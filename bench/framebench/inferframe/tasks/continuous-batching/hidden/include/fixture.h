#ifndef INFERFRAME_SCHED_FIXTURE_H
#define INFERFRAME_SCHED_FIXTURE_H

#include <stddef.h>
#include <stdint.h>

#include "sched.h"

/*
 * Small deterministic stand-in for a model step, used by the visible decode
 * test and the tokens/s comparison. Each row holds 128 signed four-bit weights
 * in 64 packed bytes, biased by eight. A token walks the whole table with an
 * activation derived from the sequence state. Decoding a row is shared work:
 * a grouped call decodes it once for every sequence in the group.
 */

#define INFERFRAME_FIXTURE_ROWS 256
#define INFERFRAME_FIXTURE_PACKED 64
#define INFERFRAME_FIXTURE_WEIGHTS (2 * INFERFRAME_FIXTURE_PACKED)
#define INFERFRAME_FIXTURE_MAX_GROUP 16

typedef struct {
    uint32_t hash;
    size_t position;
} inferframe_fixture_state;

typedef struct inferframe_fixture inferframe_fixture;

inferframe_fixture *inferframe_fixture_create(uint32_t seed, char *error, size_t error_size);
void inferframe_fixture_destroy(inferframe_fixture *fixture);
void inferframe_fixture_reset(void *state, const inferframe_sched_request *request, size_t slot, void *ctx);
int32_t inferframe_fixture_advance(void *state, int32_t token, size_t position, void *ctx);
void inferframe_fixture_advance_batch(void **states, const int32_t *tokens, const size_t *positions, size_t count,
                                      int32_t *next, void *ctx);

/* Trusted pieces of the model step, exposed for the grouped reference kernel
 * in fast/sched.c. The kernel supplies the dot product itself. */
uint32_t inferframe_fixture_prepare(inferframe_fixture_state *state, int32_t token, size_t position);
int32_t inferframe_fixture_finish(uint32_t hash, int32_t accumulator);
int32_t inferframe_fixture_activation(uint32_t hash, size_t row);
void inferframe_fixture_row(const void *ctx, size_t row, int8_t *weights);

#endif
