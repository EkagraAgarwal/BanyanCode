#include "moe.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define TOKENS 128u
#define DIM 64u
#define FF 128u
#define EXPERTS 8u
#define TOP_K 2u
#define WARMUP 3u
#define REPS 15u

void inferframe_moe_forward_frozen(float *output, const float *input, const float *scores, const float *gate,
                                   const float *up, const float *down, size_t tokens, size_t dim, size_t ff,
                                   size_t experts, size_t top_k);

static uint32_t state = 0x51ed270bu;

static float next_value(void)
{
    state ^= state >> 12;
    state ^= state << 25;
    state ^= state >> 27;
    return (float)((state * 0x2545f4914f6cdd1dull) >> 40) * (1.0f / 16777216.0f) - 0.5f;
}

static double now_seconds(void)
{
    struct timespec ts;

    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}

int main(void)
{
    static float input[TOKENS * DIM];
    static float scores[TOKENS * EXPERTS];
    static float gate[EXPERTS * FF * DIM];
    static float up[EXPERTS * FF * DIM];
    static float down[EXPERTS * DIM * FF];
    static float baseline[TOKENS * DIM];
    static float candidate[TOKENS * DIM];
    double ratios[REPS];
    double sorted[REPS];
    size_t i;
    size_t rep;

    for (i = 0; i < TOKENS * DIM; i++) {
        input[i] = next_value();
    }
    for (i = 0; i < TOKENS * EXPERTS; i++) {
        scores[i] = next_value() * 2.0f;
    }
    for (i = 0; i < EXPERTS * FF * DIM; i++) {
        gate[i] = next_value() * 0.05f;
        up[i] = next_value() * 0.05f;
    }
    for (i = 0; i < EXPERTS * DIM * FF; i++) {
        down[i] = next_value() * 0.05f;
    }

    for (i = 0; i < WARMUP; i++) {
        memset(baseline, 0, sizeof(baseline));
        memset(candidate, 0, sizeof(candidate));
        inferframe_moe_forward_frozen(baseline, input, scores, gate, up, down, TOKENS, DIM, FF, EXPERTS, TOP_K);
        inferframe_moe_forward(candidate, input, scores, gate, up, down, TOKENS, DIM, FF, EXPERTS, TOP_K);
    }
    /* Grouped dispatch may reorder float sums; the issue bounds that drift. */
    for (i = 0; i < TOKENS * DIM; i++) {
        float difference = fabsf(baseline[i] - candidate[i]);
        float scale = 1e-3f + 1e-4f * fabsf(baseline[i]);

        if (!(difference <= scale)) {
            fprintf(stderr, "moe-perf: current path differs from the frozen scalar path at %zu (%g vs %g)\n", i,
                    (double)candidate[i], (double)baseline[i]);
            return 1;
        }
    }

    for (rep = 0; rep < REPS; rep++) {
        double start;
        double baseline_time;
        double candidate_time;

        if (rep % 2 == 0) {
            start = now_seconds();
            inferframe_moe_forward_frozen(baseline, input, scores, gate, up, down, TOKENS, DIM, FF, EXPERTS, TOP_K);
            baseline_time = now_seconds() - start;
            start = now_seconds();
            inferframe_moe_forward(candidate, input, scores, gate, up, down, TOKENS, DIM, FF, EXPERTS, TOP_K);
            candidate_time = now_seconds() - start;
        } else {
            start = now_seconds();
            inferframe_moe_forward(candidate, input, scores, gate, up, down, TOKENS, DIM, FF, EXPERTS, TOP_K);
            candidate_time = now_seconds() - start;
            start = now_seconds();
            inferframe_moe_forward_frozen(baseline, input, scores, gate, up, down, TOKENS, DIM, FF, EXPERTS, TOP_K);
            baseline_time = now_seconds() - start;
        }
        ratios[rep] = baseline_time / candidate_time;
    }
    memcpy(sorted, ratios, sizeof(sorted));
    for (i = 0; i < REPS; i++) {
        size_t j;
        for (j = i + 1; j < REPS; j++) {
            if (sorted[j] < sorted[i]) {
                double swap = sorted[i];
                sorted[i] = sorted[j];
                sorted[j] = swap;
            }
        }
    }
    printf("moe-grouped single-worker speedup vs frozen scalar path: %.3fx (median of %u pairs)\n", sorted[REPS / 2],
           REPS);
    return 0;
}
