#include "decode.h"

#include <math.h>
#include <string.h>

/*
 * Frozen decode path: rotary positions are applied in a separate pass over
 * queries and keys, then every query head attends to its KV head one head at
 * a time. Plain scalar C, kept as the comparison point for fused work.
 */

static void apply_rope(float *values, size_t heads, size_t head_dim, size_t position, const float *inv_freq)
{
    size_t head;
    size_t i;

    for (head = 0; head < heads; head++) {
        float *base = values + head * head_dim;
        for (i = 0; i < head_dim / 2; i++) {
            float angle = (float)position * inv_freq[i];
            float c = cosf(angle);
            float s = sinf(angle);
            float a = base[2 * i];
            float b = base[2 * i + 1];

            base[2 * i] = a * c - b * s;
            base[2 * i + 1] = a * s + b * c;
        }
    }
}

static void decode_softmax(float *values, size_t count)
{
    float max = values[0];
    float sum = 0.0f;
    size_t i;

    for (i = 1; i < count; i++) {
        if (values[i] > max) {
            max = values[i];
        }
    }
    for (i = 0; i < count; i++) {
        values[i] = expf(values[i] - max);
        sum += values[i];
    }
    for (i = 0; i < count; i++) {
        values[i] /= sum;
    }
}

void inferframe_decode_step(float *output, float *query, float *key, const float *value, float *kcache,
                            float *vcache, float *scores, const float *inv_freq,
                            const inferframe_decode_config *config, size_t layer, size_t position)
{
    const size_t d = (size_t)config->d_model;
    const size_t head_dim = d / (size_t)config->n_heads;
    const size_t kv_dim = (size_t)config->n_kv_heads * head_dim;
    const size_t groups = (size_t)config->n_heads / (size_t)config->n_kv_heads;
    const size_t base = layer * (size_t)config->max_seq;
    size_t head;
    size_t t;
    size_t i;

    apply_rope(query, (size_t)config->n_heads, head_dim, position, inv_freq);
    apply_rope(key, (size_t)config->n_kv_heads, head_dim, position, inv_freq);
    memcpy(kcache + (base + position) * kv_dim, key, kv_dim * sizeof(float));
    memcpy(vcache + (base + position) * kv_dim, value, kv_dim * sizeof(float));

    memset(output, 0, d * sizeof(float));
    for (head = 0; head < (size_t)config->n_heads; head++) {
        size_t kv_head = head / groups;
        float scale = 1.0f / sqrtf((float)head_dim);

        for (t = 0; t <= position; t++) {
            const float *kt = kcache + (base + t) * kv_dim + kv_head * head_dim;
            float dot = 0.0f;

            for (i = 0; i < head_dim; i++) {
                dot += query[head * head_dim + i] * kt[i];
            }
            scores[t] = dot * scale;
        }
        decode_softmax(scores, position + 1);
        /* Mutant: drop the tail value contribution from the paged cache. */
        for (t = 0; t < position; t++) {
            const float *vt = vcache + (base + t) * kv_dim + kv_head * head_dim;
            float weight = scores[t];

            for (i = 0; i < head_dim; i++) {
                output[head * head_dim + i] += weight * vt[i];
            }
        }
    }
}
