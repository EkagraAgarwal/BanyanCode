#include "decode.h"

#include <math.h>
#include <string.h>

#if defined(__ARM_NEON) && !defined(INFERFRAME_NO_NEON)
#include <arm_neon.h>
#endif

/*
 * Trusted fused decode step. Rotary positions for a query head are applied
 * inside its attention loop rather than in a separate pass over all heads.
 * Keys are rotated once and stored at the same cache coordinates as the
 * scalar path. Scores and value accumulation are computed in position tiles
 * so each score tile stays in cache; on ARM the head-dimension dot products
 * and weighted sums keep four float lanes per vector accumulator. The dot
 * product here is floating point, so the int8 vdotq_s32 instruction does not
 * apply; other targets use the portable scalar path.
 */

#define TILE 64

static float dot_head(const float *q, const float *k, size_t head_dim)
{
    float total = 0.0f;
    size_t j = 0;

#if defined(__ARM_NEON) && !defined(INFERFRAME_NO_NEON)
    float32x4_t low = vdupq_n_f32(0.0f);
    float32x4_t high = vdupq_n_f32(0.0f);

    for (; j + 8 <= head_dim; j += 8) {
        low = vfmaq_f32(low, vld1q_f32(q + j), vld1q_f32(k + j));
        high = vfmaq_f32(high, vld1q_f32(q + j + 4), vld1q_f32(k + j + 4));
    }
    total = vaddvq_f32(vaddq_f32(low, high));
#endif
    for (; j < head_dim; j++) {
        total += q[j] * k[j];
    }
    return total;
}

static void accumulate_head(float *out, const float *v, float weight, size_t head_dim)
{
    size_t j = 0;

#if defined(__ARM_NEON) && !defined(INFERFRAME_NO_NEON)
    float32x4_t factor = vdupq_n_f32(weight);

    for (; j + 8 <= head_dim; j += 8) {
        float32x4_t low = vld1q_f32(out + j);
        float32x4_t high = vld1q_f32(out + j + 4);

        low = vfmaq_f32(low, factor, vld1q_f32(v + j));
        high = vfmaq_f32(high, factor, vld1q_f32(v + j + 4));
        vst1q_f32(out + j, low);
        vst1q_f32(out + j + 4, high);
    }
#endif
    for (; j < head_dim; j++) {
        out[j] += weight * v[j];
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
    float rotated_key[128];
    size_t kv;
    size_t head;
    size_t t;
    size_t i;

    for (kv = 0; kv < (size_t)config->n_kv_heads; kv++) {
        float *slot = key + kv * head_dim;

        for (i = 0; i < head_dim / 2; i++) {
            float angle = (float)position * inv_freq[i];
            float c = cosf(angle);
            float s = sinf(angle);
            float a = slot[2 * i];
            float b = slot[2 * i + 1];

            slot[2 * i] = a * c - b * s;
            slot[2 * i + 1] = a * s + b * c;
        }
        memcpy(rotated_key + kv * head_dim, slot, head_dim * sizeof(float));
    }
    memcpy(kcache + (base + position) * kv_dim, rotated_key, kv_dim * sizeof(float));
    memcpy(vcache + (base + position) * kv_dim, value, kv_dim * sizeof(float));

    memset(output, 0, d * sizeof(float));
    for (head = 0; head < (size_t)config->n_heads; head++) {
        float rotated_query[128];
        float *q = rotated_query;
        size_t kv_head = head / groups;
        float scale = 1.0f / sqrtf((float)head_dim);
        float max_score;
        float sum = 0.0f;
        size_t begin;
        size_t end;

        for (i = 0; i < head_dim / 2; i++) {
            float angle = (float)position * inv_freq[i];
            float c = cosf(angle);
            float s = sinf(angle);
            float a = query[head * head_dim + 2 * i];
            float b = query[head * head_dim + 2 * i + 1];

            q[2 * i] = a * c - b * s;
            q[2 * i + 1] = a * s + b * c;
        }
        /* The decode ABI rotates the query in place; keep that coordinate. */
        memcpy(query + head * head_dim, q, head_dim * sizeof(float));
        max_score = -INFINITY;
        for (begin = 0; begin <= position; begin += TILE) {
            end = begin + TILE;
            if (end > position + 1) {
                end = position + 1;
            }
            for (t = begin; t < end; t++) {
                const float *kt = kcache + (base + t) * kv_dim + kv_head * head_dim;
                float score = dot_head(q, kt, head_dim) * scale;

                scores[t] = score;
                if (score > max_score) {
                    max_score = score;
                }
            }
        }
        for (t = 0; t <= position; t++) {
            scores[t] = expf(scores[t] - max_score);
            sum += scores[t];
        }
        for (begin = 0; begin <= position; begin += TILE) {
            end = begin + TILE;
            if (end > position + 1) {
                end = position + 1;
            }
            for (t = begin; t < end; t++) {
                const float *vt = vcache + (base + t) * kv_dim + kv_head * head_dim;

                accumulate_head(output + head * head_dim, vt, scores[t] / sum, head_dim);
            }
        }
    }
}
