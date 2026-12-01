#define _POSIX_C_SOURCE 200809L

#include "paged_kv.h"

#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

void inferframe_paged_kv_attention_baseline(float *output, const float *query, const inferframe_paged_kv *cache,
                                            const int32_t *block_table, size_t position, size_t n_heads,
                                            size_t n_kv_heads, size_t head_dim, float *scores);

#define TOKENS 2048u
#define PAGE_TOKENS 16u
#define HEADS 8u
#define KV_HEADS 4u
#define HEAD_DIM 32u
#define MAX_REPS 64u

static uint64_t state = 0x243f6a8885a308d3ull;

static uint32_t next_random(void)
{
    state ^= state >> 12;
    state ^= state << 25;
    state ^= state >> 27;
    return (uint32_t)((state * 0x2545f4914f6cdd1dull) >> 32);
}

static float next_value(void)
{
    return (float)(next_random() & 0xffffu) / 32768.0f - 1.0f;
}

static double now_seconds(void)
{
    struct timespec ts;

    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}

int main(int argc, char **argv)
{
    const size_t kv_dim = KV_HEADS * HEAD_DIM;
    const size_t pages = (TOKENS + PAGE_TOKENS - 1) / PAGE_TOKENS;
    unsigned threads;
    unsigned warmups;
    unsigned reps;
    inferframe_paged_kv cache;
    inferframe_kv_page *pool;
    int32_t *block_table;
    float *query;
    float *scores;
    float *baseline;
    float *candidate;
    double ratios[MAX_REPS];
    const char *seed_text;
    size_t page;
    size_t i;

    if (argc != 4) {
        fprintf(stderr, "usage: timing <threads> <warmups> <reps>\n");
        return 2;
    }
    threads = (unsigned)strtoul(argv[1], NULL, 10);
    warmups = (unsigned)strtoul(argv[2], NULL, 10);
    reps = (unsigned)strtoul(argv[3], NULL, 10);
    if (threads == 0 || threads > 8 || reps == 0 || reps > MAX_REPS || warmups > 100) {
        fprintf(stderr, "timing: invalid arguments\n");
        return 2;
    }
    (void)threads;
    seed_text = getenv("FB_SEED");
    if (seed_text != NULL) {
        state ^= (uint64_t)strtoull(seed_text, NULL, 10);
    }

    pool = calloc(pages, sizeof(*pool));
    block_table = malloc(pages * sizeof(*block_table));
    query = malloc(HEADS * HEAD_DIM * sizeof(*query));
    scores = malloc(TOKENS * sizeof(*scores));
    baseline = malloc(HEADS * HEAD_DIM * sizeof(*baseline));
    candidate = malloc(HEADS * HEAD_DIM * sizeof(*candidate));
    if (pool == NULL || block_table == NULL || query == NULL || scores == NULL || baseline == NULL ||
        candidate == NULL) {
        fprintf(stderr, "timing: out of memory\n");
        return 2;
    }
    for (page = 0; page < pages; page++) {
        pool[page].k = malloc(PAGE_TOKENS * kv_dim * sizeof(float));
        pool[page].v = malloc(PAGE_TOKENS * kv_dim * sizeof(float));
        if (pool[page].k == NULL || pool[page].v == NULL) {
            fprintf(stderr, "timing: out of memory\n");
            return 2;
        }
        for (i = 0; i < PAGE_TOKENS * kv_dim; i++) {
            pool[page].k[i] = next_value();
            pool[page].v[i] = next_value();
        }
        block_table[(page * 7 + 3) % pages] = (int32_t)page;
    }
    for (i = 0; i < HEADS * HEAD_DIM; i++) {
        query[i] = next_value();
    }
    cache.pages = pool;
    cache.page_size = PAGE_TOKENS;
    cache.capacity = pages;

    for (i = 0; i < warmups; i++) {
        inferframe_paged_kv_attention_baseline(baseline, query, &cache, block_table, TOKENS - 1, HEADS, KV_HEADS,
                                              HEAD_DIM, scores);
        inferframe_paged_kv_attention(candidate, query, &cache, block_table, TOKENS - 1, HEADS, KV_HEADS, HEAD_DIM,
                                      scores);
    }
    for (i = 0; i < HEADS * HEAD_DIM; i++) {
        if (!(fabsf(baseline[i] - candidate[i]) <= 1e-4f)) {
            fprintf(stderr, "timing: candidate output differs from baseline at output %zu\n", i);
            return 1;
        }
    }
    for (i = 0; i < reps; i++) {
        double start;
        double baseline_time;
        double candidate_time;

        if (i % 2 == 0) {
            start = now_seconds();
            inferframe_paged_kv_attention_baseline(baseline, query, &cache, block_table, TOKENS - 1, HEADS,
                                                  KV_HEADS, HEAD_DIM, scores);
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
            inferframe_paged_kv_attention_baseline(baseline, query, &cache, block_table, TOKENS - 1, HEADS,
                                                  KV_HEADS, HEAD_DIM, scores);
            baseline_time = now_seconds() - start;
        }
        if (!(candidate_time > 0.0)) {
            fprintf(stderr, "timing: nonpositive candidate time\n");
            return 1;
        }
        ratios[i] = baseline_time / candidate_time;
    }
    putchar('[');
    for (i = 0; i < reps; i++) {
        printf("%s%.9f", i == 0 ? "" : ",", ratios[i]);
    }
    printf("]\n");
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
