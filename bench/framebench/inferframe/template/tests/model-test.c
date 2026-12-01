#include "inferframe.h"

#include <stdio.h>
#include <string.h>

int main(int argc, char **argv)
{
    const inferframe_config *config;
    inferframe_model *model;
    char error[256] = {0};
    int32_t prompt[] = {1, 7, 2, 19};
    int32_t first[8];
    int32_t second[8];
    int32_t threaded[8];
    int32_t invalid[] = {-1};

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
    for (size_t i = 0; i < 8; i++) {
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

    printf("model tests passed (first token %d)\n", first[0]);
    inferframe_model_free(model);
    return 0;
}
