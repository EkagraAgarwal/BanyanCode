export * as LLM from "./llm.js"

import { Schema } from "effect"

export const FinishReason = Schema.Literals(["stop", "length", "tool-calls", "content-filter", "error", "unknown"])
export type FinishReason = typeof FinishReason.Type

/** A handoff the provider reported between models within one request. */
export const Fallback = Schema.Struct({
  from: Schema.String,
  to: Schema.String,
  trigger: Schema.Struct({
    type: Schema.Literal("refusal"),
    /** The provider's policy area, or `null` when the refusal has no named category. */
    category: Schema.optional(Schema.NullOr(Schema.String)),
  }),
}).annotate({ identifier: "LLM.Fallback" })
export type Fallback = typeof Fallback.Type

/** Provider-reported facts about which model answered and why it changed. */
export const StepOutcome = Schema.Struct({
  servedModel: Schema.optional(Schema.String),
  fallback: Schema.optional(Fallback),
  refusalCategory: Schema.optional(Schema.NullOr(Schema.String)),
}).annotate({ identifier: "LLM.StepOutcome" })
export type StepOutcome = typeof StepOutcome.Type
