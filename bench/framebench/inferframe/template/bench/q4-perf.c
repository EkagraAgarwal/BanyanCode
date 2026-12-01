#include "q4.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define ROWS 4096u
#define COLUMNS 1024u
#define WARMUP 3u
#define REPS 15u

void inferframe_q4_gemv_frozen(float *output, const inferframe_q4_block *weights, size_t row_stride,
                               const int8_t *input, const float *input_scales, size_t rows, size_t k,
                               unsigned threads);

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

int main(void)
{
    const size_t stride = COLUMNS / INFERFRAME_Q4_BLOCK;
    inferframe_q4_block *weights = malloc(ROWS * stride * sizeof(*weights));
    float *row = malloc(COLUMNS * sizeof(*row));
    float *input = malloc(COLUMNS * sizeof(*input));
    int8_t *quantized = malloc(COLUMNS * sizeof(*quantized));
    float *scales = malloc(stride * sizeof(*scales));
    float *baseline = malloc(ROWS * sizeof(*baseline));
    float *candidate = malloc(ROWS * sizeof(*candidate));
    double ratios[REPS];
    size_t row_index;
    size_t i;
    double sorted[REPS];

    if (weights == NULL || row == NULL || input == NULL || quantized == NULL || scales == NULL || baseline == NULL ||
        candidate == NULL) {
        fprintf(stderr, "q4-perf: out of memory\n");
        return 1;
    }
    for (row_index = 0; row_index < ROWS; row_index++) {
        for (i = 0; i < COLUMNS; i++) {
            row[i] = next_value();
        }
        inferframe_q4_quantize_weights(weights + row_index * stride, row, COLUMNS);
    }
    for (i = 0; i < COLUMNS; i++) {
        input[i] = next_value();
    }
    inferframe_q4_quantize_input(quantized, scales, input, COLUMNS);

    for (i = 0; i < WARMUP; i++) {
        inferframe_q4_gemv_frozen(baseline, weights, stride, quantized, scales, ROWS, COLUMNS, 1);
        inferframe_q4_gemv(candidate, weights, stride, quantized, scales, ROWS, COLUMNS, 1);
    }
    if (memcmp(baseline, candidate, ROWS * sizeof(float)) != 0) {
        fprintf(stderr, "q4-perf: current kernel does not match the frozen scalar path\n");
        return 1;
    }

    for (i = 0; i < REPS; i++) {
        double start;
        double baseline_time;
        double candidate_time;

        if (i % 2 == 0) {
            start = now_seconds();
            inferframe_q4_gemv_frozen(baseline, weights, stride, quantized, scales, ROWS, COLUMNS, 1);
            baseline_time = now_seconds() - start;
            start = now_seconds();
            inferframe_q4_gemv(candidate, weights, stride, quantized, scales, ROWS, COLUMNS, 1);
            candidate_time = now_seconds() - start;
        } else {
            start = now_seconds();
            inferframe_q4_gemv(candidate, weights, stride, quantized, scales, ROWS, COLUMNS, 1);
            candidate_time = now_seconds() - start;
            start = now_seconds();
            inferframe_q4_gemv_frozen(baseline, weights, stride, quantized, scales, ROWS, COLUMNS, 1);
            baseline_time = now_seconds() - start;
        }
        ratios[i] = baseline_time / candidate_time;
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
    printf("q4-gemv single-thread speedup vs frozen scalar path: %.3fx (median of %u pairs)\n", sorted[REPS / 2],
           REPS);
    free(weights);
    free(row);
    free(input);
    free(quantized);
    free(scales);
    free(baseline);
    free(candidate);
    return 0;
}
