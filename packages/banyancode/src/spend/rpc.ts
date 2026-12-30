import type { Context } from "@opencode/plugin/effect/plugin"
import { Rpc } from "@opencode/schema/rpc"
import { Session } from "@opencode/schema/session"
import { Effect, Schema } from "effect"

export const State = Schema.Struct({
  rootSessionID: Session.ID,
  spent: Schema.Number,
  limit: Schema.Union([Schema.Number, Schema.Null]),
  source: Schema.Literals(["session", "config", "none"]),
  waiting: Schema.Array(Session.ID),
}).annotate({ identifier: "Banyan.SpendState" })
export type State = typeof State.Type

const GetInput = Schema.Struct({ sessionID: Session.ID }).annotate({ identifier: "Banyan.SpendGetInput" })
export type GetInput = typeof GetInput.Type

const SetInput = Schema.Struct({
  sessionID: Session.ID,
  limit: Schema.optional(Schema.Union([Schema.Number, Schema.Null])),
  useDefault: Schema.optional(Schema.Boolean),
}).annotate({ identifier: "Banyan.SpendSetInput" })
export type SetInput = typeof SetInput.Type

const SetSuccess = Schema.Struct({ ok: Schema.Literal(true), state: State }).annotate({
  identifier: "Banyan.SpendSetSuccess",
})
const SetFailure = Schema.Struct({
  ok: Schema.Literal(false),
  error: Schema.String,
  state: State,
}).annotate({ identifier: "Banyan.SpendSetFailure" })
export const SetResult = Schema.Union([SetSuccess, SetFailure])
export type SetResult = typeof SetResult.Type

export const Definition = Rpc.define({
  id: "banyancode.spend",
  methods: {
    get: { input: GetInput, output: State },
    set: { input: SetInput, output: SetResult },
  },
  events: {
    updated: { schema: Schema.Struct({ state: State }).annotate({ identifier: "Banyan.SpendUpdated" }) },
  },
})

export interface Handlers {
  readonly get: (input: GetInput) => Effect.Effect<State, unknown>
  readonly set: (input: SetInput) => Effect.Effect<SetResult, unknown>
}

export const registerSpendRpc = (ctx: Context, handlers: Handlers) =>
  ctx.rpc.register(Definition, {
    get: (input) => handlers.get(input).pipe(Effect.orDie),
    set: (input) => handlers.set(input).pipe(Effect.orDie),
  })
