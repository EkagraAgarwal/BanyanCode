import { inflateRawSync } from "node:zlib"

// A small file can unpack to gigabytes, so both limits apply to the unpacked size.
const MAX_ENTRY_BYTES = 100 * 1024 * 1024
const MAX_TOTAL_BYTES = 200 * 1024 * 1024
const STORED = 0
const DEFLATED = 8

/** The XML parts of an Office file, by path. Pictures, videos and fonts are left packed. */
export function readXmlParts(bytes: Uint8Array) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
  const decoder = new TextDecoder()
  const parts = new Map<string, string>()
  const directory = findDirectory(view)
  let at = directory.offset
  let total = 0
  for (let index = 0; index < directory.count; index++) {
    if (at + 46 > bytes.length || view.getUint32(at, true) !== 0x02014b50) throw new Error("the file is damaged")
    const nameLength = view.getUint16(at + 28, true)
    const name = decoder.decode(bytes.subarray(at + 46, at + 46 + nameLength))
    if (/\.(xml|rels)$/i.test(name)) {
      const data = unpack(bytes, view, {
        method: view.getUint16(at + 10, true),
        packed: view.getUint32(at + 20, true),
        header: view.getUint32(at + 42, true),
      })
      total += data.length
      if (total > MAX_TOTAL_BYTES) throw new Error("it unpacks to more than 200 MB")
      parts.set(name, decoder.decode(data))
    }
    at += 46 + nameLength + view.getUint16(at + 30, true) + view.getUint16(at + 32, true)
  }
  return parts
}

// The directory sits at the end of the file, before a comment of at most 64 KB.
function findDirectory(view: DataView) {
  for (let at = view.byteLength - 22; at >= Math.max(0, view.byteLength - 22 - 0xffff); at--) {
    if (view.getUint32(at, true) === 0x06054b50)
      return { count: view.getUint16(at + 10, true), offset: view.getUint32(at + 16, true) }
  }
  // Office stores password-protected files in its old binary container instead of a zip.
  if (view.byteLength > 4 && view.getUint32(0) === 0xd0cf11e0)
    throw new Error("it is password-protected or in the old binary Office format")
  throw new Error("the file is damaged or not an Office file")
}

function unpack(bytes: Uint8Array, view: DataView, entry: { method: number; packed: number; header: number }) {
  if (entry.header + 30 > bytes.length || view.getUint32(entry.header, true) !== 0x04034b50)
    throw new Error("the file is damaged")
  const start =
    entry.header + 30 + view.getUint16(entry.header + 26, true) + view.getUint16(entry.header + 28, true)
  const data = bytes.subarray(start, start + entry.packed)
  if (entry.method === STORED) return data
  if (entry.method === DEFLATED) return inflateRawSync(data, { maxOutputLength: MAX_ENTRY_BYTES })
  throw new Error("it uses an unsupported compression method")
}
