import { ToolDefinition } from "@opencode/ai/effect"
import { Agent } from "@opencode/schema/agent"
import { SubagentMetadata } from "@opencode/schema/session-metadata"
import { Effect, Option, Schema } from "effect"
import { StepFailedError } from "./error.js"

export const resultSchemaKey = SubagentMetadata.resultSchema
/** Validated final object of a child run; mesh and goal consumers read it instead of parsing text. */
export const structuredKey = SubagentMetadata.structured
export const decodeObject = Schema.decodeUnknownOption(Agent.ResultSchema)

const toolName = "structured_output"

export const prepareResult = Effect.fnUntraced(function* (schema: Agent.ResultSchema) {
  if (schema.type !== undefined && schema.type !== "object")
    return yield* new StepFailedError({
      error: { type: "subagent.result-schema", message: "Subagent result schema must describe an object" },
    })
  const validator = yield* Effect.tryPromise({
    try: async () => {
      if (typeof schema.$schema === "string" && schema.$schema.includes("2020-12")) {
        const { default: Ajv } = await import("ajv/dist/2020.js")
        return new Ajv({ strict: false }).compile(schema)
      }
      const { default: Ajv } = await import("ajv")
      return new Ajv({ strict: false }).compile(schema)
    },
    catch: (error) => new StepFailedError({
      error: { type: "subagent.result-schema", message: `Invalid subagent result schema: ${String(error)}` },
    }),
  })
  return {
    definition: ToolDefinition.make({
      name: toolName,
      description: "Return the final result as a JSON object matching the supplied schema.",
      inputSchema: { type: "object", ...schema },
    }),
    decode(input: unknown) {
      const object = Option.getOrUndefined(decodeObject(input))
      if (object === undefined) return "Expected a JSON object"
      if (!validator(object)) {
        const error = validator.errors?.[0]
        return error ? `${error.instancePath || "/"}: ${error.message}` : "Result does not match the JSON Schema"
      }
      return object
    },
  }
})
