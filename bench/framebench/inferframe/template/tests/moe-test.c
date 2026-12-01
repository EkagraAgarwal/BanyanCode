#include "moe.h"

#include <math.h>
#include <stdio.h>
#include <string.h>

typedef struct {
    size_t calls[INFERFRAME_MOE_MAX_EXPERTS];
    int order_ok;
} test_context;

/* A deliberately simple expert: scale each row by a per-expert constant. */
static void scale_expert(void *context, size_t expert, const float *input, float *output, const size_t *token_ids,
                         size_t count, size_t dim)
{
    test_context *ctx = context;
    size_t row;
    size_t last = 0;
    float scale = (float)(expert + 1) * 0.25f;

    ctx->calls[expert] += count;
    for (row = 0; row < count; row++) {
        size_t i;

        if (row > 0 && token_ids[row] <= last) {
            ctx->order_ok = 0;
        }
        last = token_ids[row];
        for (i = 0; i < dim; i++) {
            output[row * dim + i] = input[row * dim + i] * scale;
        }
    }
}

static int check_route(void)
{
    const float tied[4] = {0.5f, 0.5f, 0.5f, 0.1f};
    const float distinct[4] = {0.1f, 0.9f, 0.3f, 0.7f};
    int32_t indices[INFERFRAME_MOE_MAX_TOP_K];
    float weights[INFERFRAME_MOE_MAX_TOP_K];

    inferframe_moe_route(tied, 1, 4, 2, indices, weights);
    if (indices[0] != 0 || indices[1] != 1 || fabsf(weights[0] - 0.5f) > 1e-6f ||
        fabsf(weights[1] - 0.5f) > 1e-6f) {
        fprintf(stderr, "moe-test: tied scores did not pick the lower indices\n");
        return 1;
    }
    inferframe_moe_route(distinct, 1, 4, 3, indices, weights);
    if (indices[0] != 1 || indices[1] != 3 || indices[2] != 2) {
        fprintf(stderr, "moe-test: route order differs from descending score\n");
        return 1;
    }
    if (weights[0] < weights[1] || weights[1] < weights[2] || fabsf(weights[0] + weights[1] + weights[2] - 1.0f) > 1e-5f) {
        fprintf(stderr, "moe-test: routing weights are not normalized softmax values\n");
        return 1;
    }
    return 0;
}

static int check_dispatch(void)
{
    const float input[3][4] = {{1.0f, 2.0f, 3.0f, 4.0f}, {-1.0f, 0.0f, 1.0f, 2.0f}, {2.0f, -2.0f, 0.5f, 1.0f}};
    const float scores[3][4] = {{0.25f, 0.25f, 0.25f, 0.25f},
                                {1.0f, 1.0f, 1.0f, 1.0f},
                                {-3.0f, -3.0f, -3.0f, -3.0f}};
    float output[3][4];
    test_context ctx;
    size_t token;
    size_t i;

    memset(&ctx, 0, sizeof(ctx));
    ctx.order_ok = 1;
    memset(output, 0, sizeof(output));
    inferframe_moe_dispatch(&output[0][0], &input[0][0], &scores[0][0], &ctx, scale_expert, 3, 4, 4, 2);
    if (!ctx.order_ok) {
        fprintf(stderr, "moe-test: tokens reached an expert out of order\n");
        return 1;
    }
    /* Every row ties, so each picks experts 0 and 1 with equal weight. */
    for (token = 0; token < 3; token++) {
        for (i = 0; i < 4; i++) {
            float expected = input[token][i] * 0.375f;

            if (fabsf(output[token][i] - expected) > 1e-5f) {
                fprintf(stderr, "moe-test: weighted output differs at token %zu column %zu\n", token, i);
                return 1;
            }
        }
    }

    memset(&ctx, 0, sizeof(ctx));
    ctx.order_ok = 1;
    memset(output, 0, sizeof(output));
    inferframe_moe_dispatch(&output[0][0], &input[0][0], &scores[0][0], &ctx, scale_expert, 1, 4, 4, 1);
    if (ctx.calls[0] != 1 || ctx.calls[1] != 0 || ctx.calls[2] != 0 || ctx.calls[3] != 0) {
        fprintf(stderr, "moe-test: an unselected expert was called\n");
        return 1;
    }
    for (i = 0; i < 4; i++) {
        if (fabsf(output[0][i] - input[0][i] * 0.25f) > 1e-6f) {
            fprintf(stderr, "moe-test: single-expert output differs at column %zu\n", i);
            return 1;
        }
    }
    return 0;
}

int main(void)
{
    if (check_route() != 0 || check_dispatch() != 0) {
        return 1;
    }
    printf("moe tests passed\n");
    return 0;
}
