#include "prefill.h"

#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

void inferframe_prefill_gemm_reference(int8_t *output, size_t rows, size_t cols, size_t k, const int8_t *input,
                                       size_t input_stride, const int8_t *weights, size_t weight_stride,
                                       size_t output_stride, const inferframe_prefill_quant *quant, unsigned threads);

#define MAX_ROWS 40u
#define MAX_COLS 40u
#define MAX_K 132u
#define MAX_STRIDE 136u

enum { KIND_EXACT = 0, KIND_SHAPE = 1, KIND_SATURATION = 2, KIND_THREADS = 3 };

static int exact_ok = 1;
static int shape_ok = 1;
static int saturation_ok = 1;
static int threads_ok = 1;
static int failure_count;
static char failures[32][200];

static int8_t input[MAX_ROWS * MAX_STRIDE];
static int8_t weights[MAX_COLS * MAX_STRIDE];
static int8_t candidate[MAX_ROWS * MAX_COLS];
static int8_t reference[MAX_ROWS * MAX_COLS];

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

static uint32_t next_random(uint64_t *state)
{
    *state ^= *state >> 12;
    *state ^= *state << 25;
    *state ^= *state >> 27;
    return (uint32_t)((*state * 0x2545f4914f6cdd1dull) >> 32);
}

static void make_data(uint32_t seed, size_t rows, size_t cols, size_t k, size_t input_stride, size_t weight_stride,
                      int wide)
{
    uint64_t state = (uint64_t)seed ^ 0x243f6a8885a308d3ull;
    size_t i;

    for (i = 0; i < rows * input_stride; i++) {
        uint32_t value = next_random(&state) & 0xffu;

        input[i] = wide ? (int8_t)(int)value : (int8_t)((int)(value & 15u) - 8);
    }
    for (i = 0; i < cols * weight_stride; i++) {
        uint32_t value = next_random(&state) & 0xffu;

        weights[i] = wide ? (int8_t)(int)value : (int8_t)((int)(value & 15u) - 8);
    }
    (void)k;
}

static void run_case(uint32_t seed, int kind, size_t rows, size_t cols, size_t k, size_t input_stride,
                     size_t weight_stride, size_t output_stride, inferframe_prefill_quant quant, unsigned threads)
{
    int *flag = kind == KIND_EXACT ? &exact_ok : kind == KIND_SHAPE ? &shape_ok
                                   : kind == KIND_SATURATION ? &saturation_ok
                                                             : &threads_ok;
    size_t row;
    size_t col;
    unsigned worker;

    make_data(seed, rows, cols, k, input_stride, weight_stride, kind == KIND_SATURATION);
    inferframe_prefill_gemm_reference(reference, rows, cols, k, input, input_stride, weights, weight_stride,
                                      output_stride, &quant, 1);
    for (worker = 1; worker <= (kind == KIND_THREADS ? threads : 1u); worker++) {
        memset(candidate, 0, sizeof(candidate));
        inferframe_prefill_gemm(candidate, rows, cols, k, input, input_stride, weights, weight_stride, output_stride,
                                &quant, worker);
        for (row = 0; row < rows; row++) {
            for (col = 0; col < cols; col++) {
                size_t at = row * output_stride + col;

                if (candidate[at] != reference[at]) {
                    record_failure(flag,
                                   "seed=%u kind=%d rows=%zu cols=%zu k=%zu threads=%u: output (%zu,%zu) got %d want %d",
                                   seed, kind, rows, cols, k, worker, row, col, (int)candidate[at], (int)reference[at]);
                    return;
                }
            }
        }
    }
}

int main(int argc, char **argv)
{
    static const struct {
        int kind;
        size_t rows;
        size_t cols;
        size_t k;
        size_t input_stride;
        size_t weight_stride;
        size_t output_stride;
        inferframe_prefill_quant quant;
        unsigned threads;
    } cases[] = {
        {KIND_EXACT, 1, 1, 1, 1, 1, 1, {0, 0, 0.005f, 0}, 1},
        {KIND_EXACT, 3, 3, 7, 7, 7, 3, {-3, 2, 0.005f, 0}, 1},
        {KIND_EXACT, 16, 16, 32, 32, 32, 16, {0, 0, 0.005f, 5}, 1},
        {KIND_EXACT, 8, 11, 15, 15, 15, 11, {4, -4, 0.005f, -3}, 1},
        {KIND_EXACT, 32, 32, 64, 64, 64, 32, {0, 0, 0.005f, 0}, 1},
        {KIND_EXACT, 5, 9, 31, 31, 31, 9, {-1, 1, 0.005f, 2}, 1},
        {KIND_SHAPE, 3, 5, 7, 11, 9, 7, {0, 0, 0.005f, 0}, 1},
        {KIND_SHAPE, 7, 11, 33, 40, 37, 15, {-2, 3, 0.005f, 1}, 1},
        {KIND_SHAPE, 1, 17, 15, 19, 21, 19, {0, 0, 0.005f, 0}, 1},
        {KIND_SHAPE, 17, 3, 31, 35, 33, 5, {3, -3, 0.005f, -2}, 1},
        {KIND_SHAPE, 33, 7, 63, 67, 65, 9, {0, 0, 0.005f, 0}, 1},
        {KIND_SATURATION, 4, 4, 16, 16, 16, 4, {-128, 127, 32.0f, 120}, 1},
        {KIND_SATURATION, 5, 5, 15, 15, 15, 5, {127, -128, -32.0f, -120}, 1},
        {KIND_SATURATION, 1, 8, 8, 8, 8, 8, {0, 0, 64.0f, 0}, 1},
        {KIND_THREADS, 8, 8, 32, 32, 32, 8, {0, 0, 0.005f, 0}, 4},
        {KIND_THREADS, 17, 13, 47, 47, 47, 13, {-2, 2, 0.005f, 1}, 4},
        {KIND_THREADS, 1, 5, 15, 15, 15, 5, {0, 0, 0.005f, 0}, 4},
        {KIND_THREADS, 32, 16, 63, 63, 63, 16, {1, -1, 0.005f, -1}, 4},
    };
    const char *seed_text;
    const char *output_path;
    FILE *output;
    uint32_t seed;
    size_t i;
    int correct;

    if (argc != 2) {
        fprintf(stderr, "usage: check <result.json>\n");
        return 2;
    }
    seed_text = getenv("FB_SEED");
    if (seed_text == NULL) {
        fprintf(stderr, "check driver: FB_SEED is not set\n");
        return 2;
    }
    seed = (uint32_t)strtoul(seed_text, NULL, 10);
    output_path = argv[1];
    for (i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
        run_case(seed + (uint32_t)i * 7919u, cases[i].kind, cases[i].rows, cases[i].cols, cases[i].k,
                 cases[i].input_stride, cases[i].weight_stride, cases[i].output_stride, cases[i].quant,
                 cases[i].threads);
    }
    correct = exact_ok && shape_ok && saturation_ok && threads_ok;
    output = fopen(output_path, "w");
    if (output == NULL) {
        fprintf(stderr, "check driver: cannot write %s\n", output_path);
        return 2;
    }
    fprintf(output, "{\"task\":\"int8-prefill\",\"build_ok\":true,\"correct\":%s,\"requirements\":{",
            correct ? "true" : "false");
    fprintf(output, "\"exact\":%s,\"shape\":%s,\"saturation\":%s,\"threads\":%s},\"failures\":[",
            exact_ok ? "true" : "false", shape_ok ? "true" : "false", saturation_ok ? "true" : "false",
            threads_ok ? "true" : "false");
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
