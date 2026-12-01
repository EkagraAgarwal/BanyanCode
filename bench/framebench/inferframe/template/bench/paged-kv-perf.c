#define _POSIX_C_SOURCE 200809L

#include "paged_kv.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define TOKENS 2048u
#define PAGE_TOKENS 16u
#define HEADS 8u
#define KV_HEADS 4u
#define HEAD_DIM 32u
#define WARMUP 3u
#define REPS 15u

void inferframe_paged_kv_attention_frozen(float *output, const float *query, const inferframe_paged_kv *cache,
                                          const int32_t *block_table, size_t position, size_t n_heads,
                                          size_t n_kv_heads, size_t head_dim, float *scores);

static uint32_t random_state = 0x12345678u;

static float next_value(void)
{
    random_state = random_state * 1664525u + 1013904223u;
    return (float)(random_state >> 8) / 8388608.0f - 1.0f;
}

static double now_seconds(void)
{
    struct timespec ts;

    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}

static void sort(double *values, size_t count)
{
    size_t i;

    for (i = 0; i < count; i++) {
        size_t j;

        for (j = i + 1; j < count; j++) {
            if (values[j] < values[i]) {
                double swap = values[i];
                values[i] = values[j];
                values[j] = swap;
            }
        }
    }
}

int main(void)
{
    const size_t kv_dim = KV_HEADS * HEAD_DIM;
    const size_t pages = (TOKENS + PAGE_TOKENS - 1) / PAGE_TOKENS;
    inferframe_paged_kv cache;
    inferframe_kv_page *pool = calloc(pages, sizeof(*pool));
    int32_t *block_table = malloc(pages * sizeof(*block_table));
    float *query = malloc(HEADS * HEAD_DIM * sizeof(*query));
    float *scores = malloc(TOKENS * sizeof(*scores));
    float *baseline = malloc(HEADS * HEAD_DIM * sizeof(*baseline));
    float *candidate = malloc(HEADS * HEAD_DIM * sizeof(*candidate));
    double ratios[REPS];
    size_t page;
    size_t i;

    if (pool == NULL || block_table == NULL || query == NULL || scores == NULL || baseline == NULL ||
        candidate == NULL) {
        fprintf(stderr, "paged-kv-perf: out of memory\n");
        return 1;
    }
    for (page = 0; page < pages; page++) {
        pool[page].k = malloc(PAGE_TOKENS * kv_dim * sizeof(float));
        pool[page].v = malloc(PAGE_TOKENS * kv_dim * sizeof(float));
        if (pool[page].k == NULL || pool[page].v == NULL) {
            fprintf(stderr, "paged-kv-perf: out of memory\n");
            return 1;
        }
        for (i = 0; i < PAGE_TOKENS * kv_dim; i++) {
            pool[page].k[i] = next_value();
            pool[page].v[i] = next_value();
        }
        /* Physical pages arrive in a different order than the logical pages. */
        block_table[(page * 7 + 3) % pages] = (int32_t)page;
    }
    for (i = 0; i < HEADS * HEAD_DIM; i++) {
        query[i] = next_value();
    }
    cache.pages = pool;
    cache.page_size = PAGE_TOKENS;
    cache.capacity = pages;

    for (i = 0; i < WARMUP; i++) {
        inferframe_paged_kv_attention_frozen(baseline, query, &cache, block_table, TOKENS - 1, HEADS, KV_HEADS,
                                            HEAD_DIM, scores);
        inferframe_paged_kv_attention(candidate, query, &cache, block_table, TOKENS - 1, HEADS, KV_HEADS, HEAD_DIM,
                                      scores);
    }
    for (i = 0; i < HEADS * HEAD_DIM; i++) {
        if (fabsf(baseline[i] - candidate[i]) > 1e-4f) {
            fprintf(stderr, "paged-kv-perf: current kernel does not match the frozen scalar path\n");
            return 1;
        }
    }

    for (i = 0; i < REPS; i++) {
        double start;
        double baseline_time;
        double candidate_time;

        if (i % 2 == 0) {
            start = now_seconds();
            inferframe_paged_kv_attention_frozen(baseline, query, &cache, block_table, TOKENS - 1, HEADS, KV_HEADS,
                                                HEAD_DIM, scores);
            baseline_time = now_seconds() - start;
            start = now_seconds();
            inferframe_paged_kv_attention(candidate, query, &cache, block_table, TOKENS - 1, HEADS, KV_HEADS,
                                          HEAD_DIM, scores);
            candidate_time = now_seconds() - start;
        } else {
            start = now_seconds();
            inferframe_paged_kv_attention(candidate, query, &cache, block_table, TOKENS - 1, HEADS, KV_HEADS,
                                          HEAD_DIM, scores);
            candidate_time = now_seconds() - start;
            start = now_seconds();
            inferframe_paged_kv_attention_frozen(baseline, query, &cache, block_table, TOKENS - 1, HEADS, KV_HEADS,
                                                HEAD_DIM, scores);
            baseline_time = now_seconds() - start;
        }
        ratios[i] = baseline_time / candidate_time;
    }
    sort(ratios, REPS);
    printf("paged-kv single-thread speedup vs frozen scalar path: %.3fx (median of %u pairs)\n", ratios[REPS / 2],
           REPS);
    for (page = 0; page < pages; page++) {
        free(pool[page].k);
        free(pool[page].v);
    }
    free(pool);
    free(block_table);
    free(query);
    free(scores);
    free(baseline);
    free(candidate);
    return 0;
}
