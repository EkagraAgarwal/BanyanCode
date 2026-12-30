import type { Context } from "@opencode/plugin/effect/plugin"
import { Tool } from "@opencode/schema/tool"
import { Global } from "@opencode/util/global"
import { Clock, Effect, Option, Schema, type Scope, Stream } from "effect"
import { mkdir, rm, writeFile } from "node:fs/promises"
import path from "node:path"
import { pathToFileURL } from "node:url"
import { profileOf } from "../agents/apply.js"
import type { Loaded } from "../config/index.js"
import { page } from "./page.js"
import { approve, describeTodos, edit, EMPTY, nudge, type Result, slug, text, write } from "./plan.js"
import EDIT from "./prompt/edit.txt"
import GUIDANCE from "./prompt/guidance.txt"
import PLANNER from "./prompt/planner.txt"
import TODO from "./prompt/todo.txt"
import WRITE from "./prompt/write.txt"
import { Definition, State, Todo } from "./rpc.js"

export const PLAN_WRITE = "plan_write"
export const PLAN_EDIT = "plan_edit"
export const PLAN_READ = "plan_read"
export const TODO_WRITE = "todowrite"

const PREFIX = "plan:"
const decode = Schema.decodeUnknownOption(State)

const Section = Schema.Struct({
  id: Schema.String.annotate({ description: "Short stable id, such as server-routes" }),
  title: Schema.optional(Schema.String).annotate({ description: "Heading. Omit in plan_edit to keep the current one" }),
  html: Schema.String.annotate({
    description:
      "The section's body as HTML. Leave out headings, step numbers, checkboxes, progress, scripts, styles and images. Colour an svg with var(--text), var(--muted), var(--line), var(--fill), var(--accent), var(--good), var(--warn) or var(--bad), so it fits light and dark",
  }),
  step: Schema.optional(Schema.Boolean).annotate({ description: "True when the section is work to do" }),
})

export const WriteInput = Schema.Struct({
  title: Schema.String.annotate({ description: "What the plan achieves, in a few words" }),
  summary: Schema.String.annotate({ description: "One or two sentences of HTML: what will be different and for whom" }),
  sections: Schema.Array(Section).annotate({ description: "Every section of the plan, in reading order" }),
})

export const EditInput = Schema.Struct({
  note: Schema.String.annotate({ description: "What changed and why, in one sentence" }),
  sections: Schema.optional(Schema.Array(Section)).annotate({ description: "New and changed sections only" }),
  after: Schema.optional(Schema.String).annotate({ description: "Section id that new sections follow" }),
  remove: Schema.optional(Schema.Array(Schema.String)).annotate({ description: "Section ids to remove" }),
  title: Schema.optional(Schema.String).annotate({ description: "New title, when it changes" }),
  summary: Schema.optional(Schema.String).annotate({ description: "New summary, when it changes" }),
})

export const TodoInput = Schema.Struct({
  todos: Schema.Array(
    Schema.Struct({
      content: Schema.String.annotate({ description: "Brief description of the task" }),
      status: Todo.fields.status.annotate({ description: "pending, in_progress, completed or cancelled" }),
      section: Schema.optional(Schema.String).annotate({ description: "Id of the plan step it carries out" }),
    }),
  ).annotate({ description: "The whole list, in order" }),
})

const Written = Schema.Struct({ version: Schema.Number, sections: Schema.Array(Schema.String) })

export interface PlanDeps {
  readonly config: { readonly get: () => Effect.Effect<Loaded> }
  /** Where plan pages are written. Tests pass their own. */
  readonly directory?: string
}

/**
 * One HTML plan and one to-do list per session.
 *
 * Both live in the plugin's storage, so they outlast compaction, and every write is published to clients and saved as
 * a page for the browser. `todowrite` replaces core's experimental tool of the same name: it keeps the input clients
 * already read and adds the link from an item to the plan step it carries out.
 */
export const register = (ctx: Context, deps: PlanDeps): Effect.Effect<void, never, Scope.Scope> =>
  Effect.gen(function* () {
    if ((yield* deps.config.get()).config.banyancode_plans === false) return
    const directory = deps.directory ?? path.join(Global.Path.data, "plans")
    const fileOf = (sessionID: string) => path.join(directory, `${sessionID.replace(/[^\w-]/g, "_")}.html`)

    const stored = (sessionID: string) =>
      ctx.storage.get(PREFIX + sessionID).pipe(Effect.map((value) => Option.getOrUndefined(decode(value))))

    /** A fork starts from the plan it was forked with, until it writes its own. */
    const read = Effect.fn("banyancode.plan.read")(function* (sessionID: Tool.Context["sessionID"]) {
      const own = yield* stored(sessionID)
      if (own !== undefined) return own
      const session = yield* ctx.session.get({ sessionID }).pipe(Effect.option)
      const source = Option.getOrUndefined(session)?.fork?.sessionID
      return (source === undefined ? undefined : yield* stored(source)) ?? EMPTY
    })

    /** A subagent reads the plan of the session that started it. */
    const readUp = Effect.fn("banyancode.plan.readUp")(function* (sessionID: Tool.Context["sessionID"]) {
      let current: Tool.Context["sessionID"] | undefined = sessionID
      while (current !== undefined) {
        const state: State = yield* read(current)
        if (state.plan !== null) return state
        const session: { readonly parentID?: Tool.Context["sessionID"] | undefined } | undefined =
          Option.getOrUndefined(yield* ctx.session.get({ sessionID: current }).pipe(Effect.option))
        current = session?.parentID
      }
      return EMPTY
    })

    const rpc = yield* ctx.rpc
      .register(Definition, {
        get: (input) => read(input.sessionID as Tool.Context["sessionID"]),
        approve: (input): Effect.Effect<State> =>
          Effect.gen(function* () {
            const sessionID = input.sessionID as Tool.Context["sessionID"]
            const state = yield* read(sessionID)
            if (state.plan === null) return state
            return yield* save(sessionID, { ...state, plan: approve(state.plan, input.version) })
          }),
      })
      .pipe(Effect.orDie)

    const save = Effect.fn("banyancode.plan.save")(function* (sessionID: string, next: State) {
      const html = page(next)
      const file = fileOf(sessionID)
      // The page is a copy for the browser. A full disk must not lose the plan itself.
      const written =
        html !== undefined &&
        (yield* Effect.tryPromise(async () => {
          await mkdir(directory, { recursive: true })
          await writeFile(file, html)
        }).pipe(
          Effect.as(true),
          Effect.catchCause((cause) =>
            Effect.logWarning("banyancode: could not save the plan page", { cause }).pipe(Effect.as(false)),
          ),
        ))
      const state: State = { plan: next.plan, todos: next.todos, ...(written ? { page: file } : {}) }
      yield* ctx.storage.set(PREFIX + sessionID, state as unknown as Schema.Json)
      yield* rpc.events
        .emit("changed", { sessionID, state })
        .pipe(Effect.catchCause((cause) => Effect.logWarning("banyancode: could not publish a plan change", { cause })))
      return state
    })

    const apply = (
      sessionID: Tool.Context["sessionID"],
      state: State,
      result: Result,
      verb: string,
    ): Effect.Effect<Tool.Result<typeof Written>, Tool.Error> =>
      Effect.gen(function* () {
        if ("error" in result) return yield* new Tool.Error({ message: result.error })
        const saved = yield* save(sessionID, { ...state, plan: result.plan })
        const sections = result.plan.sections.map((section) => section.id)
        return {
          output: { version: result.plan.version, sections },
          content: [
            `${verb}: ${result.plan.title}. Sections: ${sections.join(", ")}.`,
            ...(saved.page === undefined ? [] : [`Page: ${pathToFileURL(saved.page).href}`]),
          ].join("\n"),
        }
      })

    yield* ctx.tool
      .transform((editor) => {
        editor.add({
          name: PLAN_WRITE,
          description: WRITE.trim(),
          input: WriteInput,
          output: Written,
          options: { codemode: false, permission: PLAN_WRITE },
          execute: (input, context) =>
            Effect.gen(function* () {
              const state = yield* read(context.sessionID)
              const now = yield* Clock.currentTimeMillis
              return yield* apply(context.sessionID, state, write(state.plan, input, now), "Plan written")
            }),
        })
        editor.add({
          name: PLAN_EDIT,
          description: EDIT.trim(),
          input: EditInput,
          output: Written,
          options: { codemode: false, permission: PLAN_EDIT },
          execute: (input, context) =>
            Effect.gen(function* () {
              const state = yield* read(context.sessionID)
              const now = yield* Clock.currentTimeMillis
              return yield* apply(context.sessionID, state, edit(state.plan, input, now), "Plan updated")
            }),
        })
        editor.add({
          name: PLAN_READ,
          description:
            "Use to read the current plan. Returns its sections with their ids, and its progress. A subagent gets the plan of the session that started it.",
          input: Schema.Struct({}),
          options: { codemode: false, permission: PLAN_READ },
          execute: (_, context) => readUp(context.sessionID).pipe(Effect.map((state) => ({ content: text(state) }))),
        })
        editor.add({
          name: TODO_WRITE,
          description: TODO.trim(),
          input: TodoInput,
          options: { codemode: false, permission: TODO_WRITE },
          execute: (input, context) =>
            Effect.gen(function* () {
              const state = yield* read(context.sessionID)
              const todos = input.todos.map(
                (todo): Todo => ({
                  content: todo.content,
                  status: todo.status,
                  ...(todo.section ? { section: slug(todo.section) } : {}),
                }),
              )
              yield* save(context.sessionID, { ...state, todos })
              return {
                content: [describeTodos(todos), nudge(state, todos)].filter((line) => line !== undefined).join("\n"),
                metadata: { todos },
              }
            }),
        })
      })
      .pipe(Effect.orDie)

    yield* ctx.session
      .hook("context", (event) =>
        Effect.gen(function* () {
          if (!(PLAN_WRITE in event.tools)) return
          const loaded = yield* deps.config.get()
          if (profileOf(loaded.config, event.agent) === "lean") return
          event.system.push({
            type: "text",
            text: event.agent === "plan" ? `${GUIDANCE.trim()}\n\n${PLANNER.trim()}` : GUIDANCE.trim(),
            metadata: { banyancode: { source: "plan" } },
          })
        }).pipe(Effect.catchCause(() => Effect.void)),
      )
      .pipe(Effect.orDie)

    yield* ctx.event.subscribe({ types: ["session.deleted"] }).pipe(
      Stream.runForEach((event) =>
        Effect.gen(function* () {
          yield* ctx.storage.remove(PREFIX + event.data.sessionID)
          yield* Effect.promise(() => rm(fileOf(event.data.sessionID), { force: true }).catch(() => undefined))
        }),
      ),
      Effect.forkScoped({ startImmediately: true }),
    )
  })
