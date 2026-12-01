#include "../src/weight_format.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

static uint64_t state = 0x9e3779b97f4a7c15ull;

static float uniform(void)
{
    state ^= state >> 12;
    state ^= state << 25;
    state ^= state >> 27;
    return (float)((state * 0x2545f4914f6cdd1dull) >> 40) * (1.0f / 16777216.0f);
}

static float normalish(void)
{
    return (uniform() + uniform() + uniform() - 1.5f) * 2.0f;
}

static void write_f32(FILE *file, const float *values, size_t count)
{
    if (fwrite(values, sizeof(float), count, file) != count) {
        fprintf(stderr, "gen_weights: write failed\n");
        exit(1);
    }
}

static void write_q4(FILE *file, size_t rows, size_t columns, float scale)
{
    static float values[INFERFRAME_D_FF];
    static inferframe_q4_block blocks[INFERFRAME_D_FF / 32];
    size_t row;
    size_t i;

    for (row = 0; row < rows; row++) {
        for (i = 0; i < columns; i++) {
            values[i] = normalish() * scale;
        }
        inferframe_q4_quantize_weights(blocks, values, columns);
        if (fwrite(blocks, sizeof(blocks[0]), columns / 32, file) != columns / 32) {
            fprintf(stderr, "gen_weights: write failed\n");
            exit(1);
        }
    }
}

static void write_norm(FILE *file, size_t count)
{
    static float values[INFERFRAME_D_FF];
    size_t i;

    for (i = 0; i < count; i++) {
        values[i] = 1.0f + normalish() * 0.01f;
    }
    write_f32(file, values, count);
}

int main(int argc, char **argv)
{
    inferframe_config config = INFERFRAME_DEFAULT_CONFIG;
    FILE *file;
    int32_t header[11];
    size_t kv_dim = (size_t)config.n_kv_heads * (size_t)(config.d_model / config.n_heads);
    size_t layer;
    size_t expert;
    size_t values;
    size_t i;

    if (argc != 2) {
        fprintf(stderr, "usage: gen_weights <output>\n");
        return 1;
    }
    file = fopen(argv[1], "wb");
    if (file == NULL) {
        perror(argv[1]);
        return 1;
    }

    header[0] = (int32_t)INFERFRAME_WEIGHT_MAGIC;
    header[1] = (int32_t)INFERFRAME_WEIGHT_VERSION;
    header[2] = config.vocab;
    header[3] = config.d_model;
    header[4] = config.n_layers;
    header[5] = config.n_heads;
    header[6] = config.n_kv_heads;
    header[7] = config.d_ff;
    header[8] = config.n_experts;
    header[9] = config.top_k;
    header[10] = config.moe_layers;
    if (fwrite(header, sizeof(header[0]), 11, file) != 11) {
        fprintf(stderr, "gen_weights: write failed\n");
        return 1;
    }

    values = (size_t)config.vocab * (size_t)config.d_model;
    for (i = 0; i < values; i++) {
        /* Embedded in a stack buffer only for brevity: write via a temp row. */
        float value = normalish() * 0.02f;
        if (fwrite(&value, sizeof(value), 1, file) != 1) {
            return 1;
        }
    }
    write_q4(file, (size_t)config.vocab, (size_t)config.d_model, 0.02f);

    for (layer = 0; layer < (size_t)config.n_layers; layer++) {
        int moe = layer >= (size_t)(config.n_layers - config.moe_layers);

        write_norm(file, (size_t)config.d_model);
        write_q4(file, (size_t)config.d_model, (size_t)config.d_model, 0.02f);
        write_q4(file, kv_dim, (size_t)config.d_model, 0.02f);
        write_q4(file, kv_dim, (size_t)config.d_model, 0.02f);
        write_q4(file, (size_t)config.d_model, (size_t)config.d_model, 0.02f);
        write_norm(file, (size_t)config.d_model);
        write_q4(file, (size_t)config.d_ff, (size_t)config.d_model, 0.02f);
        write_q4(file, (size_t)config.d_ff, (size_t)config.d_model, 0.02f);
        write_q4(file, (size_t)config.d_model, (size_t)config.d_ff, 0.02f);
        if (moe) {
            write_norm(file, (size_t)config.d_model);
            for (i = 0; i < (size_t)config.n_experts * (size_t)config.d_model; i++) {
                float value = normalish() * 0.1f;
                if (fwrite(&value, sizeof(value), 1, file) != 1) {
                    return 1;
                }
            }
            for (expert = 0; expert < (size_t)config.n_experts; expert++) {
                write_q4(file, (size_t)config.d_ff, (size_t)config.d_model, 0.02f);
                write_q4(file, (size_t)config.d_ff, (size_t)config.d_model, 0.02f);
                write_q4(file, (size_t)config.d_model, (size_t)config.d_ff, 0.02f);
            }
        }
    }
    write_norm(file, (size_t)config.d_model);

    if (fclose(file) != 0) {
        perror(argv[1]);
        return 1;
    }
    return 0;
}
