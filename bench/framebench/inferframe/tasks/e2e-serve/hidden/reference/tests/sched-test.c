#include "inferframe.h"
#include "sched.h"
#include "sched_fixture.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define REQUESTS 9
#define MAX_NEW 16
#define MAX_PROMPT 64
#define MAX_STEPS 256

static int32_t prompts[REQUESTS][MAX_PROMPT];
static inferframe_sched_request requests[REQUESTS];
static int32_t expected[REQUESTS][MAX_NEW];
static int32_t actual[REQUESTS][MAX_NEW];
static size_t actual_count[REQUESTS];
static size_t expected_count[REQUESTS];
static size_t first_step[REQUESTS];
static size_t retired_step[REQUESTS];

static void build_requests(void)
{
    static const size_t arrival[REQUESTS] = {0, 0, 1, 2, 2, 4, 5, 7, 0};
    static const size_t prompt_len[REQUESTS] = {7, 5, 11, 3, 9, 6, 13, 4, 8};
    static const size_t new_tokens[REQUESTS] = {5, 0, 9, 3, 12, 1, 7, 10, 6};
    size_t r;
    size_t i;

    for (r = 0; r < REQUESTS; r++) {
        for (i = 0; i < prompt_len[r]; i++) {
            prompts[r][i] = (int32_t)((r * 37 + i * 11) % 4096);
        }
        requests[r].prompt = prompts[r];
        requests[r].prompt_len = prompt_len[r];
        requests[r].new_tokens = new_tokens[r];
        requests[r].arrival = arrival[r];
        expected_count[r] = new_tokens[r];
    }
}

static void build_expected(inferframe_fixture *fixture)
{
    size_t r;
    size_t e;

    for (r = 0; r < REQUESTS; r++) {
        inferframe_fixture_state state;
        int32_t token = 0;

        inferframe_fixture_reset(&state, &requests[r], 0, fixture);
        for (e = 0; e < requests[r].prompt_len; e++) {
            token = inferframe_fixture_advance(&state, requests[r].prompt[e], e, fixture);
        }
        for (e = 0; e < requests[r].new_tokens; e++) {
            expected[r][e] = token;
            if (e + 1 < requests[r].new_tokens) {
                token = inferframe_fixture_advance(&state, token, requests[r].prompt_len + e, fixture);
            }
        }
    }
}

int main(void)
{
    inferframe_fixture *fixture;
    inferframe_sched_config config;
    inferframe_scheduler *scheduler;
    int32_t tokens[INFERFRAME_SCHED_MAX_SLOTS];
    size_t ids[INFERFRAME_SCHED_MAX_SLOTS];
    size_t step;
    size_t r;
    size_t i;

    fixture = inferframe_fixture_create(20260520u, NULL, 0);
    if (fixture == NULL) {
        fprintf(stderr, "sched-test: cannot create fixture\n");
        return 2;
    }
    build_requests();
    build_expected(fixture);
    memset(first_step, 0xff, sizeof(first_step));
    memset(retired_step, 0xff, sizeof(retired_step));

    config.slots = 4;
    config.state_size = sizeof(inferframe_fixture_state);
    config.reset = inferframe_fixture_reset;
    config.advance = inferframe_fixture_advance;
    config.advance_batch = inferframe_fixture_advance_batch;
    config.ctx = fixture;
    scheduler = inferframe_sched_create(&config, NULL, 0);
    if (scheduler == NULL || inferframe_sched_submit(scheduler, requests, REQUESTS) != 0) {
        fprintf(stderr, "sched-test: cannot create or submit scheduler\n");
        return 2;
    }
    for (step = 0; step < MAX_STEPS && !inferframe_sched_done(scheduler); step++) {
        size_t emitted = inferframe_sched_step(scheduler, tokens, ids, 4);

        if (emitted > 4 || inferframe_sched_active(scheduler) > 4) {
            fprintf(stderr, "sched-test: slot capacity exceeded\n");
            return 1;
        }
        for (i = 0; i < emitted; i++) {
            size_t request = ids[i];

            if (request >= REQUESTS || actual_count[request] >= expected_count[request]) {
                fprintf(stderr, "sched-test: unexpected token for request %zu\n", request);
                return 1;
            }
            if (request < REQUESTS && step < requests[request].arrival) {
                fprintf(stderr, "sched-test: request %zu emitted before arrival\n", request);
                return 1;
            }
            actual[request][actual_count[request]++] = tokens[i];
            if (actual_count[request] == expected_count[request]) {
                retired_step[request] = step;
            }
        }
        for (r = 0; r < REQUESTS; r++) {
            int slot = inferframe_sched_slot_for(scheduler, r);
            int64_t position = inferframe_sched_position(scheduler, r);

            if (slot >= 0) {
                if (first_step[r] == SIZE_MAX) {
                    first_step[r] = step;
                }
                if (position != (int64_t)(requests[r].prompt_len + actual_count[r])) {
                    fprintf(stderr, "sched-test: request %zu has position %lld\n", r, (long long)position);
                    return 1;
                }
            }
        }
    }
    if (!inferframe_sched_done(scheduler)) {
        fprintf(stderr, "sched-test: scheduler did not finish\n");
        return 1;
    }
    for (r = 0; r < REQUESTS; r++) {
        if (actual_count[r] != expected_count[r] || memcmp(actual[r], expected[r], expected_count[r] * sizeof(int32_t)) != 0) {
            fprintf(stderr, "sched-test: request %zu token stream differs\n", r);
            return 1;
        }
        if (inferframe_sched_slot_for(scheduler, r) >= 0) {
            fprintf(stderr, "sched-test: request %zu kept its slot after finishing\n", r);
            return 1;
        }
        if (first_step[r] != SIZE_MAX && first_step[r] < requests[r].arrival) {
            fprintf(stderr, "sched-test: request %zu admitted before arrival\n", r);
            return 1;
        }
        if (expected_count[r] > 0 && retired_step[r] == SIZE_MAX) {
            fprintf(stderr, "sched-test: request %zu never retired\n", r);
            return 1;
        }
    }
    inferframe_sched_destroy(scheduler);
    inferframe_fixture_destroy(fixture);
    printf("sched-test: ok\n");
    return 0;
}
