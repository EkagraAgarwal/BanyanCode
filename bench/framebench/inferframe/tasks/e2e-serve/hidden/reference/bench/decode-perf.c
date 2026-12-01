#include "decode.h"

#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

#define D 256
#define HEADS 8
#define KV_HEADS 4
#define MAX_SEQ 2048
#define HEAD_DIM (D / HEADS)
#define KV_DIM (KV_HEADS * HEAD_DIM)
#define CONTEXT 1024
#define STEPS 48
#define REPEATS 5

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

static double now_seconds(void)
{
    struct timespec ts;

    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}

static void inputs(size_t position)
{
    size_t i;

    for (i = 0; i < D; i++) {
        query[i] = 0.01f * (float)((i * 13 + position * 7) % 41 - 20);
    }
    for (i = 0; i < KV_DIM; i++) {
        key[i] = 0.02f * (float)((i * 17 + position * 11) % 37 - 18);
        value[i] = 0.03f * (float)((i * 19 + position * 5) % 31 - 15);
    }
}

int main(void)
{
    inferframe_decode_config config = {D, HEADS, KV_HEADS, MAX_SEQ};
    double baseline_time = 0.0;
    double candidate_time = 0.0;
    size_t position;
    size_t i;
    size_t rep;

    for (i = 0; i < HEAD_DIM / 2; i++) {
        inv_freq[i] = powf(10000.0f, -2.0f * (float)i / (float)HEAD_DIM);
    }
    for (position = 0; position < CONTEXT; position++) {
        inputs(position);
        inferframe_decode_step_baseline(baseline_out, query, key, value, kcache, vcache, scores, inv_freq, &config, 0,
                                        position);
    }
    for (rep = 0; rep < REPEATS; rep++) {
        double start;

        for (position = CONTEXT; position < CONTEXT + STEPS; position++) {
            inputs(position);
            start = now_seconds();
            inferframe_decode_step_baseline(baseline_out, query, key, value, kcache, vcache, scores, inv_freq, &config,
                                            0, position);
            baseline_time += now_seconds() - start;
        }
        for (position = CONTEXT; position < CONTEXT + STEPS; position++) {
            inputs(position);
            start = now_seconds();
            inferframe_decode_step(candidate_out, query, key, value, kcache, vcache, scores, inv_freq, &config, 0,
                                   position);
            candidate_time += now_seconds() - start;
        }
    }
    if (memcmp(baseline_out, candidate_out, sizeof(baseline_out)) != 0) {
        size_t head;

        /* Fused decode may reassociate floats; the issue bounds that drift. */
        for (head = 0; head < D; head++) {
            if (!(fabsf(baseline_out[head] - candidate_out[head]) <= 1e-4f)) {
                fprintf(stderr, "decode-perf: current path changed the decode output at %zu (%g vs %g)\n", head,
                        (double)candidate_out[head], (double)baseline_out[head]);
                return 1;
            }
        }
    }
    printf("decode: sequential %.1f tok/s, current %.1f tok/s, ratio %.2fx\n",
           (double)(STEPS * REPEATS) / baseline_time, (double)(STEPS * REPEATS) / candidate_time,
           baseline_time / candidate_time);
    return 0;
}
