import { expect, test } from "bun:test"
import { HeadTail } from "./head-tail.js"

const log = Array.from({ length: 5_000 }, (_, index) =>
  index === 0 ? "error TS2322: first failure" : index === 4_999 ? "Tests: 3 failed, 997 passed" : `line ${index + 1}`,
).join("\n")

test("keeps the first and last lines of a long log within both limits", () => {
  const result = HeadTail.clip(log, { maxLines: 2_000, maxBytes: 50 * 1024, note: "full output saved to /tmp/out" })
  const lines = result.text.split("\n")
  expect(result.truncated).toBe(true)
  expect(lines[0]).toBe("error TS2322: first failure")
  expect(lines.at(-1)).toBe("Tests: 3 failed, 997 passed")
  expect(lines.length).toBeLessThanOrEqual(2_000)
  expect(Buffer.byteLength(result.text)).toBeLessThanOrEqual(50 * 1024)
  const marker = lines.findIndex((line) => line.startsWith("[..."))
  expect(lines[marker]).toStartWith(`[... ${5_000 - lines.length + 1} lines (`)
  expect(lines[marker]).toEndWith(" bytes) omitted; full output saved to /tmp/out ...]")
  expect(marker).toBeLessThan(lines.length / 2)
  expect(lines.slice(1, marker)).toEqual(Array.from({ length: marker - 1 }, (_, index) => `line ${index + 2}`))
})

test("keeps the end when only the byte limit is exceeded", () => {
  const result = HeadTail.clip(log, { maxLines: 10_000, maxBytes: 400 })
  expect(result.text.startsWith("error TS2322: first failure\n")).toBe(true)
  expect(result.text.endsWith("\nline 4999\nTests: 3 failed, 997 passed")).toBe(true)
  expect(Buffer.byteLength(result.text)).toBeLessThanOrEqual(400)
})

test("returns text within the limits unchanged", () => {
  expect(HeadTail.clip("one\ntwo\n", { maxLines: 2, maxBytes: 100 })).toEqual({ text: "one\ntwo\n", truncated: false })
})

test("cuts a single long line at both ends without splitting a character", () => {
  const result = HeadTail.clip("é".repeat(100), { maxLines: 10, maxBytes: 60 })
  const lines = result.text.split("\n")
  expect(lines).toHaveLength(3)
  expect(lines[0]).toMatch(/^é+$/)
  expect(lines[2]).toMatch(/^é+$/)
  expect(lines[1]).toMatch(/^\[\.\.\. \d+ bytes omitted \.\.\.\]$/)
  expect(Buffer.byteLength(result.text)).toBeLessThanOrEqual(60)
})

test("reports the complete size when given only the first and last pages", () => {
  const result = HeadTail.clip("first\nsecond\n...\npenultimate\nlast\n", {
    maxLines: 4,
    maxBytes: 1_000,
    total: { lines: 1_000, bytes: 20_000 },
  })
  expect(result.text).toBe("first\n[... 997 lines (19980 bytes) omitted ...]\npenultimate\nlast")
})
