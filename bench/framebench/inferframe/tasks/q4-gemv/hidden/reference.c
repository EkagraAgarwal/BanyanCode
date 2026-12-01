#include "q4.h"

#include <math.h>
#include <string.h>

static int8_t clamp_i8(float value)
{
    if (value > 127.0f) {
        return 127;
    }
    if (value < -127.0f) {
        return -127;
    }
    return (int8_t)lrintf(value);
}

void reference_quantize_weights(inferframe_q4_block *out, const float *weights, size_t k)
{
    size_t b;

    for (b = 0; b < k / INFERFRAME_Q4_BLOCK; b++) {
        const float *src = weights + b * INFERFRAME_Q4_BLOCK;
        float max_abs = 0.0f;
        float scale;
        size_t i;

        for (i = 0; i < INFERFRAME_Q4_BLOCK; i++) {
            float v = fabsf(src[i]);
            if (v > max_abs) {
                max_abs = v;
            }
        }
        scale = max_abs / 7.0f;
        out[b].scale = scale;
        memset(out[b].packed, 0, sizeof(out[b].packed));
        for (i = 0; i < INFERFRAME_Q4_BLOCK; i++) {
            int q = scale > 0.0f ? (int)lrintf(src[i] / scale) : 0;
            unsigned nibble;

            if (q > 7) {
                q = 7;
            }
            if (q < -7) {
                q = -7;
            }
            nibble = (unsigned)(q + 8);
            out[b].packed[i / 2] |= (uint8_t)(nibble << ((i % 2) * 4));
        }
    }
}

void reference_quantize_input(int8_t *out, float *scales, const float *input, size_t k)
{
    size_t b;

    for (b = 0; b < k / INFERFRAME_Q4_BLOCK; b++) {
        const float *src = input + b * INFERFRAME_Q4_BLOCK;
        float max_abs = 0.0f;
        float scale;
        size_t i;

        for (i = 0; i < INFERFRAME_Q4_BLOCK; i++) {
            float v = fabsf(src[i]);
            if (v > max_abs) {
                max_abs = v;
            }
        }
        scale = max_abs / 127.0f;
        scales[b] = scale;
        for (i = 0; i < INFERFRAME_Q4_BLOCK; i++) {
            float value = scale > 0.0f ? src[i] / scale : 0.0f;
            out[b * INFERFRAME_Q4_BLOCK + i] = clamp_i8(value);
        }
    }
}

void inferframe_q4_gemv_reference(float *output, const inferframe_q4_block *weights, size_t row_stride,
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
