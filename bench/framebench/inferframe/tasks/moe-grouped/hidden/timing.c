#include "moe.h"
#include "support.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

void inferframe_moe_forward_baseline(float *output, const float *input, const float *scores, const float *gate,
                                     const float *up, const float *down, size_t tokens, size_t dim, size_t ff,
                                     size_t experts, size_t top_k);

#define TOKENS 256u
#define DIM 256u
#define FF 256u
#define EXPERTS 8u
#define TOP_K 2u
#define MAX_REPS 64u

static double now_seconds(void)
{
    struct timespec ts;

    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}

static int close_enough(float actual, float expected)
{
    float difference = actual - expected;
    float magnitude = expected < 0.0f ? -expected : expected;

    if (difference < 0.0f) {
        difference = -difference;
    }
    return difference <= 1e-3f + 1e-4f * magnitude;
}

int main(int argc, char **argv)
{
    static float input[TOKENS * DIM];
    static float scores[TOKENS * EXPERTS];
    static float gate[EXPERTS * FF * DIM];
    static float up[EXPERTS * FF * DIM];
    static float down[EXPERTS * DIM * FF];
    static float baseline[TOKENS * DIM];
    static float candidate[TOKENS * DIM];
    static double ratios[MAX_REPS];
    const char *seed_text;
    unsigned threads;
    unsigned warmups;
    unsigned reps;
    unsigned i;

    if (argc != 4) {
        fprintf(stderr, "usage: timing <threads> <warmups> <reps>\n");
        return 2;
    }
    threads = (unsigned)strtoul(argv[1], NULL, 10);
    warmups = (unsigned)strtoul(argv[2], NULL, 10);
    reps = (unsigned)strtoul(argv[3], NULL, 10);
    if (threads == 0 || threads > INFERFRAME_MOE_MAX_EXPERTS || reps == 0 || reps > MAX_REPS || warmups > 100) {
        fprintf(stderr, "timing: invalid arguments\n");
        return 2;
    }
    /* Both paths are single-worker kernels; the worker count is accepted so
     * paired measurements use identical invocations. */
    seed_text = getenv("FB_SEED");
    moe_support_make_case(seed_text == NULL ? 20260520u : (uint32_t)strtoul(seed_text, NULL, 10), TOKENS, DIM, FF,
                          EXPERTS, MOE_CASE_RANDOM, input, scores, gate, up, down);

    for (i = 0; i < warmups; i++) {
        memset(baseline, 0, sizeof(baseline));
        memset(candidate, 0, sizeof(candidate));
        inferframe_moe_forward_baseline(baseline, input, scores, gate, up, down, TOKENS, DIM, FF, EXPERTS, TOP_K);
        inferframe_moe_forward(candidate, input, scores, gate, up, down, TOKENS, DIM, FF, EXPERTS, TOP_K);
    }
    for (i = 0; i < TOKENS * DIM; i++) {
        if (!close_enough(candidate[i], baseline[i])) {
            fprintf(stderr, "timing: candidate output differs from the frozen path at %u\n", i);
            return 1;
        }
    }

    for (i = 0; i < reps; i++) {
        double start;
        double baseline_time;
        double candidate_time;

        if (i % 2 == 0) {
            start = now_seconds();
            inferframe_moe_forward_baseline(baseline, input, scores, gate, up, down, TOKENS, DIM, FF, EXPERTS, TOP_K);
            baseline_time = now_seconds() - start;
            start = now_seconds();
            inferframe_moe_forward(candidate, input, scores, gate, up, down, TOKENS, DIM, FF, EXPERTS, TOP_K);
            candidate_time = now_seconds() - start;
        } else {
            start = now_seconds();
            inferframe_moe_forward(candidate, input, scores, gate, up, down, TOKENS, DIM, FF, EXPERTS, TOP_K);
            candidate_time = now_seconds() - start;
            start = now_seconds();
            inferframe_moe_forward_baseline(baseline, input, scores, gate, up, down, TOKENS, DIM, FF, EXPERTS, TOP_K);
            baseline_time = now_seconds() - start;
        }
        if (!(candidate_time > 0.0)) {
            fprintf(stderr, "timing: nonpositive candidate time\n");
            return 1;
        }
        ratios[i] = baseline_time / candidate_time;
    }
    putchar('[');
    for (i = 0; i < reps; i++) {
        printf("%s%.9f", i == 0 ? "" : ",", ratios[i]);
    }
    printf("]\n");
    return 0;
}
