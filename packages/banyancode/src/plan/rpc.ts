import { Rpc } from "@opencode/schema/rpc"
import { Schema } from "effect"

/**
 * A session's plan and to-do list. The plan is HTML in named sections, so the agent can rewrite one part without
 * sending the rest again, and to-do items can point at the section they carry out. `version` counts edits; a section
 * whose `version` is above `approved` changed after the user approved the plan.
 */
export const Section = Schema.Struct({
  id: Schema.String,
  title: Schema.String,
  html: Schema.String,
  /** The section is work to do, so clients number it and show its progress. */
  step: Schema.Boolean,
  version: Schema.Number,
}).annotate({ identifier: "Banyan.PlanSection" })
export type Section = typeof Section.Type

export const Plan = Schema.Struct({
  title: Schema.String,
  summary: Schema.String,
  sections: Schema.Array(Section),
  version: Schema.Number,
  updatedAt: Schema.Number,
  /** What the last edit changed, in the agent's words. */
  note: Schema.optionalKey(Schema.String),
  approved: Schema.optionalKey(Schema.Number),
}).annotate({ identifier: "Banyan.Plan" })
export type Plan = typeof Plan.Type

export const Todo = Schema.Struct({
  content: Schema.String,
  status: Schema.Literals(["pending", "in_progress", "completed", "cancelled"]),
  section: Schema.optionalKey(Schema.String),
}).annotate({ identifier: "Banyan.PlanTodo" })
export type Todo = typeof Todo.Type

export const State = Schema.Struct({
  plan: Schema.NullOr(Plan),
  todos: Schema.Array(Todo),
  /** The plan as a page on disk, for a browser. */
  page: Schema.optionalKey(Schema.String),
}).annotate({ identifier: "Banyan.PlanState" })
export type State = typeof State.Type

const ForSession = Schema.Struct({ sessionID: Schema.String })

export const Definition = Rpc.define({
  id: "banyancode.plan",
  methods: {
    get: { input: Schema.toStandardSchemaV1(ForSession), output: Schema.toStandardSchemaV1(State) },
    /** Marks the version the user read as approved. The client sends the go-ahead to the agent itself. */
    approve: {
      input: Schema.toStandardSchemaV1(Schema.Struct({ sessionID: Schema.String, version: Schema.Number })),
      output: Schema.toStandardSchemaV1(State),
    },
  },
  events: {
    changed: {
      schema: Schema.toStandardSchemaV1(Schema.Struct({ sessionID: Schema.String, state: State })),
    },
  },
})
