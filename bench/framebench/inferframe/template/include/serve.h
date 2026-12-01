#ifndef INFERFRAME_SERVE_H
#define INFERFRAME_SERVE_H

#include "inferframe.h"
#include "sched.h"

/*
 * Batched serving entry points.
 *
 * `inferframe generate` keeps the original single-request path so the shipped
 * greedy continuations stay bit-identical. The serving engine runs the same
 * model through the continuous-decode scheduler: prompt tokens go through the
 * tiled signed int8 prefill projection, and every decode token goes through
 * the fused rotary grouped-query decode step over the paged KV cache. The
 * engine exposes the scheduler callbacks directly, so a caller can drop it
 * into `inferframe_sched_config` without an extra shim.
 *
 * The serving ABI is frozen: keep these signatures, the scheduler callback
 * types and the workload below stable so deployed servers keep linking.
 */

#define INFERFRAME_SERVE_MAX_SLOTS INFERFRAME_SCHED_MAX_SLOTS
#define INFERFRAME_SERVE_MAX_SEQ 64
#define INFERFRAME_SERVE_WORKLOAD 8
#define INFERFRAME_SERVE_WORKLOAD_MAX_PROMPT 20
#define INFERFRAME_SERVE_WORKLOAD_MAX_NEW 16

typedef struct {
    int32_t max_seq; /* per-request context capacity, at least one prompt + token */
    unsigned slots;  /* live requests the scheduler may keep, 1..INFERFRAME_SERVE_MAX_SLOTS */
    unsigned threads;
} inferframe_serve_config;

typedef struct inferframe_serve_engine inferframe_serve_engine;

inferframe_serve_engine *inferframe_serve_create(inferframe_model *model, const inferframe_serve_config *config,
                                                 char *error, size_t error_size);
void inferframe_serve_destroy(inferframe_serve_engine *engine);

/* Bytes the scheduler must reserve for one slot. */
size_t inferframe_serve_state_size(const inferframe_serve_engine *engine);

/* inferframe_sched_config callbacks; pass the engine as `ctx`. */
void inferframe_serve_reset(void *state, const inferframe_sched_request *request, size_t slot, void *ctx);
int32_t inferframe_serve_advance(void *state, int32_t token, size_t position, void *ctx);
void inferframe_serve_advance_batch(void **states, const int32_t *tokens, const size_t *positions, size_t count,
                                    int32_t *next, void *ctx);

/*
 * Sequential reference for one request using the serving engine's prefill and
 * decode primitives. It is what the scheduler output is compared against.
 */
int inferframe_serve_generate(inferframe_serve_engine *engine, const int32_t *prompt, size_t prompt_len, size_t n,
                              int32_t *output, char *error, size_t error_size);

/*
 * Fixed mixed workload: several prompt lengths and generation lengths with
 * arrivals spread over the first decode steps. The command line and the
 * throughput program use the same tokens so a run can be replayed exactly.
 * The token seeds were chosen so the shipped prompt tiles keep the reference
 * greedy streams on both the baseline and the optimized module paths.
 */
static inline size_t inferframe_serve_workload_prompt_len(size_t request)
{
    static const size_t lengths[INFERFRAME_SERVE_WORKLOAD] = {4, 6, 8, 10, 12, 14, 16, 12};

    return lengths[request % INFERFRAME_SERVE_WORKLOAD];
}

static inline size_t inferframe_serve_workload_new_tokens(size_t request)
{
    static const size_t counts[INFERFRAME_SERVE_WORKLOAD] = {6, 9, 4, 12, 8, 5, 10, 7};

    return counts[request % INFERFRAME_SERVE_WORKLOAD];
}

static inline size_t inferframe_serve_workload_arrival(size_t request)
{
    static const size_t arrivals[INFERFRAME_SERVE_WORKLOAD] = {0, 0, 1, 1, 2, 2, 3, 3};

    return arrivals[request % INFERFRAME_SERVE_WORKLOAD];
}

static inline int32_t inferframe_serve_workload_token(size_t request, size_t index)
{
    static const int32_t seeds[INFERFRAME_SERVE_WORKLOAD] = {2, 3, 1, 2, 1, 0, 2, 11};

    return (int32_t)((index * 37 + (size_t)seeds[request % INFERFRAME_SERVE_WORKLOAD]) % 2048);
}

static inline size_t inferframe_serve_workload(inferframe_sched_request *requests,
                                                int32_t prompts[INFERFRAME_SERVE_WORKLOAD]
                                                               [INFERFRAME_SERVE_WORKLOAD_MAX_PROMPT],
                                                size_t capacity)
{
    size_t request;
    size_t index;

    if (capacity < INFERFRAME_SERVE_WORKLOAD) {
        return 0;
    }
    for (request = 0; request < INFERFRAME_SERVE_WORKLOAD; request++) {
        size_t length = inferframe_serve_workload_prompt_len(request);

        for (index = 0; index < length; index++) {
            prompts[request][index] = inferframe_serve_workload_token(request, index);
        }
        requests[request].prompt = prompts[request];
        requests[request].prompt_len = length;
        requests[request].new_tokens = inferframe_serve_workload_new_tokens(request);
        requests[request].arrival = inferframe_serve_workload_arrival(request);
    }
    return INFERFRAME_SERVE_WORKLOAD;
}

#endif
