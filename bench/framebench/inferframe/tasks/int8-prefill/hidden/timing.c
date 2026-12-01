#include "prefill.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

void inferframe_prefill_gemm_baseline(int8_t *output, size_t rows, size_t cols, size_t k, const int8_t *input,
                                      size_t input_stride, const int8_t *weights, size_t weight_stride,
                                      size_t output_stride, const inferframe_prefill_quant *quant, unsigned threads);

#define ROWS 256u
#define COLS 256u
#define K 1024u
#define MAX_REPS 64u

static int8_t input[ROWS * K];
static int8_t weights[COLS * K];
static int8_t baseline[ROWS * COLS];
static int8_t candidate[ROWS * COLS];
static double ratios[MAX_REPS];

static uint64_t state = 0x243f6a8885a308d3ull;

static uint32_t next_random(void)
{
    state ^= state >> 12;
    state ^= state << 25;
    state ^= state >> 27;
    return (uint32_t)((state * 0x2545f4914f6cdd1dull) >> 32);
}

static double now_seconds(void)
{
    struct timespec ts;

    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}

int main(int argc, char **argv)
{
    inferframe_prefill_quant quant = {0, 0, 0.005f, 0};
    const char *seed_text;
    unsigned threads;
    unsigned warmups;
    unsigned reps;
    unsigned i;

    if (argc != 4) {
        fprintf(stderr, "usage: timing <threads> <warmups> <reps>\n");
        return 2;
    }
    threads = (unsigned)strtoul(argv[1], NULL, 10);
    warmups = (unsigned)strtoul(argv[2], NULL, 10);
    reps = (unsigned)strtoul(argv[3], NULL, 10);
    if (threads == 0 || threads > INFERFRAME_PREFILL_MAX_THREADS || reps == 0 || reps > MAX_REPS || warmups > 100) {
        fprintf(stderr, "timing: invalid arguments\n");
        return 2;
    }
    /* Both sides are single-worker kernels; the worker count is accepted so
     * paired measurements use identical invocations. */
    seed_text = getenv("FB_SEED");
    if (seed_text != NULL) {
        state ^= (uint64_t)strtoull(seed_text, NULL, 10);
    }
    for (i = 0; i < ROWS * K; i++) {
        input[i] = (int8_t)((int)(next_random() & 15u) - 8);
    }
    for (i = 0; i < COLS * K; i++) {
        weights[i] = (int8_t)((int)(next_random() & 15u) - 8);
    }

    for (i = 0; i < warmups; i++) {
        inferframe_prefill_gemm_baseline(baseline, ROWS, COLS, K, input, K, weights, K, COLS, &quant, 1);
        inferframe_prefill_gemm(candidate, ROWS, COLS, K, input, K, weights, K, COLS, &quant, threads);
    }
    if (memcmp(baseline, candidate, sizeof(baseline)) != 0) {
        fprintf(stderr, "timing: candidate output differs from the frozen path\n");
        return 1;
    }
    for (i = 0; i < reps; i++) {
        double start;
        double baseline_time;
        double candidate_time;

        if (i % 2 == 0) {
            start = now_seconds();
            inferframe_prefill_gemm_baseline(baseline, ROWS, COLS, K, input, K, weights, K, COLS, &quant, 1);
            baseline_time = now_seconds() - start;
            start = now_seconds();
            inferframe_prefill_gemm(candidate, ROWS, COLS, K, input, K, weights, K, COLS, &quant, threads);
            candidate_time = now_seconds() - start;
        } else {
            start = now_seconds();
            inferframe_prefill_gemm(candidate, ROWS, COLS, K, input, K, weights, K, COLS, &quant, threads);
            candidate_time = now_seconds() - start;
            start = now_seconds();
            inferframe_prefill_gemm_baseline(baseline, ROWS, COLS, K, input, K, weights, K, COLS, &quant, 1);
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
    return 0;
}
