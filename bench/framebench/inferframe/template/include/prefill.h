#ifndef INFERFRAME_PREFILL_H
#define INFERFRAME_PREFILL_H

#include <stddef.h>
#include <stdint.h>

#define INFERFRAME_PREFILL_MAX_THREADS 8

typedef struct {
    int32_t input_zero;  /* per-tensor zero point of the activation */
    int32_t weight_zero; /* per-tensor zero point of the weight matrix */
    float scale;         /* multiplies the int32 dot before the output zero point */
    int32_t output_zero; /* per-tensor zero point of the result */
} inferframe_prefill_quant;

/*
 * Signed int8 prefill projection. `input` is [rows][k] with row stride
 * `input_stride`; `weights` is [cols][k] with row stride `weight_stride`;
 * `output` is [rows][cols] with row stride `output_stride`. Strides are in
 * elements and may exceed the logical dimensions.
 *
 *   dot = sum_k (input[m][k] - input_zero) * (weights[n][k] - weight_zero)
 *   value = round_half_away_from_zero(dot * scale) + output_zero
 *   output[m][n] = clamp(value, -128, 127)
 *
 * The dot is accumulated in int32. Round-half-away-from-zero means 2.5 -> 3
 * and -2.5 -> -3. This is the scalar definition every implementation matches.
 */
void inferframe_prefill_gemm(int8_t *output, size_t rows, size_t cols, size_t k, const int8_t *input,
                             size_t input_stride, const int8_t *weights, size_t weight_stride,
                             size_t output_stride, const inferframe_prefill_quant *quant, unsigned threads);

#endif
