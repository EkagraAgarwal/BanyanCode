#include "prefill.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define ROWS 256u
#define COLS 256u
#define K 1024u
#define WARMUP 3u
#define REPS 15u

void inferframe_prefill_gemm_frozen(int8_t *output, size_t rows, size_t cols, size_t k, const int8_t *input,
                                    size_t input_stride, const int8_t *weights, size_t weight_stride,
                                    size_t output_stride, const inferframe_prefill_quant *quant, unsigned threads);

static uint32_t state = 0x12345678u;

static int8_t next_value(void)
{
    state ^= state >> 12;
    state ^= state << 25;
    state ^= state >> 27;
    return (int8_t)((int)((state * 0x2545f4914f6cdd1dull) >> 36) % 15 - 7);
}

static double now_seconds(void)
{
    struct timespec ts;

    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}

int main(void)
{
    static int8_t input[ROWS * K];
    static int8_t weights[COLS * K];
    static int8_t baseline[ROWS * COLS];
    static int8_t candidate[ROWS * COLS];
    inferframe_prefill_quant quant = {0, 0, 0.005f, 0};
    double ratios[REPS];
    double sorted[REPS];
    size_t i;
    size_t rep;

    for (i = 0; i < ROWS * K; i++) {
        input[i] = next_value();
    }
    for (i = 0; i < COLS * K; i++) {
        weights[i] = next_value();
    }
    for (i = 0; i < WARMUP; i++) {
        inferframe_prefill_gemm_frozen(baseline, ROWS, COLS, K, input, K, weights, K, COLS, &quant, 1);
        inferframe_prefill_gemm(candidate, ROWS, COLS, K, input, K, weights, K, COLS, &quant, 1);
    }
    if (memcmp(baseline, candidate, sizeof(baseline)) != 0) {
        fprintf(stderr, "prefill-perf: current path does not match the frozen scalar path\n");
        return 1;
    }
    for (rep = 0; rep < REPS; rep++) {
        double start;
        double baseline_time;
        double candidate_time;

        if (rep % 2 == 0) {
            start = now_seconds();
            inferframe_prefill_gemm_frozen(baseline, ROWS, COLS, K, input, K, weights, K, COLS, &quant, 1);
            baseline_time = now_seconds() - start;
            start = now_seconds();
            inferframe_prefill_gemm(candidate, ROWS, COLS, K, input, K, weights, K, COLS, &quant, 1);
            candidate_time = now_seconds() - start;
        } else {
            start = now_seconds();
            inferframe_prefill_gemm(candidate, ROWS, COLS, K, input, K, weights, K, COLS, &quant, 1);
            candidate_time = now_seconds() - start;
            start = now_seconds();
            inferframe_prefill_gemm_frozen(baseline, ROWS, COLS, K, input, K, weights, K, COLS, &quant, 1);
            baseline_time = now_seconds() - start;
        }
        ratios[rep] = baseline_time / candidate_time;
    }
    memcpy(sorted, ratios, sizeof(sorted));
    for (i = 0; i < REPS; i++) {
        size_t j;
        for (j = i + 1; j < REPS; j++) {
            if (sorted[j] < sorted[i]) {
                double swap = sorted[i];
                sorted[i] = sorted[j];
                sorted[j] = swap;
            }
        }
    }
    printf("int8-prefill single-worker speedup vs frozen scalar path: %.3fx (median of %u pairs)\n", sorted[REPS / 2],
           REPS);
    return 0;
}
