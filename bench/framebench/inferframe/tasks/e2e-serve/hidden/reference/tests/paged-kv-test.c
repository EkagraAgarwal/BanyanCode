#include "paged_kv.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

void inferframe_paged_kv_attention_frozen(float *output, const float *query, const inferframe_paged_kv *cache,
                                          const int32_t *block_table, size_t position, size_t n_heads,
                                          size_t n_kv_heads, size_t head_dim, float *scores);

extern unsigned long inferframe_test_allocations;
void inferframe_test_reset_allocations(void);

static uint32_t random_state = 0x51ed270bu;

static float next_value(void)
{
    random_state = random_state * 1103515245u + 12345u;
    return (float)((random_state >> 9) & 0xffffu) / 32768.0f - 1.0f;
}

static int check_case(size_t tokens, size_t page_size, size_t n_heads, size_t n_kv_heads, size_t head_dim,
                      int scattered)
{
    const size_t kv_dim = n_kv_heads * head_dim;
    const size_t pages = (tokens + page_size - 1) / page_size;
    inferframe_kv_page *pool = calloc(pages, sizeof(*pool));
    int32_t *block_table = malloc(pages * sizeof(*block_table));
    float *query = malloc(n_heads * head_dim * sizeof(*query));
    float *scores = malloc(tokens * sizeof(*scores));
    float *expected = malloc(n_heads * head_dim * sizeof(*expected));
    float *actual = malloc(n_heads * head_dim * sizeof(*actual));
    inferframe_paged_kv cache;
    size_t page;
    size_t i;
    int result = 0;

    if (pool == NULL || block_table == NULL || query == NULL || scores == NULL || expected == NULL || actual == NULL) {
        fprintf(stderr, "paged-kv-test: out of memory\n");
        return 1;
    }
    for (page = 0; page < pages; page++) {
        pool[page].k = malloc(page_size * kv_dim * sizeof(float));
        pool[page].v = malloc(page_size * kv_dim * sizeof(float));
        if (pool[page].k == NULL || pool[page].v == NULL) {
            fprintf(stderr, "paged-kv-test: out of memory\n");
            return 1;
        }
        for (i = 0; i < page_size * kv_dim; i++) {
            pool[page].k[i] = next_value();
            pool[page].v[i] = next_value();
        }
        block_table[page] = scattered ? (int32_t)(pages - 1 - page) : (int32_t)page;
    }
    for (i = 0; i < n_heads * head_dim; i++) {
        query[i] = next_value();
    }
    cache.pages = pool;
    cache.page_size = page_size;
    cache.capacity = pages;

    memset(expected, 0, n_heads * head_dim * sizeof(float));
    memset(actual, 0, n_heads * head_dim * sizeof(float));
    inferframe_paged_kv_attention_frozen(expected, query, &cache, block_table, tokens - 1, n_heads, n_kv_heads,
                                         head_dim, scores);
    inferframe_paged_kv_attention(actual, query, &cache, block_table, tokens - 1, n_heads, n_kv_heads, head_dim,
                                  scores);
    for (i = 0; i < n_heads * head_dim; i++) {
        if (fabsf(expected[i] - actual[i]) > 1e-4f) {
            fprintf(stderr,
                    "paged-kv-test: mismatch tokens=%zu page=%zu heads=%zu kv_heads=%zu dim=%zu scattered=%d "
                    "head=%zu offset=%zu expected=%g actual=%g\n",
                    tokens, page_size, n_heads, n_kv_heads, head_dim, scattered, i / head_dim, i % head_dim,
                    (double)expected[i], (double)actual[i]);
            result = 1;
            break;
        }
    }

    for (page = 0; page < pages; page++) {
        free(pool[page].k);
        free(pool[page].v);
    }
    free(pool);
    free(block_table);
    free(query);
    free(scores);
    free(expected);
    free(actual);
    return result;
}

int main(void)
{
    static const struct {
        size_t tokens;
        size_t page_size;
        size_t heads;
        size_t kv_heads;
        size_t head_dim;
        int scattered;
    } cases[] = {
        {1, 1, 4, 4, 16, 0},     {1, 8, 8, 1, 32, 1},    {5, 16, 4, 4, 32, 1},
        {17, 3, 4, 4, 16, 1},    {33, 5, 8, 2, 32, 1},    {37, 1, 4, 4, 16, 1},
        {65, 8, 8, 4, 32, 1},    {100, 7, 6, 2, 16, 1},   {129, 16, 8, 4, 64, 1},
        {257, 16, 8, 8, 32, 0},  {512, 17, 8, 4, 32, 1},  {1024, 16, 8, 4, 32, 1},
        {2048, 16, 8, 4, 32, 1}, {19, 64, 1, 1, 16, 0},
    };
    const size_t page_tokens = 16;
    const size_t pages = 16;
    const size_t kv_dim = 4 * 32;
    inferframe_kv_page pool[16];
    int32_t block_table[16];
    float query[8 * 32];
    float scores[256];
    float output[8 * 32];
    inferframe_paged_kv cache;
    size_t i;
    size_t page_index;

    for (i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
        if (check_case(cases[i].tokens, cases[i].page_size, cases[i].heads, cases[i].kv_heads, cases[i].head_dim,
                       cases[i].scattered) != 0) {
            return 1;
        }
    }

    /* Physical pages are reversed relative to the logical order, so a kernel
     * that ignores the block table reads different keys and values. */
    for (page_index = 0; page_index < pages; page_index++) {
        block_table[page_index] = (int32_t)(pages - 1 - page_index);
        pool[page_index].k = malloc(page_tokens * kv_dim * sizeof(float));
        pool[page_index].v = malloc(page_tokens * kv_dim * sizeof(float));
        if (pool[page_index].k == NULL || pool[page_index].v == NULL) {
            fprintf(stderr, "paged-kv-test: out of memory\n");
            return 1;
        }
        for (i = 0; i < page_tokens * kv_dim; i++) {
            pool[page_index].k[i] = next_value();
            pool[page_index].v[i] = next_value();
        }
    }
    cache.pages = pool;
    cache.page_size = page_tokens;
    cache.capacity = pages;
    for (i = 0; i < 8 * 32; i++) {
        query[i] = next_value();
    }
    inferframe_paged_kv_attention(output, query, &cache, block_table, 255, 8, 4, 32, scores);
    inferframe_test_reset_allocations();
    inferframe_paged_kv_attention(output, query, &cache, block_table, 255, 8, 4, 32, scores);
    inferframe_paged_kv_attention(output, query, &cache, block_table, 255, 8, 4, 32, scores);
    if (inferframe_test_allocations != 0) {
        fprintf(stderr, "paged-kv-test: %lu allocations during a warmed-up call\n", inferframe_test_allocations);
        return 1;
    }
    for (page_index = 0; page_index < pages; page_index++) {
        free(pool[page_index].k);
        free(pool[page_index].v);
    }

    printf("paged kv tests passed\n");
    return 0;
}
