import type { ExperimentalSessionApi, SessionApi } from "@opencode/client/effect/api"
import type { GenerationOptionsFields, Message, SystemPart } from "@opencode/ai/effect"
import type { Agent } from "@opencode/schema/agent"
import type { Model } from "@opencode/schema/model"
import type { Money } from "@opencode/schema/money"
import type { PromptInput } from "@opencode/schema/prompt-input"
import type { Form } from "@opencode/schema/form"
import type { Session } from "@opencode/schema/session"
import type { SessionInbox } from "@opencode/schema/session-inbox"
import type { SessionError } from "@opencode/schema/session-error"
import type { SessionMessage } from "@opencode/schema/session-message"
import type { TokenUsage } from "@opencode/schema/token-usage"
import type { Effect, JsonSchema, Types } from "effect"
import type { ModelHooks } from "./registration.js"

export interface SessionPrompt {
  readonly sessionID: Session.ID
  readonly messageID: SessionMessage.ID
  prompt: Types.DeepMutable<PromptInput.Prompt>
  metadata?: Record<string, unknown>
  delivery: SessionInbox.Delivery
}

/** Request overrides. Typed keys are generation settings; any other key is a provider option. */
export type SessionRequestOptions = Types.DeepMutable<GenerationOptionsFields> & Record<string, unknown>

export interface SessionRequest {
  readonly sessionID: Session.ID
  readonly model: Model.Ref
  /**
   * The instructions part keeps each source's text in `metadata.experimental.instructions` as `{ key, text }`. It is
   * not updated when a hook edits `text`. Experimental.
   */
  system: Array<SystemPart>
  messages: Array<Message>
  options: SessionRequestOptions
}

export interface SessionContext extends SessionRequest {
  readonly agent: Agent.ID
  tools: Record<string, { description: string; input: JsonSchema.JsonSchema }>
}

export interface SessionCompactionResult {
  summary: string
  /** `native.messages`, when set, must be a provider replacement window; it replays instead of `summary`. */
  native?: SessionMessage.Native
  metadata?: Record<string, unknown>
  tokens?: TokenUsage.Info
}

export interface SessionCompaction extends SessionContext {
  /** Set to use this compaction and skip the model request. */
  result?: SessionCompactionResult
}

export interface SessionGenerate extends SessionContext {}

export interface SessionTitle extends SessionRequest {
  /** Set to use this title and skip the model request. */
  result?: string
}

/**
 * Why a Session request is being made. Auxiliary requests share the Session's
 * hook identity but need to be told apart from the agent loop.
 */
export type SessionRequestKind = "primary" | "compaction" | "title" | "generate"

export interface SessionModelRequest {
  readonly sessionID: Session.ID
  readonly agent: Agent.ID
  readonly model: Model.Ref
  readonly kind: SessionRequestKind
  baseURL?: string
  headers: Record<string, string>
}

export interface SessionHttpRequest {
  readonly sessionID: Session.ID
  readonly agent: Agent.ID
  readonly model: Model.Ref
  readonly kind: SessionRequestKind
  request: Request
}

export interface SessionHttpResponse {
  readonly sessionID: Session.ID
  readonly agent: Agent.ID
  readonly model: Model.Ref
  readonly kind: SessionRequestKind
  readonly request: Request
  response: Response
}

/**
 * Connection a WebSocket-backed request opens or reuses. Runs once per model call before the
 * Session's socket is selected; changing `url` or `headers` reopens the socket. Experimental.
 */
export interface SessionWebSocketHandshake {
  readonly sessionID: Session.ID
  readonly agent: Agent.ID
  readonly model: Model.Ref
  readonly kind: SessionRequestKind
  url: string
  headers: Record<string, string>
}

/**
 * Outbound frame about to be written to the Session's socket, after the provider driver has built
 * it. Replacing `frame` sends the replacement verbatim; the driver still tracks state from the
 * provider's replies, so a rewrite that changes protocol meaning is on the plugin. Experimental.
 */
export interface SessionWebSocketSend {
  readonly sessionID: Session.ID
  readonly agent: Agent.ID
  readonly model: Model.Ref
  readonly kind: SessionRequestKind
  frame: string
}

/**
 * Inbound frame read from the Session's socket, before the provider driver observes it. Replacing
 * `frame` hands the replacement to the driver verbatim. Experimental.
 */
export interface SessionWebSocketReceive {
  readonly sessionID: Session.ID
  readonly agent: Agent.ID
  readonly model: Model.Ref
  readonly kind: SessionRequestKind
  frame: string
}

export type SessionRetryDecision = { retry: false } | { retry: true; delay: number }

export interface SessionRetry {
  readonly sessionID: Session.ID
  readonly agent: Agent.ID
  readonly model: Model.Ref
  /** A `compaction` retry resends the same request, so it stays on `model` even when the Session has moved to another. */
  readonly kind?: Extract<SessionRequestKind, "primary" | "compaction">
  readonly error: SessionError.Error
  readonly attempt: number
  decision: SessionRetryDecision
}

/**
 * Background work still running for the idle Session or one of its descendants. `sessionID` is
 * the Session that owns the job: the idle Session itself, or a descendant such as a subagent child.
 */
export type SessionIdleBackground =
  | {
      readonly kind: "shell"
      readonly sessionID: Session.ID
      readonly shellID: string
      readonly command: string
    }
  | {
      readonly kind: "subagent"
      readonly sessionID: Session.ID
      readonly childSessionID: Session.ID
      readonly agent: string
      readonly description: string
    }
  | {
      readonly kind: "image"
      readonly sessionID: Session.ID
      readonly path: string
      readonly model: string
    }

/**
 * Runs when a Session finishes model work and has no pending input, just before it goes idle.
 * It does not run after interruption, failure, or control-only work such as a manual compaction.
 * Input admitted by the hook, such as a synthetic message, runs in the same execution instead
 * of the Session going idle.
 *
 * `background` lists work that is still running. When the Session's own shell or subagent finishes,
 * its notice wakes the Session and the hook runs again, so a plugin that waits for that work can
 * simply return. Work a descendant owns, such as a shell a subagent left running, wakes that
 * descendant instead, so it is listed for information only. Notices admitted with `resume: false`,
 * such as those recovered after a restart, wait for the next wake. Experimental.
 */
export interface SessionIdle {
  readonly sessionID: Session.ID
  readonly background: ReadonlyArray<SessionIdleBackground>
}

export type SessionSubagentStatus = "running" | "completed" | "error" | "cancelled"

/**
 * Subagent lifecycle event. `experimental.subagent.start` runs once the child Session exists and
 * `experimental.subagent.stop` runs once its run reaches a terminal state, including a background
 * run that finishes after the parent tool call returned. Cost and token usage come from the child
 * Session when the run stops. Experimental.
 */
export interface SessionSubagent {
  readonly parentSessionID: Session.ID
  readonly childSessionID: Session.ID
  readonly agent: string
  readonly description: string
  status?: SessionSubagentStatus
  cost?: Money.USD
  tokens?: TokenUsage.Info
}

export interface SessionHooks {
  readonly prompt: SessionPrompt
  readonly context: SessionContext
  readonly compaction: SessionCompaction
  readonly generate: SessionGenerate
  readonly title: SessionTitle
  readonly "model.request": SessionModelRequest
  readonly "http.request": SessionHttpRequest
  readonly "http.response": SessionHttpResponse
  readonly "experimental.ws.handshake": SessionWebSocketHandshake
  readonly "experimental.ws.send": SessionWebSocketSend
  readonly "experimental.ws.receive": SessionWebSocketReceive
  readonly retry: SessionRetry
  readonly "experimental.idle": SessionIdle
  readonly "experimental.subagent.start": SessionSubagent
  readonly "experimental.subagent.stop": SessionSubagent
}

export interface SessionAskInput {
  readonly sessionID: Session.ID
  readonly title: string
  readonly metadata?: Form.Metadata
  readonly fields: Form.Info["fields"]
}

export type SessionAskResult =
  | { readonly status: "answered"; readonly answer: Form.Answer }
  | { readonly status: "cancelled"; readonly message?: string }

export type SessionDomain = Omit<
  Pick<
    SessionApi<unknown>,
    | "list"
    | "create"
    | "get"
    | "remove"
    | "switchAgent"
    | "prompt"
    | "generate"
    | "command"
    | "compact"
    | "synthetic"
    | "interrupt"
    | "update"
    | "move"
    | "context"
    // v1 `banyancode.mesh.background`: stop the session's running work and let it idle.
    | "background"
  >,
  "generate"
> &
  Pick<ExperimentalSessionApi<unknown>, "wait" | "instructions"> & {
    /** Switches the model like the Session API. `reason` is kept on the recorded switch and shown with it. */
    readonly switchModel: (input: {
      readonly sessionID: Session.ID
      readonly model: Model.Ref
      readonly reason?: string
    }) => Effect.Effect<void, unknown>
    /**
     * Asks the user a form on a session and waits for the answer. Interrupting the caller cancels the form, so the
     * caller is interrupted too. Experimental.
     */
    readonly ask: (input: SessionAskInput) => Effect.Effect<SessionAskResult, unknown>
    /**
     * Generates text from Session context like the Session API, with an optional model override: the BanyanCode goal
     * reviewer asks with `banyancode_goal_evaluator_model` instead of the Session's model.
     */
    readonly generate: (input: {
      readonly sessionID: Session.ID
      readonly prompt: string
      readonly model?: Model.Ref
    }) => Effect.Effect<{ readonly text: string }, unknown>
    readonly hook: ModelHooks<SessionHooks>
  }
