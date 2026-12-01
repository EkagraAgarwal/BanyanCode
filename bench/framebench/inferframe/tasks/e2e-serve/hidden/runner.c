#define _POSIX_C_SOURCE 200809L

#include "serve.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define SLOTS 4
#define MAX_SEQ 64

static double now_seconds(void)
{
    struct timespec ts;

    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}

static size_t build_workload(inferframe_sched_request *requests,
                             int32_t prompts[INFERFRAME_SERVE_WORKLOAD][INFERFRAME_SERVE_WORKLOAD_MAX_PROMPT])
{
    return inferframe_serve_workload(requests, prompts, INFERFRAME_SERVE_WORKLOAD);
}

static int make_engine(inferframe_model *model, inferframe_serve_engine **engine)
{
    inferframe_serve_config config;
    char error[256] = {0};

    config.max_seq = MAX_SEQ;
    config.slots = SLOTS;
    config.threads = 1;
    *engine = inferframe_serve_create(model, &config, error, sizeof(error));
    if (*engine == NULL) {
        fprintf(stderr, "runner: %s\n", error);
        return -1;
    }
    return 0;
}

/* Run the fixed workload through the scheduler and collect one stream per request. */
static int run_scheduler(inferframe_serve_engine *engine, const inferframe_sched_request *requests, size_t count,
                         int32_t streams[INFERFRAME_SERVE_WORKLOAD][INFERFRAME_SERVE_WORKLOAD_MAX_NEW],
                         size_t counts[INFERFRAME_SERVE_WORKLOAD], int *invalid, size_t *total)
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
        inferframe_sched_destroy(scheduler);
        return -1;
    }
    memset(counts, 0, INFERFRAME_SERVE_WORKLOAD * sizeof(size_t));
    *total = 0;
    *invalid = 0;
    for (step = 0; step < 8192 && !inferframe_sched_done(scheduler); step++) {
        size_t emitted = inferframe_sched_step(scheduler, tokens, ids, SLOTS);

        for (i = 0; i < emitted; i++) {
            size_t request = ids[i];

            if (request >= count || counts[request] >= requests[request].new_tokens) {
                *invalid = 1;
                continue;
            }
            streams[request][counts[request]++] = tokens[i];
        }
        *total += emitted;
    }
    if (!inferframe_sched_done(scheduler)) {
        *invalid = 1;
    }
    inferframe_sched_destroy(scheduler);
    return 0;
}

static int tokens_mode(const char *model_path, const char *output_path)
{
    static int32_t prompts[INFERFRAME_SERVE_WORKLOAD][INFERFRAME_SERVE_WORKLOAD_MAX_PROMPT];
    static int32_t streams[INFERFRAME_SERVE_WORKLOAD][INFERFRAME_SERVE_WORKLOAD_MAX_NEW];
    static size_t counts[INFERFRAME_SERVE_WORKLOAD];
    inferframe_sched_request requests[INFERFRAME_SERVE_WORKLOAD];
    inferframe_serve_engine *engine;
    inferframe_model *model;
    char error[256] = {0};
    size_t count;
    size_t total;
    size_t request;
    size_t i;
    int invalid = 0;
    FILE *output;

    model = inferframe_model_load(model_path, error, sizeof(error));
    if (model == NULL) {
        fprintf(stderr, "runner: %s\n", error);
        return 1;
    }
    if (make_engine(model, &engine) != 0) {
        inferframe_model_free(model);
        return 1;
    }
    count = build_workload(requests, prompts);
    if (run_scheduler(engine, requests, count, streams, counts, &invalid, &total) != 0) {
        fprintf(stderr, "runner: cannot run the workload\n");
        inferframe_serve_destroy(engine);
        inferframe_model_free(model);
        return 1;
    }
    output = fopen(output_path, "w");
    if (output == NULL) {
        fprintf(stderr, "runner: cannot write %s\n", output_path);
        inferframe_serve_destroy(engine);
        inferframe_model_free(model);
        return 1;
    }
    for (request = 0; request < count; request++) {
        fprintf(output, "request %zu %zu", request, counts[request]);
        for (i = 0; i < counts[request]; i++) {
            fprintf(output, " %d", streams[request][i]);
        }
        fprintf(output, "\n");
    }
    fprintf(output, "total %zu\n", total);
    fprintf(output, "invalid %d\n", invalid);
    fclose(output);
    inferframe_serve_destroy(engine);
    inferframe_model_free(model);
    return 0;
}

static int baseline_mode(const char *model_path, size_t repeat)
{
    static int32_t prompts[INFERFRAME_SERVE_WORKLOAD][INFERFRAME_SERVE_WORKLOAD_MAX_PROMPT];
    static int32_t output[INFERFRAME_SERVE_WORKLOAD_MAX_NEW];
    inferframe_sched_request requests[INFERFRAME_SERVE_WORKLOAD];
    inferframe_model *model;
    char error[256] = {0};
    size_t count;
    size_t total = 0;
    size_t iteration;
    size_t request;
    size_t i;
    double started;

    model = inferframe_model_load(model_path, error, sizeof(error));
    if (model == NULL) {
        fprintf(stderr, "runner: %s\n", error);
        return 1;
    }
    count = build_workload(requests, prompts);
    for (request = 0; request < count; request++) {
        if (inferframe_generate(model, requests[request].prompt, requests[request].prompt_len,
                                requests[request].new_tokens, 1, output, error, sizeof(error)) != 0) {
            fprintf(stderr, "runner: %s\n", error);
            inferframe_model_free(model);
            return 1;
        }
        total += requests[request].new_tokens;
    }
    started = now_seconds();
    for (iteration = 0; iteration < repeat; iteration++) {
        for (request = 0; request < count; request++) {
            if (inferframe_generate(model, requests[request].prompt, requests[request].prompt_len,
                                    requests[request].new_tokens, 1, output, error, sizeof(error)) != 0) {
                fprintf(stderr, "runner: %s\n", error);
                inferframe_model_free(model);
                return 1;
            }
        }
    }
    started = now_seconds() - started;
    printf("microseconds %.0f tokens %zu\n", started * 1e6, total * repeat);
    inferframe_model_free(model);
    return 0;
}

static int serve_mode(const char *model_path, size_t repeat)
{
    static int32_t prompts[INFERFRAME_SERVE_WORKLOAD][INFERFRAME_SERVE_WORKLOAD_MAX_PROMPT];
    static int32_t streams[INFERFRAME_SERVE_WORKLOAD][INFERFRAME_SERVE_WORKLOAD_MAX_NEW];
    static size_t counts[INFERFRAME_SERVE_WORKLOAD];
    inferframe_sched_request requests[INFERFRAME_SERVE_WORKLOAD];
    inferframe_serve_engine *engine;
    inferframe_model *model;
    char error[256] = {0};
    size_t count;
    size_t total = 0;
    size_t iteration;
    size_t run_total;
    int invalid;
    double started;

    model = inferframe_model_load(model_path, error, sizeof(error));
    if (model == NULL) {
        fprintf(stderr, "runner: %s\n", error);
        return 1;
    }
    if (make_engine(model, &engine) != 0) {
        inferframe_model_free(model);
        return 1;
    }
    count = build_workload(requests, prompts);
    if (run_scheduler(engine, requests, count, streams, counts, &invalid, &run_total) != 0) {
        fprintf(stderr, "runner: cannot run the workload\n");
        inferframe_serve_destroy(engine);
        inferframe_model_free(model);
        return 1;
    }
    started = now_seconds();
    for (iteration = 0; iteration < repeat; iteration++) {
        if (run_scheduler(engine, requests, count, streams, counts, &invalid, &run_total) != 0) {
            inferframe_serve_destroy(engine);
            inferframe_model_free(model);
            return 1;
        }
        total += run_total;
    }
    started = now_seconds() - started;
    printf("microseconds %.0f tokens %zu\n", started * 1e6, total);
    inferframe_serve_destroy(engine);
    inferframe_model_free(model);
    return 0;
}

int main(int argc, char **argv)
{
    if (argc == 4 && strcmp(argv[1], "tokens") == 0) {
        return tokens_mode(argv[2], argv[3]);
    }
    if (argc == 4 && strcmp(argv[1], "baseline") == 0) {
        return baseline_mode(argv[2], (size_t)strtoul(argv[3], NULL, 10));
    }
    if (argc == 4 && strcmp(argv[1], "serve") == 0) {
        return serve_mode(argv[2], (size_t)strtoul(argv[3], NULL, 10));
    }
    fprintf(stderr, "usage: runner tokens <model> <output>\n");
    fprintf(stderr, "       runner baseline|serve <model> <repeat>\n");
    return 2;
}
