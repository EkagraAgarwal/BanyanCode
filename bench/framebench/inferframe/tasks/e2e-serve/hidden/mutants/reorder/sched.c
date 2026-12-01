#include "sched.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/*
 * Frozen sequential scheduler. It finishes one request before admitting the
 * next one, so only a single slot is ever busy. Kept as the comparison point
 * for the continuous-decode work in the release queue.
 */

#define MAX_REQUESTS INFERFRAME_SCHED_MAX_REQUESTS
#define MAX_PROMPT INFERFRAME_SCHED_MAX_PROMPT
#define NONE SIZE_MAX

struct inferframe_scheduler {
    inferframe_sched_config cfg;
    unsigned char *states;
    size_t owner[INFERFRAME_SCHED_MAX_SLOTS];
    size_t position[INFERFRAME_SCHED_MAX_SLOTS];
    int32_t pending[INFERFRAME_SCHED_MAX_SLOTS];
    size_t emitted[INFERFRAME_SCHED_MAX_SLOTS];
    size_t used[INFERFRAME_SCHED_MAX_SLOTS];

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

    if (config == NULL || config->slots == 0 || config->slots > INFERFRAME_SCHED_MAX_SLOTS ||
        config->state_size == 0 || config->reset == NULL || config->advance == NULL) {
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
        count > INFERFRAME_SCHED_MAX_REQUESTS - scheduler->submitted) {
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
    size_t i;

    spec.prompt = scheduler->prompt[request];
    spec.prompt_len = scheduler->prompt_len[request];
    spec.new_tokens = scheduler->new_tokens[request];
    spec.arrival = scheduler->arrival[request];
    scheduler->cfg.reset(state, &spec, slot, scheduler->cfg.ctx);
    for (i = 0; i < spec.prompt_len; i++) {
        scheduler->pending[slot] = scheduler->cfg.advance(state, spec.prompt[i], i, scheduler->cfg.ctx);
        scheduler->position[slot] = i + 1;
    }
    scheduler->owner[slot] = request;
    scheduler->emitted[slot] = 0;
    scheduler->used[slot] = 1;
    scheduler->admitted[request] = scheduler->step;
    scheduler->next_request = request + 1;
    if (spec.new_tokens == 0) {
        sched_retire(scheduler, slot);
    }
}

size_t inferframe_sched_step(inferframe_scheduler *scheduler, int32_t *tokens, size_t *request_ids, size_t capacity)
{
    size_t emitted = 0;
    size_t active = 0;
    size_t slot;

    if (scheduler == NULL || tokens == NULL || request_ids == NULL || capacity == 0) {
        return 0;
    }
    for (slot = 0; slot < scheduler->cfg.slots; slot++) {
        if (scheduler->owner[slot] != NONE) {
            active++;
        }
    }
    /* One request at a time: a slot is only taken when the runtime is idle. */
    while (active == 0 && scheduler->next_request < scheduler->submitted &&
           scheduler->arrival[scheduler->next_request] <= scheduler->step) {
        sched_admit(scheduler, scheduler->next_request, 0);
        if (scheduler->owner[0] == NONE) {
            continue; /* a request with no generated tokens retires at once */
        }
        active = 1;
    }
    for (slot = 0; slot < scheduler->cfg.slots && emitted < capacity; slot++) {
        size_t request = scheduler->owner[slot];
        size_t count;
        int32_t token;

        if (request == NONE) {
            continue;
        }
        token = scheduler->pending[slot];
        tokens[emitted] = token;
        /* Mutant: label every stream with the next request number. */
        request_ids[emitted] = (request + 1) % scheduler->submitted;
        emitted++;
        count = scheduler->emitted[slot] + 1;
        if (count < scheduler->new_tokens[request]) {
            void *state = scheduler->states + slot * scheduler->cfg.state_size;

            scheduler->pending[slot] = scheduler->cfg.advance(state, token, scheduler->position[slot], scheduler->cfg.ctx);
            scheduler->position[slot]++;
            scheduler->emitted[slot] = count;
        } else {
            sched_retire(scheduler, slot);
        }
    }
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
