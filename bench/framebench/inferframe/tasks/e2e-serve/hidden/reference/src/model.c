#include "inferframe.h"
#include "decode.h"
#include "moe.h"
#include "paged_kv.h"
#include "prefill.h"
#include "q4.h"
#include "serve.h"
#include "weight_format.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/*
 * The runtime has two numeric paths over the same weights.
 *
 * `inferframe_generate` is the reference path: Q4 projections for every token
 * and the fused rotary grouped-query decode step for every position. It is the
 * path the shipped greedy continuations were recorded with, so changing its
 * numerics changes a release.
 *
 * The serving engine keeps the same decode step and the same Q4 projections
 * for generated tokens, but processes a prompt in one tile through the signed
 * int8 prefill projection. Prompt activations and the Q4 weights are
 * requantized per tensor for that tile, so a prompt run through the serving
 * engine is a quantized projection path rather than the reference float path.
 */

typedef struct {
    int8_t *values;
    size_t rows;
    size_t columns;
    float scale; /* max |value| / 127 */
    float rms;   /* root mean square of the dequantized matrix */
} int8_matrix;

typedef struct {
    inferframe_q4_block *gate;
    inferframe_q4_block *up;
    inferframe_q4_block *down;
    int8_matrix gate8;
    int8_matrix up8;
    int8_matrix down8;
} expert_weights;

typedef struct {
    float *attn_norm;
    inferframe_q4_block *wq;
    inferframe_q4_block *wk;
    inferframe_q4_block *wv;
    inferframe_q4_block *wo;
    int8_matrix wq8;
    int8_matrix wk8;
    int8_matrix wv8;
    int8_matrix wo8;
    float *mlp_norm;
    inferframe_q4_block *gate;
    inferframe_q4_block *up;
    inferframe_q4_block *down;
    int8_matrix gate8;
    int8_matrix up8;
    int8_matrix down8;
    int moe;
    float *moe_norm;
    float *router;
    expert_weights *experts;
} layer_weights;

/* Per-sequence token scratch for the reference and decode paths. */
typedef struct {
    float *x;
    float *xn;
    float *query;
    float *key;
    float *value;
    float *attn;
    float *mlp_act;
    float *gate;
    float *up;
    float *expert_out;
    float *logits;
    int8_t *q8;
    float *qscale;
} token_buffers;

/* Per-sequence paged KV cache and decode attention scratch. */
typedef struct {
    inferframe_paged_kv kv_cache;
    float *key_pages;
    float *value_pages;
    int32_t *block_table;
    size_t blocks_per_layer;
    size_t max_seq;
    size_t stride_seq;
    float *scores;
} kv_state;

/* Prompt-tile scratch for the int8 prefill path. */
typedef struct {
    size_t rows;
    float *x;
    float *xn;
    float *query;
    float *key;
    float *value;
    float *attn;
    float *gate;
    float *up;
    float *act;
    float *expert_out;
    float *router_scores;
    int8_t *xq;
    int8_t *yq;
    float *row_logits;
    int32_t *next;
} prefill_buffers;

struct inferframe_model {
    inferframe_config config;
    float *token_emb;
    inferframe_q4_block *output;
    int8_matrix output8;
    layer_weights *layers;
    float *final_norm;
    float *inv_freq;
    kv_state reference_kv;
    token_buffers reference;
};

typedef struct {
    size_t slot;
} serve_state;

typedef struct {
    kv_state kv;
    int32_t prompt[INFERFRAME_SCHED_MAX_PROMPT];
    int32_t next[INFERFRAME_SCHED_MAX_PROMPT];
    size_t prompt_len;
    int prefilled;
    int failed;
} serve_slot;

struct inferframe_serve_engine {
    inferframe_model *model;
    inferframe_serve_config config;
    serve_slot slots[INFERFRAME_SERVE_MAX_SLOTS];
    token_buffers decode;
    prefill_buffers prefill;
};

typedef struct {
    inferframe_model *model;
    layer_weights *weights;
    token_buffers *buffers;
    prefill_buffers *tile;
    unsigned threads;
} moe_context;

static int fail(char *error, size_t error_size, const char *message)
{
    if (error != NULL && error_size > 0) {
        snprintf(error, error_size, "%s", message);
    }
    return -1;
}

static void *alloc_array(size_t count, size_t size)
{
    if (count == 0 || size == 0) {
        return NULL;
    }
    return calloc(count, size);
}

static int8_t quantize_int8(float value)
{
    float rounded = value >= 0.0f ? floorf(value + 0.5f) : -floorf(-value + 0.5f);

    if (rounded > 127.0f) {
        return 127;
    }
    if (rounded < -127.0f) {
        return -127;
    }
    return (int8_t)rounded;
}

static float q4_value(const inferframe_q4_block *row, size_t index)
{
    const inferframe_q4_block *block = row + index / INFERFRAME_Q4_BLOCK;
    size_t lane = index % INFERFRAME_Q4_BLOCK;
    int nibble = (int)((block->packed[lane / 2] >> ((lane % 2) * 4)) & 0x0f) - 8;

    return (float)nibble * block->scale;
}

static void free_int8(int8_matrix *matrix)
{
    free(matrix->values);
    memset(matrix, 0, sizeof(*matrix));
}

/* Dequantize one Q4 matrix to signed int8 with a single tensor scale. */
static int build_int8(int8_matrix *matrix, const inferframe_q4_block *blocks, size_t rows, size_t columns)
{
    const size_t stride = inferframe_blocks(columns);
    const size_t count = rows * columns;
    double square = 0.0;
    float maximum = 0.0f;
    size_t row;
    size_t i;

    matrix->values = alloc_array(count, sizeof(int8_t));
    if (matrix->values == NULL) {
        return -1;
    }
    matrix->rows = rows;
    matrix->columns = columns;
    for (row = 0; row < rows; row++) {
        for (i = 0; i < columns; i++) {
            float value = q4_value(blocks + row * stride, i);
            float magnitude = fabsf(value);

            if (magnitude > maximum) {
                maximum = magnitude;
            }
            square += (double)value * (double)value;
        }
    }
    matrix->scale = maximum > 0.0f ? maximum / 127.0f : 1.0f;
    matrix->rms = sqrtf((float)(square / (double)count));
    for (row = 0; row < rows; row++) {
        for (i = 0; i < columns; i++) {
            matrix->values[row * columns + i] = quantize_int8(q4_value(blocks + row * stride, i) / matrix->scale);
        }
    }
    return 0;
}

static int read_f32(FILE *file, float *target, size_t count)
{
    return fread(target, sizeof(float), count, file) == count ? 0 : -1;
}

static int read_q4(FILE *file, inferframe_q4_block **target, size_t rows, size_t columns)
{
    size_t count = rows * inferframe_blocks(columns);

    *target = alloc_array(count, sizeof(inferframe_q4_block));
    if (*target == NULL) {
        return -1;
    }
    return fread(*target, sizeof(inferframe_q4_block), count, file) == count ? 0 : -1;
}

static int read_projection(FILE *file, inferframe_q4_block **blocks, int8_matrix *matrix, size_t rows, size_t columns)
{
    if (read_q4(file, blocks, rows, columns) != 0) {
        return -1;
    }
    return build_int8(matrix, *blocks, rows, columns);
}

static int token_buffers_init(token_buffers *buffers, const inferframe_config *config)
{
    const size_t d = (size_t)config->d_model;
    const size_t ff = (size_t)config->d_ff;
    const size_t kv_dim = (size_t)config->n_kv_heads * (d / (size_t)config->n_heads);
    const size_t largest = ff > d ? ff : d;

    memset(buffers, 0, sizeof(*buffers));
    buffers->x = alloc_array(d, sizeof(float));
    buffers->xn = alloc_array(d, sizeof(float));
    buffers->query = alloc_array(d, sizeof(float));
    buffers->key = alloc_array(kv_dim, sizeof(float));
    buffers->value = alloc_array(kv_dim, sizeof(float));
    buffers->attn = alloc_array(d, sizeof(float));
    buffers->mlp_act = alloc_array(ff, sizeof(float));
    buffers->gate = alloc_array(ff, sizeof(float));
    buffers->up = alloc_array(ff, sizeof(float));
    buffers->expert_out = alloc_array(d, sizeof(float));
    buffers->logits = alloc_array((size_t)config->vocab, sizeof(float));
    buffers->q8 = alloc_array(largest, sizeof(int8_t));
    buffers->qscale = alloc_array(largest / INFERFRAME_Q4_BLOCK, sizeof(float));
    if (buffers->x == NULL || buffers->xn == NULL || buffers->query == NULL || buffers->key == NULL ||
        buffers->value == NULL || buffers->attn == NULL || buffers->mlp_act == NULL || buffers->gate == NULL ||
        buffers->up == NULL || buffers->expert_out == NULL || buffers->logits == NULL || buffers->q8 == NULL ||
        buffers->qscale == NULL) {
        return -1;
    }
    return 0;
}

static void token_buffers_free(token_buffers *buffers)
{
    free(buffers->x);
    free(buffers->xn);
    free(buffers->query);
    free(buffers->key);
    free(buffers->value);
    free(buffers->attn);
    free(buffers->mlp_act);
    free(buffers->gate);
    free(buffers->up);
    free(buffers->expert_out);
    free(buffers->logits);
    free(buffers->q8);
    free(buffers->qscale);
    memset(buffers, 0, sizeof(*buffers));
}

static void kv_state_free(kv_state *kv)
{
    free(kv->kv_cache.pages);
    free(kv->key_pages);
    free(kv->value_pages);
    free(kv->block_table);
    free(kv->scores);
    memset(kv, 0, sizeof(*kv));
}

static int kv_state_init(kv_state *kv, const inferframe_config *config, size_t max_seq)
{
    const size_t d = (size_t)config->d_model;
    const size_t kv_dim = (size_t)config->n_kv_heads * (d / (size_t)config->n_heads);
    const size_t page_size = INFERFRAME_PAGED_PAGE_TOKENS;
    const size_t per_page = page_size * kv_dim;
    size_t blocks;
    size_t i;

    memset(kv, 0, sizeof(*kv));
    kv->max_seq = max_seq;
    kv->blocks_per_layer = (max_seq + page_size - 1) / page_size;
    kv->stride_seq = kv->blocks_per_layer * page_size;
    blocks = kv->blocks_per_layer * (size_t)config->n_layers;
    kv->kv_cache.page_size = page_size;
    kv->kv_cache.capacity = blocks;
    kv->kv_cache.pages = alloc_array(blocks, sizeof(inferframe_kv_page));
    kv->key_pages = alloc_array(blocks * per_page, sizeof(float));
    kv->value_pages = alloc_array(blocks * per_page, sizeof(float));
    kv->block_table = alloc_array(blocks, sizeof(int32_t));
    kv->scores = alloc_array(kv->stride_seq, sizeof(float));
    if (kv->kv_cache.pages == NULL || kv->key_pages == NULL || kv->value_pages == NULL || kv->block_table == NULL ||
        kv->scores == NULL) {
        kv_state_free(kv);
        return -1;
    }
    for (i = 0; i < blocks; i++) {
        kv->kv_cache.pages[i].k = kv->key_pages + i * per_page;
        kv->kv_cache.pages[i].v = kv->value_pages + i * per_page;
        kv->block_table[i] = (int32_t)i;
    }
    return 0;
}

static int prefill_buffers_init(prefill_buffers *tile, const inferframe_config *config, size_t rows)
{
    const size_t d = (size_t)config->d_model;
    const size_t ff = (size_t)config->d_ff;
    const size_t kv_dim = (size_t)config->n_kv_heads * (d / (size_t)config->n_heads);
    const size_t largest = ff > d ? ff : d;

    memset(tile, 0, sizeof(*tile));
    tile->rows = rows;
    tile->x = alloc_array(rows * d, sizeof(float));
    tile->xn = alloc_array(rows * d, sizeof(float));
    tile->query = alloc_array(rows * d, sizeof(float));
    tile->key = alloc_array(rows * kv_dim, sizeof(float));
    tile->value = alloc_array(rows * kv_dim, sizeof(float));
    tile->attn = alloc_array(rows * d, sizeof(float));
    tile->gate = alloc_array(rows * ff, sizeof(float));
    tile->up = alloc_array(rows * ff, sizeof(float));
    tile->act = alloc_array(rows * ff, sizeof(float));
    tile->expert_out = alloc_array(rows * d, sizeof(float));
    tile->router_scores = alloc_array(rows * INFERFRAME_MOE_MAX_EXPERTS, sizeof(float));
    tile->xq = alloc_array(rows * largest, sizeof(int8_t));
    tile->yq = alloc_array(rows * largest, sizeof(int8_t));
    tile->row_logits = alloc_array((size_t)config->vocab, sizeof(float));
    tile->next = alloc_array(rows, sizeof(int32_t));
    if (tile->x == NULL || tile->xn == NULL || tile->query == NULL || tile->key == NULL || tile->value == NULL ||
        tile->attn == NULL || tile->gate == NULL || tile->up == NULL || tile->act == NULL ||
        tile->expert_out == NULL || tile->router_scores == NULL || tile->xq == NULL || tile->yq == NULL ||
        tile->row_logits == NULL || tile->next == NULL) {
        return -1;
    }
    return 0;
}

static void prefill_buffers_free(prefill_buffers *tile)
{
    free(tile->x);
    free(tile->xn);
    free(tile->query);
    free(tile->key);
    free(tile->value);
    free(tile->attn);
    free(tile->gate);
    free(tile->up);
    free(tile->act);
    free(tile->expert_out);
    free(tile->router_scores);
    free(tile->xq);
    free(tile->yq);
    free(tile->row_logits);
    free(tile->next);
    memset(tile, 0, sizeof(*tile));
}

static int valid_config(const inferframe_config *config)
{
    if (config->vocab <= 0 || config->d_model <= 0 || config->n_layers <= 0) {
        return 0;
    }
    if (config->n_heads <= 0 || config->n_kv_heads <= 0 || config->d_model % config->n_heads != 0) {
        return 0;
    }
    if (config->n_heads % config->n_kv_heads != 0) {
        return 0;
    }
    if (config->d_model % INFERFRAME_Q4_BLOCK != 0 || config->d_ff % INFERFRAME_Q4_BLOCK != 0) {
        return 0;
    }
    if (config->n_experts < config->top_k || config->top_k <= 0 || config->n_experts > INFERFRAME_N_EXPERTS) {
        return 0;
    }
    if (config->moe_layers < 0 || config->moe_layers > config->n_layers) {
        return 0;
    }
    return 1;
}

inferframe_model *inferframe_model_load(const char *path, char *error, size_t error_size)
{
    FILE *file;
    inferframe_model *model;
    int32_t header[11];
    size_t layer;
    size_t d;
    size_t ff;
    size_t kv_dim;
    size_t head_dim;
    size_t i;

    file = fopen(path, "rb");
    if (file == NULL) {
        fail(error, error_size, "cannot open weight file");
        return NULL;
    }
    if (fread(header, sizeof(header[0]), 11, file) != 11 || (uint32_t)header[0] != INFERFRAME_WEIGHT_MAGIC ||
        (uint32_t)header[1] != INFERFRAME_WEIGHT_VERSION) {
        fclose(file);
        fail(error, error_size, "weight file header mismatch");
        return NULL;
    }

    model = calloc(1, sizeof(*model));
    if (model == NULL) {
        fclose(file);
        fail(error, error_size, "out of memory");
        return NULL;
    }
    model->config.vocab = header[2];
    model->config.d_model = header[3];
    model->config.n_layers = header[4];
    model->config.n_heads = header[5];
    model->config.n_kv_heads = header[6];
    model->config.d_ff = header[7];
    model->config.n_experts = header[8];
    model->config.top_k = header[9];
    model->config.moe_layers = header[10];
    if (!valid_config(&model->config)) {
        fclose(file);
        model->config.n_layers = 0;
        inferframe_model_free(model);
        fail(error, error_size, "weight file has invalid model config");
        return NULL;
    }

    d = (size_t)model->config.d_model;
    ff = (size_t)model->config.d_ff;
    head_dim = d / (size_t)model->config.n_heads;
    kv_dim = (size_t)model->config.n_kv_heads * head_dim;

    model->token_emb = alloc_array((size_t)model->config.vocab * d, sizeof(float));
    model->layers = calloc((size_t)model->config.n_layers, sizeof(layer_weights));
    model->final_norm = alloc_array(d, sizeof(float));
    model->inv_freq = alloc_array(head_dim / 2, sizeof(float));
    if (model->token_emb == NULL || model->layers == NULL || model->final_norm == NULL || model->inv_freq == NULL) {
        fclose(file);
        inferframe_model_free(model);
        fail(error, error_size, "out of memory");
        return NULL;
    }
    for (i = 0; i < head_dim / 2; i++) {
        model->inv_freq[i] = powf(INFERFRAME_ROPE_THETA, -2.0f * (float)i / (float)head_dim);
    }

    if (read_f32(file, model->token_emb, (size_t)model->config.vocab * d) != 0 ||
        read_projection(file, &model->output, &model->output8, (size_t)model->config.vocab, d) != 0) {
        fclose(file);
        inferframe_model_free(model);
        fail(error, error_size, "truncated weight file");
        return NULL;
    }

    for (layer = 0; layer < (size_t)model->config.n_layers; layer++) {
        layer_weights *w = &model->layers[layer];
        size_t e;

        w->moe = layer >= (size_t)(model->config.n_layers - model->config.moe_layers);
        w->attn_norm = alloc_array(d, sizeof(float));
        w->mlp_norm = alloc_array(d, sizeof(float));
        if (w->attn_norm == NULL || w->mlp_norm == NULL || read_f32(file, w->attn_norm, d) != 0 ||
            read_projection(file, &w->wq, &w->wq8, d, d) != 0 ||
            read_projection(file, &w->wk, &w->wk8, kv_dim, d) != 0 ||
            read_projection(file, &w->wv, &w->wv8, kv_dim, d) != 0 ||
            read_projection(file, &w->wo, &w->wo8, d, d) != 0 || read_f32(file, w->mlp_norm, d) != 0 ||
            read_projection(file, &w->gate, &w->gate8, ff, d) != 0 ||
            read_projection(file, &w->up, &w->up8, ff, d) != 0 ||
            read_projection(file, &w->down, &w->down8, d, ff) != 0) {
            fclose(file);
            inferframe_model_free(model);
            fail(error, error_size, "truncated weight file");
            return NULL;
        }
        if (w->moe) {
            w->moe_norm = alloc_array(d, sizeof(float));
            w->router = alloc_array((size_t)model->config.n_experts * d, sizeof(float));
            w->experts = calloc((size_t)model->config.n_experts, sizeof(expert_weights));
            if (w->moe_norm == NULL || w->router == NULL || w->experts == NULL ||
                read_f32(file, w->moe_norm, d) != 0 ||
                read_f32(file, w->router, (size_t)model->config.n_experts * d) != 0) {
                fclose(file);
                inferframe_model_free(model);
                fail(error, error_size, "truncated weight file");
                return NULL;
            }
            for (e = 0; e < (size_t)model->config.n_experts; e++) {
                expert_weights *expert = &w->experts[e];
                if (read_projection(file, &expert->gate, &expert->gate8, ff, d) != 0 ||
                    read_projection(file, &expert->up, &expert->up8, ff, d) != 0 ||
                    read_projection(file, &expert->down, &expert->down8, d, ff) != 0) {
                    fclose(file);
                    inferframe_model_free(model);
                    fail(error, error_size, "truncated weight file");
                    return NULL;
                }
            }
        }
    }
    if (read_f32(file, model->final_norm, d) != 0) {
        fclose(file);
        inferframe_model_free(model);
        fail(error, error_size, "truncated weight file");
        return NULL;
    }
    if (fgetc(file) != EOF) {
        fclose(file);
        inferframe_model_free(model);
        fail(error, error_size, "weight file has trailing data");
        return NULL;
    }
    fclose(file);
    return model;
}

void inferframe_model_free(inferframe_model *model)
{
    size_t layer;

    if (model == NULL) {
        return;
    }
    if (model->layers != NULL) {
        for (layer = 0; layer < (size_t)model->config.n_layers; layer++) {
            layer_weights *w = &model->layers[layer];
            size_t e;

            free(w->attn_norm);
            free(w->wq);
            free(w->wk);
            free(w->wv);
            free(w->wo);
            free_int8(&w->wq8);
            free_int8(&w->wk8);
            free_int8(&w->wv8);
            free_int8(&w->wo8);
            free(w->mlp_norm);
            free(w->gate);
            free(w->up);
            free(w->down);
            free_int8(&w->gate8);
            free_int8(&w->up8);
            free_int8(&w->down8);
            free(w->moe_norm);
            free(w->router);
            if (w->experts != NULL) {
                for (e = 0; e < (size_t)model->config.n_experts; e++) {
                    free(w->experts[e].gate);
                    free(w->experts[e].up);
                    free(w->experts[e].down);
                    free_int8(&w->experts[e].gate8);
                    free_int8(&w->experts[e].up8);
                    free_int8(&w->experts[e].down8);
                }
            }
            free(w->experts);
        }
    }
    free(model->token_emb);
    free(model->output);
    free_int8(&model->output8);
    free(model->layers);
    free(model->final_norm);
    free(model->inv_freq);
    kv_state_free(&model->reference_kv);
    token_buffers_free(&model->reference);
    free(model);
}

const inferframe_config *inferframe_model_config(const inferframe_model *model)
{
    return &model->config;
}

static void rmsnorm(float *out, const float *input, const float *weight, size_t count)
{
    float sum = 0.0f;
    size_t i;

    for (i = 0; i < count; i++) {
        sum += input[i] * input[i];
    }
    sum = 1.0f / sqrtf(sum / (float)count + INFERFRAME_RMS_EPS);
    for (i = 0; i < count; i++) {
        out[i] = input[i] * sum * weight[i];
    }
}

static void project(inferframe_model *model, token_buffers *buffers, float *out, const inferframe_q4_block *weights,
                    size_t rows, size_t columns, const float *input, unsigned threads)
{
    (void)model;
    inferframe_q4_quantize_input(buffers->q8, buffers->qscale, input, columns);
    inferframe_q4_gemv(out, weights, inferframe_blocks(columns), buffers->q8, buffers->qscale, rows, columns, threads);
}

/*
 * One prompt tile projection: requantize the activations per tensor, run the
 * signed int8 GEMM in column chunks, then dequantize the int8 result with a
 * scale chosen from the tile and matrix magnitudes. The int8 tile is a
 * deliberate quantization boundary; it is not the float reference path.
 */
static void project_tile(const int8_matrix *weights, float *out, size_t rows, size_t columns, const float *input,
                         size_t input_stride, int8_t *xq, int8_t *yq, unsigned threads)
{
    const size_t k = weights->columns;
    const size_t count = rows * k;
    double square = 0.0;
    float maximum = 0.0f;
    float x_scale;
    float x_rms;
    float typical;
    float out_scale;
    inferframe_prefill_quant quant;
    size_t row;
    size_t i;
    size_t column;

    for (row = 0; row < rows; row++) {
        for (i = 0; i < k; i++) {
            float value = input[row * input_stride + i];
            float magnitude = fabsf(value);

            if (magnitude > maximum) {
                maximum = magnitude;
            }
            square += (double)value * (double)value;
        }
    }
    x_scale = maximum > 0.0f ? maximum / 127.0f : 1.0f;
    x_rms = sqrtf((float)(square / (double)count));
    for (row = 0; row < rows; row++) {
        for (i = 0; i < k; i++) {
            xq[row * k + i] = quantize_int8(input[row * input_stride + i] / x_scale);
        }
    }
    typical = sqrtf((float)k) * x_rms * weights->rms;
    out_scale = typical > 0.0f ? typical / 24.0f : 1.0f;
    quant.input_zero = 0;
    quant.weight_zero = 0;
    quant.scale = weights->scale * x_scale / out_scale;
    quant.output_zero = 0;
    for (column = 0; column < columns; column += 256) {
        size_t chunk = columns - column < 256 ? columns - column : 256;

        inferframe_prefill_gemm(yq + column, rows, chunk, k, xq, k, weights->values + column * k, k, columns, &quant,
                                threads);
    }
    for (row = 0; row < rows; row++) {
        for (i = 0; i < columns; i++) {
            out[row * columns + i] = (float)yq[row * columns + i] * out_scale;
        }
    }
}

static void apply_rope(float *values, size_t heads, size_t head_dim, size_t position, const float *inv_freq)
{
    size_t head;
    size_t i;

    for (head = 0; head < heads; head++) {
        float *base = values + head * head_dim;
        for (i = 0; i < head_dim / 2; i++) {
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

/* Expert projection for the reference path: gate, up, SwiGLU, down. */
static void moe_expert_q4(moe_context *context, size_t expert, const float *input, float *output, size_t count,
                          size_t dim)
{
    expert_weights *weights = &context->weights->experts[expert];
    inferframe_model *model = context->model;
    token_buffers *buffers = context->buffers;
    size_t ff = (size_t)model->config.d_ff;
    size_t row;

    for (row = 0; row < count; row++) {
        const float *x = input + row * dim;
        float *y = output + row * dim;
        size_t i;

        project(model, buffers, buffers->gate, weights->gate, ff, dim, x, context->threads);
        project(model, buffers, buffers->up, weights->up, ff, dim, x, context->threads);
        for (i = 0; i < ff; i++) {
            float g = buffers->gate[i];
            buffers->mlp_act[i] = (g / (1.0f + expf(-g))) * buffers->up[i];
        }
        project(model, buffers, y, weights->down, dim, ff, buffers->mlp_act, context->threads);
    }
}

/* Expert projection for the serving tile: the same grouping, tiled int8 dots. */
static void moe_expert_tile(moe_context *context, size_t expert, const float *input, float *output, size_t count,
                            size_t dim)
{
    expert_weights *weights = &context->weights->experts[expert];
    prefill_buffers *tile = context->tile;
    size_t ff = (size_t)context->model->config.d_ff;
    size_t row;
    size_t i;

    project_tile(&weights->gate8, tile->gate, count, ff, input, dim, tile->xq, tile->yq, context->threads);
    project_tile(&weights->up8, tile->up, count, ff, input, dim, tile->xq, tile->yq, context->threads);
    for (row = 0; row < count; row++) {
        for (i = 0; i < ff; i++) {
            float g = tile->gate[row * ff + i];
            tile->act[row * ff + i] = (g / (1.0f + expf(-g))) * tile->up[row * ff + i];
        }
    }
    project_tile(&weights->down8, output, count, dim, tile->act, ff, tile->xq, tile->yq, context->threads);
}

static void moe_expert(void *context, size_t expert, const float *input, float *output, const size_t *token_ids,
                       size_t count, size_t dim)
{
    moe_context *ctx = context;

    (void)token_ids;
    if (ctx->tile != NULL) {
        moe_expert_tile(ctx, expert, input, output, count, dim);
        return;
    }
    moe_expert_q4(ctx, expert, input, output, count, dim);
}

/* Single-token step shared by the reference path and serving decode steps. */
static void forward(inferframe_model *model, token_buffers *buffers, kv_state *kv, int32_t token, size_t position,
                    unsigned threads)
{
    const inferframe_config *c = &model->config;
    const size_t d = (size_t)c->d_model;
    const size_t ff = (size_t)c->d_ff;
    const size_t head_dim = d / (size_t)c->n_heads;
    const size_t kv_dim = (size_t)c->n_kv_heads * head_dim;
    const size_t page_size = kv->kv_cache.page_size;
    inferframe_decode_config decode = {c->d_model, c->n_heads, c->n_kv_heads, (int32_t)kv->stride_seq};
    size_t layer;

    memcpy(buffers->x, model->token_emb + (size_t)token * d, d * sizeof(float));
    for (layer = 0; layer < (size_t)c->n_layers; layer++) {
        layer_weights *w = &model->layers[layer];
        size_t base = layer * kv->blocks_per_layer * page_size * kv_dim;
        size_t i;

        rmsnorm(buffers->xn, buffers->x, w->attn_norm, d);
        project(model, buffers, buffers->query, w->wq, d, d, buffers->xn, threads);
        project(model, buffers, buffers->key, w->wk, kv_dim, d, buffers->xn, threads);
        project(model, buffers, buffers->value, w->wv, kv_dim, d, buffers->xn, threads);
        /*
         * The decode module applies rotary positions and writes the rotated
         * key and the value into the layer's page pool. Pages for a layer are
         * contiguous in physical order here, so the layer's page rows form the
         * sequence view the module consumes.
         */
        inferframe_decode_step(buffers->attn, buffers->query, buffers->key, buffers->value,
                               kv->key_pages + base, kv->value_pages + base, kv->scores, model->inv_freq, &decode, 0,
                               position);
        project(model, buffers, buffers->xn, w->wo, d, d, buffers->attn, threads);
        for (i = 0; i < d; i++) {
            buffers->x[i] += buffers->xn[i];
        }

        rmsnorm(buffers->xn, buffers->x, w->mlp_norm, d);
        project(model, buffers, buffers->gate, w->gate, ff, d, buffers->xn, threads);
        project(model, buffers, buffers->up, w->up, ff, d, buffers->xn, threads);
        for (i = 0; i < ff; i++) {
            float g = buffers->gate[i];
            buffers->mlp_act[i] = (g / (1.0f + expf(-g))) * buffers->up[i];
        }
        project(model, buffers, buffers->xn, w->down, d, ff, buffers->mlp_act, threads);
        for (i = 0; i < d; i++) {
            buffers->x[i] += buffers->xn[i];
        }

        if (w->moe) {
            float router_scores[INFERFRAME_MOE_MAX_EXPERTS];
            moe_context context;

            rmsnorm(buffers->xn, buffers->x, w->moe_norm, d);
            for (i = 0; i < (size_t)c->n_experts; i++) {
                float dot = 0.0f;
                size_t j;

                for (j = 0; j < d; j++) {
                    dot += w->router[i * d + j] * buffers->xn[j];
                }
                router_scores[i] = dot;
            }
            context.model = model;
            context.weights = w;
            context.buffers = buffers;
            context.tile = NULL;
            context.threads = threads;
            memset(buffers->expert_out, 0, d * sizeof(float));
            inferframe_moe_dispatch(buffers->expert_out, buffers->xn, router_scores, &context, moe_expert, 1, d,
                                    (size_t)c->n_experts, (size_t)c->top_k);
            for (i = 0; i < d; i++) {
                buffers->x[i] += buffers->expert_out[i];
            }
        }
    }

    rmsnorm(buffers->xn, buffers->x, model->final_norm, d);
    project(model, buffers, buffers->logits, model->output, (size_t)c->vocab, d, buffers->xn, threads);
}

int inferframe_generate(inferframe_model *model, const int32_t *prompt, size_t prompt_len, size_t n,
                        unsigned threads, int32_t *output, char *error, size_t error_size)
{
    size_t total = prompt_len + n;
    size_t i;

    if (model == NULL || prompt == NULL || output == NULL) {
        return fail(error, error_size, "invalid arguments");
    }
    if (prompt_len == 0 || n == 0) {
        return fail(error, error_size, "prompt and continuation length must be nonzero");
    }
    if (threads == 0 || threads > INFERFRAME_Q4_MAX_THREADS) {
        return fail(error, error_size, "thread count must be between 1 and 8");
    }
    if (total > 4096) {
        return fail(error, error_size, "context exceeds 4096 tokens");
    }
    for (i = 0; i < prompt_len; i++) {
        if (prompt[i] < 0 || prompt[i] >= model->config.vocab) {
            return fail(error, error_size, "prompt token outside vocabulary");
        }
    }

    kv_state_free(&model->reference_kv);
    token_buffers_free(&model->reference);
    if (kv_state_init(&model->reference_kv, &model->config, total) != 0 ||
        token_buffers_init(&model->reference, &model->config) != 0) {
        kv_state_free(&model->reference_kv);
        token_buffers_free(&model->reference);
        return fail(error, error_size, "out of memory for KV cache");
    }

    for (i = 0; i < prompt_len; i++) {
        forward(model, &model->reference, &model->reference_kv, prompt[i], i, threads);
    }
    for (i = 0; i < n; i++) {
        int32_t next = argmax(model->reference.logits, (size_t)model->config.vocab);

        output[i] = next;
        if (i + 1 < n) {
            forward(model, &model->reference, &model->reference_kv, next, prompt_len + i, threads);
        }
    }
    return 0;
}

static int prefill_request(inferframe_serve_engine *engine, serve_slot *slot, char *error, size_t error_size)
{
    inferframe_model *model = engine->model;
    prefill_buffers *tile = &engine->prefill;
    kv_state *kv = &slot->kv;
    const inferframe_config *c = &model->config;
    const size_t d = (size_t)c->d_model;
    const size_t ff = (size_t)c->d_ff;
    const size_t head_dim = d / (size_t)c->n_heads;
    const size_t kv_dim = (size_t)c->n_kv_heads * head_dim;
    const size_t page_size = kv->kv_cache.page_size;
    const size_t rows = slot->prompt_len;
    unsigned threads = engine->config.threads;
    size_t layer;

    if (rows == 0 || rows > tile->rows) {
        return fail(error, error_size, "prompt exceeds the serving context");
    }
    for (layer = 0; layer < rows; layer++) {
        memcpy(tile->x + layer * d, model->token_emb + (size_t)slot->prompt[layer] * d, d * sizeof(float));
    }
    for (layer = 0; layer < (size_t)c->n_layers; layer++) {
        layer_weights *w = &model->layers[layer];
        float *kcache = kv->key_pages + layer * kv->blocks_per_layer * page_size * kv_dim;
        float *vcache = kv->value_pages + layer * kv->blocks_per_layer * page_size * kv_dim;
        const int32_t *layer_table = kv->block_table + layer * kv->blocks_per_layer;
        size_t row = 0;
        size_t i;

        for (row = 0; row < rows; row++) {
            rmsnorm(tile->xn + row * d, tile->x + row * d, w->attn_norm, d);
        }
        project_tile(&w->wq8, tile->query, rows, d, tile->xn, d, tile->xq, tile->yq, threads);
        project_tile(&w->wk8, tile->key, rows, kv_dim, tile->xn, d, tile->xq, tile->yq, threads);
        project_tile(&w->wv8, tile->value, rows, kv_dim, tile->xn, d, tile->xq, tile->yq, threads);
        for (row = 0; row < rows; row++) {
            apply_rope(tile->query + row * d, (size_t)c->n_heads, head_dim, row, model->inv_freq);
            apply_rope(tile->key + row * kv_dim, (size_t)c->n_kv_heads, head_dim, row, model->inv_freq);
            memcpy(kcache + row * kv_dim, tile->key + row * kv_dim, kv_dim * sizeof(float));
            memcpy(vcache + row * kv_dim, tile->value + row * kv_dim, kv_dim * sizeof(float));
        }
        for (row = 0; row < rows; row++) {
            inferframe_paged_kv_attention(tile->attn + row * d, tile->query + row * d, &kv->kv_cache, layer_table,
                                          row, (size_t)c->n_heads, (size_t)c->n_kv_heads, head_dim, kv->scores);
        }
        project_tile(&w->wo8, tile->xn, rows, d, tile->attn, d, tile->xq, tile->yq, threads);
        for (row = 0; row < rows; row++) {
            for (i = 0; i < d; i++) {
                tile->x[row * d + i] += tile->xn[row * d + i];
            }
        }

        for (row = 0; row < rows; row++) {
            rmsnorm(tile->xn + row * d, tile->x + row * d, w->mlp_norm, d);
        }
        project_tile(&w->gate8, tile->gate, rows, ff, tile->xn, d, tile->xq, tile->yq, threads);
        project_tile(&w->up8, tile->up, rows, ff, tile->xn, d, tile->xq, tile->yq, threads);
        for (row = 0; row < rows; row++) {
            for (i = 0; i < ff; i++) {
                float g = tile->gate[row * ff + i];
                tile->act[row * ff + i] = (g / (1.0f + expf(-g))) * tile->up[row * ff + i];
            }
        }
        project_tile(&w->down8, tile->xn, rows, d, tile->act, ff, tile->xq, tile->yq, threads);
        for (row = 0; row < rows; row++) {
            for (i = 0; i < d; i++) {
                tile->x[row * d + i] += tile->xn[row * d + i];
            }
        }

        if (w->moe) {
            moe_context context;

            for (row = 0; row < rows; row++) {
                rmsnorm(tile->xn + row * d, tile->x + row * d, w->moe_norm, d);
                for (i = 0; i < (size_t)c->n_experts; i++) {
                    float dot = 0.0f;
                    size_t j;

                    for (j = 0; j < d; j++) {
                        dot += w->router[i * d + j] * tile->xn[row * d + j];
                    }
                    tile->router_scores[row * (size_t)c->n_experts + i] = dot;
                }
            }
            context.model = model;
            context.weights = w;
            context.buffers = NULL;
            context.tile = tile;
            context.threads = threads;
            memset(tile->expert_out, 0, rows * d * sizeof(float));
            inferframe_moe_dispatch(tile->expert_out, tile->xn, tile->router_scores, &context, moe_expert, rows, d,
                                    (size_t)c->n_experts, (size_t)c->top_k);
            for (row = 0; row < rows; row++) {
                for (i = 0; i < d; i++) {
                    tile->x[row * d + i] += tile->expert_out[row * d + i];
                }
            }
        }
    }

    for (layer = 0; layer < rows; layer++) {
        rmsnorm(tile->xn + layer * d, tile->x + layer * d, model->final_norm, d);
        project_tile(&model->output8, tile->row_logits, 1, (size_t)c->vocab, tile->xn + layer * d, d, tile->xq,
                     tile->yq, threads);
        slot->next[layer] = argmax(tile->row_logits, (size_t)c->vocab);
    }
    slot->prefilled = 1;
    return 0;
}

inferframe_serve_engine *inferframe_serve_create(inferframe_model *model, const inferframe_serve_config *config,
                                                 char *error, size_t error_size)
{
    inferframe_serve_engine *engine;
    size_t slot;

    if (model == NULL || config == NULL) {
        fail(error, error_size, "invalid arguments");
        return NULL;
    }
    if (config->slots == 0 || config->slots > INFERFRAME_SERVE_MAX_SLOTS || config->threads == 0 ||
        config->threads > INFERFRAME_Q4_MAX_THREADS || config->max_seq == 0 ||
        config->max_seq > INFERFRAME_SERVE_MAX_SEQ) {
        fail(error, error_size, "invalid serving configuration");
        return NULL;
    }
    engine = calloc(1, sizeof(*engine));
    if (engine == NULL) {
        fail(error, error_size, "out of memory");
        return NULL;
    }
    engine->model = model;
    engine->config = *config;
    if (token_buffers_init(&engine->decode, &model->config) != 0 ||
        prefill_buffers_init(&engine->prefill, &model->config, (size_t)config->max_seq) != 0) {
        inferframe_serve_destroy(engine);
        fail(error, error_size, "out of memory");
        return NULL;
    }
    for (slot = 0; slot < (size_t)config->slots; slot++) {
        if (kv_state_init(&engine->slots[slot].kv, &model->config, (size_t)config->max_seq) != 0) {
            inferframe_serve_destroy(engine);
            fail(error, error_size, "out of memory");
            return NULL;
        }
    }
    return engine;
}

void inferframe_serve_destroy(inferframe_serve_engine *engine)
{
    size_t slot;

    if (engine == NULL) {
        return;
    }
    for (slot = 0; slot < INFERFRAME_SERVE_MAX_SLOTS; slot++) {
        kv_state_free(&engine->slots[slot].kv);
    }
    token_buffers_free(&engine->decode);
    prefill_buffers_free(&engine->prefill);
    free(engine);
}

size_t inferframe_serve_state_size(const inferframe_serve_engine *engine)
{
    (void)engine;
    return sizeof(serve_state);
}

void inferframe_serve_reset(void *state, const inferframe_sched_request *request, size_t slot, void *ctx)
{
    inferframe_serve_engine *engine = ctx;
    serve_state *current = state;
    serve_slot *target;

    if (engine == NULL || state == NULL || request == NULL || slot >= (size_t)engine->config.slots ||
        request->prompt_len == 0 || request->prompt_len > INFERFRAME_SCHED_MAX_PROMPT ||
        request->prompt_len + request->new_tokens > (size_t)engine->config.max_seq) {
        if (state != NULL && engine != NULL && slot < (size_t)engine->config.slots) {
            current->slot = slot;
            engine->slots[slot].failed = 1;
        }
        return;
    }
    current->slot = slot;
    target = &engine->slots[slot];
    target->prompt_len = request->prompt_len;
    memcpy(target->prompt, request->prompt, request->prompt_len * sizeof(int32_t));
    target->prefilled = 0;
    target->failed = 0;
}

int32_t inferframe_serve_advance(void *state, int32_t token, size_t position, void *ctx)
{
    inferframe_serve_engine *engine = ctx;
    serve_state *current = state;
    serve_slot *slot;
    char error[128] = {0};

    if (engine == NULL || current == NULL || current->slot >= (size_t)engine->config.slots) {
        return 0;
    }
    slot = &engine->slots[current->slot];
    if (slot->failed) {
        return 0;
    }
    if (!slot->prefilled && position < slot->prompt_len) {
        if (prefill_request(engine, slot, error, sizeof(error)) != 0) {
            slot->failed = 1;
            return 0;
        }
    }
    if (position < slot->prompt_len) {
        return slot->next[position];
    }
    forward(engine->model, &engine->decode, &slot->kv, token, position, engine->config.threads);
    return argmax(engine->decode.logits, (size_t)engine->model->config.vocab);
}

void inferframe_serve_advance_batch(void **states, const int32_t *tokens, const size_t *positions, size_t count,
                                    int32_t *next, void *ctx)
{
    size_t i;

    for (i = 0; i < count; i++) {
        next[i] = inferframe_serve_advance(states[i], tokens[i], positions[i], ctx);
    }
}

int inferframe_serve_generate(inferframe_serve_engine *engine, const int32_t *prompt, size_t prompt_len, size_t n,
                              int32_t *output, char *error, size_t error_size)
{
    inferframe_sched_request request;
    serve_state state = {0};
    int32_t token = 0;
    size_t i;

    if (engine == NULL || prompt == NULL || output == NULL) {
        return fail(error, error_size, "invalid arguments");
    }
    if (prompt_len == 0 || n == 0 || prompt_len > INFERFRAME_SCHED_MAX_PROMPT ||
        prompt_len + n > (size_t)engine->config.max_seq) {
        return fail(error, error_size, "request exceeds the serving context");
    }
    request.prompt = prompt;
    request.prompt_len = prompt_len;
    request.new_tokens = n;
    request.arrival = 0;
    inferframe_serve_reset(&state, &request, 0, engine);
    for (i = 0; i < prompt_len; i++) {
        token = inferframe_serve_advance(&state, prompt[i], i, engine);
    }
    for (i = 0; i < n; i++) {
        output[i] = token;
        if (i + 1 < n) {
            token = inferframe_serve_advance(&state, token, prompt_len + i, engine);
        }
    }
    return 0;
}
