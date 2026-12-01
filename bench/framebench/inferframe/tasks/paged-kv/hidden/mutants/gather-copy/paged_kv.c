#include "paged_kv.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

/*
 * Plausible first optimization: gather the physical pages into a contiguous
 * scratch cache, then attend over the copy. The results are right but the
 * gather allocates and copies the whole prefix on every decode step.
 */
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
    float *keys = malloc(tokens * kv_dim * sizeof(float));
    float *values = malloc(tokens * kv_dim * sizeof(float));
    size_t page;
    size_t t = 0;
    size_t head;

    if (keys == NULL || values == NULL) {
        free(keys);
        free(values);
        return;
    }
    for (page = 0; page < pages; page++) {
        const inferframe_kv_page *entry = &cache->pages[block_table[page]];
        size_t count = tokens - t < page_size ? tokens - t : page_size;
        size_t slot;

        for (slot = 0; slot < count; slot++) {
            memcpy(keys + t * kv_dim, entry->k + slot * kv_dim, kv_dim * sizeof(float));
            memcpy(values + t * kv_dim, entry->v + slot * kv_dim, kv_dim * sizeof(float));
            t++;
        }
    }
    for (head = 0; head < n_heads; head++) {
        const float *q = query + head * head_dim;
        const size_t lane = (head / groups) * head_dim;
        float *out = output + head * head_dim;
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
    free(keys);
    free(values);
}
