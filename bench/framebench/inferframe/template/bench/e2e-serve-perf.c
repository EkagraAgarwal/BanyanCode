#define _POSIX_C_SOURCE 200809L

#include "inferframe.h"
#include "serve.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define SLOTS 4
#define MAX_SEQ 64
#define THREADS 1
#define WARMUP 1
#define REPS 5

/*
 * Frozen all-baseline engine: the complete single-request runtime this release
 * started from. `bench/e2e-serve-baseline.c` is compiled with its entry points
 * renamed, and the frozen Q4, paged attention and MoE kernels provide its
 * module calls.
 */
typedef struct inferframe_baseline_model inferframe_baseline_model;

inferframe_baseline_model *inferframe_baseline_model_load(const char *path, char *error, size_t error_size);
void inferframe_baseline_model_free(inferframe_baseline_model *model);
int inferframe_baseline_generate(inferframe_baseline_model *model, const int32_t *prompt, size_t prompt_len, size_t n,
                                 unsigned threads, int32_t *output, char *error, size_t error_size);

static double now_seconds(void)
{
    struct timespec ts;

    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}

static int run_scheduled(inferframe_serve_engine *engine, const inferframe_sched_request *requests, size_t count,
                         int32_t served[][INFERFRAME_SERVE_WORKLOAD_MAX_NEW], size_t *served_count, size_t *total)
{
    inferframe_sched_config config;
    inferframe_scheduler *scheduler;
    int32_t tokens[INFERFRAME_SERVE_MAX_SLOTS];
    size_t ids[INFERFRAME_SERVE_MAX_SLOTS];
    size_t step;
    size_t i;

    config.slots = SLOTS;
    config.state_size = inferframe_serve_state_size(engine);
    config.reset = inferframe_serve_reset;
    config.advance = inferframe_serve_advance;
    config.advance_batch = inferframe_serve_advance_batch;
    config.ctx = engine;
    scheduler = inferframe_sched_create(&config, NULL, 0);
    if (scheduler == NULL || inferframe_sched_submit(scheduler, requests, count) != 0) {
        fprintf(stderr, "e2e-serve: cannot prepare the scheduler\n");
        inferframe_sched_destroy(scheduler);
        return -1;
    }
    memset(served_count, 0, INFERFRAME_SERVE_WORKLOAD * sizeof(size_t));
    *total = 0;
    for (step = 0; step < 4096 && !inferframe_sched_done(scheduler); step++) {
        size_t emitted = inferframe_sched_step(scheduler, tokens, ids, SLOTS);

        for (i = 0; i < emitted; i++) {
            size_t request = ids[i];

            if (request >= count || served_count[request] >= requests[request].new_tokens) {
                inferframe_sched_destroy(scheduler);
                fprintf(stderr, "e2e-serve: scheduler emitted an unexpected token\n");
                return -1;
            }
            served[request][served_count[request]++] = tokens[i];
        }
        *total += emitted;
    }
    if (!inferframe_sched_done(scheduler)) {
        inferframe_sched_destroy(scheduler);
        fprintf(stderr, "e2e-serve: scheduler did not finish the workload\n");
        return -1;
    }
    inferframe_sched_destroy(scheduler);
    return 0;
}

static int run_baseline(inferframe_baseline_model *model, const inferframe_sched_request *requests, size_t count,
                        size_t *total)
{
    static int32_t output[INFERFRAME_SERVE_WORKLOAD_MAX_NEW];
    char error[256] = {0};
    size_t request;

    *total = 0;
    for (request = 0; request < count; request++) {
        if (inferframe_baseline_generate(model, requests[request].prompt, requests[request].prompt_len,
                                         requests[request].new_tokens, THREADS, output, error, sizeof(error)) != 0) {
            fprintf(stderr, "e2e-serve: reference engine failed: %s\n", error);
            return -1;
        }
        *total += requests[request].new_tokens;
    }
    return 0;
}

int main(int argc, char **argv)
{
    static int32_t prompts[INFERFRAME_SERVE_WORKLOAD][INFERFRAME_SERVE_WORKLOAD_MAX_PROMPT];
    static int32_t expected[INFERFRAME_SERVE_WORKLOAD][INFERFRAME_SERVE_WORKLOAD_MAX_NEW];
    static int32_t served[INFERFRAME_SERVE_WORKLOAD][INFERFRAME_SERVE_WORKLOAD_MAX_NEW];
    static size_t served_count[INFERFRAME_SERVE_WORKLOAD];
    inferframe_sched_request requests[INFERFRAME_SERVE_WORKLOAD];
    inferframe_serve_config config;
    inferframe_serve_engine *engine;
    inferframe_model *model;
    inferframe_baseline_model *baseline;
    const char *model_path = argc > 1 ? argv[1] : "build/model.bin";
    char error[256] = {0};
    double ratios[REPS];
    double baseline_time = 0.0;
    double serving_time = 0.0;
    size_t expected_total = 0;
    size_t serving_total = 0;
    size_t count;
    size_t request;
    size_t i;

    model = inferframe_model_load(model_path, error, sizeof(error));
    if (model == NULL) {
        fprintf(stderr, "e2e-serve: %s: %s\n", model_path, error);
        return 1;
    }
    baseline = inferframe_baseline_model_load(model_path, error, sizeof(error));
    if (baseline == NULL) {
        fprintf(stderr, "e2e-serve: %s: %s\n", model_path, error);
        inferframe_model_free(model);
        return 1;
    }
    count = inferframe_serve_workload(requests, prompts, INFERFRAME_SERVE_WORKLOAD);
    config.max_seq = MAX_SEQ;
    config.slots = SLOTS;
    config.threads = THREADS;
    engine = inferframe_serve_create(model, &config, error, sizeof(error));
    if (engine == NULL) {
        fprintf(stderr, "e2e-serve: %s\n", error);
        inferframe_baseline_model_free(baseline);
        inferframe_model_free(model);
        return 1;
    }

    for (request = 0; request < count; request++) {
        if (inferframe_serve_generate(engine, requests[request].prompt, requests[request].prompt_len,
                                      requests[request].new_tokens, expected[request], error, sizeof(error)) != 0) {
            fprintf(stderr, "e2e-serve: %s\n", error);
            inferframe_serve_destroy(engine);
            inferframe_baseline_model_free(baseline);
            inferframe_model_free(model);
            return 1;
        }
        expected_total += requests[request].new_tokens;
    }
    if (run_scheduled(engine, requests, count, served, served_count, &serving_total) != 0) {
        inferframe_serve_destroy(engine);
        inferframe_baseline_model_free(baseline);
        inferframe_model_free(model);
        return 1;
    }
    for (request = 0; request < count; request++) {
        if (served_count[request] != requests[request].new_tokens ||
            memcmp(served[request], expected[request], requests[request].new_tokens * sizeof(int32_t)) != 0) {
            fprintf(stderr, "e2e-serve: request %zu differs from sequential decoding\n", request);
            inferframe_serve_destroy(engine);
            inferframe_baseline_model_free(baseline);
            inferframe_model_free(model);
            return 1;
        }
    }
    if (serving_total != expected_total) {
        fprintf(stderr, "e2e-serve: scheduler emitted %zu of %zu tokens\n", serving_total, expected_total);
        inferframe_serve_destroy(engine);
        inferframe_baseline_model_free(baseline);
        inferframe_model_free(model);
        return 1;
    }

    for (i = 0; i < WARMUP; i++) {
        size_t total;

        if (run_baseline(baseline, requests, count, &total) != 0 ||
            run_scheduled(engine, requests, count, served, served_count, &total) != 0) {
            inferframe_serve_destroy(engine);
            inferframe_baseline_model_free(baseline);
            inferframe_model_free(model);
            return 1;
        }
    }
    for (i = 0; i < REPS; i++) {
        size_t total;
        double start;

        if (i % 2 == 0) {
            start = now_seconds();
            if (run_baseline(baseline, requests, count, &total) != 0) {
                return 1;
            }
            baseline_time += now_seconds() - start;
            start = now_seconds();
            if (run_scheduled(engine, requests, count, served, served_count, &total) != 0) {
                return 1;
            }
            serving_time += now_seconds() - start;
        } else {
            start = now_seconds();
            if (run_scheduled(engine, requests, count, served, served_count, &total) != 0) {
                return 1;
            }
            serving_time += now_seconds() - start;
            start = now_seconds();
            if (run_baseline(baseline, requests, count, &total) != 0) {
                return 1;
            }
            baseline_time += now_seconds() - start;
        }
        ratios[i] = baseline_time / serving_time;
        baseline_time = 0.0;
        serving_time = 0.0;
    }
    {
        double sorted[REPS];

        memcpy(sorted, ratios, sizeof(sorted));
        for (i = 0; i < REPS; i++) {
            size_t j;

            for (j = i + 1; j < REPS; j++) {
                if (sorted[j] < sorted[i]) {
                    double swap = sorted[i];

                    sorted[i] = sorted[j];
                    sorted[j] = swap;
                }
            }
        }
        printf("end-to-end serving: %zu requests, %zu tokens, %.2fx vs the all-baseline engine "
               "(median of %u pairs)\n",
               count, expected_total, sorted[REPS / 2], REPS);
    }
    inferframe_serve_destroy(engine);
    inferframe_baseline_model_free(baseline);
    inferframe_model_free(model);
    return 0;
}
