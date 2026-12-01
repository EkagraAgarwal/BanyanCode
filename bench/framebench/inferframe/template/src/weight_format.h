#ifndef INFERFRAME_WEIGHT_FORMAT_H
#define INFERFRAME_WEIGHT_FORMAT_H

#include "inferframe.h"
#include "q4.h"

/*
 * build/model.bin field order. Bump the version and update both the generator
 * and the loader together; the visible tests load every generated file.
 *
 *   magic (uint32), version (uint32)
 *   config (9 x int32, in inferframe_config order)
 *   token embedding (vocab * d_model f32)
 *   output projection (vocab rows, d_model columns, q4 blocks)
 *   per layer:
 *     attention RMSNorm (d_model f32)
 *     wq (d_model x d_model q4), wk/wv (kv_dim x d_model q4),
 *     wo (d_model x d_model q4)
 *     MLP RMSNorm (d_model f32)
 *     gate,up (d_ff x d_model q4), down (d_model x d_ff q4)
 *     when the layer is an MoE layer:
 *       router norm (d_model f32), router (n_experts x d_model f32),
 *       per expert: gate,up (d_ff x d_model q4), down (d_model x d_ff q4)
 *   final RMSNorm (d_model f32)
 */
#define INFERFRAME_WEIGHT_MAGIC 0x49465732u
#define INFERFRAME_WEIGHT_VERSION 1u

#define INFERFRAME_VOCAB 2048
#define INFERFRAME_D_MODEL 256
#define INFERFRAME_N_LAYERS 6
#define INFERFRAME_N_HEADS 8
#define INFERFRAME_N_KV_HEADS 4
#define INFERFRAME_D_FF 704
#define INFERFRAME_N_EXPERTS 4
#define INFERFRAME_TOP_K 2
#define INFERFRAME_MOE_LAYERS 2
#define INFERFRAME_ROPE_THETA 10000.0f
#define INFERFRAME_RMS_EPS 1e-5f

#define INFERFRAME_DEFAULT_CONFIG                                                                                   \
    {                                                                                                               \
        INFERFRAME_VOCAB, INFERFRAME_D_MODEL, INFERFRAME_N_LAYERS, INFERFRAME_N_HEADS, INFERFRAME_N_KV_HEADS,        \
            INFERFRAME_D_FF, INFERFRAME_N_EXPERTS, INFERFRAME_TOP_K, INFERFRAME_MOE_LAYERS                          \
    }

static inline size_t inferframe_blocks(size_t columns)
{
    return columns / 32u;
}

static inline size_t inferframe_q4_bytes(size_t rows, size_t columns)
{
    return rows * inferframe_blocks(columns) * sizeof(inferframe_q4_block);
}

#endif
