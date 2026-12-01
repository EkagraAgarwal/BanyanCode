#include "inferframe.h"

#include <stdio.h>
#include <string.h>

static int check_golden(inferframe_model *model, const int32_t *prompt, size_t prompt_len, size_t n,
                        const int32_t *expected)
{
    int32_t actual[32];

    if (n > sizeof(actual) / sizeof(actual[0])) {
        return 1;
    }
    if (inferframe_generate(model, prompt, prompt_len, n, 1, actual, NULL, 0) != 0) {
        fprintf(stderr, "model-test: golden generation failed\n");
        return 1;
    }
    if (memcmp(actual, expected, n * sizeof(int32_t)) != 0) {
        size_t i;

        fprintf(stderr, "model-test: released greedy continuation changed:");
        for (i = 0; i < n; i++) {
            fprintf(stderr, " %d", actual[i]);
        }
        fprintf(stderr, "\n");
        return 1;
    }
    return 0;
}

int main(int argc, char **argv)
{
    static const int32_t short_prompt[] = {1, 7, 2, 19};
    static const int32_t short_expected[] = {1220, 1220, 50, 1220, 1174, 1174, 1174, 1220};
    static const int32_t mid_prompt[] = {3, 1, 4, 1, 5, 9, 2, 6};
    static const int32_t mid_expected[] = {92, 92, 920, 920, 920, 920, 920, 1016};
    static int32_t mixed32[32];
    static const int32_t mixed32_expected[] = {50, 1414, 1414, 1414, 1414, 1414, 1414, 1414};
    static int32_t mixed96[96];
    static const int32_t mixed96_expected[] = {1868, 1630, 1222, 1222, 1222, 1222, 1222, 1222};
    const inferframe_config *config;
    inferframe_model *model;
    char error[256] = {0};
    int32_t prompt[] = {1, 7, 2, 19};
    int32_t first[8];
    int32_t second[8];
    int32_t threaded[8];
    int32_t invalid[] = {-1};
    size_t i;

    if (argc != 2) {
        fprintf(stderr, "usage: model-test <model.bin>\n");
        return 2;
    }
    model = inferframe_model_load(argv[1], error, sizeof(error));
    if (model == NULL) {
        fprintf(stderr, "model-test: %s\n", error);
        return 1;
    }
    config = inferframe_model_config(model);
    if (config->vocab != 2048 || config->d_model != 256 || config->n_layers != 6 || config->n_heads != 8 ||
        config->n_kv_heads != 4 || config->d_ff != 704 || config->n_experts != 4 || config->top_k != 2 ||
        config->moe_layers != 2) {
        fprintf(stderr, "model-test: unexpected config\n");
        inferframe_model_free(model);
        return 1;
    }
    if (inferframe_generate(model, prompt, 4, 8, 1, first, error, sizeof(error)) != 0 ||
        inferframe_generate(model, prompt, 4, 8, 1, second, error, sizeof(error)) != 0) {
        fprintf(stderr, "model-test: %s\n", error);
        inferframe_model_free(model);
        return 1;
    }
    if (memcmp(first, second, sizeof(first)) != 0) {
        fprintf(stderr, "model-test: repeated generation differs\n");
        inferframe_model_free(model);
        return 1;
    }
    if (inferframe_generate(model, prompt, 4, 8, 4, threaded, error, sizeof(error)) != 0 ||
        memcmp(first, threaded, sizeof(first)) != 0) {
        fprintf(stderr, "model-test: threaded generation differs\n");
        inferframe_model_free(model);
        return 1;
    }
    for (i = 0; i < 8; i++) {
        if (first[i] < 0 || first[i] >= config->vocab) {
            fprintf(stderr, "model-test: generated token outside vocabulary\n");
            inferframe_model_free(model);
            return 1;
        }
    }
    if (inferframe_generate(model, invalid, 1, 4, 1, first, error, sizeof(error)) == 0 ||
        inferframe_generate(model, prompt, 0, 4, 1, first, error, sizeof(error)) == 0 ||
        inferframe_generate(model, prompt, 4, 0, 1, first, error, sizeof(error)) == 0) {
        fprintf(stderr, "model-test: invalid input accepted\n");
        inferframe_model_free(model);
        return 1;
    }

    if (check_golden(model, short_prompt, 4, 8, short_expected) != 0 ||
        check_golden(model, mid_prompt, 8, 8, mid_expected) != 0) {
        inferframe_model_free(model);
        return 1;
    }
    for (i = 0; i < 32; i++) {
        mixed32[i] = (int32_t)((i * 29 + 5) % 2048);
    }
    if (check_golden(model, mixed32, 32, 8, mixed32_expected) != 0) {
        inferframe_model_free(model);
        return 1;
    }
    for (i = 0; i < 96; i++) {
        mixed96[i] = (int32_t)((i * 53 + 17) % 2048);
    }
    if (check_golden(model, mixed96, 96, 8, mixed96_expected) != 0) {
        inferframe_model_free(model);
        return 1;
    }

    printf("model tests passed (first token %d)\n", first[0]);
    inferframe_model_free(model);
    return 0;
}
