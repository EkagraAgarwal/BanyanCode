#include "inferframe.h"
#include "q4.h"

#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void usage(FILE *out)
{
    fprintf(out, "usage: inferframe generate --prompt-ids ID[,ID...] --n COUNT [--model PATH] [-t THREADS]\n");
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

int main(int argc, char **argv)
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

    if (argc < 2 || strcmp(argv[1], "generate") != 0) {
        usage(stderr);
        return 2;
    }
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
