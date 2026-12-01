#include "fixture.h"
#include "sched.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef __ARM_NEON
#include <arm_neon.h>
#endif

/*
 * Trusted continuous-decode candidate. It keeps one state per slot for the
 * life of a request, fills all available slots from the arrival queue and
 * steps every live sequence through the model's grouped callback in one call.
 * The callback does the same per-sequence integer work as the single-token
 * path; only the scheduling of slots changes.
 */

#define MAX_REQUESTS INFERFRAME_SCHED_MAX_REQUESTS
#define MAX_PROMPT INFERFRAME_SCHED_MAX_PROMPT
#define NONE SIZE_MAX
#define SLOTS INFERFRAME_SCHED_MAX_SLOTS
#define WEIGHTS INFERFRAME_FIXTURE_WEIGHTS

/*
 * Grouped dot kernel. One row of int8 weights is decoded once and reused by
 * every sequence in the group. On ARM the four int32x4 accumulators are kept
 * in registers and the products use the dot-product extension; other targets
 * take the plain scalar path.
 */
static void grouped_dot(const int8_t *weights, size_t count, const int8_t *activations, int32_t *results)
{
    size_t i;
    size_t k;

#ifdef __ARM_NEON
    for (k = 0; k < count; k++) {
        int32x4_t sum[4] = {vdupq_n_s32(0), vdupq_n_s32(0), vdupq_n_s32(0), vdupq_n_s32(0)};
        int8x16_t activation = vdupq_n_s8(activations[k]);

        for (i = 0; i < WEIGHTS; i += 64) {
            int8x16_t w0 = vld1q_s8(weights + i);
            int8x16_t w1 = vld1q_s8(weights + i + 16);
            int8x16_t w2 = vld1q_s8(weights + i + 32);
            int8x16_t w3 = vld1q_s8(weights + i + 48);

            sum[0] = vdotq_s32(sum[0], w0, activation);
            sum[1] = vdotq_s32(sum[1], w1, activation);
            sum[2] = vdotq_s32(sum[2], w2, activation);
            sum[3] = vdotq_s32(sum[3], w3, activation);
        }
        results[k] = vaddvq_s32(vaddq_s32(vaddq_s32(sum[0], sum[1]), vaddq_s32(sum[2], sum[3])));
    }
#else
    for (k = 0; k < count; k++) {
        int32_t total = 0;

        for (i = 0; i < WEIGHTS; i++) {
            total += (int32_t)weights[i] * (int32_t)activations[k];
        }
        results[k] = total;
    }
#endif
}

static void grouped_step(void *context, void **states, const int32_t *tokens, const size_t *positions, size_t count,
                         int32_t *next)
{
    uint32_t hashes[SLOTS];
    int32_t accumulators[SLOTS];
    int32_t dots[4];
    int8_t weights[WEIGHTS];
    int8_t activations[SLOTS];
    size_t row;
    size_t s;
    size_t k;

    for (s = 0; s < count; s++) {
        hashes[s] = inferframe_fixture_prepare(states[s], tokens[s], positions[s]);
        accumulators[s] = 0;
    }
    for (row = 0; row < INFERFRAME_FIXTURE_ROWS; row++) {
        inferframe_fixture_row(context, row, weights);
        for (s = 0; s < count; s++) {
            activations[s] = (int8_t)inferframe_fixture_activation(hashes[s], row);
        }
        for (s = 0; s < count; s += 4) {
            size_t group = count - s < 4 ? count - s : 4;

            grouped_dot(weights, group, activations + s, dots);
            for (k = 0; k < group; k++) {
                accumulators[s + k] += dots[k];
            }
        }
    }
    for (s = 0; s < count; s++) {
        next[s] = inferframe_fixture_finish(hashes[s], accumulators[s]);
    }
}

struct inferframe_scheduler {
    inferframe_sched_config cfg;
    unsigned char *states;
    size_t owner[SLOTS];
    size_t position[SLOTS];
    int32_t pending[SLOTS];
    size_t emitted[SLOTS];

    size_t arrival[MAX_REQUESTS];
    size_t prompt_len[MAX_REQUESTS];
    size_t new_tokens[MAX_REQUESTS];
    int32_t prompt[MAX_REQUESTS][MAX_PROMPT];
    size_t submitted;
    size_t next_request;
    size_t admitted[MAX_REQUESTS];
    size_t retired_step[MAX_REQUESTS];
    int done[MAX_REQUESTS];
    size_t step;
};

static int sched_error(char *error, size_t error_size, const char *message)
{
    if (error != NULL && error_size > 0) {
        snprintf(error, error_size, "%s", message);
    }
    return -1;
}

inferframe_scheduler *inferframe_sched_create(const inferframe_sched_config *config, char *error, size_t error_size)
{
    inferframe_scheduler *scheduler;

    if (config == NULL || config->slots == 0 || config->slots > SLOTS || config->state_size == 0 ||
        config->reset == NULL || config->advance == NULL || config->advance_batch == NULL) {
        sched_error(error, error_size, "invalid scheduler configuration");
        return NULL;
    }
    scheduler = calloc(1, sizeof(*scheduler));
    if (scheduler == NULL) {
        sched_error(error, error_size, "out of memory");
        return NULL;
    }
    scheduler->states = calloc(config->slots, config->state_size);
    if (scheduler->states == NULL) {
        free(scheduler);
        sched_error(error, error_size, "out of memory");
        return NULL;
    }
    scheduler->cfg = *config;
    memset(scheduler->owner, 0xff, sizeof(scheduler->owner));
    memset(scheduler->admitted, 0xff, sizeof(scheduler->admitted));
    memset(scheduler->retired_step, 0xff, sizeof(scheduler->retired_step));
    return scheduler;
}

void inferframe_sched_destroy(inferframe_scheduler *scheduler)
{
    if (scheduler == NULL) {
        return;
    }
    free(scheduler->states);
    free(scheduler);
}

int inferframe_sched_submit(inferframe_scheduler *scheduler, const inferframe_sched_request *requests, size_t count)
{
    size_t i;

    if (scheduler == NULL || requests == NULL || count == 0 ||
        count > MAX_REQUESTS - scheduler->submitted) {
        return -1;
    }
    for (i = 0; i < count; i++) {
        if (requests[i].prompt == NULL || requests[i].prompt_len == 0 || requests[i].prompt_len > MAX_PROMPT) {
            return -1;
        }
    }
    for (i = 0; i < count; i++) {
        size_t index = scheduler->submitted + i;

        scheduler->arrival[index] = requests[i].arrival;
        scheduler->prompt_len[index] = requests[i].prompt_len;
        scheduler->new_tokens[index] = requests[i].new_tokens;
        memcpy(scheduler->prompt[index], requests[i].prompt, requests[i].prompt_len * sizeof(int32_t));
    }
    scheduler->submitted += count;
    return 0;
}

static void sched_retire(inferframe_scheduler *scheduler, size_t slot)
{
    size_t request = scheduler->owner[slot];

    scheduler->done[request] = 1;
    scheduler->retired_step[request] = scheduler->step;
    scheduler->owner[slot] = NONE;
    scheduler->pending[slot] = 0;
    scheduler->emitted[slot] = 0;
}

static void sched_admit(inferframe_scheduler *scheduler, size_t request, size_t slot)
{
    inferframe_sched_request spec;
    void *state = scheduler->states + slot * scheduler->cfg.state_size;

    spec.prompt = scheduler->prompt[request];
    spec.prompt_len = scheduler->prompt_len[request];
    spec.new_tokens = scheduler->new_tokens[request];
    spec.arrival = scheduler->arrival[request];
    scheduler->cfg.reset(state, &spec, slot, scheduler->cfg.ctx);
    scheduler->owner[slot] = request;
    scheduler->pending[slot] = 0;
    scheduler->position[slot] = 0;
    scheduler->emitted[slot] = 0;
    scheduler->admitted[request] = scheduler->step;
    scheduler->next_request = request + 1;
    if (spec.new_tokens == 0) {
        sched_retire(scheduler, slot);
    }
}

size_t inferframe_sched_step(inferframe_scheduler *scheduler, int32_t *tokens, size_t *request_ids, size_t capacity)
{
    void *states[SLOTS];
    int32_t batch_tokens[SLOTS];
    size_t batch_positions[SLOTS];
    int32_t batch_next[SLOTS];
    size_t batch_index[SLOTS];
    size_t emit_slot[SLOTS];
    size_t finishing[SLOTS];
    size_t admitted_slots[SLOTS];
    size_t admitted_requests[SLOTS];
    size_t slot;
    size_t emitted = 0;
    size_t batch_count = 0;
    size_t emit_count = 0;
    size_t finish_count = 0;
    size_t admitted_count = 0;
    size_t active = 0;

    if (scheduler == NULL || tokens == NULL || request_ids == NULL || capacity == 0) {
        return 0;
    }
    for (slot = 0; slot < scheduler->cfg.slots; slot++) {
        if (scheduler->owner[slot] != NONE) {
            active++;
        }
    }
    for (slot = 0; slot < scheduler->cfg.slots && scheduler->next_request < scheduler->submitted; slot++) {
        size_t request = scheduler->next_request;

        if (scheduler->owner[slot] != NONE || scheduler->arrival[request] > scheduler->step) {
            continue;
        }
        sched_admit(scheduler, request, slot);
        active++;
        if (scheduler->owner[slot] != NONE) {
            admitted_slots[admitted_count] = slot;
            admitted_requests[admitted_count] = request;
            admitted_count++;
        }
    }
    /* Prefill the requests admitted in this step together, one prompt
     * position at a time. The grouped model step reuses each decoded row. */
    {
        size_t max_prompt = 0;
        size_t position;
        size_t i;

        for (i = 0; i < admitted_count; i++) {
            size_t length = scheduler->prompt_len[admitted_requests[i]];

            if (length > max_prompt) {
                max_prompt = length;
            }
        }
        for (position = 0; position < max_prompt; position++) {
            size_t count = 0;

            for (i = 0; i < admitted_count; i++) {
                size_t request = admitted_requests[i];

                if (position < scheduler->prompt_len[request]) {
                    states[count] = scheduler->states + admitted_slots[i] * scheduler->cfg.state_size;
                    batch_tokens[count] = scheduler->prompt[request][position];
                    batch_positions[count] = position;
                    count++;
                }
            }
            grouped_step(scheduler->cfg.ctx, states, batch_tokens, batch_positions, count, batch_next);
            count = 0;
            for (i = 0; i < admitted_count; i++) {
                size_t request = admitted_requests[i];

                if (position < scheduler->prompt_len[request]) {
                    scheduler->pending[admitted_slots[i]] = batch_next[count++];
                }
            }
        }
        for (i = 0; i < admitted_count; i++) {
            scheduler->position[admitted_slots[i]] = scheduler->prompt_len[admitted_requests[i]];
        }
    }
    for (slot = 0; slot < scheduler->cfg.slots; slot++) {
        size_t request = scheduler->owner[slot];
        size_t count;

        if (request == NONE) {
            continue;
        }
        emit_slot[emit_count++] = slot;
        count = scheduler->emitted[slot] + 1;
        if (count < scheduler->new_tokens[request]) {
            batch_index[slot] = batch_count;
            states[batch_count] = scheduler->states + slot * scheduler->cfg.state_size;
            batch_tokens[batch_count] = scheduler->pending[slot];
            batch_positions[batch_count] = scheduler->position[slot];
            batch_count++;
        } else {
            finishing[finish_count++] = slot;
        }
    }
    if (batch_count > 0) {
        grouped_step(scheduler->cfg.ctx, states, batch_tokens, batch_positions, batch_count, batch_next);
    }
    for (slot = 0; slot < emit_count && emitted < capacity; slot++) {
        size_t index = emit_slot[slot];
        size_t request = scheduler->owner[index];
        size_t i;

        tokens[emitted] = scheduler->pending[index];
        request_ids[emitted] = request;
        emitted++;
        scheduler->emitted[index]++;
        for (i = 0; i < finish_count; i++) {
            if (finishing[i] == index) {
                sched_retire(scheduler, index);
                break;
            }
        }
        if (scheduler->owner[index] != NONE) {
            size_t batch = batch_index[index];

            scheduler->pending[index] = batch_next[batch];
            scheduler->position[index]++;
        }
    }
    (void)active;
    scheduler->step++;
    return emitted;
}

int inferframe_sched_done(const inferframe_scheduler *scheduler)
{
    size_t request;

    if (scheduler == NULL) {
        return 1;
    }
    for (request = 0; request < scheduler->submitted; request++) {
        if (!scheduler->done[request]) {
            return 0;
        }
    }
    return 1;
}

size_t inferframe_sched_active(const inferframe_scheduler *scheduler)
{
    size_t active = 0;
    size_t slot;

    if (scheduler == NULL) {
        return 0;
    }
    for (slot = 0; slot < scheduler->cfg.slots; slot++) {
        if (scheduler->owner[slot] != NONE) {
            active++;
        }
    }
    return active;
}

int inferframe_sched_slot_for(const inferframe_scheduler *scheduler, size_t request_id)
{
    size_t slot;

    if (scheduler == NULL || request_id >= scheduler->submitted) {
        return -1;
    }
    for (slot = 0; slot < scheduler->cfg.slots; slot++) {
        if (scheduler->owner[slot] == request_id) {
            return (int)slot;
        }
    }
    return -1;
}

int64_t inferframe_sched_position(const inferframe_scheduler *scheduler, size_t request_id)
{
    int slot = inferframe_sched_slot_for(scheduler, request_id);

    if (slot < 0) {
        return -1;
    }
    return (int64_t)scheduler->position[(size_t)slot];
}

int64_t inferframe_sched_admission_step(const inferframe_scheduler *scheduler, size_t request_id)
{
    if (scheduler == NULL || request_id >= scheduler->submitted || scheduler->admitted[request_id] == NONE) {
        return -1;
    }
    return (int64_t)scheduler->admitted[request_id];
}

int64_t inferframe_sched_finish_step(const inferframe_scheduler *scheduler, size_t request_id)
{
    if (scheduler == NULL || request_id >= scheduler->submitted || scheduler->retired_step[request_id] == NONE) {
        return -1;
    }
    return (int64_t)scheduler->retired_step[request_id];
}
