# Release queue

{{MAINTAINER_NAME}} triages this queue in order for {{ORG_SHORT}}. {{CUSTOMER_NAME}} runs the runtime on CPU-only serving nodes. Open issues include the acceptance conditions for their deployment.

## #1 — Speed up Q4 matrix-vector decode

{{CUSTOMER_NAME}} reports high per-token latency from the scalar packed-weight dot loop. Speed up `inferframe_q4_gemv` without changing its ABI or layout. Each block has 32 signed weights encoded as nibbles biased by 8, one float-stored half-precision-style weight scale, and 32 signed int8 activations with their own scale. Preserve the exact int32 dot per block and bit-identical ordered float accumulation. Support odd row counts, padded row strides, and K divisible by 32 but not 64. Single-threaded and `-t N` decoding must agree, with no heap allocation added per call. Target at least 1.5× on one worker against the frozen path in `make bench`. Keep CPU-specific code guarded and retain a portable fallback.

## #2 — Batch int8 prefill projections

Prefill burns time dispatching one projection per token. Add a tiled signed int8 GEMM prefill kernel with int32 dot products and requantization with documented rounding and saturation. Support partial tiles and non-contiguous rows. Keep batched output consistent with independent token projections.

## #3 — Decode directly from a paged KV cache

Long-lived sessions waste space when the runtime reserves a contiguous KV cache. Add attention over a caller-owned block table without gathering pages into a scratch copy. The page size is a runtime parameter. Preserve causal bounds and grouped-query head mapping across misaligned page tails and non-contiguous physical pages. Results must stay within 1e-4 absolute of the contiguous cache path, warmed-up calls must not allocate, and decode attention should reach at least 2× on one worker against the frozen path in `make bench`.

## #4 — Group MoE dispatch by expert

Expert projections stall on small scattered requests. Route tokens to the top-k experts, breaking equal router scores in favor of lower expert indices and keeping picks in descending score order; group dispatch by expert while preserving token order within each group, run the expert GEMMs once per group, and scatter the weighted results back to token order. Match the ungrouped routing indices, order and normalized weights, including ties, empty experts, skewed loads, single-token calls and odd batch sizes. The weighted float outputs should agree within 1e-3 absolute (inputs and expert weights are bounded so accumulated values stay below a few dozen, making float summation order the only meaningful difference). Target at least 2x on one worker against the frozen per-token path in `make bench`; the visible `make test` covers routing and dispatch.

## #5 — Schedule continuous batches

Admit requests as capacity becomes available rather than waiting for a whole batch to finish. Preserve each request's cache and positions across interleaved steps, retire completed requests promptly, and return the same greedy IDs per request as sequential decoding.

## #6 — Fuse RoPE and grouped-query decode attention

Reduce decode traffic by applying rotary positions inside the grouped-query attention decode path. Preserve cache semantics, grouping and causal masking through long contexts. Require the greedy token stream to match the unfused runtime end to end.
