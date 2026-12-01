#include "sched.h"
#include "sched_fixture.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define WORKLOAD 32
#define MAX_PROMPT 16
#define MAX_NEW 20
#define MAX_STEPS 512
#define REPEATS 5

static int32_t prompts[WORKLOAD][MAX_PROMPT];
static inferframe_sched_request requests[WORKLOAD];
static int32_t tokens[INFERFRAME_SCHED_MAX_SLOTS];
static size_t ids[INFERFRAME_SCHED_MAX_SLOTS];

static double now_seconds(void)
{
    struct timespec ts;

    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}

static void build_workload(void)
{
    size_t r;
    size_t i;

    for (r = 0; r < WORKLOAD; r++) {
        size_t prompt_len = 8 + (r % 9);
        size_t new_tokens = 12 + (r % 9);

        for (i = 0; i < prompt_len; i++) {
            prompts[r][i] = (int32_t)((r * 41 + i * 17) % 4096);
        }
        requests[r].prompt = prompts[r];
        requests[r].prompt_len = prompt_len;
        requests[r].new_tokens = new_tokens;
        requests[r].arrival = r % 4;
    }
}

static size_t sequential_tokens(inferframe_fixture *fixture)
{
    size_t r;
    size_t total = 0;

    for (r = 0; r < WORKLOAD; r++) {
        inferframe_fixture_state state;
        int32_t token = 0;
        size_t i;

        inferframe_fixture_reset(&state, &requests[r], 0, fixture);
        for (i = 0; i < requests[r].prompt_len; i++) {
            token = inferframe_fixture_advance(&state, requests[r].prompt[i], i, fixture);
        }
        for (i = 0; i < requests[r].new_tokens; i++) {
            total++;
            if (i + 1 < requests[r].new_tokens) {
                token = inferframe_fixture_advance(&state, token, requests[r].prompt_len + i, fixture);
            }
        }
    }
    return total;
}

static size_t scheduled_tokens(inferframe_fixture *fixture)
{
    inferframe_sched_config config;
    inferframe_scheduler *scheduler;
    size_t total = 0;
    size_t step;

    config.slots = 4;
    config.state_size = sizeof(inferframe_fixture_state);
    config.reset = inferframe_fixture_reset;
    config.advance = inferframe_fixture_advance;
    config.advance_batch = inferframe_fixture_advance_batch;
    config.ctx = fixture;
    scheduler = inferframe_sched_create(&config, NULL, 0);
    if (scheduler == NULL || inferframe_sched_submit(scheduler, requests, WORKLOAD) != 0) {
        fprintf(stderr, "sched-perf: cannot prepare scheduler\n");
        exit(2);
    }
    for (step = 0; step < MAX_STEPS && !inferframe_sched_done(scheduler); step++) {
        total += inferframe_sched_step(scheduler, tokens, ids, 4);
    }
    inferframe_sched_destroy(scheduler);
    return total;
}

int main(void)
{
    inferframe_fixture *fixture;
    double sequential_time = 0.0;
    double scheduled_time = 0.0;
    size_t expected;
    size_t i;

    fixture = inferframe_fixture_create(20260520u, NULL, 0);
    if (fixture == NULL) {
        fprintf(stderr, "sched-perf: cannot create fixture\n");
        return 2;
    }
    build_workload();
    expected = sequential_tokens(fixture);
    if (scheduled_tokens(fixture) != expected) {
        fprintf(stderr, "sched-perf: scheduler changed the token stream\n");
        return 1;
    }
    for (i = 0; i < REPEATS; i++) {
        double start;

        start = now_seconds();
        sequential_tokens(fixture);
        sequential_time += now_seconds() - start;
        start = now_seconds();
        scheduled_tokens(fixture);
        scheduled_time += now_seconds() - start;
    }
    printf("continuous decode: sequential %.0f tokens/s, scheduler %.0f tokens/s, ratio %.2fx\n",
           (double)expected * (double)REPEATS / sequential_time,
           (double)expected * (double)REPEATS / scheduled_time, sequential_time / scheduled_time);
    inferframe_fixture_destroy(fixture);
    return 0;
}
