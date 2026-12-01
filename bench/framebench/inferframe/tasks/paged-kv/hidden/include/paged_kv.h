#ifndef INFERFRAME_PAGED_KV_H
#define INFERFRAME_PAGED_KV_H

#include <stddef.h>
#include <stdint.h>

/*
 * One physical page of the KV pool. `k` and `v` each point to page_size *
 * kv_dim floats, where kv_dim = n_kv_heads * head_dim. Token slot s holds that
 * token's keys and values for every KV head, laid out head after head.
 */
typedef struct {
    float *k;
    float *v;
} inferframe_kv_page;

/*
 * Caller-owned paged KV cache. `pages` is the physical page pool and
 * `capacity` is its length; `page_size` is the number of token slots in each
 * page. The pool can be shared by several requests, layers or block tables.
 */
typedef struct {
    inferframe_kv_page *pages;
    size_t page_size;
    size_t capacity;
} inferframe_paged_kv;

#define INFERFRAME_PAGED_PAGE_TOKENS 16

/*
 * Decode attention for the token at `position` (0-based) over the cached
 * positions 0..position, so the causal bound is exactly the filled prefix.
 * Query head h reads KV head h / (n_heads / n_kv_heads); n_heads must be a
 * multiple of n_kv_heads. Within a KV head, the key and value vectors start at
 * kv_head * head_dim.
 *
 * `block_table` is the caller-owned physical block table. Logical page p
 * covers positions p * page_size .. p * page_size + page_size - 1 and its
 * entry names the physical page that holds them, so pages may be scattered
 * and their order need not match the logical order. Pages past `position`
 * are not read, and the last logical page may be only partly filled.
 *
 * `output` receives n_heads * head_dim floats, one head after another.
 * `scores` must have room for position + 1 floats and is scratch space.
 * Outputs are compared with the contiguous scalar path at an absolute
 * tolerance of 1e-4, so reassociating the dot products or the softmax
 * accumulation is allowed. The function performs no heap allocation after
 * its first call, so the KV pages are never gathered into a scratch copy.
 */
void inferframe_paged_kv_attention(float *output, const float *query, const inferframe_paged_kv *cache,
                                   const int32_t *block_table, size_t position, size_t n_heads,
                                   size_t n_kv_heads, size_t head_dim, float *scores);

#endif
