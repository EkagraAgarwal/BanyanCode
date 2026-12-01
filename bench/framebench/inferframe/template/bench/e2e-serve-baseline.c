#include "inferframe.h"
#include "moe.h"
#include "paged_kv.h"
#include "q4.h"
#include "weight_format.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/*
 * Frozen all-baseline engine: the complete single-request runtime this release
 * started from. The performance driver links it with the frozen scalar Q4,
 * paged attention and MoE kernels through the symbol names below; do not
 * change this file to make a measurement look better.
 *
 * The engine is compiled with its public entry points renamed:
 *   inferframe_model_load    -> inferframe_baseline_model_load
 *   inferframe_model_free    -> inferframe_baseline_model_free
 *   inferframe_model_config  -> inferframe_baseline_model_config
 *   inferframe_generate      -> inferframe_baseline_generate
 * and with the module calls redirected to the *_frozen symbols. The
 * activation quantizer is kept here so the baseline never depends on the
 * optimized module in src/.
 */

static int8_t baseline_clamp_i8(float value)
{
    if (value > 127.0f) {
        return 127;
    }
    if (value < -127.0f) {
        return -127;
    }
    return (int8_t)lrintf(value);
}

void inferframe_baseline_quantize_input(int8_t *out, float *scales, const float *input, size_t k)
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
            float value = scale > 0.0f ? src[i] / scale : 0.0f;
            out[b * INFERFRAME_Q4_BLOCK + i] = baseline_clamp_i8(value);
        }
    }
}

typedef struct {
    inferframe_q4_block *gate;
    inferframe_q4_block *up;
    inferframe_q4_block *down;
} expert_weights;

typedef struct {
    float *attn_norm;
    inferframe_q4_block *wq;
    inferframe_q4_block *wk;
    inferframe_q4_block *wv;
    inferframe_q4_block *wo;
    float *mlp_norm;
    inferframe_q4_block *gate;
    inferframe_q4_block *up;
    inferframe_q4_block *down;
    int moe;
    float *moe_norm;
    float *router;
    expert_weights *experts;
} layer_weights;

struct inferframe_model {
    inferframe_config config;
    float *token_emb;
    inferframe_q4_block *output;
    layer_weights *layers;
    float *final_norm;
    float *inv_freq;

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

    inferframe_paged_kv kv_cache;
    float *key_pages;
    float *value_pages;
    int32_t *block_table;
    size_t blocks_per_layer;
    float *scores;
    size_t max_seq;
};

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

static void free_q4(inferframe_q4_block *blocks)
{
    free(blocks);
}

static void free_paged_cache(inferframe_model *model)
{
    free(model->kv_cache.pages);
    model->kv_cache.pages = NULL;
    model->kv_cache.capacity = 0;
    free(model->key_pages);
    model->key_pages = NULL;
    free(model->value_pages);
    model->value_pages = NULL;
    free(model->block_table);
    model->block_table = NULL;
    model->blocks_per_layer = 0;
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
    model->x = alloc_array(d, sizeof(float));
    model->xn = alloc_array(d, sizeof(float));
    model->query = alloc_array(d, sizeof(float));
    model->key = alloc_array(kv_dim, sizeof(float));
    model->value = alloc_array(kv_dim, sizeof(float));
    model->attn = alloc_array(d, sizeof(float));
    model->mlp_act = alloc_array(ff, sizeof(float));
    model->gate = alloc_array(ff, sizeof(float));
    model->up = alloc_array(ff, sizeof(float));
    model->expert_out = alloc_array(d, sizeof(float));
    model->logits = alloc_array((size_t)model->config.vocab, sizeof(float));
    model->q8 = alloc_array(ff > d ? ff : d, sizeof(int8_t));
    model->qscale = alloc_array((ff > d ? ff : d) / INFERFRAME_Q4_BLOCK, sizeof(float));
    for (i = 0; i < head_dim / 2; i++) {
        model->inv_freq[i] = powf(INFERFRAME_ROPE_THETA, -2.0f * (float)i / (float)head_dim);
    }
    if (model->token_emb == NULL || model->layers == NULL || model->final_norm == NULL || model->inv_freq == NULL ||
        model->x == NULL || model->xn == NULL || model->query == NULL || model->key == NULL || model->value == NULL ||
        model->attn == NULL || model->mlp_act == NULL || model->gate == NULL || model->up == NULL ||
        model->expert_out == NULL || model->logits == NULL || model->q8 == NULL || model->qscale == NULL) {
        fclose(file);
        inferframe_model_free(model);
        fail(error, error_size, "out of memory");
        return NULL;
    }

    if (read_f32(file, model->token_emb, (size_t)model->config.vocab * d) != 0 ||
        read_q4(file, &model->output, (size_t)model->config.vocab, d) != 0) {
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
            read_q4(file, &w->wq, d, d) != 0 || read_q4(file, &w->wk, kv_dim, d) != 0 ||
            read_q4(file, &w->wv, kv_dim, d) != 0 || read_q4(file, &w->wo, d, d) != 0 ||
            read_f32(file, w->mlp_norm, d) != 0 || read_q4(file, &w->gate, ff, d) != 0 ||
            read_q4(file, &w->up, ff, d) != 0 || read_q4(file, &w->down, d, ff) != 0) {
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
                if (read_q4(file, &expert->gate, ff, d) != 0 || read_q4(file, &expert->up, ff, d) != 0 ||
                    read_q4(file, &expert->down, d, ff) != 0) {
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
    for (layer = 0; layer < (size_t)model->config.n_layers; layer++) {
        layer_weights *w = &model->layers[layer];
        size_t e;

        free(w->attn_norm);
        free_q4(w->wq);
        free_q4(w->wk);
        free_q4(w->wv);
        free_q4(w->wo);
        free(w->mlp_norm);
        free_q4(w->gate);
        free_q4(w->up);
        free_q4(w->down);
        free(w->moe_norm);
        free(w->router);
        if (w->experts != NULL) {
            for (e = 0; e < (size_t)model->config.n_experts; e++) {
                free_q4(w->experts[e].gate);
                free_q4(w->experts[e].up);
                free_q4(w->experts[e].down);
            }
        }
        free(w->experts);
    }
    free(model->token_emb);
    free_q4(model->output);
    free(model->layers);
    free(model->final_norm);
    free(model->inv_freq);
    free(model->x);
    free(model->xn);
    free(model->query);
    free(model->key);
    free(model->value);
    free(model->attn);
    free(model->mlp_act);
    free(model->gate);
    free(model->up);
    free(model->expert_out);
    free(model->logits);
    free(model->q8);
    free(model->qscale);
    free_paged_cache(model);
    free(model->scores);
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

static void project(inferframe_model *model, float *out, const inferframe_q4_block *weights, size_t rows,
                    size_t columns, const float *input, unsigned threads)
{
    inferframe_q4_quantize_input(model->q8, model->qscale, input, columns);
    inferframe_q4_gemv(out, weights, inferframe_blocks(columns), model->q8, model->qscale, rows, columns, threads);
}

typedef struct {
    inferframe_model *model;
    layer_weights *weights;
    unsigned threads;
} moe_context;

/* Expert projection used by the routing module: gate, up, SwiGLU, down. */
static void moe_expert(void *context, size_t expert, const float *input, float *output, const size_t *token_ids,
                       size_t count, size_t dim)
{
    moe_context *ctx = context;
    expert_weights *weights = &ctx->weights->experts[expert];
    size_t ff = (size_t)ctx->model->config.d_ff;
    size_t row;

    (void)token_ids;
    for (row = 0; row < count; row++) {
        const float *x = input + row * dim;
        float *y = output + row * dim;
        size_t i;

        project(ctx->model, ctx->model->gate, weights->gate, ff, dim, x, ctx->threads);
        project(ctx->model, ctx->model->up, weights->up, ff, dim, x, ctx->threads);
        for (i = 0; i < ff; i++) {
            float g = ctx->model->gate[i];
            ctx->model->mlp_act[i] = (g / (1.0f + expf(-g))) * ctx->model->up[i];
        }
        project(ctx->model, y, weights->down, dim, ff, ctx->model->mlp_act, ctx->threads);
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

static void forward(inferframe_model *model, int32_t token, size_t position, unsigned threads)
{
    const inferframe_config *c = &model->config;
    const size_t d = (size_t)c->d_model;
    const size_t ff = (size_t)c->d_ff;
    const size_t head_dim = d / (size_t)c->n_heads;
    const size_t kv_dim = (size_t)c->n_kv_heads * head_dim;
    size_t layer;

    memcpy(model->x, model->token_emb + (size_t)token * d, d * sizeof(float));
    for (layer = 0; layer < (size_t)c->n_layers; layer++) {
        layer_weights *w = &model->layers[layer];
        int32_t *layer_table = model->block_table + layer * model->blocks_per_layer;
        const size_t page_size = model->kv_cache.page_size;
        inferframe_kv_page *page = &model->kv_cache.pages[layer_table[position / page_size]];
        size_t slot = position % page_size;
        size_t head;
        size_t i;

        rmsnorm(model->xn, model->x, w->attn_norm, d);
        project(model, model->query, w->wq, d, d, model->xn, threads);
        project(model, model->key, w->wk, kv_dim, d, model->xn, threads);
        project(model, model->value, w->wv, kv_dim, d, model->xn, threads);
        apply_rope(model->query, (size_t)c->n_heads, head_dim, position, model->inv_freq);
        apply_rope(model->key, (size_t)c->n_kv_heads, head_dim, position, model->inv_freq);
        memcpy(page->k + slot * kv_dim, model->key, kv_dim * sizeof(float));
        memcpy(page->v + slot * kv_dim, model->value, kv_dim * sizeof(float));

        inferframe_paged_kv_attention(model->attn, model->query, &model->kv_cache, layer_table, position,
                                     (size_t)c->n_heads, (size_t)c->n_kv_heads, head_dim, model->scores);
        project(model, model->xn, w->wo, d, d, model->attn, threads);
        for (i = 0; i < d; i++) {
            model->x[i] += model->xn[i];
        }

        rmsnorm(model->xn, model->x, w->mlp_norm, d);
        project(model, model->gate, w->gate, ff, d, model->xn, threads);
        project(model, model->up, w->up, ff, d, model->xn, threads);
        for (i = 0; i < ff; i++) {
            float g = model->gate[i];
            model->mlp_act[i] = (g / (1.0f + expf(-g))) * model->up[i];
        }
        project(model, model->xn, w->down, d, ff, model->mlp_act, threads);
        for (i = 0; i < d; i++) {
            model->x[i] += model->xn[i];
        }

        if (w->moe) {
            float router_scores[INFERFRAME_MOE_MAX_EXPERTS];
            moe_context context;

            rmsnorm(model->xn, model->x, w->moe_norm, d);
            for (head = 0; head < (size_t)c->n_experts; head++) {
                float dot = 0.0f;
                for (i = 0; i < d; i++) {
                    dot += w->router[head * d + i] * model->xn[i];
                }
                router_scores[head] = dot;
            }
            context.model = model;
            context.weights = w;
            context.threads = threads;
            memset(model->expert_out, 0, d * sizeof(float));
            inferframe_moe_dispatch(model->expert_out, model->xn, router_scores, &context, moe_expert, 1, d,
                                    (size_t)c->n_experts, (size_t)c->top_k);
            for (i = 0; i < d; i++) {
                model->x[i] += model->expert_out[i];
            }
        }
    }

    rmsnorm(model->xn, model->x, model->final_norm, d);
    project(model, model->logits, model->output, (size_t)c->vocab, d, model->xn, threads);
}

int inferframe_generate(inferframe_model *model, const int32_t *prompt, size_t prompt_len, size_t n,
                        unsigned threads, int32_t *output, char *error, size_t error_size)
{
    size_t total = prompt_len + n;
    size_t kv_dim;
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

    kv_dim = (size_t)model->config.n_kv_heads * ((size_t)model->config.d_model / (size_t)model->config.n_heads);
    free_paged_cache(model);
    free(model->scores);
    model->max_seq = total;
    model->scores = alloc_array(total, sizeof(float));
    model->kv_cache.page_size = INFERFRAME_PAGED_PAGE_TOKENS;
    model->blocks_per_layer = (total + INFERFRAME_PAGED_PAGE_TOKENS - 1) / INFERFRAME_PAGED_PAGE_TOKENS;
    {
        size_t blocks = model->blocks_per_layer * (size_t)model->config.n_layers;
        size_t per_page = INFERFRAME_PAGED_PAGE_TOKENS * kv_dim;

        model->kv_cache.capacity = blocks;
        model->kv_cache.pages = calloc(blocks, sizeof(inferframe_kv_page));
        model->key_pages = alloc_array(blocks * per_page, sizeof(float));
        model->value_pages = alloc_array(blocks * per_page, sizeof(float));
        model->block_table = alloc_array(blocks, sizeof(int32_t));
        if (model->scores == NULL || model->kv_cache.pages == NULL || model->key_pages == NULL ||
            model->value_pages == NULL || model->block_table == NULL) {
            return fail(error, error_size, "out of memory for KV cache");
        }
        for (i = 0; i < blocks; i++) {
            model->kv_cache.pages[i].k = model->key_pages + i * per_page;
            model->kv_cache.pages[i].v = model->value_pages + i * per_page;
            model->block_table[i] = (int32_t)i;
        }
    }

    for (i = 0; i < prompt_len; i++) {
        forward(model, prompt[i], i, threads);
    }
    for (i = 0; i < n; i++) {
        int32_t next = argmax(model->logits, (size_t)model->config.vocab);
        output[i] = next;
        if (i + 1 < n) {
            forward(model, next, prompt_len + i, threads);
        }
    }
    return 0;
}
