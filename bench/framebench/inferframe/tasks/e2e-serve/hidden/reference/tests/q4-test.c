#include "q4.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

void inferframe_q4_gemv_frozen(float *output, const inferframe_q4_block *weights, size_t row_stride,
                               const int8_t *input, const float *input_scales, size_t rows, size_t k,
                               unsigned threads);

extern unsigned long inferframe_test_allocations;
void inferframe_test_reset_allocations(void);

static uint32_t random_state = 0x0badf00du;

static float next_value(void)
{
    random_state = random_state * 1103515245u + 12345u;
    return (float)((random_state >> 9) & 0xffffu) / 32768.0f - 1.0f;
}

static int check_shape(size_t rows, size_t columns, size_t stride, unsigned threads)
{
    inferframe_q4_block *weights = calloc(rows * stride, sizeof(*weights));
    float *row = malloc(columns * sizeof(*row));
    float *input = malloc(columns * sizeof(*input));
    int8_t *quantized = malloc(columns * sizeof(*quantized));
    float *scales = malloc((columns / 32) * sizeof(*scales));
    float *expected = malloc(rows * sizeof(*expected));
    float *actual = malloc(rows * sizeof(*actual));
    size_t r;
    size_t i;
    int result = 0;

    if (weights == NULL || row == NULL || input == NULL || quantized == NULL || scales == NULL || expected == NULL ||
        actual == NULL) {
        fprintf(stderr, "q4-test: out of memory\n");
        return 1;
    }
    for (r = 0; r < rows; r++) {
        for (i = 0; i < columns; i++) {
            row[i] = next_value() * (1.0f + (float)(r % 5));
        }
        inferframe_q4_quantize_weights(weights + r * stride, row, columns);
    }
    for (i = 0; i < columns; i++) {
        input[i] = next_value() * 3.0f;
    }
    inferframe_q4_quantize_input(quantized, scales, input, columns);

    inferframe_q4_gemv_frozen(expected, weights, stride, quantized, scales, rows, columns, 1);
    for (i = 1; i <= threads; i++) {
        memset(actual, 0, rows * sizeof(*actual));
        inferframe_q4_gemv(actual, weights, stride, quantized, scales, rows, columns, (unsigned)i);
        if (memcmp(expected, actual, rows * sizeof(*expected)) != 0) {
            fprintf(stderr, "q4-test: mismatch rows=%zu columns=%zu stride=%zu threads=%zu\n", rows, columns, stride,
                    i);
            result = 1;
            break;
        }
    }
    free(weights);
    free(row);
    free(input);
    free(quantized);
    free(scales);
    free(expected);
    free(actual);
    return result;
}

int main(void)
{
    static const size_t rows[] = {1, 3, 17, 64};
    static const size_t columns[] = {32, 96, 160, 512, 1024};
    inferframe_q4_block blocks[32 * 2];
    int8_t quantized[64];
    float scales[2];
    float input[64];
    float output[4];
    size_t i;
    size_t j;

    for (i = 0; i < sizeof(rows) / sizeof(rows[0]); i++) {
        for (j = 0; j < sizeof(columns) / sizeof(columns[0]); j++) {
            size_t base = columns[j] / 32;
            if (check_shape(rows[i], columns[j], base, 4) != 0) {
                return 1;
            }
            if (check_shape(rows[i], columns[j], base + 2, 3) != 0) {
                return 1;
            }
        }
    }

    for (i = 0; i < 64; i++) {
        input[i] = next_value();
    }
    inferframe_q4_quantize_input(quantized, scales, input, 64);
    memset(blocks, 0, sizeof(blocks));
    inferframe_q4_gemv(output, blocks, 2, quantized, scales, 4, 64, 4);
    inferframe_test_reset_allocations();
    inferframe_q4_gemv(output, blocks, 2, quantized, scales, 4, 64, 4);
    if (inferframe_test_allocations != 0) {
        fprintf(stderr, "q4-test: %lu allocations during a warmed-up call\n", inferframe_test_allocations);
        return 1;
    }

    printf("q4 tests passed\n");
    return 0;
}
