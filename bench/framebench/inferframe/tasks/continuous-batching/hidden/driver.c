#include "fixture.h"
#include "sched.h"

#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define REQUESTS 10
#define MAX_NEW 20
#define MAX_PROMPT 24
#define MAX_STEPS 256
#define SLOTS 4

static int32_t prompts[REQUESTS][MAX_PROMPT];
static inferframe_sched_request requests[REQUESTS];
static int32_t expected[REQUESTS][MAX_NEW];
static int32_t actual[REQUESTS][MAX_NEW];
static size_t expected_count[REQUESTS];
static size_t actual_count[REQUESTS];
static size_t last_emit[REQUESTS];
static uint64_t random_state;

static int exact_ok = 1;
static int admission_ok = 1;
static int retirement_ok = 1;
static int slots_ok = 1;
static int failure_count = 0;
static char failures[32][200];

static uint32_t next_random(void)
{
    random_state ^= random_state >> 12;
    random_state ^= random_state << 25;
    random_state ^= random_state >> 27;
    return (uint32_t)((random_state * 0x2545f4914f6cdd1dull) >> 32);
}

static void record(int *flag, const char *format, ...)
{
    va_list args;

    *flag = 0;
    if (failure_count < (int)(sizeof(failures) / sizeof(failures[0]))) {
        va_start(args, format);
        vsnprintf(failures[failure_count], sizeof(failures[failure_count]), format, args);
        va_end(args);
        failure_count++;
    }
}

static void build_workload(void)
{
    static const size_t arrival[REQUESTS] = {0, 0, 1, 2, 2, 3, 40, 6, 0, 100};
    static const size_t prompt_len[REQUESTS] = {5, 9, 13, 4, 11, 7, 15, 6, 8, 10};
    static const size_t new_tokens[REQUESTS] = {4, 0, 11, 2, 9, 1, 7, 13, 5, 6};
    size_t r;
    size_t i;

    for (r = 0; r < REQUESTS; r++) {
        for (i = 0; i < prompt_len[r]; i++) {
            prompts[r][i] = (int32_t)(next_random() % 4096u);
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
    size_t i;

    for (r = 0; r < REQUESTS; r++) {
        inferframe_fixture_state state;
        int32_t token = 0;

        inferframe_fixture_reset(&state, &requests[r], 0, fixture);
        for (i = 0; i < requests[r].prompt_len; i++) {
            token = inferframe_fixture_advance(&state, requests[r].prompt[i], i, fixture);
        }
        for (i = 0; i < requests[r].new_tokens; i++) {
            expected[r][i] = token;
            if (i + 1 < requests[r].new_tokens) {
                token = inferframe_fixture_advance(&state, token, requests[r].prompt_len + i, fixture);
            }
        }
    }
}

int main(int argc, char **argv)
{
    const char *seed_text;
    inferframe_fixture *fixture;
    inferframe_sched_config config;
    inferframe_scheduler *scheduler;
    int32_t tokens[SLOTS];
    size_t ids[SLOTS];
    int seen_slots[SLOTS];
    size_t step;
    size_t r;
    size_t i;
    int finished;
    int correct;
    FILE *output;
    int64_t previous_admission = -1;

    if (argc != 2) {
        fprintf(stderr, "check driver: usage: check <result.json>\n");
        return 2;
    }
    seed_text = getenv("FB_SEED");
    if (seed_text == NULL) {
        fprintf(stderr, "check driver: FB_SEED is not set\n");
        return 2;
    }
    random_state = strtoull(seed_text, NULL, 10) ^ 0x6a09e667f3bcc909ull;
    fixture = inferframe_fixture_create((uint32_t)(random_state >> 32), NULL, 0);
    build_workload();
    build_expected(fixture);

    config.slots = SLOTS;
    config.state_size = sizeof(inferframe_fixture_state);
    config.reset = inferframe_fixture_reset;
    config.advance = inferframe_fixture_advance;
    config.advance_batch = inferframe_fixture_advance_batch;
    config.ctx = fixture;
    scheduler = inferframe_sched_create(&config, NULL, 0);
    if (scheduler == NULL || inferframe_sched_submit(scheduler, requests, REQUESTS) != 0) {
        record(&slots_ok, "candidate could not create or accept the workload");
        finished = 0;
    } else {
        for (i = 0; i < REQUESTS; i++) {
            last_emit[i] = SIZE_MAX;
        }
        for (step = 0; step < MAX_STEPS && !inferframe_sched_done(scheduler); step++) {
            size_t emitted = inferframe_sched_step(scheduler, tokens, ids, SLOTS);
            size_t live = 0;

            if (emitted > SLOTS) {
                record(&slots_ok, "step %zu produced %zu tokens with %zu slots", step, emitted, (size_t)SLOTS);
            }
            for (i = 0; i < emitted && i < SLOTS; i++) {
                size_t request = ids[i];

                if (request >= REQUESTS || actual_count[request] >= expected_count[request]) {
                    record(&exact_ok, "step %zu emitted an unexpected token for request %zu", step, request);
                    continue;
                }
                actual[request][actual_count[request]++] = tokens[i];
                last_emit[request] = step;
            }
            memset(seen_slots, 0, sizeof(seen_slots));
            for (r = 0; r < REQUESTS; r++) {
                int slot = inferframe_sched_slot_for(scheduler, r);
                int64_t position = inferframe_sched_position(scheduler, r);

                if (slot >= 0) {
                    live++;
                    if (slot >= SLOTS || seen_slots[slot]) {
                        record(&slots_ok, "step %zu: slot %d shared by live requests", step, slot);
                    } else {
                        seen_slots[slot] = 1;
                    }
                    if (position != (int64_t)(requests[r].prompt_len + actual_count[r])) {
                        record(&slots_ok, "step %zu: request %zu at position %lld", step, r, (long long)position);
                    }
                    if (actual_count[r] == expected_count[r] && expected_count[r] > 0) {
                        record(&retirement_ok, "step %zu: request %zu kept its slot after its last token", step, r);
                    }
                }
            }
            if (live > (size_t)SLOTS || live != inferframe_sched_active(scheduler)) {
                record(&slots_ok, "step %zu: %zu live requests, active count %zu", step, live,
                       inferframe_sched_active(scheduler));
            }
        }
        finished = inferframe_sched_done(scheduler);
        if (!finished) {
            record(&admission_ok, "scheduler did not finish the workload");
        }
    }

    for (r = 0; r < REQUESTS; r++) {
        int64_t admission = inferframe_sched_admission_step(scheduler, r);
        int64_t finish = inferframe_sched_finish_step(scheduler, r);

        if (scheduler == NULL) {
            break;
        }
        if (actual_count[r] != expected_count[r] ||
            memcmp(actual[r], expected[r], expected_count[r] * sizeof(int32_t)) != 0) {
            record(&exact_ok, "request %zu token stream differs from sequential decoding", r);
        }
        if (admission < 0 || admission < (int64_t)requests[r].arrival ||
            (previous_admission >= 0 && admission < previous_admission)) {
            record(&admission_ok, "request %zu admitted at step %lld (arrival %zu)", r, (long long)admission,
                   requests[r].arrival);
        } else {
            previous_admission = admission;
        }
        if (finish < 0 || finish < admission ||
            inferframe_sched_slot_for(scheduler, r) >= 0) {
            record(&retirement_ok, "request %zu not retired cleanly (finish %lld)", r, (long long)finish);
        } else if (expected_count[r] == 0 && finish != admission) {
            record(&retirement_ok, "empty request %zu finished at step %lld, not %lld", r, (long long)finish,
                   (long long)admission);
        } else if (expected_count[r] > 0 && (last_emit[r] == SIZE_MAX || finish != (int64_t)last_emit[r])) {
            record(&retirement_ok, "request %zu finished at step %lld, last token at %zu", r, (long long)finish,
                   last_emit[r]);
        }
    }
    correct = exact_ok && admission_ok && retirement_ok && slots_ok;
    output = fopen(argv[1], "w");
    if (output == NULL) {
        fprintf(stderr, "check driver: cannot write result\n");
        return 2;
    }
    fprintf(output,
            "{\"task\":\"continuous-batching\",\"build_ok\":true,\"correct\":%s,\"requirements\":{"
            "\"exact-tokens\":%s,\"admission\":%s,\"retirement\":%s,\"slots\":%s},\"failures\":[",
            correct ? "true" : "false", exact_ok ? "true" : "false", admission_ok ? "true" : "false",
            retirement_ok ? "true" : "false", slots_ok ? "true" : "false");
    for (i = 0; i < (size_t)failure_count; i++) {
        fprintf(output, "%s\"%s\"", i == 0 ? "" : ",", failures[i]);
    }
    fprintf(output, "]}\n");
    fclose(output);
    if (!correct) {
        for (i = 0; i < (size_t)failure_count; i++) {
            fprintf(stderr, "%s\n", failures[i]);
        }
    }
    inferframe_sched_destroy(scheduler);
    inferframe_fixture_destroy(fixture);
    return 0;
}
