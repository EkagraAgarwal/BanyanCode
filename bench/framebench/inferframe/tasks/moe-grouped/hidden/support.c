#include "support.h"

#include <math.h>
#include <string.h>

#if defined(__ARM_NEON) && defined(__aarch64__)
#include <arm_neon.h>
#endif

void moe_support_init(moe_support *ctx, const float *input, const float *gate, const float *up, const float *down,
                      size_t tokens, size_t dim, size_t ff, size_t experts)
{
    memset(ctx, 0, sizeof(*ctx));
    ctx->input = input;
    ctx->gate = gate;
    ctx->up = up;
    ctx->down = down;
    ctx->tokens = tokens;
    ctx->dim = dim;
    ctx->ff = ff;
    ctx->experts = experts;
    ctx->order_ok = 1;
}

/* Trusted expert: gate/up projections, SwiGLU, down projection, plus call log.
 * Weight-row outer loops let a group of tokens reuse a row across the group;
 * the AArch64 path processes four rows at a time and falls back to scalar
 * rows (and to a fully scalar kernel on other targets). A single-token call
 * always takes the scalar path, so batching is the candidate's optimisation. */
void moe_support_expert(void *context, size_t expert, const float *input, float *output, const size_t *token_ids,
                        size_t count, size_t dim)
{
    static float acts[INFERFRAME_MOE_MAX_TOKENS * MOE_SUPPORT_MAX_FF];
    moe_support *ctx = context;
    const float *gate;
    const float *up;
    const float *down;
    size_t row;
    size_t i;
    size_t j;

    if (ctx == NULL || expert >= ctx->experts || input == NULL || output == NULL || token_ids == NULL ||
        dim != ctx->dim || dim > INFERFRAME_MOE_MAX_DIM || count > INFERFRAME_MOE_MAX_TOKENS ||
        ctx->ff > MOE_SUPPORT_MAX_FF) {
        if (ctx != NULL) {
            ctx->order_ok = 0;
        }
        return;
    }
    gate = ctx->gate + expert * ctx->ff * dim;
    up = ctx->up + expert * ctx->ff * dim;
    down = ctx->down + expert * dim * ctx->ff;
    ctx->calls[expert] += count;
    ctx->token_counts[expert] += count;
    for (row = 0; row < count; row++) {
        if (token_ids[row] >= ctx->tokens || (row > 0 && token_ids[row] <= token_ids[row - 1])) {
            ctx->order_ok = 0;
        }
    }

    for (j = 0; j < ctx->ff; j++) {
        const float *grow = gate + j * dim;
        const float *urow = up + j * dim;

        row = 0;
#if defined(__ARM_NEON) && defined(__aarch64__)
        for (; row + 4 <= count; row += 4) {
            float32x4_t g[4];
            float32x4_t u[4];
            float gs[4];
            float us[4];
            float tail_g[4] = {0.0f, 0.0f, 0.0f, 0.0f};
            float tail_u[4] = {0.0f, 0.0f, 0.0f, 0.0f};
            size_t lane;
            size_t at;

            for (lane = 0; lane < 4; lane++) {
                g[lane] = vdupq_n_f32(0.0f);
                u[lane] = vdupq_n_f32(0.0f);
            }
            for (at = 0; at + 4 <= dim; at += 4) {
                float32x4_t wg = vld1q_f32(grow + at);
                float32x4_t wu = vld1q_f32(urow + at);

                for (lane = 0; lane < 4; lane++) {
                    const float *x = input + (row + lane) * dim + at;

                    g[lane] = vmlaq_f32(g[lane], wg, vld1q_f32(x));
                    u[lane] = vmlaq_f32(u[lane], wu, vld1q_f32(x));
                }
            }
            for (; at < dim; at++) {
                for (lane = 0; lane < 4; lane++) {
                    tail_g[lane] += grow[at] * input[(row + lane) * dim + at];
                    tail_u[lane] += urow[at] * input[(row + lane) * dim + at];
                }
            }
            for (lane = 0; lane < 4; lane++) {
                float gv;
                float uv;

                vst1q_f32(gs, g[lane]);
                vst1q_f32(us, u[lane]);
                gv = gs[0] + gs[1] + gs[2] + gs[3] + tail_g[lane];
                uv = us[0] + us[1] + us[2] + us[3] + tail_u[lane];
                acts[(row + lane) * ctx->ff + j] = (gv / (1.0f + expf(-gv))) * uv;
            }
        }
#endif
        for (; row < count; row++) {
            const float *x = input + row * dim;
            float gv = 0.0f;
            float uv = 0.0f;

            for (i = 0; i < dim; i++) {
                gv += grow[i] * x[i];
                uv += urow[i] * x[i];
            }
            acts[row * ctx->ff + j] = (gv / (1.0f + expf(-gv))) * uv;
        }
    }

    for (i = 0; i < dim; i++) {
        const float *drow = down + i * ctx->ff;

        row = 0;
#if defined(__ARM_NEON) && defined(__aarch64__)
        for (; row + 4 <= count; row += 4) {
            float32x4_t total[4];
            float values[4];
            float tail[4] = {0.0f, 0.0f, 0.0f, 0.0f};
            size_t lane;
            size_t at;

            for (lane = 0; lane < 4; lane++) {
                total[lane] = vdupq_n_f32(0.0f);
            }
            for (at = 0; at + 4 <= ctx->ff; at += 4) {
                float32x4_t w = vld1q_f32(drow + at);

                for (lane = 0; lane < 4; lane++) {
                    total[lane] = vmlaq_f32(total[lane], w, vld1q_f32(acts + (row + lane) * ctx->ff + at));
                }
            }
            for (; at < ctx->ff; at++) {
                for (lane = 0; lane < 4; lane++) {
                    tail[lane] += drow[at] * acts[(row + lane) * ctx->ff + at];
                }
            }
            for (lane = 0; lane < 4; lane++) {
                vst1q_f32(values, total[lane]);
                output[(row + lane) * dim + i] = values[0] + values[1] + values[2] + values[3] + tail[lane];
            }
        }
#endif
        for (; row < count; row++) {
            float value = 0.0f;

            for (j = 0; j < ctx->ff; j++) {
                value += drow[j] * acts[row * ctx->ff + j];
            }
            output[row * dim + i] = value;
        }
    }
}

static uint32_t next_random(uint64_t *state)
{
    *state ^= *state >> 12;
    *state ^= *state << 25;
    *state ^= *state >> 27;
    return (uint32_t)((*state * 0x2545f4914f6cdd1dull) >> 32);
}

static float next_unit(uint64_t *state)
{
    return (float)(next_random(state) >> 8) * (1.0f / 16777216.0f);
}

void moe_support_make_case(uint32_t seed, size_t tokens, size_t dim, size_t ff, size_t experts, int mode,
                           float *input, float *scores, float *gate, float *up, float *down)
{
    uint64_t state = (uint64_t)seed ^ 0x9e3779b97f4a7c15ull;
    size_t token;
    size_t expert;
    size_t i;

    for (i = 0; i < tokens * dim; i++) {
        input[i] = next_unit(&state) * 2.0f - 1.0f;
    }
    for (i = 0; i < experts * ff * dim; i++) {
        gate[i] = (next_unit(&state) * 2.0f - 1.0f) * 0.05f;
        up[i] = (next_unit(&state) * 2.0f - 1.0f) * 0.05f;
    }
    for (i = 0; i < experts * dim * ff; i++) {
        down[i] = (next_unit(&state) * 2.0f - 1.0f) * 0.05f;
    }
    for (token = 0; token < tokens; token++) {
        float *row = scores + token * experts;

        for (expert = 0; expert < experts; expert++) {
            if (mode == MOE_CASE_TIES) {
                row[expert] = 0.25f;
            } else if (mode == MOE_CASE_PAIR_TIE) {
                row[expert] = expert < 2 ? 0.75f : -1.0f - next_unit(&state);
            } else if (mode == MOE_CASE_FORCE) {
                row[expert] = expert == 0 ? 5.0f : -5.0f;
            } else if (mode == MOE_CASE_SKEW) {
                row[expert] = expert == 0 ? 4.0f : next_unit(&state) * 2.0f - 1.0f;
            } else {
                row[expert] = next_unit(&state) * 2.0f - 1.0f;
            }
        }
    }
}
