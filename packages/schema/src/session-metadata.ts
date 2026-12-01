import { Schema } from "effect"

/**
 * Host-supplied session annotations, durable and opaque to core. Keys are
 * arbitrary; values must be JSON-serializable. Children and forks inherit
 * the parent's current metadata unless the creator supplies its own.
 */
export const SessionMetadata = Schema.Record(Schema.String, Schema.Json).annotate({
  identifier: "Session.Metadata",
})
export type SessionMetadata = typeof SessionMetadata.Type

/**
 * Durable keys core uses for subagent runs. Kept here because hosts and the
 * mesh read the same annotations instead of parsing child text.
 */
export const SubagentMetadata = {
  /** Per-call cap the parent stored on the child at spawn time. */
  maxSteps: "opencode.subagent.max_steps",
  /** Assistant message ID of the Step the cap ended; cleared when a follow-up runs. */
  partialStep: "opencode.subagent.partial_step",
  /** JSON Schema override supplied by the parent for this run. */
  resultSchema: "opencode.subagent.result_schema",
  /** Validated final object of a child run. */
  structured: "opencode.subagent.structured",
} as const
