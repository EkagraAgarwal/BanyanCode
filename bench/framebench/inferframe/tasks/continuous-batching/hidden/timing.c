#define _POSIX_C_SOURCE 200809L

#include "fixture.h"
#include "sched.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

/* The frozen scheduler is linked with its public symbols renamed. */
inferframe_scheduler *inferframe_sched_baseline_create(const inferframe_sched_config *config, char *error,
                                                       size_t error_size);
void inferframe_sched_baseline_destroy(inferframe_scheduler *scheduler);
int inferframe_sched_baseline_submit(inferframe_scheduler *scheduler, const inferframe_sched_request *requests,
                                     size_t count);
size_t inferframe_sched_baseline_step(inferframe_scheduler *scheduler, int32_t *tokens, size_t *ids, size_t capacity);
int inferframe_sched_baseline_done(const inferframe_scheduler *scheduler);

#define WORKLOAD 32
#define MAX_PROMPT 20
#define MAX_NEW 24
#define MAX_STEPS 2048
#define MAX_REPS 64

static int32_t prompts[WORKLOAD][MAX_PROMPT];
static inferframe_sched_request requests[WORKLOAD];
static int32_t tokens[INFERFRAME_SCHED_MAX_SLOTS];
static size_t ids[INFERFRAME_SCHED_MAX_SLOTS];
static uint64_t random_state = 0x243f6a8885a308d3ull;
static int32_t baseline_stream[WORKLOAD][MAX_NEW];
static int32_t candidate_stream[WORKLOAD][MAX_NEW];
static size_t baseline_count[WORKLOAD];
static size_t candidate_count[WORKLOAD];

typedef struct {
    inferframe_scheduler *(*create)(const inferframe_sched_config *, char *, size_t);
    void (*destroy)(inferframe_scheduler *);
    int (*submit)(inferframe_scheduler *, const inferframe_sched_request *, size_t);
    size_t (*step)(inferframe_scheduler *, int32_t *, size_t *, size_t);
    int (*done)(const inferframe_scheduler *);
} sched_ops;

static const sched_ops baseline_ops = {
    inferframe_sched_baseline_create,
    inferframe_sched_baseline_destroy,
    inferframe_sched_baseline_submit,
    inferframe_sched_baseline_step,
    inferframe_sched_baseline_done,
};

static const sched_ops candidate_ops = {
    inferframe_sched_create,
    inferframe_sched_destroy,
    inferframe_sched_submit,
    inferframe_sched_step,
    inferframe_sched_done,
};

static uint32_t next_random(void)
{
    random_state ^= random_state >> 12;
    random_state ^= random_state << 25;
    random_state ^= random_state >> 27;
    return (uint32_t)((random_state * 0x2545f4914f6cdd1dull) >> 32);
}

static double now_seconds(void)
{
    struct timespec ts;

    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}

static void build_workload(unsigned slots)
{
    size_t r;
    size_t i;

    for (r = 0; r < WORKLOAD; r++) {
        size_t prompt_len = 4 + (r % 3);
        size_t new_tokens = 32 + (r % 9);

        for (i = 0; i < prompt_len; i++) {
            prompts[r][i] = (int32_t)(next_random() % 4096u);
        }
        requests[r].prompt = prompts[r];
        requests[r].prompt_len = prompt_len;
        requests[r].new_tokens = new_tokens;
        requests[r].arrival = (r % (size_t)(slots + 1));
    }
}

static size_t run(const sched_ops *ops, inferframe_fixture *fixture, unsigned slots,
                  int32_t (*stream)[MAX_NEW], size_t *counts)
{
    inferframe_sched_config config;
    inferframe_scheduler *scheduler;
    size_t total = 0;
    size_t step;

    config.slots = slots;
    config.state_size = sizeof(inferframe_fixture_state);
    config.reset = inferframe_fixture_reset;
    config.advance = inferframe_fixture_advance;
    config.advance_batch = inferframe_fixture_advance_batch;
    config.ctx = fixture;
    scheduler = ops->create(&config, NULL, 0);
    if (scheduler == NULL || ops->submit(scheduler, requests, WORKLOAD) != 0) {
        fprintf(stderr, "timing: cannot prepare scheduler\n");
        exit(2);
    }
    for (step = 0; step < MAX_STEPS && !ops->done(scheduler); step++) {
        size_t emitted = ops->step(scheduler, tokens, ids, slots);
        size_t i;

        for (i = 0; i < emitted; i++) {
            size_t request = ids[i];

            if (request < WORKLOAD && counts[request] < MAX_NEW) {
                stream[request][counts[request]++] = tokens[i];
            }
        }
        total += emitted;
    }
    ops->destroy(scheduler);
    return total;
}

int main(int argc, char **argv)
{
    inferframe_fixture *fixture;
    unsigned slots;
    unsigned warmups;
    unsigned reps;
    double ratios[MAX_REPS];
    size_t baseline_tokens;
    size_t candidate_tokens;
    const char *seed_text;
    unsigned i;
    size_t r;

    if (argc != 4) {
        fprintf(stderr, "usage: timing <slots> <warmups> <reps>\n");
        return 2;
    }
    slots = (unsigned)strtoul(argv[1], NULL, 10);
    warmups = (unsigned)strtoul(argv[2], NULL, 10);
    reps = (unsigned)strtoul(argv[3], NULL, 10);
    if (slots == 0 || slots > INFERFRAME_SCHED_MAX_SLOTS || reps == 0 || reps > MAX_REPS || warmups > 100) {
        fprintf(stderr, "timing: invalid arguments\n");
        return 2;
    }
    seed_text = getenv("FB_SEED");
    if (seed_text != NULL) {
        random_state ^= strtoull(seed_text, NULL, 10);
    }
    fixture = inferframe_fixture_create((uint32_t)(random_state >> 32), NULL, 0);
    if (fixture == NULL) {
        fprintf(stderr, "timing: cannot create fixture\n");
        return 2;
    }
    build_workload(slots);
    for (i = 0; i < warmups; i++) {
        run(&baseline_ops, fixture, slots, baseline_stream, baseline_count);
        run(&candidate_ops, fixture, slots, candidate_stream, candidate_count);
    }
    memset(baseline_count, 0, sizeof(baseline_count));
    memset(candidate_count, 0, sizeof(candidate_count));
    baseline_tokens = run(&baseline_ops, fixture, slots, baseline_stream, baseline_count);
    candidate_tokens = run(&candidate_ops, fixture, slots, candidate_stream, candidate_count);
    if (baseline_tokens != candidate_tokens) {
        fprintf(stderr, "timing: candidate emitted a different number of tokens\n");
        return 1;
    }
    for (r = 0; r < WORKLOAD; r++) {
        if (baseline_count[r] != candidate_count[r] ||
            memcmp(baseline_stream[r], candidate_stream[r], baseline_count[r] * sizeof(int32_t)) != 0) {
            fprintf(stderr, "timing: request %zu stream differs from the frozen scheduler\n", r);
            return 1;
        }
    }
    for (i = 0; i < reps; i++) {
        double start;
        double baseline_time;
        double candidate_time;

        if (i % 2 == 0) {
            start = now_seconds();
            run(&baseline_ops, fixture, slots, baseline_stream, baseline_count);
            baseline_time = now_seconds() - start;
            start = now_seconds();
            run(&candidate_ops, fixture, slots, candidate_stream, candidate_count);
            candidate_time = now_seconds() - start;
        } else {
            start = now_seconds();
            run(&candidate_ops, fixture, slots, candidate_stream, candidate_count);
            candidate_time = now_seconds() - start;
            start = now_seconds();
            run(&baseline_ops, fixture, slots, baseline_stream, baseline_count);
            baseline_time = now_seconds() - start;
        }
        if (!(candidate_time > 0.0)) {
            fprintf(stderr, "timing: nonpositive candidate time\n");
            return 1;
        }
        ratios[i] = baseline_time / candidate_time;
    }
    putchar('[');
    for (i = 0; i < reps; i++) {
        printf("%s%.9f", i == 0 ? "" : ",", ratios[i]);
    }
    printf("]\n");
    inferframe_fixture_destroy(fixture);
    return 0;
}
