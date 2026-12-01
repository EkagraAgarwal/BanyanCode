#ifndef INFERFRAME_SCHED_H
#define INFERFRAME_SCHED_H

#include <stddef.h>
#include <stdint.h>

/*
 * Continuous-decode scheduler interface.
 *
 * A request supplies prompt token IDs, the number of tokens to generate and
 * the first decode step at which it may enter the runtime. Slots own their
 * state for the whole life of a request; a slot is reset when a new request
 * takes it. The scheduler never decides token values itself: it calls the
 * supplied model callbacks, so every admitted request produces the same
 * greedy stream it would have produced alone.
 */

#define INFERFRAME_SCHED_MAX_SLOTS 8
#define INFERFRAME_SCHED_MAX_REQUESTS 64
#define INFERFRAME_SCHED_MAX_PROMPT 64

typedef struct {
    const int32_t *prompt;
    size_t prompt_len;
    size_t new_tokens;
    size_t arrival;
} inferframe_sched_request;

typedef struct inferframe_scheduler inferframe_scheduler;

/* Prepare caller-owned slot memory for a newly admitted request. */
typedef void (*inferframe_sched_reset)(void *state, const inferframe_sched_request *request, size_t slot, void *ctx);

/* One-token model step. Returns the greedy token that follows `token`. */
typedef int32_t (*inferframe_sched_advance)(void *state, int32_t token, size_t position, void *ctx);

/* One-token model step for several sequences at once; next[i] is the greedy
 * token for states[i]. Implementations may group the work across slots. */
typedef void (*inferframe_sched_advance_batch)(void **states, const int32_t *tokens, const size_t *positions,
                                               size_t count, int32_t *next, void *ctx);

typedef struct {
    size_t slots;
    size_t state_size;
    inferframe_sched_reset reset;
    inferframe_sched_advance advance;
    inferframe_sched_advance_batch advance_batch;
    void *ctx;
} inferframe_sched_config;

inferframe_scheduler *inferframe_sched_create(const inferframe_sched_config *config, char *error, size_t error_size);
void inferframe_sched_destroy(inferframe_scheduler *scheduler);
int inferframe_sched_submit(inferframe_scheduler *scheduler, const inferframe_sched_request *requests, size_t count);

/* Advance the decode by one step. Writes at most `capacity` tokens and their
 * request indices; returns how many tokens were written. */
size_t inferframe_sched_step(inferframe_scheduler *scheduler, int32_t *tokens, size_t *request_ids, size_t capacity);

int inferframe_sched_done(const inferframe_scheduler *scheduler);
size_t inferframe_sched_active(const inferframe_scheduler *scheduler);

/* Slot index of a live request, or -1 once it has been retired. */
int inferframe_sched_slot_for(const inferframe_scheduler *scheduler, size_t request_id);

/* Next sequence position of a live request, or -1 once it has been retired. */
int64_t inferframe_sched_position(const inferframe_scheduler *scheduler, size_t request_id);

/* Decode-step indices for a submitted request, or -1 before they happen. */
int64_t inferframe_sched_admission_step(const inferframe_scheduler *scheduler, size_t request_id);
int64_t inferframe_sched_finish_step(const inferframe_scheduler *scheduler, size_t request_id);

#endif
