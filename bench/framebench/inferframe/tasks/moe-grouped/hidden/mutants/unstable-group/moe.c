#include "moe.h"

#include <math.h>
#include <string.h>

/* Mutant: grouped dispatch, but tokens are presented to each expert in
 * reverse arrival order instead of stable ascending order. */

void inferframe_moe_route(const float *scores, size_t tokens, size_t experts, size_t top_k, int32_t *indices,
                          float *weights)
{
    size_t token;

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
    size_t token;
    size_t expert;

    inferframe_moe_route(scores, tokens, experts, top_k, indices, weights);
    memset(counts, 0, sizeof(counts));
    for (token = 0; token < tokens; token++) {
        size_t pick;

        for (pick = 0; pick < top_k; pick++) {
            size_t id = token * top_k + pick;
            size_t e = (size_t)indices[id];

            if (e < experts && counts[e] < tokens) {
                memmove(&lists[e][1], &lists[e][0], counts[e] * sizeof(size_t));
                lists[e][0] = token;
                counts[e]++;
            }
        }
    }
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
                /* Find this token's weight for the current expert. */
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

void inferframe_moe_forward(float *output, const float *input, const float *scores, const float *gate,
                            const float *up, const float *down, size_t tokens, size_t dim, size_t ff,
                            size_t experts, size_t top_k)
{
    enum { MAX_FF = 256 };
    int32_t indices[INFERFRAME_MOE_MAX_PAIRS];
    float weights[INFERFRAME_MOE_MAX_PAIRS];
    float act[MAX_FF];
    size_t token;

    inferframe_moe_route(scores, tokens, experts, top_k, indices, weights);
    for (token = 0; token < tokens; token++) {
        const float *x = input + token * dim;
        size_t pick;

        for (pick = 0; pick < top_k; pick++) {
            size_t id = token * top_k + pick;
            size_t e = (size_t)indices[id];
            size_t j;
            size_t i;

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
