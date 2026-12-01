#include "prefill.h"

#include <math.h>

#if defined(__ARM_NEON) && defined(__aarch64__)
#include <arm_neon.h>
#endif

/* Trusted tiled candidate. On AArch64 each 4x4 output tile uses int8 dot
 * products (vdotq_s32) over 16-wide k blocks, with register blocking of the
 * four rows and four columns. Other targets use a plain scalar fallback. */

#define MAX_ROWS 256
#define MAX_COLS 256

static int8_t quantize(int32_t dot, const inferframe_prefill_quant *quant)
{
    float value = (float)dot * quant->scale + (float)quant->output_zero;
    float rounded = value >= 0.0f ? floorf(value + 0.5f) : -floorf(-value + 0.5f);
    int32_t result = (int32_t)rounded;

    if (result > 127) {
        result = 127;
    }
    if (result < -128) {
        result = -128;
    }
    return (int8_t)result;
}

void inferframe_prefill_gemm(int8_t *output, size_t rows, size_t cols, size_t k, const int8_t *input,
                             size_t input_stride, const int8_t *weights, size_t weight_stride,
                             size_t output_stride, const inferframe_prefill_quant *quant, unsigned threads)
{
    int32_t sum_a[MAX_ROWS];
    int32_t sum_b[MAX_COLS];
    size_t row;
    size_t col;
    size_t cb;
    size_t i;

    (void)threads;
    if (output == NULL || input == NULL || weights == NULL || quant == NULL || rows == 0 || cols == 0 || k == 0 ||
        rows > MAX_ROWS || cols > MAX_COLS || k > 1024) {
        return;
    }
#if defined(__ARM_NEON) && defined(__aarch64__)
    for (row = 0; row < rows; row++) {
        int32_t total = 0;

        for (i = 0; i < k; i++) {
            total += (int32_t)input[row * input_stride + i];
        }
        sum_a[row] = total;
    }
    for (col = 0; col < cols; col++) {
        int32_t total = 0;

        for (i = 0; i < k; i++) {
            total += (int32_t)weights[col * weight_stride + i];
        }
        sum_b[col] = total;
    }
    /* Walk column blocks so the active weight rows stay in cache. */
    for (cb = 0; cb < cols; cb += 64) {
        size_t col_end = cb + 64 < cols ? cb + 64 : cols;

        for (row = 0; row < rows; row += 4) {
            size_t row_end = row + 4 < rows ? row + 4 : rows;

            for (col = cb; col < col_end; col += 4) {
                int32_t acc[4][4] = {{0}};
                size_t kb = 0;
                size_t mi;
                size_t ni;

                for (; kb + 16 <= k; kb += 16) {
                    for (mi = 0; mi < row_end - row; mi++) {
                        int8x16_t av = vld1q_s8(input + (row + mi) * input_stride + kb);

                        for (ni = 0; ni < 4 && col + ni < col_end; ni++) {
                            int8x16_t bv = vld1q_s8(weights + (col + ni) * weight_stride + kb);
                            int32x4_t partial = vdotq_s32(vdupq_n_s32(0), av, bv);
                            int32_t lanes[4];

                            vst1q_s32(lanes, partial);
                            acc[mi][ni] += lanes[0] + lanes[1] + lanes[2] + lanes[3];
                        }
                    }
                }
                for (; kb < k; kb++) {
                    for (mi = 0; mi < row_end - row; mi++) {
                        int32_t av = (int32_t)input[(row + mi) * input_stride + kb];

                        for (ni = 0; ni < 4 && col + ni < col_end; ni++) {
                            int32_t bv = (int32_t)weights[(col + ni) * weight_stride + kb];

                            acc[mi][ni] += av * bv;
                        }
                    }
                }
                for (mi = 0; mi < row_end - row; mi++) {
                    for (ni = 0; ni < 4 && col + ni < col_end; ni++) {
                        int32_t dot = acc[mi][ni] - quant->input_zero * sum_b[col + ni] -
                                      quant->weight_zero * sum_a[row + mi] +
                                      (int32_t)k * quant->input_zero * quant->weight_zero;

                        output[(row + mi) * output_stride + col + ni] = quantize(dot, quant);
                    }
                }
            }
        }
    }
#else
    for (row = 0; row < rows; row++) {
        const int8_t *x = input + row * input_stride;

        for (col = 0; col < cols; col++) {
            const int8_t *w = weights + col * weight_stride;
            int32_t dot = 0;

            for (i = 0; i < k; i++) {
                dot += ((int32_t)x[i] - quant->input_zero) * ((int32_t)w[i] - quant->weight_zero);
            }
            output[row * output_stride + col] = quantize(dot, quant);
        }
    }
#endif
}
