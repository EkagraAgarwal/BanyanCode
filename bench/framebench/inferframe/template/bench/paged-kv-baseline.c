#include "paged_kv.h"

#include <math.h>
#include <string.h>

/*
 * Frozen scalar paged path kept for local comparisons. Do not change this file
 * to make a measurement look better: it is the reference the runtime started
 * from. The table indirection and the accumulation order are preserved.
 */
void inferframe_paged_kv_attention_frozen(float *output, const float *query, const inferframe_paged_kv *cache,
                                          const int32_t *block_table, size_t position, size_t n_heads,
                                          size_t n_kv_heads, size_t head_dim, float *scores)
{
    const size_t groups = n_heads / n_kv_heads;
    const size_t kv_dim = n_kv_heads * head_dim;
    const size_t tokens = position + 1;
    const size_t page_size = cache->page_size;
    const size_t pages = (tokens + page_size - 1) / page_size;
    const float scale = 1.0f / sqrtf((float)head_dim);
    size_t head;

    for (head = 0; head < n_heads; head++) {
        const float *q = query + head * head_dim;
        const size_t lane = (head / groups) * head_dim;
        float *out = output + head * head_dim;
        size_t page;
        size_t t = 0;
        size_t i;

        for (page = 0; page < pages; page++) {
            const inferframe_kv_page *entry = &cache->pages[block_table[page]];
            size_t count = tokens - t < page_size ? tokens - t : page_size;
            size_t slot;

            for (slot = 0; slot < count; slot++) {
                const float *k = entry->k + slot * kv_dim + lane;
                float dot = 0.0f;

                for (i = 0; i < head_dim; i++) {
                    dot += q[i] * k[i];
                }
                scores[t] = dot * scale;
                t++;
            }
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
        t = 0;
        for (page = 0; page < pages; page++) {
            const inferframe_kv_page *entry = &cache->pages[block_table[page]];
            size_t count = tokens - t < page_size ? tokens - t : page_size;
            size_t slot;

            for (slot = 0; slot < count; slot++) {
                const float *v = entry->v + slot * kv_dim + lane;
                float weight = scores[t];

                for (i = 0; i < head_dim; i++) {
                    out[i] += weight * v[i];
                }
                t++;
            }
        }
    }
}
