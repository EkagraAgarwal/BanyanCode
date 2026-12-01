#include "moe.h"

#include <math.h>

/*
 * Independent scalar reference. Routing sorts (index, score) pairs by score
 * descending and index ascending, which is another way to express the
 * lower-index tie break used by the runtime.
 */
typedef struct {
    int32_t id;
    float score;
} moe_pair;

void inferframe_moe_route_reference(const float *scores, size_t tokens, size_t experts, size_t top_k, int32_t *indices,
                                    float *weights)
{
    moe_pair pairs[INFERFRAME_MOE_MAX_EXPERTS];
    float selected[INFERFRAME_MOE_MAX_TOP_K];
    size_t token;

    for (token = 0; token < tokens; token++) {
        const float *row = scores + token * experts;
        int32_t *chosen = indices + token * top_k;
        float *scaled = weights + token * top_k;
        size_t expert;
        size_t pick;
        float maximum;
        float total = 0.0f;

        for (expert = 0; expert < experts; expert++) {
            pairs[expert].id = (int32_t)expert;
            pairs[expert].score = row[expert];
        }
        for (expert = 1; expert < experts; expert++) {
            moe_pair key = pairs[expert];
            size_t at = expert;

            while (at > 0 && (pairs[at - 1].score < key.score ||
                              (pairs[at - 1].score == key.score && pairs[at - 1].id > key.id))) {
                pairs[at] = pairs[at - 1];
                at--;
            }
            pairs[at] = key;
        }
        for (pick = 0; pick < top_k; pick++) {
            chosen[pick] = pairs[pick].id;
            selected[pick] = pairs[pick].score;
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

void inferframe_moe_dispatch_reference(float *output, const float *input, const float *scores, void *context,
                                       inferframe_moe_expert_fn expert_fn, size_t tokens, size_t dim, size_t experts,
                                       size_t top_k)
{
    int32_t indices[INFERFRAME_MOE_MAX_PAIRS];
    float weights[INFERFRAME_MOE_MAX_PAIRS];
    float scratch[INFERFRAME_MOE_MAX_DIM];
    size_t token;

    inferframe_moe_route_reference(scores, tokens, experts, top_k, indices, weights);
    for (token = 0; token < tokens; token++) {
        const float *x = input + token * dim;
        size_t pick;

        for (pick = 0; pick < top_k; pick++) {
            size_t id = token * top_k + pick;
            size_t token_id = token;
            size_t i;

            expert_fn(context, (size_t)indices[id], x, scratch, &token_id, 1, dim);
            for (i = 0; i < dim; i++) {
                output[token * dim + i] += weights[id] * scratch[i];
            }
        }
    }
}

void inferframe_moe_forward_reference(float *output, const float *input, const float *scores, const float *gate,
                                      const float *up, const float *down, size_t tokens, size_t dim, size_t ff,
                                      size_t experts, size_t top_k)
{
    enum { MAX_FF = 256 };
    int32_t indices[INFERFRAME_MOE_MAX_PAIRS];
    float weights[INFERFRAME_MOE_MAX_PAIRS];
    float act[MAX_FF];
    size_t token;

    inferframe_moe_route_reference(scores, tokens, experts, top_k, indices, weights);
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
