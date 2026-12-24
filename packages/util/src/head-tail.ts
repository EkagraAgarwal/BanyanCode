export * as HeadTail from "./head-tail.js"

/** Share of the line and byte budget the start of the output gets; the end gets the rest. */
const HEAD_SHARE = 0.4

export type Options = {
  maxLines: number
  maxBytes: number
  /** Appended to the omission marker, for example where the full output was saved. */
  note?: string
  /** Size of the complete output when `text` holds only its first and last pages. */
  total?: { lines: number; bytes: number }
}

/**
 * Keeps the start and the end of text over the limits, so a long log shows both its first error and its final
 * summary, with a marker line between them saying what was left out. Cuts at line boundaries; only a single line
 * longer than its share is cut inside, and never inside a UTF-8 character. The result, marker included, stays
 * within both limits unless the limits are too small to hold the marker itself.
 */
export function clip(text: string, options: Options) {
  const lines = text.split("\n")
  if (text.endsWith("\n")) lines.pop()
  const total = options.total ?? { lines: lines.length, bytes: Buffer.byteLength(text) }
  if (total.lines <= options.maxLines && total.bytes <= options.maxBytes) return { text, truncated: false }

  const lineBudget = Math.max(0, options.maxLines - 1)
  const byteBudget = Math.max(0, options.maxBytes - Buffer.byteLength(marker(total.lines, total.bytes, options.note)))
  const head = take(lines, Math.floor(lineBudget * HEAD_SHARE), Math.floor(byteBudget * HEAD_SHARE), false)
  // A single line too long for the head share is cut there, so the tail takes the end of that same line.
  const rest = lines.slice(head.kept.length)
  const tail = take(
    (rest.length > 0 ? rest : lines.slice(-1)).reverse(),
    lineBudget - head.kept.length,
    byteBudget - head.bytes,
    true,
  )
  return {
    text: [
      ...head.kept,
      marker(
        total.lines - head.kept.length - tail.kept.length,
        // Each kept line was charged one newline; the newlines themselves count as omitted.
        total.bytes - (head.bytes - head.kept.length) - (tail.bytes - tail.kept.length),
        options.note,
      ),
      ...tail.kept.reverse(),
    ].join("\n"),
    truncated: true,
  }
}

function marker(lines: number, bytes: number, note: string | undefined) {
  const omitted = lines > 0 ? `${lines} lines (${bytes} bytes)` : `${bytes} bytes`
  return `[... ${omitted} omitted${note ? `; ${note}` : ""} ...]`
}

/** Takes whole lines in order while they fit; each costs its bytes plus one newline. */
function take(lines: string[], maxLines: number, maxBytes: number, fromEnd: boolean) {
  const kept: string[] = []
  let bytes = 0
  for (const line of lines) {
    const size = Buffer.byteLength(line) + 1
    if (kept.length >= maxLines || bytes + size > maxBytes) break
    kept.push(line)
    bytes += size
  }
  if (kept.length > 0 || maxLines < 1 || maxBytes < 2 || lines.length === 0) return { kept, bytes }
  const part = cut(lines[0], maxBytes - 1, fromEnd)
  return { kept: [part], bytes: Buffer.byteLength(part) + 1 }
}

/** The first or last `size` bytes of a line, moved inward so no UTF-8 character is split. */
function cut(line: string, size: number, fromEnd: boolean) {
  const buffer = Buffer.from(line)
  let index = fromEnd ? buffer.length - size : size
  // Continuation bytes look like 10xxxxxx; past either end the byte is undefined and the loop stops.
  while ((buffer[index] & 0xc0) === 0x80) index += fromEnd ? 1 : -1
  return (fromEnd ? buffer.subarray(index) : buffer.subarray(0, index)).toString()
}
