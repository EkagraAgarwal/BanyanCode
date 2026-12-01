#ifndef INFERFRAME_Q4_H
#define INFERFRAME_Q4_H

#include <stddef.h>
#include <stdint.h>

/*
 * Packed projection format: 32 consecutive weights per block. Nibbles are
 * biased by 8 and stored low nibble first; the block scale is max_abs / 7.
 * Activations are quantized per block to int8 with scale max_abs / 127.
 */
typedef struct {
    uint8_t packed[16];
    float scale;
} inferframe_q4_block;

#define INFERFRAME_Q4_BLOCK 32
#define INFERFRAME_Q4_MAX_THREADS 8

/* Quantize helpers used by model loading and the visible tests. */
void inferframe_q4_quantize_weights(inferframe_q4_block *out, const float *weights, size_t k);
void inferframe_q4_quantize_input(int8_t *out, float *scales, const float *input, size_t k);

/*
 * output[row] = sum over blocks of (int32 dot of 32 signed weights and 32 int8
 * activations) * weight_scale * input_scale. Blocks are accumulated in order
 * as float, so a faithful implementation is bit-identical to the scalar path.
 * row_stride is the number of blocks between rows and may exceed k / 32.
 * `threads` is 1..INFERFRAME_Q4_MAX_THREADS. The function performs no heap
 * allocation after its first call (thread-pool warm-up).
 */
void inferframe_q4_gemv(float *output, const inferframe_q4_block *weights, size_t row_stride,
                        const int8_t *input, const float *input_scales, size_t rows, size_t k,
                        unsigned threads);

#endif
