#include "prefill.h"

#include <stdio.h>
#include <string.h>

static int check(const char *name, const int8_t *input, const int8_t *weights, size_t rows, size_t cols, size_t k,
                 size_t input_stride, size_t weight_stride, size_t output_stride, inferframe_prefill_quant quant,
                 const int8_t *expected)
{
    int8_t output[32];

    memset(output, 0, sizeof(output));
    inferframe_prefill_gemm(output, rows, cols, k, input, input_stride, weights, weight_stride, output_stride, &quant,
                            1);
    if (memcmp(output, expected, rows * output_stride) != 0) {
        size_t i;

        fprintf(stderr, "prefill-test: %s failed:", name);
        for (i = 0; i < rows * output_stride; i++) {
            fprintf(stderr, " %d", (int)output[i]);
        }
        fprintf(stderr, "\n");
        return 1;
    }
    return 0;
}

int main(void)
{
    const int8_t a[] = {2, -3};
    const int8_t b[] = {4, 5};
    const int8_t expected_dot[] = {-7};
    const int8_t half[] = {5};
    const int8_t one[] = {1};
    const int8_t expected_up[] = {3};
    const int8_t negative[] = {-5};
    const int8_t expected_down[] = {-3};
    const int8_t big[] = {127};
    const int8_t expected_max[] = {127};
    const int8_t expected_min[] = {-128};
    const int8_t padded_a[] = {1, 2, 9, 3, 4, 9};
    const int8_t padded_b[] = {5, 6, 9, 7, 8, 9};
    const int8_t expected_padded[] = {17, 23, 0, 39, 53, 0};
    inferframe_prefill_quant quant = {0, 0, 1.0f, 0};
    int8_t threaded[8];
    int8_t single[8];
    size_t i;

    if (check("int32 dot", a, b, 1, 1, 2, 2, 2, 1, quant, expected_dot) != 0) {
        return 1;
    }
    quant.scale = 0.5f;
    if (check("round positive half up", half, one, 1, 1, 1, 1, 1, 1, quant, expected_up) != 0 ||
        check("round negative half away", negative, one, 1, 1, 1, 1, 1, 1, quant, expected_down) != 0) {
        return 1;
    }
    quant.scale = 100.0f;
    if (check("saturate high", big, big, 1, 1, 1, 1, 1, 1, quant, expected_max) != 0) {
        return 1;
    }
    {
        const int8_t negbig[] = {-127};

        if (check("saturate low", negbig, big, 1, 1, 1, 1, 1, 1, quant, expected_min) != 0) {
            return 1;
        }
    }
    quant.scale = 1.0f;
    if (check("padded strides", padded_a, padded_b, 2, 2, 2, 3, 3, 3, quant, expected_padded) != 0) {
        return 1;
    }
    for (i = 0; i < 8; i++) {
        single[i] = 0;
        threaded[i] = 0;
    }
    inferframe_prefill_gemm(single, 2, 2, 2, padded_a, 3, padded_b, 3, 2, &quant, 1);
    inferframe_prefill_gemm(threaded, 2, 2, 2, padded_a, 3, padded_b, 3, 2, &quant, 4);
    if (memcmp(single, threaded, sizeof(single)) != 0) {
        fprintf(stderr, "prefill-test: threaded output differs\n");
        return 1;
    }
    printf("prefill tests passed\n");
    return 0;
}
