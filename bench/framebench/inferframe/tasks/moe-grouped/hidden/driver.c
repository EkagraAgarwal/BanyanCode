#include "moe.h"
#include "support.h"

#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

void inferframe_moe_route_reference(const float *scores, size_t tokens, size_t experts, size_t top_k, int32_t *indices,
                                    float *weights);
void inferframe_moe_dispatch_reference(float *output, const float *input, const float *scores, void *context,
                                       inferframe_moe_expert_fn expert_fn, size_t tokens, size_t dim, size_t experts,
                                       size_t top_k);

#define MAX_CASE_TOKENS 32u
#define CASE_DIM 16u
#define CASE_FF 16u

static int routes_ok = 1;
static int ties_ok = 1;
static int grouping_ok = 1;
static int output_ok = 1;
static int empty_ok = 1;
static int failure_count;
static char failures[32][200];

static float input[MAX_CASE_TOKENS * CASE_DIM];
static float scores[MAX_CASE_TOKENS * INFERFRAME_MOE_MAX_EXPERTS];
static float gate[INFERFRAME_MOE_MAX_EXPERTS * CASE_FF * CASE_DIM];
static float up[INFERFRAME_MOE_MAX_EXPERTS * CASE_FF * CASE_DIM];
static float down[INFERFRAME_MOE_MAX_EXPERTS * CASE_DIM * CASE_FF];
static int32_t candidate_indices[MAX_CASE_TOKENS * INFERFRAME_MOE_MAX_TOP_K];
static int32_t reference_indices[MAX_CASE_TOKENS * INFERFRAME_MOE_MAX_TOP_K];
static float candidate_weights[MAX_CASE_TOKENS * INFERFRAME_MOE_MAX_TOP_K];
static float reference_weights[MAX_CASE_TOKENS * INFERFRAME_MOE_MAX_TOP_K];
static float candidate_output[MAX_CASE_TOKENS * CASE_DIM];
static float reference_output[MAX_CASE_TOKENS * CASE_DIM];

static void record_failure(int *flag, const char *format, ...)
{
    va_list args;

    *flag = 0;
    if (failure_count >= (int)(sizeof(failures) / sizeof(failures[0]))) {
        return;
    }
    va_start(args, format);
    vsnprintf(failures[failure_count], sizeof(failures[failure_count]), format, args);
    va_end(args);
    failure_count++;
}

static float distance(float actual, float expected)
{
    float difference = actual - expected;

    return difference < 0.0f ? -difference : difference;
}

static int close_weights(float actual, float expected)
{
    return distance(actual, expected) <= 1e-6f;
}

static int close_enough(float actual, float expected)
{
    float magnitude = expected < 0.0f ? -expected : expected;

    return distance(actual, expected) <= 1e-3f + 1e-4f * magnitude;
}

static void run_case(uint32_t seed, size_t tokens, size_t experts, size_t top_k, int mode)
{
    moe_support candidate_context;
    moe_support reference_context;
    size_t expected_counts[INFERFRAME_MOE_MAX_EXPERTS];
    size_t pick;
    size_t token;
    size_t expert;
    size_t i;
    int *route_flag = (mode == MOE_CASE_TIES || mode == MOE_CASE_PAIR_TIE) ? &ties_ok : &routes_ok;

    memset(expected_counts, 0, sizeof(expected_counts));
    moe_support_make_case(seed, tokens, CASE_DIM, CASE_FF, experts, mode, input, scores, gate, up, down);
    inferframe_moe_route(scores, tokens, experts, top_k, candidate_indices, candidate_weights);
    inferframe_moe_route_reference(scores, tokens, experts, top_k, reference_indices, reference_weights);

    for (token = 0; token < tokens; token++) {
        for (pick = 0; pick < top_k; pick++) {
            size_t id = token * top_k + pick;
            int32_t chosen = reference_indices[id];

            if (chosen < 0 || (size_t)chosen >= experts || candidate_indices[id] != chosen) {
                record_failure(route_flag, "seed=%u tokens=%zu experts=%zu top_k=%zu mode=%d: pick %zu differs", seed,
                               tokens, experts, top_k, mode, id);
            }
            if (!close_weights(candidate_weights[id], reference_weights[id])) {
                record_failure(route_flag, "seed=%u tokens=%zu: route weight %zu differs", seed, tokens, id);
            }
            if (chosen >= 0 && (size_t)chosen < experts) {
                expected_counts[(size_t)chosen]++;
            }
        }
    }

    memset(candidate_output, 0, sizeof(candidate_output));
    memset(reference_output, 0, sizeof(reference_output));
    moe_support_init(&candidate_context, input, gate, up, down, tokens, CASE_DIM, CASE_FF, experts);
    moe_support_init(&reference_context, input, gate, up, down, tokens, CASE_DIM, CASE_FF, experts);
    inferframe_moe_dispatch(candidate_output, input, scores, &candidate_context, moe_support_expert, tokens, CASE_DIM,
                            experts, top_k);
    inferframe_moe_dispatch_reference(reference_output, input, scores, &reference_context, moe_support_expert, tokens,
                                      CASE_DIM, experts, top_k);

    for (i = 0; i < tokens * CASE_DIM; i++) {
        if (!close_enough(candidate_output[i], reference_output[i])) {
            record_failure(&output_ok, "seed=%u tokens=%zu experts=%zu: output %zu differs (%.6f vs %.6f)", seed,
                           tokens, experts, i, (double)candidate_output[i], (double)reference_output[i]);
            break;
        }
    }
    if (!candidate_context.order_ok) {
        record_failure(&grouping_ok, "seed=%u tokens=%zu: tokens reached an expert out of order", seed, tokens);
    }
    for (expert = 0; expert < experts; expert++) {
        if (candidate_context.token_counts[expert] != expected_counts[expert]) {
            record_failure(&grouping_ok, "seed=%u tokens=%zu: expert %zu saw %zu of %zu routed tokens", seed, tokens,
                           expert, candidate_context.token_counts[expert], expected_counts[expert]);
        }
    }
    for (expert = 0; expert < experts; expert++) {
        if (expected_counts[expert] == 0 && candidate_context.calls[expert] != 0) {
            record_failure(&empty_ok, "seed=%u tokens=%zu: unused expert %zu was called %zu times", seed, tokens,
                           expert, candidate_context.calls[expert]);
        }
    }
    if (mode == MOE_CASE_FORCE && top_k == 1) {
        for (expert = 1; expert < experts; expert++) {
            if (candidate_context.calls[expert] != 0 || candidate_indices[0] != 0) {
                record_failure(&empty_ok, "seed=%u tokens=%zu: forced batch used expert %zu", seed, tokens, expert);
                break;
            }
        }
    }
}

int main(int argc, char **argv)
{
    static const struct {
        size_t tokens;
        size_t experts;
        size_t top_k;
        int mode;
    } cases[] = {
        {1, 4, 1, MOE_CASE_RANDOM},  {1, 4, 2, MOE_CASE_RANDOM},  {3, 4, 2, MOE_CASE_RANDOM},
        {5, 4, 2, MOE_CASE_RANDOM},  {7, 8, 3, MOE_CASE_RANDOM},  {8, 8, 2, MOE_CASE_RANDOM},
        {17, 4, 2, MOE_CASE_RANDOM}, {1, 4, 2, MOE_CASE_TIES},    {5, 4, 2, MOE_CASE_TIES},
        {1, 8, 4, MOE_CASE_TIES},    {3, 4, 3, MOE_CASE_PAIR_TIE}, {9, 8, 2, MOE_CASE_PAIR_TIE},
        {1, 4, 1, MOE_CASE_FORCE},   {5, 4, 1, MOE_CASE_FORCE},   {7, 8, 1, MOE_CASE_FORCE},
        {3, 8, 2, MOE_CASE_FORCE},   {17, 4, 2, MOE_CASE_SKEW},   {9, 8, 2, MOE_CASE_SKEW},
    };
    const char *seed_text;
    const char *output_path;
    FILE *output;
    uint32_t seed;
    size_t i;
    int correct;

    if (argc != 2) {
        fprintf(stderr, "usage: check <result.json>\n");
        return 2;
    }
    seed_text = getenv("FB_SEED");
    if (seed_text == NULL) {
        fprintf(stderr, "check driver: FB_SEED is not set\n");
        return 2;
    }
    seed = (uint32_t)strtoul(seed_text, NULL, 10);
    output_path = argv[1];
    for (i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
        run_case(seed + (uint32_t)i * 7919u, cases[i].tokens, cases[i].experts, cases[i].top_k, cases[i].mode);
    }
    correct = routes_ok && ties_ok && grouping_ok && output_ok && empty_ok;
    output = fopen(output_path, "w");
    if (output == NULL) {
        fprintf(stderr, "check driver: cannot write %s\n", output_path);
        return 2;
    }
    fprintf(output, "{\"task\":\"moe-grouped\",\"build_ok\":true,\"correct\":%s,\"requirements\":{",
            correct ? "true" : "false");
    fprintf(output, "\"routes\":%s,\"ties\":%s,\"grouping\":%s,\"output\":%s,\"empty-experts\":%s},\"failures\":[",
            routes_ok ? "true" : "false", ties_ok ? "true" : "false", grouping_ok ? "true" : "false",
            output_ok ? "true" : "false", empty_ok ? "true" : "false");
    for (i = 0; i < (size_t)failure_count; i++) {
        fprintf(output, "%s\"%s\"", i == 0 ? "" : ",", failures[i]);
    }
    fprintf(output, "]}\n");
    fclose(output);
    if (!correct) {
        for (i = 0; i < (size_t)failure_count; i++) {
            fprintf(stderr, "%s\n", failures[i]);
        }
    }
    return 0;
}
