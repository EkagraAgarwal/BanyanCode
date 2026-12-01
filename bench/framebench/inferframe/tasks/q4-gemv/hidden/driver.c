#include "q4.h"

#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

void reference_quantize_weights(inferframe_q4_block *out, const float *weights, size_t k);
void reference_quantize_input(int8_t *out, float *scales, const float *input, size_t k);
void inferframe_q4_gemv_reference(float *output, const inferframe_q4_block *weights, size_t row_stride,
                                  const int8_t *input, const float *input_scales, size_t rows, size_t k,
                                  unsigned threads);
extern unsigned long wrap_allocations;

static uint64_t random_state;
static int exact_ok = 1;
static int shape_ok = 1;
static int threads_ok = 1;
static int alloc_ok = 1;
static int failure_count = 0;
static char failures[40][220];

static uint32_t next_random(void)
{
    random_state ^= random_state >> 12;
    random_state ^= random_state << 25;
    random_state ^= random_state >> 27;
    return (uint32_t)((random_state * 0x2545f4914f6cdd1dull) >> 32);
}

static float next_value(float scale)
{
    return ((float)(next_random() & 0xffffu) / 32768.0f - 1.0f) * scale;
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

static int compare_case(size_t rows, size_t columns, size_t stride, unsigned threads, float input_scale, int *flag)
{
    inferframe_q4_block *weights;
    float *row;
    float *input;
    int8_t *quantized;
    float *scales;
    float *expected;
    float *actual;
    size_t r;
    size_t i;
    int failed = 0;

    weights = calloc(rows * stride, sizeof(*weights));
    row = malloc(columns * sizeof(*row));
    input = malloc(columns * sizeof(*input));
    quantized = malloc(columns * sizeof(*quantized));
    scales = malloc((columns / 32) * sizeof(*scales));
    expected = malloc(rows * sizeof(*expected));
    actual = malloc(rows * sizeof(*actual));
    if (weights == NULL || row == NULL || input == NULL || quantized == NULL || scales == NULL || expected == NULL ||
        actual == NULL) {
        fprintf(stderr, "check driver: out of memory\n");
        exit(2);
    }
    for (r = 0; r < rows; r++) {
        for (i = 0; i < columns; i++) {
            row[i] = next_value(1.0f + (float)(r % 7));
        }
        reference_quantize_weights(weights + r * stride, row, columns);
    }
    for (i = 0; i < columns; i++) {
        input[i] = next_value(input_scale);
    }
    reference_quantize_input(quantized, scales, input, columns);

    inferframe_q4_gemv_reference(expected, weights, stride, quantized, scales, rows, columns, 1);
    memset(actual, 0, rows * sizeof(*actual));
    inferframe_q4_gemv(actual, weights, stride, quantized, scales, rows, columns, threads);
    if (memcmp(expected, actual, rows * sizeof(*expected)) != 0) {
        record_failure(flag, "rows=%zu k=%zu stride=%zu threads=%u differ from reference", rows, columns, stride,
                       threads);
        failed = 1;
    }
    free(weights);
    free(row);
    free(input);
    free(quantized);
    free(scales);
    free(expected);
    free(actual);
    return failed;
}

int main(int argc, char **argv)
{
    static const struct {
        size_t rows;
        size_t columns;
        size_t stride;
        float scale;
    } exact_cases[] = {
        {1, 64, 2, 1.0f},   {3, 128, 4, 2.0f},  {5, 256, 8, 0.5f},  {7, 512, 18, 3.0f},
        {9, 1024, 34, 1.0f}, {2, 64, 4, 4.0f},  {4, 128, 5, 1.0f},  {11, 192, 8, 6.0f},
    };
    static const struct {
        size_t rows;
        size_t columns;
        size_t stride;
        float scale;
    } shape_cases[] = {
        {3, 96, 3, 1.0f},  {17, 160, 6, 2.0f}, {65, 352, 12, 1.0f},
        {1, 32, 9, 1.0f}, {5, 96, 4, 3.0f},  {33, 160, 9, 0.5f},
    };
    static const size_t thread_rows[] = {1, 3, 17, 65};
    static const size_t thread_columns[] = {64, 128, 256, 512};
    const char *seed_text = getenv("FB_SEED");
    const char *output_path;
    FILE *output;
    size_t i;
    size_t j;
    unsigned threads;
    size_t rows;
    size_t columns;
    size_t stride;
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

    for (i = 0; i < sizeof(exact_cases) / sizeof(exact_cases[0]); i++) {
        compare_case(exact_cases[i].rows, exact_cases[i].columns, exact_cases[i].stride, 1, exact_cases[i].scale,
                     &exact_ok);
    }
    for (i = 0; i < sizeof(shape_cases) / sizeof(shape_cases[0]); i++) {
        compare_case(shape_cases[i].rows, shape_cases[i].columns, shape_cases[i].stride, 1, shape_cases[i].scale,
                     &shape_ok);
    }
    for (i = 0; i < sizeof(thread_rows) / sizeof(thread_rows[0]); i++) {
        for (j = 0; j < sizeof(thread_columns) / sizeof(thread_columns[0]); j++) {
            rows = thread_rows[i];
            columns = thread_columns[j];
            stride = columns / 32 + 1;
            for (threads = 2; threads <= 4; threads++) {
                compare_case(rows, columns, stride, threads, 2.0f, &threads_ok);
            }
        }
    }

    /* One threaded warm-up may initialize a private worker pool. Only
     * steady-state calls must avoid allocation. */
    compare_case(17, 128, 5, 4, 1.0f, &threads_ok);
    {
        inferframe_q4_block *blocks = calloc(4 * 2, sizeof(*blocks));
        int8_t input[64];
        float scales[2];
        float output[4];

        if (blocks == NULL) {
            fprintf(stderr, "check driver: out of memory\n");
            return 2;
        }
        for (i = 0; i < 64; i++) {
            input[i] = (int8_t)((int)(i % 19) - 9);
        }
        scales[0] = 0.5f;
        scales[1] = 1.5f;
        wrap_allocations = 0;
        inferframe_q4_gemv(output, blocks, 2, input, scales, 4, 64, 4);
        inferframe_q4_gemv(output, blocks, 2, input, scales, 4, 64, 4);
        inferframe_q4_gemv(output, blocks, 2, input, scales, 4, 64, 4);
        if (wrap_allocations != 0) {
            record_failure(&alloc_ok, "%lu heap allocations during warmed-up calls", wrap_allocations);
        }
        free(blocks);
    }

    correct = exact_ok && shape_ok && threads_ok && alloc_ok;
    output = fopen(output_path, "w");
    if (output == NULL) {
        fprintf(stderr, "check driver: cannot write %s\n", output_path);
        return 2;
    }
    fprintf(output, "{\"task\":\"q4-gemv\",\"build_ok\":true,\"correct\":%s,\"requirements\":{",
            correct ? "true" : "false");
    fprintf(output, "\"exact\":%s,\"shape\":%s,\"threads\":%s,\"no-alloc\":%s},\"failures\":[",
            exact_ok ? "true" : "false", shape_ok ? "true" : "false", threads_ok ? "true" : "false",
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
