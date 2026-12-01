#include "prefill.h"

#include <math.h>

#define MAX_COLS 256

/* Independent scalar reference: k-outer accumulation into column dots. */
void inferframe_prefill_gemm_reference(int8_t *output, size_t rows, size_t cols, size_t k, const int8_t *input,
                                       size_t input_stride, const int8_t *weights, size_t weight_stride,
                                       size_t output_stride, const inferframe_prefill_quant *quant, unsigned threads)
{
    int32_t dots[MAX_COLS];
    size_t row;

    (void)threads;
    for (row = 0; row < rows; row++) {
        const int8_t *x = input + row * input_stride;
        size_t col;
        size_t i;

        for (col = 0; col < cols; col++) {
            dots[col] = 0;
        }
        for (i = 0; i < k; i++) {
            int32_t av = (int32_t)x[i] - quant->input_zero;

            for (col = 0; col < cols; col++) {
                const int8_t *w = weights + col * weight_stride;

                dots[col] += av * ((int32_t)w[i] - quant->weight_zero);
            }
        }
        for (col = 0; col < cols; col++) {
            float value = (float)dots[col] * quant->scale + (float)quant->output_zero;
            float rounded = value >= 0.0f ? floorf(value + 0.5f) : -floorf(-value + 0.5f);
            int32_t quantized = (int32_t)rounded;

            if (quantized > 127) {
                quantized = 127;
            }
            if (quantized < -128) {
                quantized = -128;
            }
            output[row * output_stride + col] = (int8_t)quantized;
        }
    }
}
