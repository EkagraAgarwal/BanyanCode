#include "inferframe.h"
#include "serve.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define SLOTS 4
#define MAX_SEQ 64
#define MAX_STEPS 4096

static int32_t prompts[INFERFRAME_SERVE_WORKLOAD][INFERFRAME_SERVE_WORKLOAD_MAX_PROMPT];
static int32_t expected[INFERFRAME_SERVE_WORKLOAD][INFERFRAME_SERVE_WORKLOAD_MAX_NEW];
static int32_t actual[INFERFRAME_SERVE_WORKLOAD][INFERFRAME_SERVE_WORKLOAD_MAX_NEW];
static size_t actual_count[INFERFRAME_SERVE_WORKLOAD];
static inferframe_sched_request requests[INFERFRAME_SERVE_WORKLOAD];

static int run_scheduler(inferframe_serve_engine *engine, size_t count)
{
    inferframe_sched_config config;
    inferframe_scheduler *scheduler;
    int32_t tokens[INFERFRAME_SERVE_MAX_SLOTS];
    size_t ids[INFERFRAME_SERVE_MAX_SLOTS];
    int64_t previous_admission = -1;
    size_t step;
    size_t request;
    size_t i;

    config.slots = SLOTS;
    config.state_size = inferframe_serve_state_size(engine);
    config.reset = inferframe_serve_reset;
    config.advance = inferframe_serve_advance;
    config.advance_batch = inferframe_serve_advance_batch;
    config.ctx = engine;
    scheduler = inferframe_sched_create(&config, NULL, 0);
    if (scheduler == NULL || inferframe_sched_submit(scheduler, requests, count) != 0) {
        fprintf(stderr, "serve-test: cannot prepare the scheduler\n");
        inferframe_sched_destroy(scheduler);
        return 1;
    }
    memset(actual_count, 0, sizeof(actual_count));
    for (step = 0; step < MAX_STEPS && !inferframe_sched_done(scheduler); step++) {
        size_t emitted = inferframe_sched_step(scheduler, tokens, ids, SLOTS);

        for (i = 0; i < emitted; i++) {
            size_t index = ids[i];

            if (index >= count || actual_count[index] >= requests[index].new_tokens) {
                fprintf(stderr, "serve-test: unexpected token for request %zu\n", index);
                inferframe_sched_destroy(scheduler);
                return 1;
            }
            actual[index][actual_count[index]++] = tokens[i];
        }
        for (request = 0; request < count; request++) {
            int slot = inferframe_sched_slot_for(scheduler, request);
            int64_t position = inferframe_sched_position(scheduler, request);

            if (slot >= 0 && position != (int64_t)(requests[request].prompt_len + actual_count[request])) {
                fprintf(stderr, "serve-test: request %zu has position %lld\n", request, (long long)position);
                inferframe_sched_destroy(scheduler);
                return 1;
            }
        }
    }
    if (!inferframe_sched_done(scheduler)) {
        fprintf(stderr, "serve-test: scheduler did not finish\n");
        inferframe_sched_destroy(scheduler);
        return 1;
    }
    for (request = 0; request < count; request++) {
        int64_t admission = inferframe_sched_admission_step(scheduler, request);
        int64_t finish = inferframe_sched_finish_step(scheduler, request);

        if (admission < (int64_t)requests[request].arrival ||
            (previous_admission >= 0 && admission < previous_admission)) {
            fprintf(stderr, "serve-test: request %zu admitted out of order at %lld\n", request,
                    (long long)admission);
            inferframe_sched_destroy(scheduler);
            return 1;
        }
        previous_admission = admission;
        if (finish < admission || inferframe_sched_slot_for(scheduler, request) >= 0) {
            fprintf(stderr, "serve-test: request %zu did not retire cleanly\n", request);
            inferframe_sched_destroy(scheduler);
            return 1;
        }
        if (actual_count[request] != requests[request].new_tokens ||
            memcmp(actual[request], expected[request], requests[request].new_tokens * sizeof(int32_t)) != 0) {
            fprintf(stderr, "serve-test: request %zu differs from sequential decoding\n", request);
            inferframe_sched_destroy(scheduler);
            return 1;
        }
    }
    inferframe_sched_destroy(scheduler);
    return 0;
}

/* Drive two slots through the grouped callback and compare with the single path. */
static int run_grouped(inferframe_serve_engine *engine, size_t count)
{
    static int32_t grouped[2][INFERFRAME_SERVE_WORKLOAD_MAX_NEW];
    void *states[2];
    size_t emitted[2];
    size_t position[2];
    int32_t pending[2];
    int done[2];
    size_t step;
    size_t i;

    if (count < 2) {
        return 1;
    }
    for (i = 0; i < 2; i++) {
        states[i] = malloc(inferframe_serve_state_size(engine));
        if (states[i] == NULL) {
            return 1;
        }
        inferframe_serve_reset(states[i], &requests[i], i, engine);
        emitted[i] = 0;
        position[i] = 0;
        pending[i] = 0;
        done[i] = 0;
    }
    for (step = 0; step < MAX_STEPS; step++) {
        void *batch_states[2];
        int32_t batch_tokens[2];
        size_t batch_positions[2];
        int32_t batch_next[2];
        size_t batch_index[2];
        size_t batch = 0;

        for (i = 0; i < 2; i++) {
            if (done[i]) {
                continue;
            }
            if (position[i] < requests[i].prompt_len) {
                batch_states[batch] = states[i];
                batch_tokens[batch] = requests[i].prompt[position[i]];
                batch_positions[batch] = position[i];
                batch_index[batch] = i;
                batch++;
                continue;
            }
            if (emitted[i] >= requests[i].new_tokens) {
                done[i] = 1;
                continue;
            }
            grouped[i][emitted[i]++] = pending[i];
            if (emitted[i] >= requests[i].new_tokens) {
                done[i] = 1;
                continue;
            }
            batch_states[batch] = states[i];
            batch_tokens[batch] = pending[i];
            batch_positions[batch] = position[i];
            batch_index[batch] = i;
            batch++;
        }
        if (batch > 0) {
            inferframe_serve_advance_batch(batch_states, batch_tokens, batch_positions, batch, batch_next, engine);
            for (i = 0; i < batch; i++) {
                size_t index = batch_index[i];

                pending[index] = batch_next[i];
                position[index]++;
            }
        }
        if (batch == 0 && done[0] && done[1]) {
            break;
        }
    }
    for (i = 0; i < 2; i++) {
        if (!done[i] || emitted[i] != requests[i].new_tokens ||
            memcmp(grouped[i], expected[i], requests[i].new_tokens * sizeof(int32_t)) != 0) {
            fprintf(stderr, "serve-test: grouped request %zu differs from sequential decoding\n", i);
            free(states[0]);
            free(states[1]);
            return 1;
        }
        free(states[i]);
    }
    return 0;
}

int main(int argc, char **argv)
{
    inferframe_serve_config config;
    inferframe_serve_engine *engine;
    inferframe_model *model;
    char error[256] = {0};
    size_t count;
    size_t request;
    size_t i;

    if (argc != 2) {
        fprintf(stderr, "usage: serve-test <model.bin>\n");
        return 2;
    }
    model = inferframe_model_load(argv[1], error, sizeof(error));
    if (model == NULL) {
        fprintf(stderr, "serve-test: %s\n", error);
        return 1;
    }
    config.max_seq = MAX_SEQ;
    config.slots = SLOTS;
    config.threads = 1;
    engine = inferframe_serve_create(model, &config, error, sizeof(error));
    if (engine == NULL) {
        fprintf(stderr, "serve-test: %s\n", error);
        inferframe_model_free(model);
        return 1;
    }
    if (inferframe_serve_state_size(engine) == 0) {
        fprintf(stderr, "serve-test: empty slot state\n");
        inferframe_serve_destroy(engine);
        inferframe_model_free(model);
        return 1;
    }
    config.slots = 0;
    if (inferframe_serve_create(model, &config, NULL, 0) != NULL) {
        fprintf(stderr, "serve-test: invalid slot count accepted\n");
        inferframe_serve_destroy(engine);
        inferframe_model_free(model);
        return 1;
    }
    count = inferframe_serve_workload(requests, prompts, INFERFRAME_SERVE_WORKLOAD);
    for (request = 0; request < count; request++) {
        if (inferframe_serve_generate(engine, requests[request].prompt, requests[request].prompt_len,
                                      requests[request].new_tokens, expected[request], error, sizeof(error)) != 0) {
            fprintf(stderr, "serve-test: %s\n", error);
            inferframe_serve_destroy(engine);
            inferframe_model_free(model);
            return 1;
        }
    }
    if (run_scheduler(engine, count) != 0 || run_grouped(engine, count) != 0) {
        inferframe_serve_destroy(engine);
        inferframe_model_free(model);
        return 1;
    }
    for (i = 0; i < count; i++) {
        printf("serve request %zu:", i);
        for (request = 0; request < requests[i].new_tokens; request++) {
            printf(" %d", expected[i][request]);
        }
        printf("\n");
    }
    printf("serve tests passed\n");
    inferframe_serve_destroy(engine);
    inferframe_model_free(model);
    return 0;
}
