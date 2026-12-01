#include "fixture.h"

#include <stdio.h>
#include <stdlib.h>

#define ROWS INFERFRAME_FIXTURE_ROWS
#define PACKED INFERFRAME_FIXTURE_PACKED
#define WEIGHTS INFERFRAME_FIXTURE_WEIGHTS
#define MAX_GROUP INFERFRAME_FIXTURE_MAX_GROUP

static const int8_t nibble_weight[16] = {-8, -7, -6, -5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7};

struct inferframe_fixture {
    uint8_t table[ROWS * PACKED];
};

static uint32_t fixture_mix(uint32_t value)
{
    value ^= value >> 16;
    value *= 0x7feb352du;
    value ^= value >> 15;
    value *= 0x846ca68bu;
    value ^= value >> 16;
    return value;
}

static uint32_t fixture_prepare(inferframe_fixture_state *state, int32_t token, size_t position)
{
    uint32_t hash = fixture_mix(state->hash ^ (uint32_t)token * 0x9e3779b9u ^ (uint32_t)position * 0x85ebca6bu);

    state->hash = hash;
    state->position = position + 1;
    return hash;
}

static int32_t fixture_finish(uint32_t hash, int32_t accumulator)
{
    return (int32_t)((uint32_t)accumulator ^ hash) & 0x3fff;
}

static int32_t fixture_activation(uint32_t hash, size_t row)
{
    return (int32_t)((hash >> (row % 16)) & 7u) - 3;
}

inferframe_fixture *inferframe_fixture_create(uint32_t seed, char *error, size_t error_size)
{
    inferframe_fixture *fixture = calloc(1, sizeof(*fixture));
    uint32_t value = seed;
    size_t i;

    if (fixture == NULL) {
        if (error != NULL && error_size > 0) {
            snprintf(error, error_size, "out of memory");
        }
        return NULL;
    }
    for (i = 0; i < sizeof(fixture->table); i++) {
        value = fixture_mix(value + (uint32_t)i);
        fixture->table[i] = (uint8_t)(value & 0xffu);
    }
    return fixture;
}

void inferframe_fixture_destroy(inferframe_fixture *fixture)
{
    free(fixture);
}

void inferframe_fixture_reset(void *memory, const inferframe_sched_request *request, size_t slot, void *context)
{
    inferframe_fixture_state *state = memory;
    uint32_t hash = 0x811c9dc5u;
    size_t i;

    (void)slot;
    (void)context;
    for (i = 0; i < request->prompt_len; i++) {
        hash = fixture_mix(hash ^ ((uint32_t)request->prompt[i] + (uint32_t)i));
    }
    state->hash = hash;
    state->position = 0;
}

int32_t inferframe_fixture_advance(void *memory, int32_t token, size_t position, void *context)
{
    inferframe_fixture *fixture = context;
    uint32_t hash = fixture_prepare(memory, token, position);
    int32_t accumulator = 0;
    size_t r;
    size_t j;

    for (r = 0; r < ROWS; r++) {
        const uint8_t *row = fixture->table + r * PACKED;
        int32_t activation = fixture_activation(hash, r);

        for (j = 0; j < PACKED; j++) {
            accumulator += (int32_t)nibble_weight[row[j] >> 4] * activation;
            accumulator += (int32_t)nibble_weight[row[j] & 0x0fu] * activation;
        }
    }
    return fixture_finish(hash, accumulator);
}

void inferframe_fixture_advance_batch(void **states, const int32_t *tokens, const size_t *positions, size_t count,
                                      int32_t *next, void *context)
{
    inferframe_fixture *fixture = context;
    uint32_t hashes[MAX_GROUP];
    int32_t accumulators[MAX_GROUP];
    int32_t weights[WEIGHTS];
    size_t s;
    size_t r;
    size_t j;
    size_t k;

    if (count == 0) {
        return;
    }
    if (count == 1) {
        next[0] = inferframe_fixture_advance(states[0], tokens[0], positions[0], context);
        return;
    }
    if (count > MAX_GROUP) {
        for (s = 0; s < count; s++) {
            next[s] = inferframe_fixture_advance(states[s], tokens[s], positions[s], context);
        }
        return;
    }
    for (s = 0; s < count; s++) {
        hashes[s] = fixture_prepare(states[s], tokens[s], positions[s]);
        accumulators[s] = 0;
    }
    for (r = 0; r < ROWS; r++) {
        const uint8_t *row = fixture->table + r * PACKED;

        for (j = 0; j < PACKED; j++) {
            weights[2 * j] = (int32_t)nibble_weight[row[j] >> 4];
            weights[2 * j + 1] = (int32_t)nibble_weight[row[j] & 0x0fu];
        }
        for (s = 0; s < count; s++) {
            int32_t activation = fixture_activation(hashes[s], r);

            for (k = 0; k < WEIGHTS; k++) {
                accumulators[s] += weights[k] * activation;
            }
        }
    }
    for (s = 0; s < count; s++) {
        next[s] = fixture_finish(hashes[s], accumulators[s]);
    }
}

/* Trusted helpers for the grouped reference kernel. */

uint32_t inferframe_fixture_prepare(inferframe_fixture_state *state, int32_t token, size_t position)
{
    return fixture_prepare(state, token, position);
}

int32_t inferframe_fixture_finish(uint32_t hash, int32_t accumulator)
{
    return fixture_finish(hash, accumulator);
}

int32_t inferframe_fixture_activation(uint32_t hash, size_t row)
{
    return fixture_activation(hash, row);
}

void inferframe_fixture_row(const void *context, size_t row, int8_t *weights)
{
    const inferframe_fixture *fixture = context;
    const uint8_t *packed = fixture->table + row * PACKED;
    size_t j;

    for (j = 0; j < PACKED; j++) {
        weights[2 * j] = (int8_t)nibble_weight[packed[j] >> 4];
        weights[2 * j + 1] = (int8_t)nibble_weight[packed[j] & 0x0fu];
    }
}
