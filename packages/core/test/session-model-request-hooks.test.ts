import { describe, expect } from "bun:test"
import { SystemPart, ToolDefinition } from "@opencode/ai/effect"
import { OpenAIChat } from "@opencode/ai/protocols"
import { Agent } from "@opencode/schema/agent"
import { Money } from "@opencode/schema/money"
import { Session } from "@opencode/schema/session"
import type { SessionRequestKind } from "@opencode/plugin/effect/session"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { InstructionBuiltIns } from "@opencode/core/instructions/builtins"
import { Instructions } from "@opencode/core/instructions/index"
import { Location } from "@opencode/core/location"
import { PluginHooks } from "@opencode/core/plugin/hooks"
import { Project } from "@opencode/core/project"
import { AbsolutePath } from "@opencode/core/schema"
import { SessionModelRequest } from "@opencode/core/session/model-request"
import { SessionModelTransport } from "@opencode/core/session/model-transport"
import { SessionRunnerModel } from "@opencode/core/session/runner/model"
import { Global } from "@opencode/util/global"
import { DateTime, Effect, Layer, Schema, Stream } from "effect"
import { HttpClientRequest, HttpClientResponse } from "effect/http"
import { TestClock } from "effect/testing"
import os from "os"
import { testEffect } from "./lib/effect"
import { PluginTestLayer } from "./plugin/fixture"
import { location } from "./fixture/location"
import { tmpdirScoped } from "./fixture/tmpdir"

const it = testEffect(PluginTestLayer)

const KINDS: ReadonlyArray<SessionRequestKind> = ["primary", "compaction", "title", "generate"]

const session = Session.Info.make({
  id: Session.ID.make("ses_hook_kind"),
  projectID: Project.ID.global,
  cost: Money.USD.zero,
  tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
  time: { created: DateTime.makeUnsafe(0), updated: DateTime.makeUnsafe(0) },
  location: Location.Ref.make({ directory: AbsolutePath.make("/project") }),
})
const model = SessionRunnerModel.resolved(OpenAIChat.route.model({ id: "gpt-5.5", provider: "test" }), {
  capabilities: { tools: true, input: ["text"], output: ["text"] },
  cost: [],
  limit: { context: 200_000, output: 32_000 },
})
const transport = SessionModelTransport.Service.of({
  bind: () => ({ execute: () => Effect.die("unused WebSocket execution") }),
  close: () => Effect.void,
  closeAll: Effect.void,
})

describe("SessionModelRequest HTTP hooks", () => {
  it.effect("tags every Session request kind on http.request and http.response", () =>
    Effect.gen(function* () {
      const hooks = yield* PluginHooks.Service
      const seen: Array<{ hook: string; kind: SessionRequestKind; agent: Agent.ID }> = []
      yield* hooks.register("session", "http.request", (event) =>
        Effect.sync(() => {
          seen.push({ hook: "request", kind: event.kind, agent: event.agent })
        }),
      )
      yield* hooks.register("session", "http.response", (event) =>
        Effect.sync(() => {
          seen.push({ hook: "response", kind: event.kind, agent: event.agent })
        }),
      )
      const requests = yield* SessionModelRequest.Service.pipe(Effect.provide(SessionModelRequest.layer))

      for (const kind of KINDS) {
        const prepared = yield* requests[kind]({
          session,
          agent: Agent.ID.make("build"),
          model,
          system: [],
          messages: [],
        })
        const http = prepared.options.http
        if (!http) throw new Error(`Expected HTTP middleware for ${kind}`)
        yield* http(HttpClientRequest.post("https://example.test/v1/chat/completions"), (request) =>
          Effect.succeed(HttpClientResponse.fromWeb(request, new Response("{}", { status: 200 }))),
        )
      }

      expect(seen).toEqual(
        KINDS.flatMap((kind) => [
          { hook: "request", kind, agent: Agent.ID.make("build") },
          { hook: "response", kind, agent: Agent.ID.make("build") },
        ]),
      )
    }).pipe(Effect.provideService(SessionModelTransport.Service, transport)),
  )

  it.effect("sends a kept request's original body and a replaced request's new body", () =>
    Effect.gen(function* () {
      const hooks = yield* PluginHooks.Service
      let replace = false
      yield* hooks.register("session", "http.request", (event) =>
        Effect.sync(() => {
          if (replace) {
            event.request = new Request(event.request.url, { method: "POST", body: '{"replaced":true}' })
            return
          }
          event.request.headers.set("x-plugin", "kept")
        }),
      )
      const requests = yield* SessionModelRequest.Service.pipe(Effect.provide(SessionModelRequest.layer))
      const prepared = yield* requests.primary({
        session,
        agent: Agent.ID.make("build"),
        model,
        system: [],
        messages: [],
      })
      const http = prepared.options.http
      if (!http) throw new Error("Expected HTTP middleware")
      const original = HttpClientRequest.post("https://example.test/v1/chat/completions").pipe(
        HttpClientRequest.bodyText('{"messages":[]}', "application/json"),
      )
      const send = () => {
        const sent: HttpClientRequest.HttpClientRequest[] = []
        return http(original, (request) =>
          Effect.sync(() => {
            sent.push(request)
            return HttpClientResponse.fromWeb(request, new Response("{}", { status: 200 }))
          }),
        ).pipe(Effect.map(() => sent[0]!))
      }

      const kept = yield* send()
      expect(kept.body).toBe(original.body)
      expect(kept.headers["x-plugin"]).toBe("kept")

      replace = true
      const replaced = yield* send()
      expect(replaced.body._tag).toBe("Uint8Array")
      if (replaced.body._tag !== "Uint8Array") return
      expect(new TextDecoder().decode(replaced.body.body)).toBe('{"replaced":true}')
    }).pipe(Effect.provideService(SessionModelTransport.Service, transport)),
  )

  it.effect("keeps hook edits to a tool schema out of later requests", () =>
    Effect.gen(function* () {
      const hooks = yield* PluginHooks.Service
      yield* hooks.register("session", "context", (event) =>
        Effect.sync(() => {
          const input = event.tools.lookup!.input as { required: string[] }
          input.required.push("extra")
        }),
      )
      const requests = yield* SessionModelRequest.Service.pipe(Effect.provide(SessionModelRequest.layer))
      const inputSchema = { type: "object", properties: { id: { type: "string" } }, required: ["id"] }
      const tools = {
        definitions: [new ToolDefinition({ name: "lookup", description: "Lookup", inputSchema })],
        execute: () => Effect.die("unused tool execution"),
      }

      const required = yield* Effect.forEach([1, 2], () =>
        requests
          .primary({ session, agent: Agent.ID.make("build"), model, system: [], messages: [], tools })
          .pipe(
            Effect.map((prepared) => {
              const tool = prepared.request.tools[0]
              return tool?.type === "tool" ? tool.inputSchema.required : undefined
            }),
          ),
      )

      expect(required).toEqual([
        ["id", "extra"],
        ["id", "extra"],
      ])
      expect(inputSchema.required).toEqual(["id"])
    }).pipe(Effect.provideService(SessionModelTransport.Service, transport)),
  )

  it.effect("offers the WebSocket executor alongside HTTP hooks and routes the WebSocket hooks", () =>
    Effect.gen(function* () {
      const hooks = yield* PluginHooks.Service
      const seen: string[] = []
      yield* hooks.register("session", "http.request", () => Effect.sync(() => void seen.push("http.request")))
      yield* hooks.register("session", "experimental.ws.handshake", (event) =>
        Effect.sync(() => {
          seen.push(`handshake:${event.kind}:${event.url}`)
          event.headers.authorization = "Bearer minted"
          delete event.headers["api-key"]
        }),
      )
      yield* hooks.register("session", "experimental.ws.send", (event) =>
        Effect.sync(() => {
          seen.push(`send:${event.kind}:${event.frame}`)
          event.frame = `${event.frame}+plugin`
        }),
      )
      yield* hooks.register("session", "experimental.ws.receive", (event) =>
        Effect.sync(() => {
          seen.push(`receive:${event.kind}:${event.frame}`)
          event.frame = event.frame.toUpperCase()
        }),
      )
      const bound: Array<{ url: string; headers: Record<string, string> }> = []
      const frames: string[] = []
      const websocketTransport = SessionModelTransport.Service.of({
        bind: (_sessionID, interceptor) => ({
          execute: () =>
            Effect.gen(function* () {
              if (!interceptor?.handshake || !interceptor.send || !interceptor.receive)
                throw new Error("Expected a full WebSocket interceptor")
              bound.push(
                yield* interceptor.handshake({ url: "wss://example.test/v1/responses", headers: { "api-key": "k" } }),
              )
              frames.push(yield* interceptor.send("create"))
              frames.push(yield* interceptor.receive("created"))
              return { frames: Stream.empty, complete: Effect.void }
            }),
        }),
        close: () => Effect.void,
        closeAll: Effect.void,
      })
      const requests = yield* SessionModelRequest.Service.pipe(
        Effect.provide(SessionModelRequest.layer),
        Effect.provideService(SessionModelTransport.Service, websocketTransport),
      )
      const prepared = yield* requests.primary({
        session,
        agent: Agent.ID.make("build"),
        model: SessionRunnerModel.resolved(OpenAIChat.route.model({ id: "gpt-5.5", provider: "test" }), {
          capabilities: { tools: true, input: ["text"], output: ["text"] },
          cost: [],
          limit: { context: 200_000, output: 32_000 },
          transport: "websocket",
        }),
        system: [],
        messages: [],
        webSocket: "session",
      })

      expect(prepared.options.http).toBeDefined()
      expect(prepared.options.webSocket).toBeDefined()
      yield* prepared.options.webSocket!.execute({} as never)
      expect(bound).toEqual([{ url: "wss://example.test/v1/responses", headers: { authorization: "Bearer minted" } }])
      expect(frames).toEqual(["create+plugin", "CREATED"])
      expect(seen).toEqual([
        "handshake:primary:wss://example.test/v1/responses",
        "send:primary:create",
        "receive:primary:created",
      ])
    }),
  )
})

describe("SessionModelRequest stable system prefix", () => {
  const volatile = { system: { volatility: "dynamic" } }
  const text = (value: string, metadata?: Record<string, unknown>) => ({
    type: "text" as const,
    text: value,
    ...(metadata === undefined ? {} : { metadata }),
  })
  const prepare = (requests: SessionModelRequest.Interface, system: Array<SystemPart>) =>
    requests.primary({ session, agent: Agent.ID.make("build"), model, system, messages: [] })

  it.effect("moves volatile parts behind stable ones so a change cannot cut the prefix", () =>
    Effect.gen(function* () {
      const hooks = yield* PluginHooks.Service
      let graph = "Graph state: missing"
      yield* hooks.register("session", "context", (event) =>
        Effect.sync(() => {
          event.system.push(text("stable codegraph policy"))
          event.system.push(text(graph, volatile))
          event.system.push(text("stable orchestration policy"))
        }),
      )
      const requests = yield* SessionModelRequest.Service.pipe(Effect.provide(SessionModelRequest.layer))
      const first = yield* prepare(requests, [SystemPart.make("agent prompt")])
      graph = "Graph state: ready (42 symbols)"
      const second = yield* prepare(requests, [SystemPart.make("agent prompt")])

      expect(first.event.system.map((part) => part.text)).toEqual([
        "agent prompt",
        "stable codegraph policy",
        "stable orchestration policy",
        "Graph state: missing",
      ])
      expect(second.event.system.map((part) => part.text)).toEqual([
        "agent prompt",
        "stable codegraph policy",
        "stable orchestration policy",
        "Graph state: ready (42 symbols)",
      ])
      // Everything before the volatile tail is byte-for-byte identical across turns.
      expect(second.event.system.slice(0, -1)).toEqual(first.event.system.slice(0, -1))
      // The wire request keeps the assembled order.
      expect(second.request.system.map((part) => part.text)).toEqual(second.event.system.map((part) => part.text))
    }).pipe(Effect.provideService(SessionModelTransport.Service, transport)),
  )

  it.effect("leaves unmarked parts in hook order", () =>
    Effect.gen(function* () {
      const hooks = yield* PluginHooks.Service
      yield* hooks.register("session", "context", (event) =>
        Effect.sync(() => {
          event.system.push(text("stable codegraph policy"))
          event.system.push(text("Graph state: missing"))
          event.system.push(text("stable orchestration policy"))
        }),
      )
      const requests = yield* SessionModelRequest.Service.pipe(Effect.provide(SessionModelRequest.layer))
      const prepared = yield* prepare(requests, [SystemPart.make("agent prompt")])
      expect(prepared.event.system.map((part) => part.text)).toEqual([
        "agent prompt",
        "stable codegraph policy",
        "Graph state: missing",
        "stable orchestration policy",
      ])
    }).pipe(Effect.provideService(SessionModelTransport.Service, transport)),
  )
})

describe("SessionModelRequest stable instruction prefix", () => {
  const day = Date.parse("2026-06-03T12:00:00.000Z")
  const nextDay = day + 24 * 60 * 60 * 1000
  const agent = { ...Agent.Info.default(Agent.ID.make("build")), system: "agent prompt" }
  const tools = { definitions: [], execute: () => Effect.die(new Error("unused tool execution")) }
  // Stands in for the project-level instructions a real session discovers.
  const project = Instructions.make({
    key: Instructions.Key.make("test/project"),
    codec: Schema.toCodecJson(Schema.String),
    read: Effect.succeed("Project instructions"),
    render: { initial: String, changed: (_previous, current) => current },
  })

  const builtins = (directory: string) =>
    AppNodeBuilder.build(InstructionBuiltIns.node, [
      Location.node.replace(
        Layer.succeed(
          Location.Service,
          Location.Service.of(
            location(
              { directory: AbsolutePath.make(directory) },
              { projectDirectory: AbsolutePath.make(directory) },
            ),
          ),
        ),
      ),
      Global.node.replace(Global.layerWith({ config: os.tmpdir(), tmp: os.tmpdir() })),
    ])

  // Renders the real baseline: a static project source plus the built-in date and environment,
  // with one injected directory and one injected clock time. The clock is fresh per render: the
  // shared test clock must not jump years past the plugin layer's periodic fibers.
  const render = (directory: string, time: number) =>
    Effect.gen(function* () {
      yield* TestClock.setTime(time)
      const built = yield* InstructionBuiltIns.Service
      const list = Instructions.combine([project, yield* built.load()])
      const admission = yield* Instructions.read(list).pipe(Effect.flatMap(Instructions.diff))
      const values = Object.fromEntries(
        Object.entries(admission.delta).flatMap(([key, hash]) =>
          hash === "removed" ? [] : [[key, admission.blobs[hash]!] as const],
        ),
      )
      return Instructions.renderInitial(list, values)
    }).pipe(Effect.provide(Layer.merge(builtins(directory), TestClock.layer())))

  const prepare = (requests: SessionModelRequest.Interface, initial: ReadonlyArray<Instructions.Rendered>) =>
    requests.primary({
      session,
      agent: Agent.ID.make("build"),
      model,
      system: SessionModelRequest.baseTranscript({ agent, model, tools, initial, messages: [] }).system,
      messages: [],
    })

  it.effect("keeps the static prefix identical across directories and dates", () =>
    Effect.gen(function* () {
      const { one, two } = yield* Effect.all({ one: tmpdirScoped(), two: tmpdirScoped() })
      const hooks = yield* PluginHooks.Service
      yield* hooks.register("session", "context", (event) =>
        Effect.sync(() => {
          event.system.push(SystemPart.make("stable codegraph policy"))
          event.system.push(SystemPart.make("stable orchestration policy"))
        }),
      )
      const requests = yield* SessionModelRequest.Service.pipe(Effect.provide(SessionModelRequest.layer))
      const initialOne = yield* render(one.path, day)
      const initialTwo = yield* render(two.path, nextDay)
      const first = yield* prepare(requests, initialOne)
      const second = yield* prepare(requests, initialTwo)
      const texts = (prepared: SessionModelRequest.Prepared) => prepared.request.system.map((part) => part.text)
      const firstTexts = texts(first)
      const secondTexts = texts(second)

      // The plugin blocks sit between the static baseline and the dynamic tail.
      expect(firstTexts).toHaveLength(5)
      expect(firstTexts.slice(0, 4)).toEqual([
        "agent prompt",
        "Project instructions",
        "stable codegraph policy",
        "stable orchestration policy",
      ])
      // Everything before the tail is byte-identical: only the date and directory differ.
      expect(firstTexts.slice(0, -1)).toEqual(secondTexts.slice(0, -1))
      expect(firstTexts.at(-1)).not.toBe(secondTexts.at(-1))
      expect(firstTexts.at(-1)).toContain(new Date(day).toDateString())
      expect(secondTexts.at(-1)).toContain(new Date(nextDay).toDateString())
      expect(firstTexts.at(-1)).toContain(one.path)
      expect(secondTexts.at(-1)).toContain(two.path)
      expect(firstTexts.slice(0, -1).join("\n")).not.toContain(one.path)
      // The tail is one marked part holding the dynamic sources in their original order.
      expect(first.request.system.at(-1)?.metadata).toMatchObject({
        system: { volatility: "dynamic" },
        experimental: { instructions: [{ key: "core/date" }, { key: "core/environment" }] },
      })
      expect(first.request.system[1]?.metadata?.system).toBeUndefined()
      // The two groups rejoin to the single baseline part's text.
      expect(`${firstTexts[1]}\n\n${firstTexts.at(-1)}`).toBe(Instructions.join(initialOne))
    }).pipe(Effect.provideService(SessionModelTransport.Service, transport)),
  )
})

