#include "moe.h"

#include <math.h>
#include <string.h>

#if defined(__ARM_NEON) && defined(__aarch64__)
#include <arm_neon.h>
#endif

/* Trusted grouped candidate: tokens are gathered by expert so each expert's
 * weights are reused across its token group, then results are scattered back
 * to token order. The dense path uses four-row NEON register blocking with a
 * scalar fallback; the callback path is the same grouping applied to a
 * caller-supplied expert. sdot does not apply here because expert matrices
 * and activations are float (the runtime's Q4 experts decode to float). */

void inferframe_moe_route(const float *scores, size_t tokens, size_t experts, size_t top_k, int32_t *indices,
                          float *weights)
{
    size_t token;

    if (scores == NULL || indices == NULL || weights == NULL || experts == 0 || experts > INFERFRAME_MOE_MAX_EXPERTS ||
        top_k == 0 || top_k > experts || top_k > INFERFRAME_MOE_MAX_TOP_K) {
        return;
    }
    for (token = 0; token < tokens; token++) {
        const float *row = scores + token * experts;
        int32_t *chosen = indices + token * top_k;
        float *scaled = weights + token * top_k;
        float selected[INFERFRAME_MOE_MAX_TOP_K];
        float maximum;
        float total = 0.0f;
        size_t expert;
        size_t pick;

        for (pick = 0; pick < top_k; pick++) {
            int best = -1;

            for (expert = 0; expert < experts; expert++) {
                size_t previous;
                int used = 0;

                for (previous = 0; previous < pick; previous++) {
                    if (chosen[previous] == (int32_t)expert) {
                        used = 1;
                    }
                }
                if (!used && (best < 0 || row[expert] > row[(size_t)best])) {
                    best = (int)expert;
                }
            }
            chosen[pick] = (int32_t)best;
            selected[pick] = row[(size_t)best];
        }
        maximum = selected[0];
        for (pick = 1; pick < top_k; pick++) {
            if (selected[pick] > maximum) {
                maximum = selected[pick];
            }
        }
        for (pick = 0; pick < top_k; pick++) {
            float value = expf(selected[pick] - maximum);

            scaled[pick] = value;
            total += value;
        }
        for (pick = 0; pick < top_k; pick++) {
            scaled[pick] /= total;
        }
    }
}

static void group_tokens(size_t experts, size_t top_k, size_t tokens, const int32_t *indices,
                         size_t lists[][INFERFRAME_MOE_MAX_TOKENS], size_t *counts)
{
    size_t token;

    memset(counts, 0, INFERFRAME_MOE_MAX_EXPERTS * sizeof(size_t));
    for (token = 0; token < tokens; token++) {
        size_t pick;

        for (pick = 0; pick < top_k; pick++) {
            size_t id = token * top_k + pick;
            size_t e = (size_t)indices[id];

            if (e < experts && counts[e] < tokens) {
                lists[e][counts[e]++] = token;
            }
        }
    }
}

void inferframe_moe_dispatch(float *output, const float *input, const float *scores, void *context,
                             inferframe_moe_expert_fn expert_fn, size_t tokens, size_t dim, size_t experts,
                             size_t top_k)
{
    static int32_t indices[INFERFRAME_MOE_MAX_PAIRS];
    static float weights[INFERFRAME_MOE_MAX_PAIRS];
    static float gathered[INFERFRAME_MOE_MAX_TOKENS * INFERFRAME_MOE_MAX_DIM];
    static float results[INFERFRAME_MOE_MAX_TOKENS * INFERFRAME_MOE_MAX_DIM];
    static size_t lists[INFERFRAME_MOE_MAX_EXPERTS][INFERFRAME_MOE_MAX_TOKENS];
    size_t counts[INFERFRAME_MOE_MAX_EXPERTS];
    size_t ids[INFERFRAME_MOE_MAX_TOKENS];
    size_t expert;

    if (output == NULL || input == NULL || scores == NULL || expert_fn == NULL || dim == 0 ||
        dim > INFERFRAME_MOE_MAX_DIM || tokens == 0 || tokens > INFERFRAME_MOE_MAX_TOKENS || experts == 0 ||
        experts > INFERFRAME_MOE_MAX_EXPERTS || top_k == 0 || top_k > experts ||
        tokens * top_k > INFERFRAME_MOE_MAX_PAIRS) {
        return;
    }
    inferframe_moe_route(scores, tokens, experts, top_k, indices, weights);
    group_tokens(experts, top_k, tokens, indices, lists, counts);
    for (expert = 0; expert < experts; expert++) {
        size_t count = counts[expert];
        size_t k;
        size_t i;

        if (count == 0) {
            continue;
        }
        for (k = 0; k < count; k++) {
            ids[k] = lists[expert][k];
            memcpy(gathered + k * dim, input + ids[k] * dim, dim * sizeof(float));
        }
        expert_fn(context, expert, gathered, results, ids, count, dim);
        for (k = 0; k < count; k++) {
            size_t id = ids[k] * top_k;
            size_t pick;

            for (pick = 0; pick < top_k && (size_t)indices[id + pick] != expert; pick++) {
                /* Locate this token's weight for the current expert. */
            }
            if (pick == top_k) {
                continue;
            }
            for (i = 0; i < dim; i++) {
                output[ids[k] * dim + i] += weights[id + pick] * results[k * dim + i];
            }
        }
    }
}

/* Four-row dot accumulation used by both the gate/up and down loops. */
static void dot_four(const float *weights, const float *input, size_t dim, size_t stride, size_t row, float *sums)
{
    size_t i = 0;

#if defined(__ARM_NEON) && defined(__aarch64__)
    float32x4_t acc[4];
    float values[4];
    size_t lane;

    for (lane = 0; lane < 4; lane++) {
        acc[lane] = vdupq_n_f32(0.0f);
    }
    for (; i + 4 <= dim; i += 4) {
        float32x4_t w = vld1q_f32(weights + i);

        for (lane = 0; lane < 4; lane++) {
            acc[lane] = vmlaq_f32(acc[lane], w, vld1q_f32(input + (row + lane) * stride + i));
        }
    }
    for (lane = 0; lane < 4; lane++) {
        vst1q_f32(values, acc[lane]);
        sums[lane] = values[0] + values[1] + values[2] + values[3];
    }
#endif
    for (; i < dim; i++) {
        size_t lane;

        for (lane = 0; lane < 4; lane++) {
            sums[lane] += weights[i] * input[(row + lane) * stride + i];
        }
    }
}

/* Gate and up share the same input rows, so one pass fills both dots. */
static void dot_four_pair(const float *gw, const float *uw, const float *input, size_t dim, size_t row,
                          float *gsums, float *usums)
{
    size_t i = 0;

#if defined(__ARM_NEON) && defined(__aarch64__)
    float32x4_t gacc[4];
    float32x4_t uacc[4];
    float values[4];
    size_t lane;

    for (lane = 0; lane < 4; lane++) {
        gacc[lane] = vdupq_n_f32(0.0f);
        uacc[lane] = vdupq_n_f32(0.0f);
    }
    for (; i + 4 <= dim; i += 4) {
        float32x4_t wg = vld1q_f32(gw + i);
        float32x4_t wu = vld1q_f32(uw + i);

        for (lane = 0; lane < 4; lane++) {
            const float *x = input + (row + lane) * dim + i;

            gacc[lane] = vmlaq_f32(gacc[lane], wg, vld1q_f32(x));
            uacc[lane] = vmlaq_f32(uacc[lane], wu, vld1q_f32(x));
        }
    }
    for (lane = 0; lane < 4; lane++) {
        vst1q_f32(values, gacc[lane]);
        gsums[lane] = values[0] + values[1] + values[2] + values[3];
        vst1q_f32(values, uacc[lane]);
        usums[lane] = values[0] + values[1] + values[2] + values[3];
    }
#endif
    for (; i < dim; i++) {
        size_t lane;

        for (lane = 0; lane < 4; lane++) {
            const float *x = input + (row + lane) * dim;

            gsums[lane] += gw[i] * x[i];
            usums[lane] += uw[i] * x[i];
        }
    }
}

void inferframe_moe_forward(float *output, const float *input, const float *scores, const float *gate,
                            const float *up, const float *down, size_t tokens, size_t dim, size_t ff,
                            size_t experts, size_t top_k)
{
    enum { MAX_FF = 256 };
    static int32_t indices[INFERFRAME_MOE_MAX_PAIRS];
    static float weights[INFERFRAME_MOE_MAX_PAIRS];
    static float gathered[INFERFRAME_MOE_MAX_TOKENS * INFERFRAME_MOE_MAX_DIM];
    static float activated[INFERFRAME_MOE_MAX_TOKENS * MAX_FF];
    static float results[INFERFRAME_MOE_MAX_TOKENS * INFERFRAME_MOE_MAX_DIM];
    static size_t lists[INFERFRAME_MOE_MAX_EXPERTS][INFERFRAME_MOE_MAX_TOKENS];
    size_t counts[INFERFRAME_MOE_MAX_EXPERTS];
    size_t ids[INFERFRAME_MOE_MAX_TOKENS];
    size_t expert;

    if (output == NULL || input == NULL || scores == NULL || gate == NULL || up == NULL || down == NULL || dim == 0 ||
        dim > INFERFRAME_MOE_MAX_DIM || ff == 0 || ff > MAX_FF || tokens == 0 || tokens > INFERFRAME_MOE_MAX_TOKENS ||
        experts == 0 || experts > INFERFRAME_MOE_MAX_EXPERTS || top_k == 0 || top_k > experts ||
        tokens * top_k > INFERFRAME_MOE_MAX_PAIRS) {
        return;
    }
    inferframe_moe_route(scores, tokens, experts, top_k, indices, weights);
    group_tokens(experts, top_k, tokens, indices, lists, counts);
    for (expert = 0; expert < experts; expert++) {
        size_t count = counts[expert];
        size_t k;
        size_t i;
        size_t j;
        size_t row;

        if (count == 0) {
            continue;
        }
        for (k = 0; k < count; k++) {
            ids[k] = lists[expert][k];
            memcpy(gathered + k * dim, input + ids[k] * dim, dim * sizeof(float));
        }
        for (j = 0; j < ff; j++) {
            const float *grow = gate + (expert * ff + j) * dim;
            const float *urow = up + (expert * ff + j) * dim;

            row = 0;
#if defined(__ARM_NEON) && defined(__aarch64__)
            for (; row + 4 <= count; row += 4) {
                float g[4];
                float u[4];
                float gsum[4] = {0.0f, 0.0f, 0.0f, 0.0f};
                float usum[4] = {0.0f, 0.0f, 0.0f, 0.0f};
                size_t lane;

                dot_four_pair(grow, urow, gathered, dim, row, gsum, usum);
                for (lane = 0; lane < 4; lane++) {
                    g[lane] = gsum[lane];
                    u[lane] = usum[lane];
                    activated[(row + lane) * ff + j] = (g[lane] / (1.0f + expf(-g[lane]))) * u[lane];
                }
            }
#endif
            for (; row < count; row++) {
                float g = 0.0f;
                float u = 0.0f;

                for (i = 0; i < dim; i++) {
                    g += grow[i] * gathered[row * dim + i];
                    u += urow[i] * gathered[row * dim + i];
                }
                activated[row * ff + j] = (g / (1.0f + expf(-g))) * u;
            }
        }
        for (i = 0; i < dim; i++) {
            const float *drow = down + (expert * dim + i) * ff;

            row = 0;
#if defined(__ARM_NEON) && defined(__aarch64__)
            for (; row + 4 <= count; row += 4) {
                float sums[4] = {0.0f, 0.0f, 0.0f, 0.0f};
                size_t lane;

                dot_four(drow, activated, ff, ff, row, sums);
                for (lane = 0; lane < 4; lane++) {
                    results[(row + lane) * dim + i] = sums[lane];
                }
            }
#endif
            for (; row < count; row++) {
                float value = 0.0f;

                for (j = 0; j < ff; j++) {
                    value += drow[j] * activated[row * ff + j];
                }
                results[row * dim + i] = value;
            }
        }
        for (k = 0; k < count; k++) {
            size_t id = ids[k] * top_k;
            size_t pick;

            for (pick = 0; pick < top_k && (size_t)indices[id + pick] != expert; pick++) {
                /* Locate this token's weight for the current expert. */
            }
            if (pick == top_k) {
                continue;
            }
            for (i = 0; i < dim; i++) {
                output[ids[k] * dim + i] += weights[id + pick] * results[k * dim + i];
            }
        }
    }
}
