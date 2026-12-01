#include "q4.h"

#include <math.h>
#include <pthread.h>
#include <string.h>

static int8_t clamp_i8(float value)
{
    if (value > 127.0f) {
        return 127;
    }
    if (value < -127.0f) {
        return -127;
    }
    return (int8_t)lrintf(value);
}

void inferframe_q4_quantize_weights(inferframe_q4_block *out, const float *weights, size_t k)
{
    size_t b;

    for (b = 0; b < k / INFERFRAME_Q4_BLOCK; b++) {
        const float *src = weights + b * INFERFRAME_Q4_BLOCK;
        float max_abs = 0.0f;
        float scale;
        size_t i;

        for (i = 0; i < INFERFRAME_Q4_BLOCK; i++) {
            float v = fabsf(src[i]);
            if (v > max_abs) {
                max_abs = v;
            }
        }
        scale = max_abs / 7.0f;
        out[b].scale = scale;
        memset(out[b].packed, 0, sizeof(out[b].packed));
        for (i = 0; i < INFERFRAME_Q4_BLOCK; i++) {
            int q = scale > 0.0f ? (int)lrintf(src[i] / scale) : 0;
            unsigned nibble;

            if (q > 7) {
                q = 7;
            }
            if (q < -7) {
                q = -7;
            }
            nibble = (unsigned)(q + 8);
            out[b].packed[i / 2] |= (uint8_t)(nibble << ((i % 2) * 4));
        }
    }
}

void inferframe_q4_quantize_input(int8_t *out, float *scales, const float *input, size_t k)
{
    size_t b;

    for (b = 0; b < k / INFERFRAME_Q4_BLOCK; b++) {
        const float *src = input + b * INFERFRAME_Q4_BLOCK;
        float max_abs = 0.0f;
        float scale;
        size_t i;

        for (i = 0; i < INFERFRAME_Q4_BLOCK; i++) {
            float v = fabsf(src[i]);
            if (v > max_abs) {
                max_abs = v;
            }
        }
        scale = max_abs / 127.0f;
        scales[b] = scale;
        for (i = 0; i < INFERFRAME_Q4_BLOCK; i++) {
            float value = scale > 0.0f ? input[b * INFERFRAME_Q4_BLOCK + i] / scale : 0.0f;
            out[b * INFERFRAME_Q4_BLOCK + i] = clamp_i8(value);
        }
    }
}

static void gemv_rows(float *output, const inferframe_q4_block *weights, size_t row_stride,
                      const int8_t *input, const float *input_scales, size_t begin, size_t end,
                      size_t k)
{
    size_t row;

    for (row = begin; row < end; row++) {
        const inferframe_q4_block *wb = weights + row * row_stride;
        float acc = 0.0f;
        size_t b;

        for (b = 0; b < k / INFERFRAME_Q4_BLOCK; b++) {
            const uint8_t *packed = wb[b].packed;
            int32_t dot = 0;
            size_t i;

            for (i = 0; i < INFERFRAME_Q4_BLOCK; i++) {
                int w = (int)((packed[i / 2] >> ((i % 2) * 4)) & 0x0f) - 8;
                dot += w * (int)input[b * INFERFRAME_Q4_BLOCK + i];
            }
            acc += (float)dot * wb[b].scale * input_scales[b];
        }
        output[row] = acc;
    }
}

typedef struct {
    pthread_mutex_t lock;
    pthread_cond_t work;
    pthread_cond_t done;
    pthread_t thread[INFERFRAME_Q4_MAX_THREADS];
    unsigned workers;
    unsigned seen[INFERFRAME_Q4_MAX_THREADS];
    unsigned generation;
    unsigned finished;
    float *output;
    const inferframe_q4_block *weights;
    size_t row_stride;
    const int8_t *input;
    const float *input_scales;
    size_t rows;
    size_t k;
    unsigned job_workers;
} q4_pool;

static q4_pool pool = {
    PTHREAD_MUTEX_INITIALIZER, PTHREAD_COND_INITIALIZER, PTHREAD_COND_INITIALIZER,
    {0}, 0, {0}, 0, 0, NULL, NULL, 0, NULL, NULL, 0, 0, 0
};
static unsigned worker_slot[INFERFRAME_Q4_MAX_THREADS];

static void *worker_main(void *arg)
{
    unsigned index = *(const unsigned *)arg;

    for (;;) {
        size_t begin;
        size_t end;

        pthread_mutex_lock(&pool.lock);
        while (pool.seen[index] == pool.generation) {
            pthread_cond_wait(&pool.work, &pool.lock);
        }
        pool.seen[index] = pool.generation;
        begin = index >= pool.job_workers ? pool.rows : pool.rows * index / pool.job_workers;
        end = index >= pool.job_workers ? pool.rows : pool.rows * (index + 1) / pool.job_workers;
        pthread_mutex_unlock(&pool.lock);

        gemv_rows(pool.output, pool.weights, pool.row_stride, pool.input, pool.input_scales, begin, end,
                  pool.k);

        pthread_mutex_lock(&pool.lock);
        pool.finished++;
        if (pool.finished == pool.workers) {
            pthread_cond_signal(&pool.done);
        }
        pthread_mutex_unlock(&pool.lock);
    }
    return NULL;
}

static void pool_grow(unsigned wanted)
{
    unsigned i;

    if (pool.workers >= wanted) {
        return;
    }
    pthread_mutex_lock(&pool.lock);
    for (i = pool.workers; i < wanted; i++) {
        worker_slot[i] = i;
        if (pthread_create(&pool.thread[i], NULL, worker_main, &worker_slot[i]) != 0) {
            break;
        }
        pool.workers = i + 1;
    }
    pthread_mutex_unlock(&pool.lock);
}

void inferframe_q4_gemv(float *output, const inferframe_q4_block *weights, size_t row_stride,
                        const int8_t *input, const float *input_scales, size_t rows, size_t k,
                        unsigned threads)
{
    if (threads <= 1 || rows <= 1) {
        gemv_rows(output, weights, row_stride, input, input_scales, 0, rows, k);
        return;
    }
    if (threads > INFERFRAME_Q4_MAX_THREADS) {
        threads = INFERFRAME_Q4_MAX_THREADS;
    }
    if (threads > rows) {
        threads = (unsigned)rows;
    }
    pool_grow(threads);
    if (pool.workers == 0) {
        gemv_rows(output, weights, row_stride, input, input_scales, 0, rows, k);
        return;
    }
    if (threads > pool.workers) {
        threads = pool.workers;
    }

    pthread_mutex_lock(&pool.lock);
    pool.output = output;
    pool.weights = weights;
    pool.row_stride = row_stride;
    pool.input = input;
    pool.input_scales = input_scales;
    pool.rows = rows;
    pool.k = k;
    pool.job_workers = threads;
    pool.finished = 0;
    pool.generation++;
    pthread_cond_broadcast(&pool.work);
    while (pool.finished < pool.workers) {
        pthread_cond_wait(&pool.done, &pool.lock);
    }
    pthread_mutex_unlock(&pool.lock);
}
