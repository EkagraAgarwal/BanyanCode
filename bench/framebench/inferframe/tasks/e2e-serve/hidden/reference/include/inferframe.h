#ifndef INFERFRAME_H
#define INFERFRAME_H

#include <stddef.h>
#include <stdint.h>

typedef struct {
    int32_t vocab;
    int32_t d_model;
    int32_t n_layers;
    int32_t n_heads;
    int32_t n_kv_heads;
    int32_t d_ff;
    int32_t n_experts;
    int32_t top_k;
    int32_t moe_layers;
} inferframe_config;

typedef struct inferframe_model inferframe_model;

inferframe_model *inferframe_model_load(const char *path, char *error, size_t error_size);
void inferframe_model_free(inferframe_model *model);
const inferframe_config *inferframe_model_config(const inferframe_model *model);

/*
 * Greedy continuation. `prompt` holds token IDs below vocab and `n` is the
 * number of continuation tokens. Returns 0 on success; output receives exactly
 * n IDs and must have room for n entries.
 */
int inferframe_generate(inferframe_model *model, const int32_t *prompt, size_t prompt_len, size_t n,
                        unsigned threads, int32_t *output, char *error, size_t error_size);

#endif
