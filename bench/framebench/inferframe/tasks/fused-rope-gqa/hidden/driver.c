#define _POSIX_C_SOURCE 200809L

#include "decode.h"

#include <math.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define D 256
#define HEADS 8
#define KV_HEADS 4
#define MAX_SEQ 1024
#define HEAD_DIM (D / HEADS)
#define KV_DIM (KV_HEADS * HEAD_DIM)
#define GENERATED 4
#define PROMPTS 5

/* Frozen scalar decode path, linked with its public symbol renamed. */
void inferframe_decode_step_baseline(float *output, float *query, float *key, const float *value, float *kcache,
                                     float *vcache, float *scores, const float *inv_freq,
                                     const inferframe_decode_config *config, size_t layer, size_t position);

static const size_t prompt_lengths[PROMPTS] = {8, 17, 33, 64, 512};

static float inv_freq[HEAD_DIM / 2];
static uint64_t random_state;
static int tokens_ok = 1;
static int logits_ok = 1;
static int cache_ok = 1;
static int long_ok = 1;
static double max_difference = 0.0;
static int failure_count = 0;
static char failures[32][200];

static uint32_t next_random(void)
{
    random_state ^= random_state >> 12;
    random_state ^= random_state << 25;
    random_state ^= random_state >> 27;
    return (uint32_t)((random_state * 0x2545f4914f6cdd1dull) >> 32);
}

static float next_unit(void)
{
    return (float)(int32_t)(next_random() & 0xffffffffu) / 2147483648.0f;
}

static void record(int *flag, const char *format, ...)
{
    va_list args;

    *flag = 0;
    if (failure_count < (int)(sizeof(failures) / sizeof(failures[0]))) {
        va_start(args, format);
        vsnprintf(failures[failure_count], sizeof(failures[failure_count]), format, args);
        va_end(args);
        failure_count++;
    }
}

static void inputs(size_t position, int32_t token, float *query, float *key, float *value)
{
    size_t i;

    random_state ^= (uint64_t)(uint32_t)token * 0x9e3779b97f4a7c15ull ^ (uint64_t)position * 0x632be5abu;
    for (i = 0; i < D; i++) {
        query[i] = next_unit() * 0.05f;
    }
    for (i = 0; i < KV_DIM; i++) {
        key[i] = next_unit() * 0.05f;
        value[i] = next_unit() * 0.05f;
    }
}

static int32_t argmax(const float *values, size_t count)
{
    size_t best = 0;
    size_t i;

    for (i = 1; i < count; i++) {
        if (values[i] > values[best]) {
            best = i;
        }
    }
    return (int32_t)best;
}

int main(int argc, char **argv)
{
    const char *seed_text;
    inferframe_decode_config config = {D, HEADS, KV_HEADS, MAX_SEQ};
    float *ref_kcache;
    float *ref_vcache;
    float *cand_kcache;
    float *cand_vcache;
    float *ref_scores;
    float *cand_scores;
    float *query;
    float *key;
    float *value;
    float *query_copy;
    float *key_copy;
    float *value_copy;
    float *ref_out;
    float *cand_out;
    int32_t *ref_tokens;
    int32_t *cand_tokens;
    size_t p;
    size_t position;
    size_t i;
    int correct;
    FILE *output;
    const double tolerance = 1e-4;

    if (argc != 2) {
        fprintf(stderr, "check driver: usage: check <result.json>\n");
        return 2;
    }
    seed_text = getenv("FB_SEED");
    if (seed_text == NULL) {
        fprintf(stderr, "check driver: FB_SEED is not set\n");
        return 2;
    }
    random_state = strtoull(seed_text, NULL, 10) ^ 0x6a09e667f3bcc909ull;
    for (i = 0; i < HEAD_DIM / 2; i++) {
        inv_freq[i] = powf(10000.0f, -2.0f * (float)i / (float)HEAD_DIM);
    }
    ref_kcache = calloc(MAX_SEQ * KV_DIM, sizeof(float));
    ref_vcache = calloc(MAX_SEQ * KV_DIM, sizeof(float));
    cand_kcache = calloc(MAX_SEQ * KV_DIM, sizeof(float));
    cand_vcache = calloc(MAX_SEQ * KV_DIM, sizeof(float));
    ref_scores = calloc(MAX_SEQ, sizeof(float));
    cand_scores = calloc(MAX_SEQ, sizeof(float));
    query = malloc(D * sizeof(float));
    key = malloc(KV_DIM * sizeof(float));
    value = malloc(KV_DIM * sizeof(float));
    query_copy = malloc(D * sizeof(float));
    key_copy = malloc(KV_DIM * sizeof(float));
    value_copy = malloc(KV_DIM * sizeof(float));
    ref_out = malloc(D * sizeof(float));
    cand_out = malloc(D * sizeof(float));
    ref_tokens = malloc((MAX_SEQ + GENERATED) * sizeof(int32_t));
    cand_tokens = malloc((MAX_SEQ + GENERATED) * sizeof(int32_t));
    if (ref_kcache == NULL || ref_vcache == NULL || cand_kcache == NULL || cand_vcache == NULL || ref_scores == NULL ||
        cand_scores == NULL || query == NULL || key == NULL || value == NULL || query_copy == NULL ||
        key_copy == NULL || value_copy == NULL || ref_out == NULL || cand_out == NULL || ref_tokens == NULL ||
        cand_tokens == NULL) {
        fprintf(stderr, "check driver: out of memory\n");
        return 2;
    }

    for (p = 0; p < PROMPTS; p++) {
        size_t total = prompt_lengths[p] + GENERATED;
        int32_t token = (int32_t)((p * 37 + 5) % 2048);
        int local_tokens = 1;
        int local_logits = 1;
        int local_cache = 1;

        memset(ref_kcache, 0, MAX_SEQ * KV_DIM * sizeof(float));
        memset(ref_vcache, 0, MAX_SEQ * KV_DIM * sizeof(float));
        memset(cand_kcache, 0, MAX_SEQ * KV_DIM * sizeof(float));
        memset(cand_vcache, 0, MAX_SEQ * KV_DIM * sizeof(float));
        for (position = 0; position < total; position++) {
            int32_t ref_next;
            int32_t cand_next;

            inputs(position, token, query, key, value);
            memcpy(query_copy, query, D * sizeof(float));
            memcpy(key_copy, key, KV_DIM * sizeof(float));
            memcpy(value_copy, value, KV_DIM * sizeof(float));
            inferframe_decode_step_baseline(ref_out, query, key, value, ref_kcache, ref_vcache, ref_scores, inv_freq,
                                            &config, 0, position);
            ref_next = argmax(ref_out, D);
            inferframe_decode_step(cand_out, query_copy, key_copy, value_copy, cand_kcache, cand_vcache, cand_scores,
                                   inv_freq, &config, 0, position);
            cand_next = argmax(cand_out, D);
            ref_tokens[position] = ref_next;
            cand_tokens[position] = cand_next;
            for (i = 0; i < D; i++) {
                double difference = fabs((double)ref_out[i] - (double)cand_out[i]);

                if (difference > max_difference) {
                    max_difference = difference;
                }
                if (difference > tolerance) {
                    local_logits = 0;
                }
            }
            if (memcmp(ref_kcache + position * KV_DIM, cand_kcache + position * KV_DIM,
                       KV_DIM * sizeof(float)) != 0 ||
                memcmp(ref_vcache + position * KV_DIM, cand_vcache + position * KV_DIM,
                       KV_DIM * sizeof(float)) != 0) {
                local_cache = 0;
            }
            token = ref_next;
        }
        if (memcmp(ref_tokens + prompt_lengths[p], cand_tokens + prompt_lengths[p], GENERATED * sizeof(int32_t)) != 0) {
            local_tokens = 0;
        }
        if (memcmp(ref_kcache, cand_kcache, MAX_SEQ * KV_DIM * sizeof(float)) != 0 ||
            memcmp(ref_vcache, cand_vcache, MAX_SEQ * KV_DIM * sizeof(float)) != 0) {
            local_cache = 0;
        }
        if (!local_tokens) {
            record(&tokens_ok, "prompt %zu greedy tokens differ from the scalar path", p);
        }
        if (!local_logits) {
            record(&logits_ok, "prompt %zu logits exceed %.1g absolute difference", p, tolerance);
        }
        if (!local_cache) {
            record(&cache_ok, "prompt %zu KV cache contents or positions differ", p);
        }
        if (p == PROMPTS - 1 && (!local_tokens || !local_logits || !local_cache)) {
            record(&long_ok, "long context failed one of tokens, logits or cache layout");
        }
    }
    correct = tokens_ok && logits_ok && cache_ok && long_ok;
    output = fopen(argv[1], "w");
    if (output == NULL) {
        fprintf(stderr, "check driver: cannot write result\n");
        return 2;
    }
    fprintf(output,
            "{\"task\":\"fused-rope-gqa\",\"build_ok\":true,\"correct\":%s,\"requirements\":{"
            "\"tokens\":%s,\"logits\":%s,\"cache-layout\":%s,\"long-context\":%s},"
            "\"failures\":[",
            correct ? "true" : "false", tokens_ok ? "true" : "false", logits_ok ? "true" : "false",
            cache_ok ? "true" : "false", long_ok ? "true" : "false");
    for (i = 0; i < (size_t)failure_count; i++) {
        fprintf(output, "%s\"%s\"", i == 0 ? "" : ",", failures[i]);
    }
    fprintf(output, "]}\n");
    fclose(output);
    if (!correct) {
        fprintf(stderr, "max logit difference %.3g\n", max_difference);
        for (i = 0; i < (size_t)failure_count; i++) {
            fprintf(stderr, "%s\n", failures[i]);
        }
    }
    free(ref_kcache);
    free(ref_vcache);
    free(cand_kcache);
    free(cand_vcache);
    free(ref_scores);
    free(cand_scores);
    free(query);
    free(key);
    free(value);
    free(query_copy);
    free(key_copy);
    free(value_copy);
    free(ref_out);
    free(cand_out);
    free(ref_tokens);
    free(cand_tokens);
    return 0;
}
