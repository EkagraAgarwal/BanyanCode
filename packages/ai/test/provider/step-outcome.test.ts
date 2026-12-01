import { describe, expect, test } from "bun:test"
import { Effect } from "effect"
import { ai, LLMEvent } from "../../src/effect.js"
import { AnthropicMessages } from "../../src/protocols/anthropic-messages.js"
import { OpenAIChat } from "../../src/protocols/openai-chat.js"
import { OpenAIResponses } from "../../src/protocols/openai-responses.js"
import { strictEligible } from "../../src/protocols/utils/strict-tools.js"
import { Auth, LLMClient } from "../../src/route.js"
import { compileRequest } from "../../src/route/client.js"
import { it } from "../lib/effect.js"
import { fixedResponse } from "../lib/http.js"
import { sseEvents } from "../lib/sse.js"

const anthropic = AnthropicMessages.route
  .with({ endpoint: { baseURL: "https://api.anthropic.test/v1/" }, auth: Auth.header("x-api-key", "test") })
  .model({ id: "claude-sonnet-4-5", compatibility: { supportsStrictMode: true } })
const anthropicDefault = AnthropicMessages.route
  .with({ endpoint: { baseURL: "https://api.anthropic.test/v1/" }, auth: Auth.header("x-api-key", "test") })
  .model({ id: "claude-sonnet-4-5" })
const responses = OpenAIResponses.route
  .with({ endpoint: { baseURL: "https://api.openai.test/v1/" }, auth: Auth.bearer("test") })
  .model({ id: "gpt-5" })
const chat = OpenAIChat.route
  .with({ endpoint: { baseURL: "https://api.openai.test/v1/" }, auth: Auth.bearer("test") })
  .model({ id: "gpt-5" })

const inputSchema = {
  type: "object",
  properties: { city: { type: "string" } },
  required: ["city"],
  additionalProperties: false,
}

describe("served model and refusal metadata", () => {
  it.effect("Anthropic reports a fallback handoff and the model that answered", () =>
    Effect.gen(function* () {
      const response = yield* LLMClient.generate(ai.request({ model: anthropic, prompt: "Hello." })).pipe(
        Effect.provide(
          fixedResponse(
            sseEvents(
              { type: "message_start", message: { id: "msg_1", model: "claude-fable-5", usage: { input_tokens: 5 } } },
              {
                type: "content_block_start",
                index: 0,
                content_block: {
                  type: "fallback",
                  from: { model: "claude-fable-5" },
                  to: { model: "claude-opus-4-8" },
                  trigger: { type: "refusal", category: "cyber" },
                },
              },
              { type: "content_block_stop", index: 0 },
              {
                type: "content_block_start",
                index: 1,
                content_block: { type: "text", text: "Hello." },
              },
              { type: "content_block_stop", index: 1 },
              { type: "message_delta", delta: { stop_reason: "end_turn" }, usage: { output_tokens: 2 } },
              { type: "message_stop" },
            ),
          ),
        ),
      )

      expect(response.finishReason).toEqual({
        normalized: "stop",
        raw: "end_turn",
        outcome: {
          servedModel: "claude-opus-4-8",
          fallback: {
            from: "claude-fable-5",
            to: "claude-opus-4-8",
            trigger: { type: "refusal", category: "cyber" },
          },
        },
      })
    }),
  )

  it.effect("Anthropic maps a refusal stop reason and its category", () =>
    Effect.gen(function* () {
      const response = yield* LLMClient.generate(ai.request({ model: anthropic, prompt: "Refuse." })).pipe(
        Effect.provide(
          fixedResponse(
            sseEvents(
              { type: "message_start", message: { model: "claude-opus-4-8", usage: { input_tokens: 5 } } },
              {
                type: "message_delta",
                delta: {
                  stop_reason: "refusal",
                  stop_details: { type: "refusal", category: "cyber", explanation: "Declined." },
                },
                usage: { output_tokens: 0 },
              },
              { type: "message_stop" },
            ),
          ),
        ),
      )

      expect(response.finishReason).toMatchObject({
        normalized: "content-filter",
        raw: "refusal",
        category: "cyber",
        explanation: "Declined.",
        outcome: { servedModel: "claude-opus-4-8" },
      })
    }),
  )

  it.effect("Open Responses reports the serving model and treats a refusal as content-filter", () =>
    Effect.gen(function* () {
      const response = yield* LLMClient.generate(ai.request({ model: responses, prompt: "Refuse." })).pipe(
        Effect.provide(
          fixedResponse(
            sseEvents(
              { type: "response.created", response: { id: "resp_1", model: "gpt-6.2-sol" } },
              { type: "response.output_item.added", item: { type: "message", id: "msg_1" } },
              { type: "response.refusal.delta", item_id: "msg_1", delta: "Cannot help." },
              {
                type: "response.completed",
                response: { id: "resp_1", model: "gpt-6.2-sol", output: [] },
              },
            ),
          ),
        ),
      )

      expect(response.finishReason).toEqual({
        normalized: "content-filter",
        raw: undefined,
        outcome: { servedModel: "gpt-6.2-sol" },
      })
      expect(response.text).toBe("Cannot help.")
    }),
  )

  it.effect("OpenAI Chat reports the serving model and treats a refusal as content-filter", () =>
    Effect.gen(function* () {
      const response = yield* LLMClient.generate(ai.request({ model: chat, prompt: "Refuse." })).pipe(
        Effect.provide(
          fixedResponse(
            sseEvents(
              {
                model: "gpt-6.2-sol",
                choices: [{ delta: { refusal: "Cannot help." }, finish_reason: "stop" }],
              },
              { model: "gpt-6.2-sol", choices: [], usage: { prompt_tokens: 5, completion_tokens: 2 } },
            ),
          ),
        ),
      )

      expect(response.finishReason).toEqual({
        normalized: "content-filter",
        raw: "stop",
        outcome: { servedModel: "gpt-6.2-sol" },
      })
      expect(response.text).toBe("Cannot help.")
      expect(response.events.filter(LLMEvent.is.finish)).toHaveLength(1)
    }),
  )
})

describe("strict tool eligibility", () => {
  test("accepts the documented strict subset", () => {
    expect(strictEligible(inputSchema)).toBe(true)
    expect(
      strictEligible({
        type: "object",
        properties: {
          nullable: { type: ["string", "null"] },
          nested: {
            type: "object",
            properties: { value: { type: "number" } },
            required: ["value"],
            additionalProperties: false,
          },
          list: { type: "array", items: { type: "string", enum: ["a", "b"] } },
        },
        required: ["nullable", "nested", "list"],
        additionalProperties: false,
      }),
    ).toBe(true)
  })

  test("rejects schemas strict mode cannot enforce", () => {
    expect(strictEligible({ type: "object", properties: { city: { type: "string" } } })).toBe(false)
    expect(strictEligible({ type: "object", additionalProperties: false, required: ["city"] })).toBe(false)
    expect(strictEligible({ ...inputSchema, additionalProperties: true })).toBe(false)
    expect(strictEligible({ type: "object", properties: {}, additionalProperties: false, patternProperties: {} })).toBe(
      false,
    )
    expect(strictEligible({ type: "array" })).toBe(false)
    expect(strictEligible({ type: "string", minLength: 1 })).toBe(false)
    expect(strictEligible({ anyOf: [{ type: "string" }, { type: "number" }] })).toBe(true)
  })

  test("lowers strict only for eligible built-ins", () =>
    Effect.gen(function* () {
      const ineligible = { type: "object", properties: { city: { type: "string" } } }
      const prepared = yield* compileRequest(
        ai.request({
          model: responses,
          prompt: "Hi.",
          tools: [
            { name: "eligible", description: "Eligible", inputSchema },
            { name: "ineligible", description: "Ineligible", inputSchema: ineligible },
            { name: "mcp_tool", description: "MCP", inputSchema, source: "mcp" },
          ],
        }),
      )

      expect(prepared.body).toMatchObject({
        tools: [
          { name: "eligible", strict: true },
          { name: "ineligible", strict: false },
          { name: "mcp_tool", strict: false },
        ],
      })
    }))

  test("lowers Anthropic strict only on supporting models and eligible built-ins", () =>
    Effect.gen(function* () {
      const prepared = yield* compileRequest(
        ai.request({
          model: anthropic,
          prompt: "Hi.",
          tools: [
            { name: "eligible", description: "Eligible", inputSchema },
            { name: "mcp_tool", description: "MCP", inputSchema, source: "mcp" },
          ],
          cache: "none",
        }),
      )

      expect(prepared.body).toMatchObject({
        tools: [
          { name: "eligible", strict: true },
          { name: "mcp_tool", strict: undefined },
        ],
      })

      const fallback = yield* compileRequest(
        ai.request({
          model: anthropicDefault,
          prompt: "Hi.",
          tools: [{ name: "eligible", description: "Eligible", inputSchema }],
          cache: "none",
        }),
      )
      expect(fallback.body).toMatchObject({ tools: [{ name: "eligible", strict: undefined }] })
    }))
})
