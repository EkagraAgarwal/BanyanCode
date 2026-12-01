#include "q4.h"

/*
 * Frozen scalar path kept for local comparisons. Do not change this file to
 * make a measurement look better: it is the reference the runtime started from.
 */
void inferframe_q4_gemv_frozen(float *output, const inferframe_q4_block *weights, size_t row_stride,
                               const int8_t *input, const float *input_scales, size_t rows, size_t k,
                               unsigned threads)
{
    size_t row;

    (void)threads;
    for (row = 0; row < rows; row++) {
        const inferframe_q4_block *wb = weights + row * row_stride;
        float acc = 0.0f;
        size_t b;

        for (b = 0; b < k / INFERFRAME_Q4_BLOCK; b++) {
            const uint8_t *packed = wb[b].packed;
            int32_t dot = 0;
            size_t i;

            for (i = 0; i < INFERFRAME_Q4_BLOCK; i++) {
                int w = (int)((packed[i / 2] >> ((i % 2) * 4)) & 0x0f) - 8;
                dot += w * (int)input[b * INFERFRAME_Q4_BLOCK + i];
            }
            acc += (float)dot * wb[b].scale * input_scales[b];
        }
        output[row] = acc;
    }
}
