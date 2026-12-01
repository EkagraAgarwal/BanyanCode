#include "moe.h"

#include <math.h>

/*
 * Frozen scalar path kept for local comparisons. Do not change this file to
 * make a measurement look better: it is the path the runtime started from.
 */
#define inferframe_moe_route inferframe_moe_route_frozen
#define inferframe_moe_dispatch inferframe_moe_dispatch_frozen
#define inferframe_moe_forward inferframe_moe_forward_frozen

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
                /* Strict comparison keeps the lowest index on a tie. */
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

void inferframe_moe_dispatch(float *output, const float *input, const float *scores, void *context,
                             inferframe_moe_expert_fn expert_fn, size_t tokens, size_t dim, size_t experts,
                             size_t top_k)
{
    int32_t indices[INFERFRAME_MOE_MAX_PAIRS];
    float weights[INFERFRAME_MOE_MAX_PAIRS];
    float scratch[INFERFRAME_MOE_MAX_DIM];
    size_t token;

    if (output == NULL || input == NULL || scores == NULL || expert_fn == NULL || dim == 0 ||
        dim > INFERFRAME_MOE_MAX_DIM || tokens == 0 || tokens > INFERFRAME_MOE_MAX_TOKENS || experts == 0 ||
        top_k == 0 || top_k > experts || tokens * top_k > INFERFRAME_MOE_MAX_PAIRS) {
        return;
    }
    inferframe_moe_route_frozen(scores, tokens, experts, top_k, indices, weights);
    for (token = 0; token < tokens; token++) {
        const float *row = input + token * dim;
        size_t pick;

        for (pick = 0; pick < top_k; pick++) {
            size_t id = token * top_k + pick;
            size_t i;
            size_t token_id = token;

            expert_fn(context, (size_t)indices[id], row, scratch, &token_id, 1, dim);
            for (i = 0; i < dim; i++) {
                output[token * dim + i] += weights[id] * scratch[i];
            }
        }
    }
}

void inferframe_moe_forward(float *output, const float *input, const float *scores, const float *gate,
                            const float *up, const float *down, size_t tokens, size_t dim, size_t ff,
                            size_t experts, size_t top_k)
{
    enum { MAX_FF = 256 };
    int32_t indices[INFERFRAME_MOE_MAX_PAIRS];
    float weights[INFERFRAME_MOE_MAX_PAIRS];
    float act[MAX_FF];
    size_t token;

    if (output == NULL || input == NULL || scores == NULL || gate == NULL || up == NULL || down == NULL || dim == 0 ||
        dim > INFERFRAME_MOE_MAX_DIM || ff == 0 || ff > MAX_FF || tokens == 0 || tokens > INFERFRAME_MOE_MAX_TOKENS ||
        experts == 0 || top_k == 0 || top_k > experts || tokens * top_k > INFERFRAME_MOE_MAX_PAIRS) {
        return;
    }
    inferframe_moe_route_frozen(scores, tokens, experts, top_k, indices, weights);
    for (token = 0; token < tokens; token++) {
        const float *x = input + token * dim;
        size_t pick;

        for (pick = 0; pick < top_k; pick++) {
            size_t id = token * top_k + pick;
            size_t e = (size_t)indices[id];
            size_t j;
            size_t i;

            if (e >= experts) {
                continue;
            }
            for (j = 0; j < ff; j++) {
                const float *grow = gate + (e * ff + j) * dim;
                const float *urow = up + (e * ff + j) * dim;
                float g = 0.0f;
                float u = 0.0f;

                for (i = 0; i < dim; i++) {
                    g += grow[i] * x[i];
                    u += urow[i] * x[i];
                }
                act[j] = (g / (1.0f + expf(-g))) * u;
            }
            for (i = 0; i < dim; i++) {
                const float *drow = down + (e * dim + i) * ff;
                float value = 0.0f;

                for (j = 0; j < ff; j++) {
                    value += drow[j] * act[j];
                }
                output[token * dim + i] += weights[id] * value;
            }
        }
    }
}
