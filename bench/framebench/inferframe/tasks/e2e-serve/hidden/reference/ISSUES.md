# Release queue

{{MAINTAINER_NAME}} triages this queue in order for {{ORG_SHORT}}. {{CUSTOMER_NAME}} runs the runtime on CPU-only serving nodes, so the issues are one sequence rather than independent patches: the serving engine in `src/` is already wired end to end, and each issue removes one measured bottleneck from that same path. Later issues assume the earlier kernels have landed.

The dependency chain is deliberate. #1 speeds the Q4 projections that every decode step uses. #2 replaces the per-token prompt projections with one signed int8 tile. #3 gives the KV cache its page table. #4 groups the MoE expert work. #5 lets several requests share the decode loop. #6 fuses rotary positions into the paged decode attention that #3 introduced. #7 measures the whole serving path against the frozen all-baseline engine, so it only reaches its target once the kernels from #1–#6 are in place.

## #1 — Speed up Q4 matrix-vector decode

{{CUSTOMER_NAME}} reports high per-token latency from the scalar packed-weight dot loop. Speed up `inferframe_q4_gemv` without changing its ABI or layout. Each block has 32 signed weights encoded as nibbles biased by 8, one float-stored half-precision-style weight scale, and 32 signed int8 activations with their own scale. Preserve the exact int32 dot per block and bit-identical ordered float accumulation. Support odd row counts, padded row strides, and K divisible by 32 but not 64. Single-threaded and `-t N` decoding must agree, with no heap allocation added per call. Target at least 1.5× on one worker against the frozen path in `make bench`. Keep CPU-specific code guarded and retain a portable fallback. This kernel supplies every decode projection in #3, #6 and #7, so its output must stay bit-identical before the later issues can be measured.

## #2 — Batch int8 prefill projections

Prefill burns time dispatching one projection per token. Add a tiled signed int8 GEMM prefill kernel with int32 dot products and requantization with documented rounding and saturation. Support partial tiles and non-contiguous rows. Keep batched output consistent with independent token projections. The serving engine feeds prompt tiles to this kernel in column chunks and uses the scaled int8 output as its prompt projection, so the exactness contract is the scalar int8 definition in `include/prefill.h`; `inferframe generate` keeps the reference float path and its released greedy streams. #7 measures the end-to-end effect of this tile once #1–#6 have landed.

## #3 — Decode directly from a paged KV cache

Long-lived sessions waste space when the runtime reserves a contiguous KV cache. Add attention over a caller-owned block table without gathering pages into a scratch copy. The page size is a runtime parameter. Preserve causal bounds and grouped-query head mapping across misaligned page tails and non-contiguous physical pages. Results must stay within 1e-4 absolute of the contiguous cache path, warmed-up calls must not allocate, and decode attention should reach at least 2× on one worker against the frozen path in `make bench`. The serving engine already stores prompt and decode keys through this page table, so #6 runs its fused decode over the cache this issue defines.

## #4 — Group MoE dispatch by expert

Expert projections stall on small scattered requests. Route tokens to the top-k experts, breaking equal router scores in favor of lower expert indices and keeping picks in descending score order; group dispatch by expert while preserving token order within each group, run the expert GEMMs once per group, and scatter the weighted results back to token order. Match the ungrouped routing indices, order and normalized weights, including ties, empty experts, skewed loads, single-token calls and odd batch sizes. The weighted float outputs should agree within 1e-3 absolute (inputs and expert weights are bounded so accumulated values stay below a few dozen, making float summation order the only meaningful difference). Target at least 2x on one worker against the frozen per-token path in `make bench`; the visible `make test` covers routing and dispatch. Every MoE layer in `src/model.c` dispatches through this module, and the serving tile groups the whole prompt at once, so the grouped path is on the critical path for #7.

## #5 — Schedule continuous batches

Admit requests as capacity becomes available rather than waiting for a whole batch to finish. Preserve each request's cache and positions across interleaved steps, retire completed requests promptly, and return the same greedy IDs per request as sequential decoding. The scheduler is model-agnostic: it calls the reset, advance and advance_batch callbacks it is given, so the serving engine in `include/serve.h` already drives the real model through it. Keep every request's stream equal to `inferframe_serve_generate` for the same prompt before #7 measures the batch.

## #6 — Fuse RoPE and grouped-query decode attention

Reduce decode traffic by applying rotary positions inside the grouped-query attention decode path. Preserve cache semantics, grouping and causal masking through long contexts. Require the greedy token stream to match the unfused runtime end to end. The decode step now reads and writes the paged cache from #3 and consumes the Q4 projections from #1, so keep the layer, position and KV-head coordinates bit for bit; #7 runs this fused step for every generated token.

## #7 — Serve a mixed workload end to end

{{CUSTOMER_NAME}} now runs several concurrent requests per node and wants the whole serving path, not one kernel at a time. `make bench` already replays a fixed mixed workload (several prompt lengths, generation lengths and arrivals) through the scheduler on the real model and prints tokens/s against the frozen all-baseline engine. Land the work from #1–#6 in that path and reach at least 1.45× end to end, measured with the same workload and one worker. Every request's greedy token stream must stay identical to the trusted reference engine, `make test` must stay green, and the serving ABI in `include/serve.h` (`inferframe_serve_create`, the slot-state size, reset, advance, advance_batch, and the workload accessors) must not change. The gain must come from the engine: do not weaken the visible tests, reorder the workload, or special-case the fixture. Keeping changes inside `src/`, `include/`, `tests/` and `bench/` is part of the acceptance.
