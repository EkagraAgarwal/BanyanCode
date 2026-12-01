#ifndef INFERFRAME_MOE_H
#define INFERFRAME_MOE_H

#include <stddef.h>
#include <stdint.h>

#define INFERFRAME_MOE_MAX_EXPERTS 8
#define INFERFRAME_MOE_MAX_TOP_K 8
#define INFERFRAME_MOE_MAX_TOKENS 256
#define INFERFRAME_MOE_MAX_DIM 256
#define INFERFRAME_MOE_MAX_PAIRS (INFERFRAME_MOE_MAX_TOKENS * INFERFRAME_MOE_MAX_TOP_K)

/*
 * A selected expert turns a group of token rows into output rows. `token_ids`
 * holds the original token number of each row in `input`, in the order they
 * were presented to the expert. `output` must be filled for every row.
 */
typedef void (*inferframe_moe_expert_fn)(void *context, size_t expert, const float *input, float *output,
                                         const size_t *token_ids, size_t count, size_t dim);

/*
 * Route every token to its top_k experts. `scores` is [tokens][experts].
 * `indices` and `weights` are both [tokens][top_k]; a pick's weight is the
 * softmax of the selected scores after subtracting their maximum. Equal
 * scores prefer the lower expert index and picks are ordered by descending
 * score, so an all-equal row selects experts 0, 1, ... in that order.
 */
void inferframe_moe_route(const float *scores, size_t tokens, size_t experts, size_t top_k, int32_t *indices,
                          float *weights);

/*
 * Add the weighted expert outputs to `output` ([tokens][dim]). The caller
 * zero-initializes `output`. This path routes each token and invokes the
 * expert callback once per (token, pick), which is the straightforward
 * implementation the rest of the runtime started from.
 */
void inferframe_moe_dispatch(float *output, const float *input, const float *scores, void *context,
                             inferframe_moe_expert_fn expert_fn, size_t tokens, size_t dim, size_t experts,
                             size_t top_k);

/*
 * Dense expert path. `input` is [tokens][dim]; `scores` is [tokens][experts];
 * `gate` and `up` are [experts][ff][dim] and `down` is [experts][dim][ff].
 * `output` is accumulated with the normalized top-k weighted expert results.
 * Each expert applies a dot, a SwiGLU activation and a dot, in float. This is
 * the path used for dense expert weights and for comparing kernel layouts.
 */
void inferframe_moe_forward(float *output, const float *input, const float *scores, const float *gate,
                            const float *up, const float *down, size_t tokens, size_t dim, size_t ff,
                            size_t experts, size_t top_k);

#endif
