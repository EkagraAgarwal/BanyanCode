#include "decode.h"

#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define D 64
#define HEADS 4
#define KV_HEADS 2
#define MAX_SEQ 32
#define HEAD_DIM (D / HEADS)
#define KV_DIM (KV_HEADS * HEAD_DIM)

static float query[D];
static float key[KV_DIM];
static float value[KV_DIM];
static float inv_freq[HEAD_DIM / 2];
static float kcache[MAX_SEQ * KV_DIM];
static float vcache[MAX_SEQ * KV_DIM];
static float scores[MAX_SEQ];
static float output[D];
static float expected[D];

static void rotate(float *values, size_t heads, size_t position)
{
    size_t head;
    size_t i;

    for (head = 0; head < heads; head++) {
        float *base = values + head * HEAD_DIM;
        for (i = 0; i < HEAD_DIM / 2; i++) {
            float angle = (float)position * inv_freq[i];
            float c = cosf(angle);
            float s = sinf(angle);
            float a = base[2 * i];
            float b = base[2 * i + 1];

            base[2 * i] = a * c - b * s;
            base[2 * i + 1] = a * s + b * c;
        }
    }
}

static void reference(float *out, const float *q, size_t position)
{
    size_t head;
    size_t t;
    size_t i;

    memset(out, 0, D * sizeof(*out));
    for (head = 0; head < HEADS; head++) {
        size_t kv_head = head / (HEADS / KV_HEADS);
        float scale = 1.0f / sqrtf((float)HEAD_DIM);

        for (t = 0; t <= position; t++) {
            const float *kt = kcache + t * KV_DIM + kv_head * HEAD_DIM;
            float dot = 0.0f;

            for (i = 0; i < HEAD_DIM; i++) {
                dot += q[head * HEAD_DIM + i] * kt[i];
            }
            scores[t] = dot * scale;
        }
        {
            float max = scores[0];
            float sum = 0.0f;
            for (t = 1; t <= position; t++) {
                if (scores[t] > max) {
                    max = scores[t];
                }
            }
            for (t = 0; t <= position; t++) {
                scores[t] = expf(scores[t] - max);
                sum += scores[t];
            }
            for (t = 0; t <= position; t++) {
                scores[t] /= sum;
            }
        }
        for (t = 0; t <= position; t++) {
            const float *vt = vcache + t * KV_DIM + kv_head * HEAD_DIM;
            for (i = 0; i < HEAD_DIM; i++) {
                out[head * HEAD_DIM + i] += scores[t] * vt[i];
            }
        }
    }
}

int main(void)
{
    inferframe_decode_config config = {D, HEADS, KV_HEADS, MAX_SEQ};
    size_t position;
    size_t i;

    for (i = 0; i < HEAD_DIM / 2; i++) {
        inv_freq[i] = powf(10000.0f, -2.0f * (float)i / (float)HEAD_DIM);
    }
    for (position = 0; position < 6; position++) {
        float rotated_key[KV_DIM];
        float rotated_query[D];

        for (i = 0; i < D; i++) {
            query[i] = 0.01f * (float)((i * 13 + position * 7) % 41 - 20);
        }
        for (i = 0; i < KV_DIM; i++) {
            key[i] = 0.02f * (float)((i * 17 + position * 11) % 37 - 18);
            value[i] = 0.03f * (float)((i * 19 + position * 5) % 31 - 15);
        }
        memcpy(rotated_key, key, sizeof(key));
        memcpy(rotated_query, query, sizeof(query));
        rotate(rotated_key, KV_HEADS, position);
        rotate(rotated_query, HEADS, position);
        inferframe_decode_step(output, query, key, value, kcache, vcache, scores, inv_freq, &config, 0, position);
        memcpy(vcache + position * KV_DIM, value, sizeof(value));
        if (memcmp(kcache + position * KV_DIM, rotated_key, sizeof(rotated_key)) != 0 ||
            memcmp(query, rotated_query, sizeof(rotated_query)) != 0) {
            fprintf(stderr, "decode-test: rotary cache or coordinates differ at %zu\n", position);
            return 1;
        }
        reference(expected, rotated_query, position);
        for (i = 0; i < D; i++) {
            if (fabsf(expected[i] - output[i]) > 1e-6f) {
                fprintf(stderr, "decode-test: attention differs at %zu (%zu)\n", position, i);
                return 1;
            }
        }
    }
    printf("decode-test: ok\n");
    return 0;
}
