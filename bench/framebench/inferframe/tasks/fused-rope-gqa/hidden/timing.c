#define _POSIX_C_SOURCE 200809L

#include "decode.h"

#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define D 256
#define HEADS 8
#define KV_HEADS 4
#define MAX_SEQ 2048
#define HEAD_DIM (D / HEADS)
#define KV_DIM (KV_HEADS * HEAD_DIM)
#define CONTEXT 768
#define STEPS 64
#define MAX_REPS 64

/* Frozen scalar decode path, linked with its public symbol renamed. */
void inferframe_decode_step_baseline(float *output, float *query, float *key, const float *value, float *kcache,
                                     float *vcache, float *scores, const float *inv_freq,
                                     const inferframe_decode_config *config, size_t layer, size_t position);

static float query[D];
static float key[KV_DIM];
static float value[KV_DIM];
static float inv_freq[HEAD_DIM / 2];
static float kcache[MAX_SEQ * KV_DIM];
static float vcache[MAX_SEQ * KV_DIM];
static float scores[MAX_SEQ];
static float baseline_out[D];
static float candidate_out[D];
static uint64_t random_state = 0x243f6a8885a308d3ull;
static uint64_t base_state = 0x243f6a8885a308d3ull;

static uint32_t next_random(void)
{
    random_state ^= random_state >> 12;
    random_state ^= random_state << 25;
    random_state ^= random_state >> 27;
    return (uint32_t)((random_state * 0x2545f4914f6cdd1dull) >> 32);
}

static void inputs(size_t position)
{
    size_t i;

    random_state = base_state ^ (uint64_t)position * 0x9e3779b97f4a7c15ull;
    for (i = 0; i < D; i++) {
        query[i] = (float)(int32_t)(next_random() & 0xffffffffu) / 21474836480.0f;
    }
    for (i = 0; i < KV_DIM; i++) {
        key[i] = (float)(int32_t)(next_random() & 0xffffffffu) / 21474836480.0f;
        value[i] = (float)(int32_t)(next_random() & 0xffffffffu) / 21474836480.0f;
    }
}

static double now_seconds(void)
{
    struct timespec ts;

    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}

int main(int argc, char **argv)
{
    inferframe_decode_config config = {D, HEADS, KV_HEADS, MAX_SEQ};
    const char *seed_text;
    unsigned threads;
    unsigned warmups;
    unsigned reps;
    double ratios[MAX_REPS];
    size_t position;
    unsigned i;

    if (argc != 4) {
        fprintf(stderr, "usage: timing <threads> <warmups> <reps>\n");
        return 2;
    }
    threads = (unsigned)strtoul(argv[1], NULL, 10);
    warmups = (unsigned)strtoul(argv[2], NULL, 10);
    reps = (unsigned)strtoul(argv[3], NULL, 10);
    if (threads == 0 || threads > 4 || reps == 0 || reps > MAX_REPS || warmups > 100) {
        fprintf(stderr, "timing: invalid arguments\n");
        return 2;
    }
    seed_text = getenv("FB_SEED");
    if (seed_text != NULL) {
        base_state ^= strtoull(seed_text, NULL, 10);
    }
    for (i = 0; i < HEAD_DIM / 2; i++) {
        inv_freq[i] = powf(10000.0f, -2.0f * (float)i / (float)HEAD_DIM);
    }
    for (position = 0; position < CONTEXT; position++) {
        inputs(position);
        inferframe_decode_step_baseline(baseline_out, query, key, value, kcache, vcache, scores, inv_freq, &config, 0,
                                        position);
    }
    for (i = 0; i < warmups; i++) {
        for (position = CONTEXT; position < CONTEXT + STEPS; position++) {
            inputs(position);
            inferframe_decode_step_baseline(baseline_out, query, key, value, kcache, vcache, scores, inv_freq, &config,
                                            0, position);
            inputs(position);
            inferframe_decode_step(candidate_out, query, key, value, kcache, vcache, scores, inv_freq, &config, 0,
                                   position);
        }
    }
    for (position = CONTEXT; position < CONTEXT + STEPS; position++) {
        inputs(position);
        inferframe_decode_step_baseline(baseline_out, query, key, value, kcache, vcache, scores, inv_freq, &config, 0,
                                        position);
        inputs(position);
        inferframe_decode_step(candidate_out, query, key, value, kcache, vcache, scores, inv_freq, &config, 0,
                               position);
        for (i = 0; i < D; i++) {
            if (fabsf(baseline_out[i] - candidate_out[i]) > 1e-4f) {
                fprintf(stderr, "timing: candidate logits differ\n");
                return 1;
            }
        }
    }
    for (i = 0; i < reps; i++) {
        double start;
        double baseline_time;
        double candidate_time;

        if (i % 2 == 0) {
            start = now_seconds();
            for (position = CONTEXT; position < CONTEXT + STEPS; position++) {
                inputs(position);
                inferframe_decode_step_baseline(baseline_out, query, key, value, kcache, vcache, scores, inv_freq,
                                                &config, 0, position);
            }
            baseline_time = now_seconds() - start;
            start = now_seconds();
            for (position = CONTEXT; position < CONTEXT + STEPS; position++) {
                inputs(position);
                inferframe_decode_step(candidate_out, query, key, value, kcache, vcache, scores, inv_freq, &config, 0,
                                       position);
            }
            candidate_time = now_seconds() - start;
        } else {
            start = now_seconds();
            for (position = CONTEXT; position < CONTEXT + STEPS; position++) {
                inputs(position);
                inferframe_decode_step(candidate_out, query, key, value, kcache, vcache, scores, inv_freq, &config, 0,
                                       position);
            }
            candidate_time = now_seconds() - start;
            start = now_seconds();
            for (position = CONTEXT; position < CONTEXT + STEPS; position++) {
                inputs(position);
                inferframe_decode_step_baseline(baseline_out, query, key, value, kcache, vcache, scores, inv_freq,
                                                &config, 0, position);
            }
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
