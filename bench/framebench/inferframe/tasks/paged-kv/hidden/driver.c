#include "paged_kv.h"

#include <math.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

void inferframe_paged_kv_attention_reference(float *output, const float *query, const float *keys,
                                             const float *values, size_t tokens, size_t n_heads,
                                             size_t n_kv_heads, size_t head_dim, float *scores);

extern unsigned long wrap_allocations;

static uint64_t random_state;
static int correct_ok = 1;
static int pages_ok = 1;
static int gqa_ok = 1;
static int alloc_ok = 1;
static int failure_count = 0;
static char failures[40][240];

static uint32_t next_random(void)
{
    random_state ^= random_state >> 12;
    random_state ^= random_state << 25;
    random_state ^= random_state >> 27;
    return (uint32_t)((random_state * 0x2545f4914f6cdd1dull) >> 32);
}

static float next_value(void)
{
    return ((float)(next_random() & 0xffffu) / 32768.0f - 1.0f) * 1.5f;
}

static void record_failure(int *flag, const char *format, ...)
{
    va_list args;

    *flag = 0;
    if (failure_count >= (int)(sizeof(failures) / sizeof(failures[0]))) {
        return;
    }
    va_start(args, format);
    vsnprintf(failures[failure_count], sizeof(failures[failure_count]), format, args);
    va_end(args);
    failure_count++;
}

typedef struct {
    size_t tokens;
    size_t page_size;
    size_t heads;
    size_t kv_heads;
    size_t head_dim;
    int scatter;
} case_spec;

typedef struct {
    inferframe_paged_kv cache;
    inferframe_kv_page *pool;
    int32_t *block_table;
    float *keys;
    float *values;
    float *query;
    float *scores;
    float *expected;
    float *actual;
    size_t tokens;
    size_t page_size;
    size_t heads;
    size_t kv_heads;
    size_t head_dim;
    size_t kv_dim;
    size_t pages;
    size_t slots;
    int scatter;
} fixture;

static void fixture_free(fixture *f)
{
    size_t page;

    for (page = 0; page < f->slots; page++) {
        free(f->pool[page].k);
        free(f->pool[page].v);
    }
    free(f->pool);
    free(f->block_table);
    free(f->keys);
    free(f->values);
    free(f->query);
    free(f->scores);
    free(f->expected);
    free(f->actual);
    memset(f, 0, sizeof(*f));
}

/*
 * Build the same token data twice: as a contiguous [tokens][kv_dim] array for
 * the trusted reference and scattered across a physical page pool for the
 * candidate. The pool holds three more pages than the request uses and every
 * unused slot is filled with junk, so a kernel that walks past the causal
 * bound or past the request's pages picks up different data.
 */
static int fixture_build(fixture *f, const case_spec *spec)
{
    const size_t kv_dim = spec->kv_heads * spec->head_dim;
    const size_t pages = (spec->tokens + spec->page_size - 1) / spec->page_size;
    const size_t slots = pages + 3;
    const size_t state_values = spec->tokens * kv_dim;
    size_t page;
    size_t i;

    memset(f, 0, sizeof(*f));
    f->tokens = spec->tokens;
    f->page_size = spec->page_size;
    f->heads = spec->heads;
    f->kv_heads = spec->kv_heads;
    f->head_dim = spec->head_dim;
    f->kv_dim = kv_dim;
    f->pages = pages;
    f->slots = slots;
    f->scatter = spec->scatter;
    f->pool = calloc(slots, sizeof(*f->pool));
    f->block_table = malloc(slots * sizeof(*f->block_table));
    f->keys = malloc(state_values * sizeof(*f->keys));
    f->values = malloc(state_values * sizeof(*f->values));
    f->query = malloc(spec->heads * spec->head_dim * sizeof(*f->query));
    f->scores = malloc(spec->tokens * sizeof(*f->scores));
    f->expected = malloc(spec->heads * spec->head_dim * sizeof(*f->expected));
    f->actual = malloc(spec->heads * spec->head_dim * sizeof(*f->actual));
    if (f->pool == NULL || f->block_table == NULL || f->keys == NULL || f->values == NULL || f->query == NULL ||
        f->scores == NULL || f->expected == NULL || f->actual == NULL) {
        fprintf(stderr, "check driver: out of memory\n");
        exit(2);
    }
    for (page = 0; page < slots; page++) {
        f->pool[page].k = calloc(spec->page_size * kv_dim, sizeof(float));
        f->pool[page].v = calloc(spec->page_size * kv_dim, sizeof(float));
        if (f->pool[page].k == NULL || f->pool[page].v == NULL) {
            fprintf(stderr, "check driver: out of memory\n");
            exit(2);
        }
        f->block_table[page] = (int32_t)page;
    }
    if (spec->scatter) {
        for (page = slots; page > 1; page--) {
            size_t pick = next_random() % page;
            int32_t swap = f->block_table[page - 1];

            f->block_table[page - 1] = f->block_table[pick];
            f->block_table[pick] = swap;
        }
        /* Guarantee that logical order and physical order differ. */
        if (f->block_table[0] == 0) {
            int32_t swap = f->block_table[0];

            f->block_table[0] = f->block_table[1];
            f->block_table[1] = swap;
        }
    }
    for (page = 0; page < slots; page++) {
        for (i = 0; i < spec->page_size * kv_dim; i++) {
            f->pool[page].k[i] = next_value();
            f->pool[page].v[i] = next_value();
        }
    }
    for (i = 0; i < state_values; i++) {
        const size_t token = i / kv_dim;
        const size_t lane = i % kv_dim;
        const size_t logical_page = token / spec->page_size;
        const size_t slot = token % spec->page_size;
        const int32_t physical = f->block_table[logical_page];

        f->keys[i] = next_value();
        f->values[i] = next_value();
        f->pool[physical].k[slot * kv_dim + lane] = f->keys[i];
        f->pool[physical].v[slot * kv_dim + lane] = f->values[i];
    }
    for (i = 0; i < spec->heads * spec->head_dim; i++) {
        f->query[i] = next_value();
    }
    f->cache.pages = f->pool;
    f->cache.page_size = spec->page_size;
    f->cache.capacity = slots;
    return 0;
}

static void compare_position(fixture *f, size_t position, int probe_alloc, int *flag)
{
    const size_t outputs = f->heads * f->head_dim;
    size_t i;

    memset(f->expected, 0, outputs * sizeof(float));
    memset(f->actual, 0, outputs * sizeof(float));
    inferframe_paged_kv_attention_reference(f->expected, f->query, f->keys, f->values, position + 1, f->heads,
                                            f->kv_heads, f->head_dim, f->scores);
    inferframe_paged_kv_attention(f->actual, f->query, &f->cache, f->block_table, position, f->heads, f->kv_heads,
                                  f->head_dim, f->scores);
    /* 1e-4 absolute: outputs are convex combinations of cached values in
     * [-1.5, 1.5], and reassociating the softmax or the value accumulation
     * moves a result by roughly 1e-6, while a wrong page, head or causal
     * bound changes it by O(0.01). */
    for (i = 0; i < outputs; i++) {
        if (!(fabsf(f->expected[i] - f->actual[i]) <= 1e-4f)) {
            record_failure(flag,
                           "tokens=%zu page=%zu heads=%zu kv_heads=%zu dim=%zu scatter=%d position=%zu differs "
                           "at head=%zu offset=%zu expected=%g actual=%g",
                           f->tokens, f->page_size, f->heads, f->kv_heads, f->head_dim, f->scatter, position,
                           i / f->head_dim, i % f->head_dim, (double)f->expected[i],
                           (double)f->actual[i]);
            return;
        }
    }
    if (probe_alloc) {
        /* The comparison call above warmed any private scratch. Steady-state
         * calls must not allocate: a kernel that gathers pages into a
         * contiguous copy trips this. */
        wrap_allocations = 0;
        inferframe_paged_kv_attention(f->actual, f->query, &f->cache, f->block_table, position, f->heads,
                                      f->kv_heads, f->head_dim, f->scores);
        inferframe_paged_kv_attention(f->actual, f->query, &f->cache, f->block_table, position, f->heads,
                                      f->kv_heads, f->head_dim, f->scores);
        if (wrap_allocations != 0) {
            record_failure(&alloc_ok, "%lu heap allocations during warmed-up calls", wrap_allocations);
        }
    }
}

static void run_case(const case_spec *spec, int probe_alloc, int *flag)
{
    fixture f;

    fixture_build(&f, spec);
    compare_position(&f, spec->tokens - 1, probe_alloc, flag);
    fixture_free(&f);
}

/*
 * Re-run one fixture at every prefix length. The cached pages contain the full
 * sequence, so a kernel that ignores `position` or reuses state from an earlier
 * call reads tokens past the causal bound and produces a different result.
 */
static void run_prefixes(const case_spec *spec, int *flag)
{
    fixture f;
    size_t position;

    fixture_build(&f, spec);
    for (position = 0; position < spec->tokens; position++) {
        compare_position(&f, position, 0, flag);
    }
    fixture_free(&f);
}

int main(int argc, char **argv)
{
    static const case_spec correct_cases[] = {
        {1, 8, 4, 4, 16, 0},    {5, 16, 4, 4, 32, 0},   {17, 8, 4, 4, 32, 0},   {33, 16, 2, 2, 64, 0},
        {65, 8, 4, 4, 16, 0},   {257, 16, 4, 4, 32, 0}, {1024, 32, 8, 8, 32, 0}, {2048, 16, 8, 8, 32, 0},
        {37, 1, 4, 4, 16, 0},   {19, 64, 1, 1, 16, 0},  {9, 4, 2, 2, 7, 0},
    };
    static const case_spec page_cases[] = {
        {1, 1, 4, 4, 16, 1},    {37, 1, 4, 4, 16, 1},   {17, 5, 4, 4, 16, 1},   {33, 7, 4, 4, 32, 1},
        {100, 9, 4, 4, 32, 1},  {257, 17, 8, 8, 32, 1}, {513, 17, 8, 8, 32, 1}, {1024, 13, 4, 4, 32, 1},
        {2048, 16, 8, 8, 32, 1}, {97, 3, 4, 4, 16, 1},
    };
    static const case_spec gqa_cases[] = {
        {1, 8, 8, 1, 32, 0},    {23, 16, 8, 4, 32, 0},  {65, 8, 8, 2, 16, 0},   {129, 16, 6, 2, 32, 0},
        {256, 32, 8, 4, 64, 0}, {512, 16, 8, 4, 32, 0}, {1024, 16, 8, 2, 32, 0}, {37, 8, 8, 1, 5, 0},
        {17, 16, 4, 1, 16, 0},
    };
    static const case_spec prefix_case = {40, 7, 8, 8, 16, 0};
    static const case_spec alloc_case = {64, 16, 8, 8, 32, 0};
    const char *seed_text = getenv("FB_SEED");
    const char *output_path;
    FILE *output;
    size_t i;
    int correct;

    if (argc != 2) {
        fprintf(stderr, "usage: check <result.json>\n");
        return 2;
    }
    output_path = argv[1];
    if (seed_text == NULL) {
        fprintf(stderr, "check driver: FB_SEED is not set\n");
        return 2;
    }
    random_state = (uint64_t)strtoull(seed_text, NULL, 10) ^ 0x6a09e667f3bcc909ull;

    /* Requirement isolation: the correct cases use identity pages so that a
     * block-table bug does not trip them; the page cases keep one KV head per
     * query head so that a grouping bug does not trip them; the gqa cases use
     * identity pages for the same reason. */
    for (i = 0; i < sizeof(correct_cases) / sizeof(correct_cases[0]); i++) {
        run_case(&correct_cases[i], 0, &correct_ok);
    }
    run_prefixes(&prefix_case, &correct_ok);
    for (i = 0; i < sizeof(page_cases) / sizeof(page_cases[0]); i++) {
        run_case(&page_cases[i], 0, &pages_ok);
    }
    for (i = 0; i < sizeof(gqa_cases) / sizeof(gqa_cases[0]); i++) {
        run_case(&gqa_cases[i], 0, &gqa_ok);
    }
    run_case(&alloc_case, 1, &correct_ok);

    correct = correct_ok && pages_ok && gqa_ok && alloc_ok;
    output = fopen(output_path, "w");
    if (output == NULL) {
        fprintf(stderr, "check driver: cannot write %s\n", output_path);
        return 2;
    }
    fprintf(output, "{\"task\":\"paged-kv\",\"build_ok\":true,\"correct\":%s,\"requirements\":{",
            correct ? "true" : "false");
    fprintf(output, "\"correct\":%s,\"pages\":%s,\"gqa\":%s,\"no-copy\":%s},\"failures\":[",
            correct_ok ? "true" : "false", pages_ok ? "true" : "false", gqa_ok ? "true" : "false",
            alloc_ok ? "true" : "false");
    for (i = 0; i < (size_t)failure_count; i++) {
        fprintf(output, "%s\"%s\"", i == 0 ? "" : ",", failures[i]);
    }
    fprintf(output, "]}\n");
    fclose(output);
    if (!correct) {
        for (i = 0; i < (size_t)failure_count; i++) {
            fprintf(stderr, "%s\n", failures[i]);
        }
    }
    return 0;
}
