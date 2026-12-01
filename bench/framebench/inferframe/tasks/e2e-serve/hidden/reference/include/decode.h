#ifndef INFERFRAME_DECODE_H
#define INFERFRAME_DECODE_H

#include <stddef.h>
#include <stdint.h>

/*
 * Decode-path rotary embedding and grouped-query attention.
 *
 * `query` holds d_model values (n_heads heads of head_dim), `key` and `value`
 * hold kv_dim = n_kv_heads * head_dim values. The rotated key for `position`
 * is stored in `kcache` at layer * max_seq + position; `vcache` is owned by
 * the caller. `output` receives d_model attention values. `inv_freq` holds
 * head_dim / 2 entries. A query head reads the KV head at head / groups.
 */

typedef struct {
    int32_t d_model;
    int32_t n_heads;
    int32_t n_kv_heads;
    int32_t max_seq;
} inferframe_decode_config;

void inferframe_decode_step(float *output, float *query, float *key, const float *value, float *kcache,
                            float *vcache, float *scores, const float *inv_freq,
                            const inferframe_decode_config *config, size_t layer, size_t position);

#endif
