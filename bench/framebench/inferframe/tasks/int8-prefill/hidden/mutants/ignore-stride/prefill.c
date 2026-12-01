#include "prefill.h"

#include <math.h>

/* Mutant: assumes tightly packed rows even when the caller passes strides. */

void inferframe_prefill_gemm(int8_t *output, size_t rows, size_t cols, size_t k, const int8_t *input,
                             size_t input_stride, const int8_t *weights, size_t weight_stride,
                             size_t output_stride, const inferframe_prefill_quant *quant, unsigned threads)
{
    size_t row;

    (void)threads;
    (void)input_stride;
    (void)weight_stride;
    (void)output_stride;
    for (row = 0; row < rows; row++) {
        const int8_t *x = input + row * k;
        size_t col;

        for (col = 0; col < cols; col++) {
            const int8_t *w = weights + col * k;
            int32_t dot = 0;
            float value;
            float rounded;
            int32_t quantized;
            size_t i;

            for (i = 0; i < k; i++) {
                dot += ((int32_t)x[i] - quant->input_zero) * ((int32_t)w[i] - quant->weight_zero);
            }
            value = (float)dot * quant->scale + (float)quant->output_zero;
            rounded = value >= 0.0f ? floorf(value + 0.5f) : -floorf(-value + 0.5f);
            quantized = (int32_t)rounded;
            if (quantized > 127) {
                quantized = 127;
            }
            if (quantized < -128) {
                quantized = -128;
            }
            output[row * cols + col] = (int8_t)quantized;
        }
    }
}
