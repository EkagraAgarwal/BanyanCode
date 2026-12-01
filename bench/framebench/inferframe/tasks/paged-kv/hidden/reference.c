#include "paged_kv.h"

#include <math.h>
#include <string.h>

/*
 * Trusted contiguous-cache reference. The driver keeps the token data in a
 * plain [tokens][kv_dim] array and only scatters it for the candidate call, so
 * this code never sees the block table. The arithmetic order matches the
 * original runtime loop: per head, positions ascending, softmax in place, then
 * the value accumulation.
 */
void inferframe_paged_kv_attention_reference(float *output, const float *query, const float *keys,
                                             const float *values, size_t tokens, size_t n_heads,
                                             size_t n_kv_heads, size_t head_dim, float *scores)
{
    const size_t groups = n_heads / n_kv_heads;
    const size_t kv_dim = n_kv_heads * head_dim;
    const float scale = 1.0f / sqrtf((float)head_dim);
    size_t head;

    for (head = 0; head < n_heads; head++) {
        const float *q = query + head * head_dim;
        const size_t lane = (head / groups) * head_dim;
        float *out = output + head * head_dim;
        size_t t;
        size_t i;

        for (t = 0; t < tokens; t++) {
            const float *k = keys + t * kv_dim + lane;
            float dot = 0.0f;

            for (i = 0; i < head_dim; i++) {
                dot += q[i] * k[i];
            }
            scores[t] = dot * scale;
        }
        {
            float max = scores[0];
            float sum = 0.0f;

            for (i = 1; i < tokens; i++) {
                if (scores[i] > max) {
                    max = scores[i];
                }
            }
            for (i = 0; i < tokens; i++) {
                scores[i] = expf(scores[i] - max);
                sum += scores[i];
            }
            for (i = 0; i < tokens; i++) {
                scores[i] /= sum;
            }
        }
        memset(out, 0, head_dim * sizeof(float));
        for (t = 0; t < tokens; t++) {
            const float *v = values + t * kv_dim + lane;
            float weight = scores[t];

            for (i = 0; i < head_dim; i++) {
                out[i] += weight * v[i];
            }
        }
    }
}
