#include "paged_kv.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

#if defined(__ARM_NEON)
#include <arm_neon.h>
#define INFERFRAME_HAVE_NEON 1
#endif

/*
 * Decode attention tuned for the ARMv8 CPU nodes: one pass over K and V per
 * KV head, with the query heads of a group sharing the same loaded key and
 * value vectors (register blocking), 4-wide float32 FMA, and an online
 * softmax so the score array is never written and the value pass is fused
 * with the key pass. The sequence is consumed one page at a time (cache
 * tiling by physical page) and the block table is followed exactly. Keys and
 * values are float32, so the float FMA path is the applicable NEON kernel;
 * integer dot products belong to the quantized projection path.
 */

static float *scratch;
static size_t scratch_floats;

static float *ensure_scratch(size_t floats)
{
    if (scratch_floats < floats) {
        float *grown = realloc(scratch, floats * sizeof(float));

        if (grown == NULL) {
            return NULL;
        }
        scratch = grown;
        scratch_floats = floats;
    }
    return scratch;
}

#ifdef INFERFRAME_HAVE_NEON
static float dot_f32(const float *a, const float *b, size_t n)
{
    float32x4_t acc0 = vdupq_n_f32(0.0f);
    float32x4_t acc1 = vdupq_n_f32(0.0f);
    size_t i = 0;

    for (; i + 8 <= n; i += 8) {
        acc0 = vfmaq_f32(acc0, vld1q_f32(a + i), vld1q_f32(b + i));
        acc1 = vfmaq_f32(acc1, vld1q_f32(a + i + 4), vld1q_f32(b + i + 4));
    }
    for (; i + 4 <= n; i += 4) {
        acc0 = vfmaq_f32(acc0, vld1q_f32(a + i), vld1q_f32(b + i));
    }
    {
        float32x2_t pair = vadd_f32(vget_low_f32(acc0), vget_high_f32(acc0));
        float32x2_t half = vadd_f32(vget_low_f32(acc1), vget_high_f32(acc1));
        float sum = vget_lane_f32(vpadd_f32(vadd_f32(pair, half), vadd_f32(pair, half)), 0);

        for (; i < n; i++) {
            sum += a[i] * b[i];
        }
        return sum;
    }
}

static void axpy_f32(float *out, const float *v, float w, size_t n)
{
    const float32x4_t weight = vdupq_n_f32(w);
    size_t i = 0;

    for (; i + 8 <= n; i += 8) {
        vst1q_f32(out + i, vfmaq_f32(vld1q_f32(out + i), weight, vld1q_f32(v + i)));
        vst1q_f32(out + i + 4, vfmaq_f32(vld1q_f32(out + i + 4), weight, vld1q_f32(v + i + 4)));
    }
    for (; i + 4 <= n; i += 4) {
        vst1q_f32(out + i, vfmaq_f32(vld1q_f32(out + i), weight, vld1q_f32(v + i)));
    }
    for (; i < n; i++) {
        out[i] += w * v[i];
    }
}

static void scale_f32(float *out, float s, size_t n)
{
    const float32x4_t factor = vdupq_n_f32(s);
    size_t i = 0;

    for (; i + 8 <= n; i += 8) {
        vst1q_f32(out + i, vmulq_f32(vld1q_f32(out + i), factor));
        vst1q_f32(out + i + 4, vmulq_f32(vld1q_f32(out + i + 4), factor));
    }
    for (; i + 4 <= n; i += 4) {
        vst1q_f32(out + i, vmulq_f32(vld1q_f32(out + i), factor));
    }
    for (; i < n; i++) {
        out[i] *= s;
    }
}
#else
static float dot_f32(const float *a, const float *b, size_t n)
{
    float sum = 0.0f;
    size_t i;

    for (i = 0; i < n; i++) {
        sum += a[i] * b[i];
    }
    return sum;
}

static void axpy_f32(float *out, const float *v, float w, size_t n)
{
    size_t i;

    for (i = 0; i < n; i++) {
        out[i] += w * v[i];
    }
}

static void scale_f32(float *out, float s, size_t n)
{
    size_t i;

    for (i = 0; i < n; i++) {
        out[i] *= s;
    }
}
#endif

void inferframe_paged_kv_attention(float *output, const float *query, const inferframe_paged_kv *cache,
                                   const int32_t *block_table, size_t position, size_t n_heads,
                                   size_t n_kv_heads, size_t head_dim, float *scores)
{
    const size_t groups = n_heads / n_kv_heads;
    const size_t kv_dim = n_kv_heads * head_dim;
    const size_t tokens = position + 1;
    const size_t page_size = cache->page_size;
    const size_t pages = (tokens + page_size - 1) / page_size;
    const float scale = 1.0f / sqrtf((float)head_dim);
    const size_t stride = head_dim + 2;
    float *state = ensure_scratch(groups * stride);
    size_t kv_head;

    (void)scores;

    if (state == NULL) {
        return;
    }
    for (kv_head = 0; kv_head < n_kv_heads; kv_head++) {
        const size_t lane = kv_head * head_dim;
        const float *q0 = query + kv_head * groups * head_dim;
        size_t g;
        size_t page;
        size_t slot;
        size_t i;

        for (g = 0; g < groups; g++) {
            float *acc = state + g * stride;

            memset(acc, 0, head_dim * sizeof(float));
            acc[head_dim] = -INFINITY;
            acc[head_dim + 1] = 0.0f;
        }
        for (page = 0; page < pages; page++) {
            const inferframe_kv_page *entry = &cache->pages[block_table[page]];
            size_t count = tokens - page * page_size < page_size ? tokens - page * page_size : page_size;

            for (slot = 0; slot < count; slot++) {
                const float *k = entry->k + slot * kv_dim + lane;
                const float *v = entry->v + slot * kv_dim + lane;

                for (g = 0; g < groups; g++) {
                    float *acc = state + g * stride;
                    float score = dot_f32(q0 + g * head_dim, k, head_dim) * scale;
                    float maximum = acc[head_dim];

                    if (score > maximum) {
                        float correction = expf(maximum - score);

                        acc[head_dim + 1] *= correction;
                        scale_f32(acc, correction, head_dim);
                        maximum = score;
                        acc[head_dim] = score;
                    }
                    {
                        float weight = expf(score - maximum);

                        acc[head_dim + 1] += weight;
                        axpy_f32(acc, v, weight, head_dim);
                    }
                }
            }
        }
        for (g = 0; g < groups; g++) {
            const float *acc = state + g * stride;
            float inverse = 1.0f / acc[head_dim + 1];
            float *out = output + (kv_head * groups + g) * head_dim;

            for (i = 0; i < head_dim; i++) {
                out[i] = acc[i] * inverse;
            }
        }
    }
}
