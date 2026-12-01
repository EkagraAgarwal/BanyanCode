// Whether a tool's JSON schema can be sent with `strict: true` without the provider rejecting the request.
// Strict function calling only supports a subset of JSON Schema, so stay conservative: a schema that is
// merely unusual keeps best-effort tool calling instead of failing the whole request.
import { isRecord } from "../../utils/record.js"

const TYPES = new Set(["object", "array", "string", "number", "integer", "boolean", "null"])
const KEYS = new Set([
  "type",
  "description",
  "title",
  "properties",
  "required",
  "additionalProperties",
  "items",
  "enum",
  "anyOf",
])

export const strictEligible = (schema: unknown): boolean => {
  if (!isRecord(schema)) return false
  if (Object.keys(schema).some((key) => !KEYS.has(key))) return false

  if (schema.anyOf !== undefined) {
    // A union carries its types on the members; sibling value constraints are outside the strict subset.
    if (
      schema.type !== undefined ||
      schema.enum !== undefined ||
      schema.properties !== undefined ||
      schema.required !== undefined ||
      schema.additionalProperties !== undefined ||
      schema.items !== undefined
    )
      return false
    if (!Array.isArray(schema.anyOf) || schema.anyOf.length === 0) return false
    return schema.anyOf.every(strictEligible)
  }

  const type = schema.type
  const types = typeof type === "string" ? [type] : Array.isArray(type) ? type : []
  if (types.length === 0 || types.some((entry) => typeof entry !== "string" || !TYPES.has(entry))) return false
  if (types.length > 1 && types.filter((entry) => entry === "null").length > 1) return false

  if (
    schema.enum !== undefined &&
    (!Array.isArray(schema.enum) ||
      schema.enum.length === 0 ||
      schema.enum.some((value) => value !== null && !["string", "number", "boolean"].includes(typeof value)))
  )
    return false

  if (types.includes("object")) {
    if (schema.additionalProperties !== false) return false
    const properties = schema.properties
    if (properties !== undefined && !isRecord(properties)) return false
    const names = Object.keys(properties ?? {})
    const required = schema.required
    if (names.length === 0) {
      if (required !== undefined && (!Array.isArray(required) || required.length > 0)) return false
    } else if (
      !Array.isArray(required) ||
      required.length !== names.length ||
      !names.every((name) => required.includes(name))
    )
      return false
    if (!names.every((name) => strictEligible(properties?.[name]))) return false
  } else if (
    schema.properties !== undefined ||
    schema.required !== undefined ||
    schema.additionalProperties !== undefined
  )
    return false

  if (types.includes("array")) {
    if (!strictEligible(schema.items)) return false
  } else if (schema.items !== undefined) return false

  return true
}
