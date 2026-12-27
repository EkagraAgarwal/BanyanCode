import type {
  EventSubscribeOutput,
  JsonValue,
  LocationRef,
  OpenCodeClient,
  SessionMessageAssistantTool,
  SessionMessageInfo,
  ToolContent,
} from "@opencode/client/promise"
import { SessionMessage } from "@opencode/schema/session-message"
import { EOL } from "node:os"
import { readFile } from "node:fs/promises"
import { nonEmptyToolContent, toolOutputText, type MiniToolPart } from "@opencode/tui/mini/tool"
import { rateLimitMessage } from "@opencode/tui/util/rate-limit"
import { UI } from "./ui"

type Model = {
  providerID: string
  modelID: string
}

type File = {
  url: string
  filename: string
  mime: string
}

type Input = {
  client: OpenCodeClient
  sessionID: string
  location: LocationRef
  message: string
  files: File[]
  agent?: string
  model?: Model
  variant?: string
  thinking: boolean
  format: "default" | "json"
  auto: boolean
  /** Interrupt the run once this run's spend, subagents included, reaches this many dollars. */
  maxCost?: number
  /** True when the client is attached to a shared server rather than an exclusive in-process one. */
  attached: boolean
  compatibility?: "v1"
  renderTool: (part: SessionMessageAssistantTool) => Promise<void>
  renderToolError: (part: SessionMessageAssistantTool) => Promise<void>
}

type StartedPart = {
  id: string
  timestamp: number
}

type ToolState = StartedPart & {
  assistantMessageID: string
  tool: string
  input: Record<string, JsonValue>
  raw?: string
  provider?: unknown
  native?: SessionMessageAssistantTool["native"]
  metadata: Record<string, JsonValue>
  content: ToolContent[]
}

type V2Event = EventSubscribeOutput
type FormRequest = Extract<V2Event, { type: "form.created" }>["data"]["form"]

// MCP elicitations are temporarily owned by the "global" sentinel instead of a real
// session. An exclusive local process may treat them as this run's blockers; an
// attached client must not cancel input that may belong to another session.
const GLOBAL_FORM_SESSION_ID = "global"

const QUESTION_CANCELLED_FEEDBACK =
  "This non-interactive run cannot ask the user questions, so the question was cancelled. Continue without an answer; make reasonable assumptions and state them."

const PERMISSION_REJECTED_FEEDBACK =
  "This non-interactive run cannot ask the user for permission, so the request was rejected. Continue without this action."

export async function runNonInteractivePrompt(input: Input) {
  const controller = new AbortController()
  const stream = input.client.event.subscribe({ signal: controller.signal })[Symbol.asyncIterator]()
  const connected = await stream.next()
  if (connected.done) throw new Error("Event stream disconnected before prompt admission")

  const messageID = SessionMessage.ID.create()
  const starts = new Map<string, StartedPart>()
  const tools = new Map<string, ToolState>()
  const renderedText = new Map<string, string>()
  const renderedReasoning = new Map<string, string>()
  const renderedTools = new Set<string>()
  // Live step events stop being read once the session goes idle, and the last step usually ends after
  // that. Reconcile uses this to emit only the step_start/step_finish lines the live stream missed.
  const steps = new Map<string, "started" | "ended">()
  let submitted = false
  let promoted = false
  let emittedError = false
  let permissionRejected = false
  let formCancelled = false
  let interrupted = false
  let capped = false
  let unpriced = false
  let v1InvalidOutput = false
  let prePromotionError: { message: string; [key: string]: unknown } | undefined
  let finalizing = false
  let admission: AbortController | undefined
  let pendingStep: { timestamp: number; part: { messageID: string }; label: string } | undefined
  // A step failure followed by a retry is not the run's outcome: the last attempt decides the error and exit code.
  let failedStep: string | undefined
  const retried = new Set<string>()
  // The header last printed for each step. A retry restarts the same step, so it repeats the header only
  // when the retry changed the agent or model.
  const headers = new Map<string, string>()
  // The model of the latest step, so a rate limit can name the model that hit it.
  let stepModel: { providerID: string; id: string } | undefined
  // Held until the failed step has printed, so the lines read in the order things happened.
  let movedModel: { providerID: string; id: string; reason: string } | undefined
  const reportMovedModel = () => {
    if (!movedModel) return false
    UI.println(
      UI.Style.TEXT_WARNING_BOLD + "Switched model" + UI.Style.TEXT_NORMAL,
      `to ${movedModel.providerID}/${movedModel.id}: ${movedModel.reason}`,
    )
    movedModel = undefined
    return true
  }

  const errorText = async (error: { type: string; message: string; retryAfterMs?: number }) => {
    if (!stepModel || (error.type !== "provider.rate-limit" && error.type !== "provider.quota")) return error.message
    const models = await input.client.model
      .list({ location: input.location })
      .then((result) => result.data)
      .catch(() => [])
    return rateLimitMessage({ error, model: stepModel, models, command: "--model" }) ?? error.message
  }

  const emit = (type: string, timestamp: number, data: Record<string, unknown>) => {
    if (input.format !== "json") return false
    process.stdout.write(JSON.stringify({ type, timestamp, sessionID: input.sessionID, ...data }) + EOL)
    return true
  }

  const writeText = (part: { text: string; [key: string]: unknown }, timestamp: number) => {
    if (emit("text", timestamp, { part })) return
    const text = part.text.trim()
    if (!text) return
    if (!process.stdout.isTTY) {
      process.stdout.write(text + EOL)
      return
    }
    UI.empty()
    UI.println(text)
    UI.empty()
  }

  const writeReasoning = (part: { text: string; [key: string]: unknown }, timestamp: number) => {
    if (emit("reasoning", timestamp, { part })) return
    const text = part.text.trim()
    if (!text) return
    const line = `Thinking: ${text}`
    if (!process.stdout.isTTY) return void process.stdout.write(line + EOL)
    UI.empty()
    UI.println(`${UI.Style.TEXT_DIM}\u001b[3m${line}\u001b[0m${UI.Style.TEXT_NORMAL}`)
    UI.empty()
  }

  const flushStep = () => {
    if (!pendingStep) return
    const value = pendingStep
    pendingStep = undefined
    if (!emit("step_start", value.timestamp, { part: value.part }) && input.format !== "json")
      printHeader(value.part.messageID, value.label)
  }

  const printHeader = (messageID: string, label: string) => {
    if (headers.get(messageID) === label) return
    headers.set(messageID, label)
    UI.empty()
    UI.println(label)
    UI.empty()
  }

  // Subagents run in child sessions; their asks and questions belong to this run too. Other
  // sessions on a shared server (e.g. the TUI's) must be left alone.
  const owned = new Map<string, Promise<boolean>>([[input.sessionID, Promise.resolve(true)]])
  const ownsSession = (sessionID: string): Promise<boolean> => {
    const known = owned.get(sessionID)
    if (known) return known
    const result =
      sessionID === GLOBAL_FORM_SESSION_ID
        ? Promise.resolve(false)
        : input.client.session
            .get({ sessionID })
            .then((session) => (session.parentID ? ownsSession(session.parentID) : false))
            .catch(() => false)
    owned.set(sessionID, result)
    return result
  }

  const replyPermission = async (request: {
    id: string
    sessionID: string
    action: string
    resources: ReadonlyArray<string>
  }) => {
    // Nobody can approve here. Outside V1 compatibility, reject with feedback so the tool fails
    // as ordinary model-visible output and the model continues without the action.
    const continuing = !input.auto && input.compatibility !== "v1"
    if (!input.auto) {
      if (!continuing) permissionRejected = true
      UI.println(
        UI.Style.TEXT_WARNING_BOLD + "!",
        UI.Style.TEXT_NORMAL +
          `permission requested: ${request.action} (${request.resources.join(", ")}); auto-rejecting`,
      )
    }
    await input.client.permission
      .reply({
        sessionID: request.sessionID,
        requestID: request.id,
        decision: input.auto ? "once" : "reject",
        ...(continuing ? { message: PERMISSION_REJECTED_FEEDBACK } : {}),
      })
      .catch(() => {})
    if (!input.auto && !continuing) {
      await input.client.session.interrupt({ sessionID: input.sessionID }).catch(() => {})
    }
  }

  const cancelForm = async (request: Pick<FormRequest, "id" | "sessionID" | "metadata">) => {
    // Nobody can answer a question here. Outside V1 compatibility, cancel it with a message so the
    // question tool fails as ordinary model-visible output and the model continues without an answer.
    const continuing = request.metadata?.kind === "question" && input.compatibility !== "v1"
    try {
      await input.client.session.form.cancel(
        {
          sessionID: request.sessionID,
          formID: request.id,
          ...(continuing ? { message: QUESTION_CANCELLED_FEEDBACK } : {}),
        },
        ...formRequestOptions(request.sessionID === GLOBAL_FORM_SESSION_ID ? input.location : undefined),
      )
    } catch (error) {
      if (!formAlreadySettled(error)) throw error
    }
    if (continuing) return
    formCancelled = true
    if (input.compatibility !== "v1") process.exitCode = 1
  }

  const consume = async () => {
    while (!controller.signal.aborted) {
      const next = await stream.next().catch((error) => {
        if (!emittedError) throw error
        return { done: true as const, value: undefined }
      })
      if (next.done) {
        if (emittedError) return
        throw new Error("Event stream disconnected during prompt execution")
      }
      const event = next.value

      if (event.type === "permission.asked" && submitted && (await ownsSession(event.data.sessionID))) {
        await replyPermission(event.data)
        continue
      }
      if (
        event.type === "form.created" &&
        submitted &&
        ((await ownsSession(event.data.form.sessionID)) ||
          (!input.attached &&
            event.data.form.sessionID === GLOBAL_FORM_SESSION_ID &&
            sameLocation(event.location, input.location)))
      ) {
        await cancelForm(event.data.form)
        continue
      }
      if (
        event.type === "session.step.ended" &&
        input.maxCost !== undefined &&
        promoted &&
        !finalizing &&
        !interrupted &&
        (event.data.sessionID === input.sessionID || (await ownsSession(event.data.sessionID)))
      ) {
        await checkCap(input.maxCost, event.data)
      }
      if (!("sessionID" in event.data) || event.data.sessionID !== input.sessionID) continue
      const time = toMillis("created" in event ? event.created : undefined)

      if (event.type === "session.inbox.delivered") {
        if (event.data.inboxID === messageID) {
          promoted = true
          prePromotionError = undefined
          continue
        }
      }
      if (
        event.type === "session.execution.interrupted" &&
        event.data.reason === "user" &&
        (interrupted || permissionRejected || formCancelled)
      ) {
        return
      }
      if (!promoted && event.type === "session.execution.failed") {
        prePromotionError = event.data.error
        if (finalizing) return
        continue
      }
      if (
        !promoted &&
        finalizing &&
        (event.type === "session.execution.succeeded" || event.type === "session.execution.interrupted")
      )
        return
      if (!promoted) continue
      if (finalizing && !event.type.startsWith("session.execution.")) continue

      if (event.type === "session.step.started") {
        stepModel = event.data.model
        // A failed compaction leaves no retry, so the first step on the new model reports the switch.
        if (movedModel?.providerID === stepModel.providerID && movedModel.id === stepModel.id) reportMovedModel()
        const part = {
          id: partID(event.id),
          sessionID: input.sessionID,
          messageID: event.data.assistantMessageID,
          type: "step-start",
          snapshot: event.data.snapshot,
        }
        if (input.compatibility === "v1") {
          pendingStep = {
            timestamp: time,
            part,
            label: `> ${event.data.agent} · ${event.data.model.id}`,
          }
          continue
        }
        steps.set(event.data.assistantMessageID, "started")
        if (!emit("step_start", time, { part }) && input.format !== "json")
          printHeader(event.data.assistantMessageID, `> ${event.data.agent} · ${event.data.model.id}`)
        continue
      }

      if (event.type === "session.text.started") {
        flushStep()
        starts.set(`text\u0000${contentKey(event.data.assistantMessageID, event.data.ordinal)}`, {
          id: partID(event.id),
          timestamp: time,
        })
        continue
      }
      if (event.type === "session.text.ended") {
        const key = contentKey(event.data.assistantMessageID, event.data.ordinal)
        const started = starts.get(`text\u0000${key}`)
        starts.delete(`text\u0000${key}`)
        const part = {
          id: started?.id ?? partID(event.id),
          sessionID: input.sessionID,
          messageID: event.data.assistantMessageID,
          type: "text",
          text: event.data.text,
          time: { start: started?.timestamp ?? time, end: time },
        }
        renderedText.set(key, event.data.text)
        writeText(part, time)
        continue
      }

      if (event.type === "session.reasoning.started") {
        flushStep()
        starts.set(`reasoning\u0000${contentKey(event.data.assistantMessageID, event.data.ordinal)}`, {
          id: partID(event.id),
          timestamp: time,
        })
        continue
      }
      if (event.type === "session.reasoning.ended" && input.thinking) {
        const key = contentKey(event.data.assistantMessageID, event.data.ordinal)
        const started = starts.get(`reasoning\u0000${key}`)
        starts.delete(`reasoning\u0000${key}`)
        const part = {
          id: started?.id ?? partID(event.id),
          sessionID: input.sessionID,
          messageID: event.data.assistantMessageID,
          type: "reasoning",
          text: event.data.text,
          metadata: event.data.native,
          time: { start: started?.timestamp ?? time, end: time },
        }
        renderedReasoning.set(key, event.data.text)
        writeReasoning(part, time)
        continue
      }

      if (event.type === "session.tool.input.started") {
        flushStep()
        tools.set(toolKey(event.data.assistantMessageID, event.data.id), {
          id: partID(event.id),
          timestamp: time,
          assistantMessageID: event.data.assistantMessageID,
          tool: event.data.name,
          input: {},
          metadata: {},
          content: [],
        })
        continue
      }
      if (event.type === "session.tool.input.ended") {
        const current = tools.get(toolKey(event.data.assistantMessageID, event.data.id))
        if (current) current.raw = event.data.text
        continue
      }
      if (event.type === "session.tool.input.delta") {
        const current = tools.get(toolKey(event.data.assistantMessageID, event.data.id))
        if (current) current.raw = (current.raw ?? "") + event.data.delta
        continue
      }
      if (event.type === "session.tool.called") {
        flushStep()
        const key = toolKey(event.data.assistantMessageID, event.data.id)
        const current = tools.get(key)
        tools.set(key, {
          id: current?.id ?? partID(event.id),
          timestamp: current?.timestamp ?? time,
          assistantMessageID: event.data.assistantMessageID,
          tool: current?.tool ?? "tool",
          input: event.data.input,
          raw: current?.raw,
          provider: { executed: event.data.executed, state: event.data.native },
          native: event.data.native,
          metadata: {},
          content: [],
        })
        continue
      }
      if (event.type === "session.tool.progress") {
        const current = tools.get(toolKey(event.data.assistantMessageID, event.data.id))
        if (current) {
          current.metadata = event.data.metadata
        }
        continue
      }
      if (event.type === "session.tool.success") {
        const key = toolKey(event.data.assistantMessageID, event.data.id)
        const current = tools.get(key) ?? fallbackTool(event)
        const tool: SessionMessageAssistantTool = {
          type: "tool",
          id: event.data.id,
          name: current.tool,
          executed: event.data.executed,
          native: event.data.native ? { ...current.native, ...event.data.native } : current.native,
          state: {
            status: "completed",
            input: current.input,
            metadata: event.data.metadata,
            content: event.data.content,
          },
          time: { created: current.timestamp, ran: current.timestamp, completed: time },
        }
        const part: MiniToolPart = {
          partID: current.id,
          sessionID: input.sessionID,
          messageID: event.data.assistantMessageID,
          type: "tool",
          id: event.data.id,
          tool: current.tool,
          state: {
            status: "completed",
            input: current.input,
            output: toolOutputText(current.tool, event.data.content),
            title: current.tool,
            metadata: {
              metadata: event.data.metadata,
              content: event.data.content,
              providerCall: current.provider,
              providerResult: { executed: event.data.executed, state: event.data.native },
              rawInput: current.raw,
            },
            time: { start: current.timestamp, end: time },
          },
        }
        tools.delete(key)
        renderedTools.add(key)
        if (!emit("tool_use", time, { part })) await input.renderTool(tool)
        continue
      }
      if (event.type === "session.tool.failed") {
        const key = toolKey(event.data.assistantMessageID, event.data.id)
        const current = tools.get(key) ?? fallbackTool(event)
        const error = event.data.error.message
        const metadata = event.data.metadata ?? current.metadata
        const content = event.data.content ?? nonEmptyToolContent(current.content)
        const tool: SessionMessageAssistantTool = {
          type: "tool",
          id: event.data.id,
          name: current.tool,
          executed: event.data.executed,
          native: event.data.native ? { ...current.native, ...event.data.native } : current.native,
          state: {
            status: "error",
            input: current.input,
            metadata,
            content,
            error: event.data.error,
          },
          time: { created: current.timestamp, ran: current.timestamp, completed: time },
        }
        const part: MiniToolPart = {
          partID: current.id,
          sessionID: input.sessionID,
          messageID: event.data.assistantMessageID,
          type: "tool",
          id: event.data.id,
          tool: current.tool,
          state: {
            status: "error",
            input: current.input,
            error,
            metadata: {
              providerCall: current.provider,
              providerResult: { executed: event.data.executed, state: event.data.native },
              rawInput: current.raw,
            },
            time: { start: current.timestamp, end: time },
          },
        }
        tools.delete(key)
        renderedTools.add(key)
        if (input.compatibility === "v1" && (permissionRejected || formCancelled)) continue
        if (!emit("tool_use", time, { part })) {
          if (content && toolOutputText(current.tool, content).trim())
            await input.renderTool({
              ...tool,
              state: {
                status: "completed",
                input: current.input,
                metadata,
                content,
              },
            })
          await input.renderToolError(tool)
          UI.error(error)
        }
        continue
      }

      if (event.type === "session.step.ended") {
        flushStep()
        steps.set(event.data.assistantMessageID, "ended")
        const part = {
          id: partID(event.id),
          sessionID: input.sessionID,
          messageID: event.data.assistantMessageID,
          type: "step-finish",
          reason: event.data.finish,
          snapshot: event.data.snapshot,
          cost: event.data.cost,
          tokens: event.data.tokens,
        }
        emit("step_finish", time, { part })
        continue
      }
      if (event.type === "session.step.failed") {
        if (input.compatibility === "v1" && event.data.error.message === "The provider response ended unexpectedly.") {
          pendingStep = undefined
          v1InvalidOutput = true
          continue
        }
        if (interrupted || permissionRejected || formCancelled) continue
        flushStep()
        emittedError = true
        failedStep = event.data.assistantMessageID
        process.exitCode = 1
        if (!emit("error", time, { error: event.data.error })) UI.error(await errorText(event.data.error))
        continue
      }
      // Only a switch BanyanCode made on its own carries a reason (`banyancode_fallback_models`).
      if (event.type === "session.model.selected" && typeof event.metadata?.reason === "string") {
        if (input.format !== "json")
          movedModel = {
            providerID: event.data.model.providerID,
            id: event.data.model.id,
            reason: event.metadata.reason,
          }
        continue
      }
      if (event.type === "session.retry.scheduled") {
        const reported = failedStep === event.data.assistantMessageID
        retried.add(event.data.assistantMessageID)
        failedStep = undefined
        if (reported) {
          emittedError = false
          process.exitCode = 0
        }
        const retry = { attempt: event.data.attempt, at: event.data.at, error: event.data.error }
        if (input.compatibility !== "v1" && emit("retry", time, retry)) continue
        if (input.format === "json") continue
        // The switch says why, and the retry follows at once.
        if (reportMovedModel()) continue
        const seconds = Math.max(0, Math.ceil((event.data.at - time) / 1_000))
        UI.println(
          UI.Style.TEXT_WARNING_BOLD + "Retrying" + UI.Style.TEXT_NORMAL,
          `in ${seconds}s (attempt ${event.data.attempt})${reported ? "" : `: ${event.data.error.message}`}`,
        )
        continue
      }
      if (event.type === "session.execution.failed") {
        if (input.compatibility === "v1" && (v1InvalidOutput || permissionRejected || formCancelled)) return
        flushStep()
        if (!emittedError && !formCancelled) {
          emittedError = true
          process.exitCode = 1
          if (!emit("error", time, { error: event.data.error })) UI.error(await errorText(event.data.error))
        }
        return
      }
      if (event.type === "session.execution.interrupted") {
        if (input.compatibility === "v1" && (permissionRejected || formCancelled)) return
        if (event.data.reason === "user" && interrupted) process.exitCode = 130
        // A declined tool call ends the step with an interruption; it was already reported above.
        if (event.data.reason !== "user" && !emittedError && !permissionRejected && !formCancelled) {
          emittedError = true
          process.exitCode = 1
          const error = { type: "aborted" as const, message: `Session interrupted: ${event.data.reason}` }
          if (!emit("error", time, { error })) UI.error(error.message)
        }
        return
      }
      if (event.type === "session.execution.succeeded") return
    }
  }

  // Steps report their cost only when they end, so a run can overshoot the cap by the step that crosses it.
  const checkCap = async (
    cap: number,
    step: {
      sessionID: string
      assistantMessageID: string
      cost: number
      tokens: { input: number; output: number }
    },
  ) => {
    if (!unpriced && step.cost === 0 && step.tokens.input + step.tokens.output > 0) {
      unpriced = true
      UI.println(
        UI.Style.TEXT_WARNING_BOLD + "!",
        UI.Style.TEXT_NORMAL + "--max-cost cannot be enforced: the model reports no price",
      )
    }
    const projected = await projectedMessages()
    const usage = await runUsage(input.client, input.sessionID, projected)
    if (!usage || usage.total.cost < cap) return
    // The runner only continues after a step that called tools, so a main-session step without tool calls is the
    // final answer. Interrupting after it would stop nothing; the end-of-run warning covers that case.
    const ended = projected.messages.find((message) => message.id === step.assistantMessageID)
    if (
      step.sessionID === input.sessionID &&
      ended?.type === "assistant" &&
      ended.content.every((item) => item.type !== "tool")
    )
      return
    capped = true
    interrupted = true
    await input.client.session.interrupt({ sessionID: input.sessionID }).catch(() => {})
  }

  const projectedMessages = async () => {
    const messages: SessionMessageInfo[] = []
    let cursor: string | undefined
    while (true) {
      const page = await input.client.message.list(
        cursor
          ? { sessionID: input.sessionID, limit: 200, cursor }
          : { sessionID: input.sessionID, limit: 200, order: "desc" },
      )
      for (const message of page.data) {
        if (message.id === messageID)
          return { found: true, messages: messages.toReversed(), started: message.time.created }
        messages.push(message)
      }
      cursor = page.cursor.next ?? undefined
      if (!cursor) return { found: false, messages: [] }
    }
  }

  const reconcile = async () => {
    const projected = await projectedMessages()
    for (const message of projected.messages) {
      if (message.type !== "assistant") continue
      const timestamp = message.time.completed ?? message.time.created
      const step = steps.get(message.id)
      if (!step) {
        emit("step_start", message.time.created, {
          part: {
            id: projectedPartID(message.id, "step-start"),
            sessionID: input.sessionID,
            messageID: message.id,
            type: "step-start",
            snapshot: message.snapshot?.start,
          },
        })
      }
      let textOrdinal = 0
      let reasoningOrdinal = 0
      for (const item of message.content) {
        if (item.type === "text") {
          const ordinal = textOrdinal++
          const key = contentKey(message.id, ordinal)
          const rendered = renderedText.get(key) ?? ""
          if (rendered === item.text || !item.text.startsWith(rendered)) continue
          const text = item.text.slice(rendered.length)
          writeText(
            {
              id: projectedPartID(message.id, `text-${ordinal}`),
              sessionID: input.sessionID,
              messageID: message.id,
              type: "text",
              text,
              time: { start: message.time.created, end: timestamp },
            },
            timestamp,
          )
          renderedText.set(key, item.text)
          continue
        }
        if (item.type === "reasoning") {
          const ordinal = reasoningOrdinal++
          if (!input.thinking) continue
          const key = contentKey(message.id, ordinal)
          const rendered = renderedReasoning.get(key) ?? ""
          if (rendered === item.text || !item.text.startsWith(rendered)) continue
          const text = item.text.slice(rendered.length)
          const part = {
            id: projectedPartID(message.id, `reasoning-${ordinal}`),
            sessionID: input.sessionID,
            messageID: message.id,
            type: "reasoning",
            text,
            metadata: item.native,
            time: { start: message.time.created, end: timestamp },
          }
          renderedReasoning.set(key, item.text)
          writeReasoning(part, timestamp)
          continue
        }

        const key = toolKey(message.id, item.id)
        if (renderedTools.has(key) || item.state.status === "streaming" || item.state.status === "running") continue
        const part: MiniToolPart = {
          partID: projectedPartID(message.id, `tool-${item.id}`),
          sessionID: input.sessionID,
          messageID: message.id,
          type: "tool",
          id: item.id,
          tool: item.name,
          state:
            item.state.status === "completed"
              ? {
                  status: "completed",
                  input: item.state.input,
                  output: toolOutputText(item.name, item.state.content),
                  title: item.name,
                  metadata: { metadata: item.state.metadata, content: item.state.content },
                  time: { start: item.time.ran ?? item.time.created, end: item.time.completed ?? timestamp },
                }
              : {
                  status: "error",
                  input: item.state.input,
                  error: item.state.error.message,
                  metadata: { metadata: item.state.metadata, content: item.state.content },
                  time: { start: item.time.ran ?? item.time.created, end: item.time.completed ?? timestamp },
                },
        }
        renderedTools.add(key)
        if (emit("tool_use", timestamp, { part })) continue
        if (item.state.status === "completed") {
          await input.renderTool(item)
          continue
        }
        if (item.state.content && toolOutputText(item.name, item.state.content).trim()) {
          await input.renderTool({
            ...item,
            state: {
              status: "completed",
              input: item.state.input,
              metadata: item.state.metadata,
              content: item.state.content,
            },
          })
        }
        await input.renderToolError(item)
        UI.error(item.state.error.message)
      }

      if (step !== "ended" && message.finish && message.tokens) {
        emit("step_finish", timestamp, {
          part: {
            id: projectedPartID(message.id, "step-finish"),
            sessionID: input.sessionID,
            messageID: message.id,
            type: "step-finish",
            reason: message.finish,
            snapshot: message.snapshot?.end,
            cost: message.cost ?? 0,
            tokens: message.tokens,
          },
        })
      }

      // A declined tool call or the spending cap ends its step with an interrupted-step error that is
      // only a consequence of our own rejection or stop; it is reported elsewhere.
      if (
        message.error &&
        !retried.has(message.id) &&
        !emittedError &&
        !permissionRejected &&
        !formCancelled &&
        !capped
      ) {
        emittedError = true
        process.exitCode = 1
        if (!emit("error", timestamp, { error: message.error })) UI.error(message.error.message)
      }
    }
    return {
      found: projected.found,
      responded: projected.messages.some((message) => message.type === "assistant"),
      messages: projected.messages,
      started: projected.started,
    }
  }

  const interrupt = () => {
    if (interrupted) process.exit(130)
    interrupted = true
    process.exitCode = 130
    admission?.abort()
    void input.client.session.interrupt({ sessionID: input.sessionID }).catch(() => {})
  }
  process.on("SIGINT", interrupt)

  let completed: Promise<void> | undefined
  try {
    if (input.agent) {
      await input.client.session.switchAgent({ sessionID: input.sessionID, agent: input.agent })
    }
    const selected = input.model
      ? { providerID: input.model.providerID, id: input.model.modelID, variant: input.variant }
      : input.variant
        ? await input.client.session
            .get({ sessionID: input.sessionID })
            .then((result) => result.model)
            .then(async (model) => {
              if (model) return { ...model, variant: input.variant }
              const result = await input.client.model.default()
              const fallback = result.data
              return fallback ? { providerID: fallback.providerID, id: fallback.id, variant: input.variant } : undefined
            })
        : undefined
    if (input.variant && !selected) throw new Error("Cannot select a variant before selecting a model")
    if (selected) {
      await input.client.session.switchModel({ sessionID: input.sessionID, model: selected })
    }

    const prepared = await Promise.all(input.files.map(prepareFile))
    if (interrupted) return
    submitted = true
    completed = consume()
    admission = new AbortController()
    const response = await input.client.session
      .prompt(
        {
          sessionID: input.sessionID,
          id: messageID,
          text: [input.message, ...prepared.flatMap((file) => (file.text ? [file.text] : []))].join("\n\n"),
          files: prepared.flatMap((file) => (file.attachment ? [file.attachment] : [])),
          delivery: "steer",
        },
        { signal: admission.signal },
      )
      .catch(async (error) => {
        if (interrupted) {
          await input.client.session.interrupt({ sessionID: input.sessionID }).catch(() => {})
        }
        controller.abort()
        await completed?.catch(() => {})
        if (interrupted || emittedError) return undefined
        throw error
      })
    admission = undefined
    if (!response) return
    if (interrupted) await input.client.session.interrupt({ sessionID: input.sessionID }).catch(() => {})

    const [permissions, forms, globals] = await Promise.all([
      input.client.permission.list({ sessionID: input.sessionID }).catch(() => undefined),
      input.client.session.form.list({ sessionID: input.sessionID }).catch(() => undefined),
      input.attached
        ? Promise.resolve(undefined)
        : input.client.form
            .list({
              location: { directory: input.location.directory },
            })
            .catch(() => undefined),
    ])
    await Promise.all([
      ...(permissions ?? []).map(replyPermission),
      ...(forms ?? []).map(cancelForm),
      ...(globals && sameLocation(globals.location, input.location)
        ? globals.data.filter((form) => form.sessionID === GLOBAL_FORM_SESSION_ID).map(cancelForm)
        : []),
    ])
    if (input.compatibility === "v1") {
      await completed
      return
    }

    const waiting = input.client.experimental.session.wait({ sessionID: input.sessionID })
    await Promise.race([waiting, completed.then(() => waiting)])
    finalizing = true
    const projected = await reconcile()
    if (
      !projected.responded &&
      !interrupted &&
      !permissionRejected &&
      !formCancelled &&
      !emittedError &&
      !prePromotionError
    ) {
      await completed
    }
    if (!projected.found && !interrupted && !permissionRejected && !formCancelled && !emittedError) {
      const error = prePromotionError ?? { type: "unknown", message: "Prompt was not promoted" }
      emittedError = true
      process.exitCode = 1
      if (!emit("error", Date.now(), { error })) UI.error(error.message)
    }
    // Background subagents outlive the session's own work, and nothing enforces the cap once this command exits.
    const leftover =
      input.maxCost === undefined || projected.started === undefined
        ? 0
        : await stopSubagents(input.client, input.sessionID, projected.started)
    if (leftover > 0 && !capped)
      UI.println(
        UI.Style.TEXT_WARNING_BOLD + "!",
        UI.Style.TEXT_NORMAL +
          `Stopped ${leftover} background subagent${leftover === 1 ? "" : "s"} still running: --max-cost ends with this command`,
      )
    const usage =
      input.format === "json" && input.maxCost === undefined
        ? undefined
        : await runUsage(input.client, input.sessionID, projected)
    if (capped && usage && input.maxCost !== undefined) {
      const message = `spending cap of ${formatCost(input.maxCost)} reached (${formatCost(usage.total.cost)} spent)`
      process.exitCode = 1
      if (!emit("error", Date.now(), { error: { type: "spending_cap", message: `Stopped: ${message}` } })) {
        UI.empty()
        UI.println(UI.Style.TEXT_WARNING_BOLD + "Stopped:", UI.Style.TEXT_NORMAL + message)
      }
    }
    // The last step usually ends after the live stream stops. A run that finished on its own succeeded,
    // so crossing the cap on that step is only worth a warning.
    if (
      !capped &&
      input.format !== "json" &&
      input.maxCost !== undefined &&
      usage &&
      usage.total.cost >= input.maxCost
    ) {
      UI.empty()
      UI.println(
        UI.Style.TEXT_WARNING_BOLD + "!",
        UI.Style.TEXT_NORMAL +
          `Spent ${formatCost(usage.total.cost)}, over the ${formatCost(input.maxCost)} spending cap`,
      )
    }
    // JSON output already carries tokens and cost in its step_finish events.
    const summary = input.format === "json" ? undefined : usage && usageSummary(usage.total, usage.subagents)
    if (summary) {
      UI.empty()
      UI.println(UI.Style.TEXT_DIM + summary + UI.Style.TEXT_NORMAL)
    }
  } finally {
    process.off("SIGINT", interrupt)
    controller.abort()
    if (input.compatibility === "v1") await stream.return?.(undefined).catch(() => {})
    else void stream.return?.(undefined).catch(() => {})
  }
}

/**
 * What this run's steps and compactions used and cost in the session and every subagent below it;
 * undefined until the run's prompt is found.
 */
async function runUsage(
  client: OpenCodeClient,
  sessionID: string,
  projected: { messages: ReadonlyArray<SessionMessageInfo>; started?: number },
) {
  if (projected.started === undefined) return
  const since = projected.started
  const subagents = (
    await Promise.all(
      (await subagentSessions(client, sessionID, since)).map((child) => messagesSince(client, child, since)),
    )
  ).filter((list) => list.length > 0)
  const total = [...projected.messages, ...subagents.flat()].reduce(
    (sum, message) => {
      // Assistant steps and finished compactions carry usage; other messages have no `tokens` field.
      if (!("tokens" in message) || !message.tokens) return sum
      return {
        input: sum.input + message.tokens.input + message.tokens.cache.read + message.tokens.cache.write,
        output: sum.output + message.tokens.output + message.tokens.reasoning,
        read: sum.read + message.tokens.cache.read,
        write: sum.write + message.tokens.cache.write,
        cost: sum.cost + (message.cost ?? 0),
      }
    },
    { input: 0, output: 0, read: 0, write: 0, cost: 0 },
  )
  return { total, subagents: subagents.length }
}

/** One line of what the run used and cost; undefined when it used nothing. */
function usageSummary(
  total: { input: number; output: number; read: number; write: number; cost: number },
  subagents: number,
) {
  if (total.input + total.output === 0 && total.cost === 0) return
  const count = (value: number) => value.toLocaleString("en-US")
  const hit = total.input > 0 ? ` (${Math.round((total.read / total.input) * 100)}% hit)` : ""
  const included = subagents > 0 ? ` (incl. ${subagents} subagent${subagents === 1 ? "" : "s"})` : ""
  return `Usage: ${count(total.input)} in, ${count(total.output)} out · cache ${count(total.read)} read, ${count(total.write)} write${hit} · ${formatCost(total.cost)}${included}`
}

// Cheap models cost fractions of a cent per run, so keep up to four decimals below one cent.
function formatCost(value: number) {
  return value.toLocaleString("en-US", {
    style: "currency",
    currency: "USD",
    maximumFractionDigits: value > 0 && value < 0.01 ? 4 : 2,
  })
}

/**
 * Stops every subagent of this run that is still working and returns how many there were. A stopped background
 * subagent reports back to its parent, which wakes the parent for another paid step, so this repeats until the
 * whole tree has stayed idle for a moment.
 */
async function stopSubagents(client: OpenCodeClient, sessionID: string, since: number) {
  const stopped = new Set<string>()
  const deadline = Date.now() + 10_000
  let idle = 0
  while (idle < 3 && Date.now() < deadline) {
    const subagents = await subagentSessions(client, sessionID, since)
    const active = await client.session.active()
    const running = [sessionID, ...subagents].filter((id) => id in active)
    if (running.length === 0 && stopped.size === 0) return 0
    await Promise.all(running.map((id) => client.session.interrupt({ sessionID: id }).catch(() => {})))
    running.filter((id) => id !== sessionID).forEach((id) => stopped.add(id))
    idle = running.length === 0 ? idle + 1 : 0
    await new Promise((resolve) => setTimeout(resolve, 100))
  }
  return stopped.size
}

/** Every subagent session below `parentID` this run touched, children of children too. */
async function subagentSessions(
  client: OpenCodeClient,
  parentID: string,
  since: number,
  cursor?: string,
): Promise<string[]> {
  const page = await client.session.list(cursor ? { cursor, limit: 100 } : { parentID, limit: 100 })
  // Every new message touches its session, so a session untouched since the prompt has nothing new below it either.
  const touched = await Promise.all(
    page.data
      .filter((child) => child.time.updated >= since)
      .map(async (child) => [child.id, ...(await subagentSessions(client, child.id, since))]),
  )
  const rest = page.cursor.next ? await subagentSessions(client, parentID, since, page.cursor.next) : []
  return [...touched.flat(), ...rest]
}

/**
 * A subagent resumed from an earlier run counts only messages created since this run's prompt, so a continued
 * session never counts earlier runs again.
 */
async function messagesSince(
  client: OpenCodeClient,
  sessionID: string,
  since: number,
  cursor?: string,
): Promise<SessionMessageInfo[]> {
  const page = await client.message.list(
    cursor ? { sessionID, limit: 200, cursor } : { sessionID, limit: 200, order: "desc" },
  )
  const recent = page.data.filter((message) => message.time.created >= since)
  if (recent.length < page.data.length || !page.cursor.next) return recent
  return [...recent, ...(await messagesSince(client, sessionID, since, page.cursor.next))]
}

function sameLocation(left: LocationRef | undefined, right: LocationRef) {
  return !!left && left.directory === right.directory
}

function formRequestOptions(location: LocationRef | undefined): [] | [{ headers: Record<string, string> }] {
  if (!location) return []
  return [
    {
      headers: {
        "x-opencode-directory": encodeURIComponent(location.directory),
      },
    },
  ]
}

function formAlreadySettled(error: unknown) {
  return !!error && typeof error === "object" && "_tag" in error && error._tag === "FormAlreadySettledError"
}

function partID(eventID: string) {
  return `prt_${eventID.replace(/^evt_/, "")}`
}

function toolKey(messageID: string, id: string) {
  return `${messageID}\u0000${id}`
}

function contentKey(messageID: string, ordinal: number) {
  return `${messageID}\u0000${ordinal}`
}

function projectedPartID(messageID: string, part: string) {
  return `prt_${messageID.replace(/^msg_/, "")}_${part}`
}

function fallbackTool(event: {
  id: string
  created: number
  data: { assistantMessageID: string; id: string }
}): ToolState {
  return {
    id: partID(event.id),
    timestamp: toMillis(event.created),
    assistantMessageID: event.data.assistantMessageID,
    tool: "tool",
    input: {},
    metadata: {},
    content: [],
  }
}

function toMillis(value: unknown) {
  if (typeof value === "number") return value
  if (typeof value === "string") return new Date(value).getTime()
  return Date.now()
}

async function prepareFile(file: File) {
  if (file.mime !== "text/plain") {
    const uri = file.url.startsWith("data:")
      ? file.url
      : `data:${file.mime};base64,${(await readFile(new URL(file.url))).toString("base64")}`
    return { attachment: { uri, name: file.filename } }
  }
  const content = file.url.startsWith("data:")
    ? Buffer.from(file.url.slice(file.url.indexOf(",") + 1), "base64").toString("utf8")
    : await readFile(new URL(file.url), "utf8")
  return { text: `<file name="${file.filename}">\n${content}\n</file>` }
}
