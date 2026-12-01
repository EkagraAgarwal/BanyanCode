#include "inferframe.h"
#include "q4.h"
#include "serve.h"

#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define SERVE_SLOTS 4
#define SERVE_MAX_SEQ 64

static void usage(FILE *out)
{
    fprintf(out, "usage: inferframe generate --prompt-ids ID[,ID...] --n COUNT [--model PATH] [-t THREADS]\n");
    fprintf(out, "       inferframe serve [--model PATH] [-t THREADS]\n");
}

static int parse_size(const char *text, size_t *value)
{
    char *end = NULL;
    unsigned long long parsed;

    errno = 0;
    parsed = strtoull(text, &end, 10);
    if (errno != 0 || end == text || *end != '\0' || parsed > 1000000ull) {
        return -1;
    }
    *value = (size_t)parsed;
    return 0;
}

static int parse_prompt(const char *text, int32_t **tokens, size_t *count)
{
    size_t capacity = 8;
    size_t used = 0;
    const char *cursor = text;
    int32_t *values = malloc(capacity * sizeof(int32_t));

    if (values == NULL) {
        return -1;
    }
    while (*cursor != '\0') {
        char *end = NULL;
        long parsed;

        errno = 0;
        parsed = strtol(cursor, &end, 10);
        if (errno != 0 || end == cursor || parsed < 0 || parsed > 2147483647L) {
            free(values);
            return -1;
        }
        if (used == capacity) {
            int32_t *grown;
            capacity *= 2;
            grown = realloc(values, capacity * sizeof(int32_t));
            if (grown == NULL) {
                free(values);
                return -1;
            }
            values = grown;
        }
        values[used++] = (int32_t)parsed;
        if (*end == ',') {
            cursor = end + 1;
        } else if (*end == '\0') {
            cursor = end;
        } else {
            free(values);
            return -1;
        }
    }
    if (used == 0) {
        free(values);
        return -1;
    }
    *tokens = values;
    *count = used;
    return 0;
}

static int run_generate(int argc, char **argv)
{
    const char *model_path = "build/model.bin";
    const char *prompt_text = NULL;
    size_t n = 0;
    size_t threads = 1;
    int32_t *prompt = NULL;
    size_t prompt_len = 0;
    int32_t *output;
    inferframe_model *model;
    char error[256] = {0};
    size_t i;

    for (i = 2; i < (size_t)argc; i++) {
        if (strcmp(argv[i], "--prompt-ids") == 0 && i + 1 < (size_t)argc) {
            prompt_text = argv[++i];
        } else if (strcmp(argv[i], "--n") == 0 && i + 1 < (size_t)argc) {
            if (parse_size(argv[++i], &n) != 0) {
                fprintf(stderr, "inferframe: invalid --n\n");
                return 2;
            }
        } else if (strcmp(argv[i], "--model") == 0 && i + 1 < (size_t)argc) {
            model_path = argv[++i];
        } else if ((strcmp(argv[i], "-t") == 0 || strcmp(argv[i], "--threads") == 0) && i + 1 < (size_t)argc) {
            if (parse_size(argv[++i], &threads) != 0) {
                fprintf(stderr, "inferframe: invalid thread count\n");
                return 2;
            }
        } else {
            fprintf(stderr, "inferframe: unexpected argument %s\n", argv[i]);
            usage(stderr);
            return 2;
        }
    }
    if (prompt_text == NULL || n == 0 || threads == 0 || threads > INFERFRAME_Q4_MAX_THREADS) {
        usage(stderr);
        return 2;
    }
    if (parse_prompt(prompt_text, &prompt, &prompt_len) != 0) {
        fprintf(stderr, "inferframe: invalid --prompt-ids\n");
        return 2;
    }
    output = malloc(n * sizeof(int32_t));
    if (output == NULL) {
        free(prompt);
        fprintf(stderr, "inferframe: out of memory\n");
        return 1;
    }
    model = inferframe_model_load(model_path, error, sizeof(error));
    if (model == NULL) {
        free(prompt);
        free(output);
        fprintf(stderr, "inferframe: %s: %s\n", model_path, error);
        return 1;
    }
    if (inferframe_generate(model, prompt, prompt_len, n, (unsigned)threads, output, error, sizeof(error)) != 0) {
        fprintf(stderr, "inferframe: %s\n", error);
        inferframe_model_free(model);
        free(prompt);
        free(output);
        return 1;
    }
    printf("generated:");
    for (i = 0; i < n; i++) {
        printf(" %d", output[i]);
    }
    printf("\n");
    inferframe_model_free(model);
    free(prompt);
    free(output);
    return 0;
}

static int run_serve(int argc, char **argv)
{
    const char *model_path = "build/model.bin";
    size_t threads = 1;
    static int32_t prompts[INFERFRAME_SERVE_WORKLOAD][INFERFRAME_SERVE_WORKLOAD_MAX_PROMPT];
    static int32_t reference[INFERFRAME_SERVE_WORKLOAD][INFERFRAME_SERVE_WORKLOAD_MAX_NEW];
    static int32_t served[INFERFRAME_SERVE_WORKLOAD][INFERFRAME_SERVE_WORKLOAD_MAX_NEW];
    static size_t served_count[INFERFRAME_SERVE_WORKLOAD];
    inferframe_sched_request requests[INFERFRAME_SERVE_WORKLOAD];
    inferframe_serve_config config;
    inferframe_sched_config sched;
    inferframe_serve_engine *engine;
    inferframe_scheduler *scheduler;
    inferframe_model *model;
    int32_t tokens[INFERFRAME_SERVE_MAX_SLOTS];
    size_t ids[INFERFRAME_SERVE_MAX_SLOTS];
    char error[256] = {0};
    size_t count;
    size_t request;
    size_t index;
    size_t total = 0;
    size_t step;
    clock_t started;
    int status = 0;

    for (index = 2; index < (size_t)argc; index++) {
        if (strcmp(argv[index], "--model") == 0 && index + 1 < (size_t)argc) {
            model_path = argv[++index];
        } else if ((strcmp(argv[index], "-t") == 0 || strcmp(argv[index], "--threads") == 0) &&
                   index + 1 < (size_t)argc) {
            if (parse_size(argv[++index], &threads) != 0) {
                fprintf(stderr, "inferframe: invalid thread count\n");
                return 2;
            }
        } else {
            fprintf(stderr, "inferframe: unexpected argument %s\n", argv[index]);
            usage(stderr);
            return 2;
        }
    }
    if (threads == 0 || threads > INFERFRAME_Q4_MAX_THREADS) {
        usage(stderr);
        return 2;
    }
    model = inferframe_model_load(model_path, error, sizeof(error));
    if (model == NULL) {
        fprintf(stderr, "inferframe: %s: %s\n", model_path, error);
        return 1;
    }
    config.max_seq = SERVE_MAX_SEQ;
    config.slots = SERVE_SLOTS;
    config.threads = (unsigned)threads;
    engine = inferframe_serve_create(model, &config, error, sizeof(error));
    if (engine == NULL) {
        fprintf(stderr, "inferframe: %s\n", error);
        inferframe_model_free(model);
        return 1;
    }
    count = inferframe_serve_workload(requests, prompts, INFERFRAME_SERVE_WORKLOAD);
    for (request = 0; request < count; request++) {
        if (inferframe_serve_generate(engine, requests[request].prompt, requests[request].prompt_len,
                                      requests[request].new_tokens, reference[request], error, sizeof(error)) != 0) {
            fprintf(stderr, "inferframe: %s\n", error);
            inferframe_serve_destroy(engine);
            inferframe_model_free(model);
            return 1;
        }
    }

    sched.slots = SERVE_SLOTS;
    sched.state_size = inferframe_serve_state_size(engine);
    sched.reset = inferframe_serve_reset;
    sched.advance = inferframe_serve_advance;
    sched.advance_batch = inferframe_serve_advance_batch;
    sched.ctx = engine;
    scheduler = inferframe_sched_create(&sched, error, sizeof(error));
    if (scheduler == NULL || inferframe_sched_submit(scheduler, requests, count) != 0) {
        fprintf(stderr, "inferframe: cannot create or submit the scheduler\n");
        inferframe_sched_destroy(scheduler);
        inferframe_serve_destroy(engine);
        inferframe_model_free(model);
        return 1;
    }
    memset(served_count, 0, sizeof(served_count));
    started = clock();
    for (step = 0; step < 4096 && !inferframe_sched_done(scheduler); step++) {
        size_t emitted = inferframe_sched_step(scheduler, tokens, ids, SERVE_SLOTS);

        for (index = 0; index < emitted; index++) {
            request = ids[index];
            if (request >= count || served_count[request] >= requests[request].new_tokens) {
                continue;
            }
            served[request][served_count[request]++] = tokens[index];
        }
        total += emitted;
    }
    {
        double elapsed = (double)(clock() - started) / (double)CLOCKS_PER_SEC;

        printf("serve: %zu requests, %zu tokens in %.3fs (%.0f tokens/s)\n", count, total, elapsed,
               elapsed > 0.0 ? (double)total / elapsed : 0.0);
    }
    for (request = 0; request < count; request++) {
        printf("request %zu:", request);
        for (index = 0; index < served_count[request]; index++) {
            printf(" %d", served[request][index]);
        }
        printf("\n");
        if (served_count[request] != requests[request].new_tokens ||
            memcmp(served[request], reference[request], requests[request].new_tokens * sizeof(int32_t)) != 0) {
            fprintf(stderr, "inferframe: request %zu differs from sequential decoding\n", request);
            status = 1;
        }
    }
    if (status == 0) {
        printf("serve: every request matches sequential decoding\n");
    }
    inferframe_sched_destroy(scheduler);
    inferframe_serve_destroy(engine);
    inferframe_model_free(model);
    return status;
}

int main(int argc, char **argv)
{
    if (argc < 2) {
        usage(stderr);
        return 2;
    }
    if (strcmp(argv[1], "generate") == 0) {
        return run_generate(argc, argv);
    }
    if (strcmp(argv[1], "serve") == 0) {
        return run_serve(argc, argv);
    }
    usage(stderr);
    return 2;
}
