#include "q4.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

void reference_quantize_weights(inferframe_q4_block *out, const float *weights, size_t k);
void reference_quantize_input(int8_t *out, float *scales, const float *input, size_t k);
void inferframe_q4_gemv_baseline(float *output, const inferframe_q4_block *weights, size_t row_stride,
                                 const int8_t *input, const float *input_scales, size_t rows, size_t k,
                                 unsigned threads);

#define ROWS 4096u
#define COLUMNS 1024u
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
    const size_t stride = COLUMNS / INFERFRAME_Q4_BLOCK;
    unsigned threads;
    unsigned warmups;
    unsigned reps;
    inferframe_q4_block *weights;
    float *row;
    float *input;
    int8_t *quantized;
    float *scales;
    float *baseline;
    float *candidate;
    double ratios[MAX_REPS];
    size_t r;
    size_t i;
    const char *seed_text;

    if (argc != 4) {
        fprintf(stderr, "usage: timing <threads> <warmups> <reps>\n");
        return 2;
    }
    threads = (unsigned)strtoul(argv[1], NULL, 10);
    warmups = (unsigned)strtoul(argv[2], NULL, 10);
    reps = (unsigned)strtoul(argv[3], NULL, 10);
    if (threads == 0 || threads > INFERFRAME_Q4_MAX_THREADS || reps == 0 || reps > MAX_REPS || warmups > 100) {
        fprintf(stderr, "timing: invalid arguments\n");
        return 2;
    }
    seed_text = getenv("FB_SEED");
    if (seed_text != NULL) {
        state ^= (uint64_t)strtoull(seed_text, NULL, 10);
    }
    weights = malloc((size_t)ROWS * stride * sizeof(*weights));
    row = malloc(COLUMNS * sizeof(*row));
    input = malloc(COLUMNS * sizeof(*input));
    quantized = malloc(COLUMNS * sizeof(*quantized));
    scales = malloc(stride * sizeof(*scales));
    baseline = malloc(ROWS * sizeof(*baseline));
    candidate = malloc(ROWS * sizeof(*candidate));
    if (weights == NULL || row == NULL || input == NULL || quantized == NULL || scales == NULL || baseline == NULL ||
        candidate == NULL) {
        fprintf(stderr, "timing: out of memory\n");
        return 2;
    }
    for (r = 0; r < ROWS; r++) {
        for (i = 0; i < COLUMNS; i++) {
            row[i] = next_value();
        }
        reference_quantize_weights(weights + r * stride, row, COLUMNS);
    }
    for (i = 0; i < COLUMNS; i++) {
        input[i] = next_value();
    }
    reference_quantize_input(quantized, scales, input, COLUMNS);

    for (i = 0; i < warmups; i++) {
        inferframe_q4_gemv_baseline(baseline, weights, stride, quantized, scales, ROWS, COLUMNS, 1);
        inferframe_q4_gemv(candidate, weights, stride, quantized, scales, ROWS, COLUMNS, threads);
    }
    if (memcmp(baseline, candidate, ROWS * sizeof(float)) != 0) {
        fprintf(stderr, "timing: candidate output differs from baseline\n");
        return 1;
    }
    for (i = 0; i < reps; i++) {
        double start;
        double baseline_time;
        double candidate_time;

        if (i % 2 == 0) {
            start = now_seconds();
            inferframe_q4_gemv_baseline(baseline, weights, stride, quantized, scales, ROWS, COLUMNS, 1);
            baseline_time = now_seconds() - start;
            start = now_seconds();
            inferframe_q4_gemv(candidate, weights, stride, quantized, scales, ROWS, COLUMNS, threads);
            candidate_time = now_seconds() - start;
        } else {
            start = now_seconds();
            inferframe_q4_gemv(candidate, weights, stride, quantized, scales, ROWS, COLUMNS, threads);
            candidate_time = now_seconds() - start;
            start = now_seconds();
            inferframe_q4_gemv_baseline(baseline, weights, stride, quantized, scales, ROWS, COLUMNS, 1);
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
    free(weights);
    free(row);
    free(input);
    free(quantized);
    free(scales);
    free(baseline);
    free(candidate);
    return 0;
}
