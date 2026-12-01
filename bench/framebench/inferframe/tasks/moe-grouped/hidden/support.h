#ifndef INFERFRAME_MOE_SUPPORT_H
#define INFERFRAME_MOE_SUPPORT_H

#include "moe.h"

#include <stddef.h>
#include <stdint.h>

#define MOE_SUPPORT_MAX_FF 256

enum {
    MOE_CASE_RANDOM = 0,
    MOE_CASE_TIES = 1,
    MOE_CASE_FORCE = 2,
    MOE_CASE_SKEW = 3,
    MOE_CASE_PAIR_TIE = 4
};

typedef struct {
    const float *input;
    const float *gate;
    const float *up;
    const float *down;
    size_t tokens;
    size_t dim;
    size_t ff;
    size_t experts;
    size_t calls[INFERFRAME_MOE_MAX_EXPERTS];
    size_t token_counts[INFERFRAME_MOE_MAX_EXPERTS];
    int order_ok;
} moe_support;

void moe_support_init(moe_support *ctx, const float *input, const float *gate, const float *up, const float *down,
                      size_t tokens, size_t dim, size_t ff, size_t experts);

/* Trusted expert: gate/up projections, SwiGLU, down projection, plus call log. */
void moe_support_expert(void *context, size_t expert, const float *input, float *output, const size_t *token_ids,
                        size_t count, size_t dim);

/* Deterministic case data: inputs, router scores and expert matrices. */
void moe_support_make_case(uint32_t seed, size_t tokens, size_t dim, size_t ff, size_t experts, int mode,
                           float *input, float *scores, float *gate, float *up, float *down);

#endif
