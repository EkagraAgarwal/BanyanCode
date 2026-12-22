const SHORT_DIMENSIONS = 256

// These models are trained so that the first numbers of a vector work on their
// own; 256 of them ranked as well as 1024 on this repository. Others need all.
const SHORTENABLE = /qwen3-embedding|text-embedding-3|gemini-embedding|voyage-(code-)?[34]|codestral-embed/

export const shorten = (model: string, vector: readonly number[]): readonly number[] =>
  SHORTENABLE.test(model) ? vector.slice(0, SHORT_DIMENSIONS) : vector

/** One byte per number: scaled to the largest value, so only the direction is kept. */
export const pack = (vector: readonly number[]): Uint8Array => {
  const largest = vector.reduce((max, value) => Math.max(max, Math.abs(value)), 0) || 1
  return new Uint8Array(Int8Array.from(vector, (value) => Math.round((value / largest) * 127)).buffer)
}

export interface Packed {
  readonly id: string
  readonly values: Int8Array
  readonly length: number
}

export const unpack = (id: string, bytes: Uint8Array): Packed => {
  const values = new Int8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength)
  return { id, values, length: Math.sqrt(values.reduce((sum, value) => sum + value * value, 0)) || 1 }
}

/** Ids of the closest vectors by cosine similarity, best first. */
export const nearest = (query: readonly number[], vectors: readonly Packed[], limit: number): string[] => {
  // A plain loop: this runs over tens of thousands of vectors on every search.
  const score = (vector: Packed) => {
    let sum = 0
    for (let index = 0; index < query.length; index++) sum += query[index]! * vector.values[index]!
    return sum / vector.length
  }
  return vectors
    .filter((vector) => vector.values.length === query.length)
    .map((vector) => ({ id: vector.id, score: score(vector) }))
    .sort((left, right) => right.score - left.score)
    .slice(0, limit)
    .map((item) => item.id)
}
