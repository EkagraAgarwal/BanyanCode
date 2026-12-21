export * as Checkout from "./checkout.js"

import type { Context } from "@opencode/plugin/effect/plugin"
import { canonicalRoot } from "./storage/paths.js"

type Location = Context["location"]

const slashes = (value: string): string => value.replaceAll("\\", "/").replace(/\/+$/, "")
const fold = (value: string): string => (process.platform === "win32" ? value.toLowerCase() : value)

/**
 * The tree this location works in. In a linked git worktree that is not the
 * project's main checkout, which is what `project.canonical` names. Anything
 * that runs, checks or edits code uses this; storage shared by every worktree
 * of a project (database, code graph, notes) stays on `canonical`.
 */
export const root = (location: Location): string => location.project.directory || location.project.canonical

/** Both roots when the location is a linked worktree, otherwise undefined. */
export const linked = (location: Location): { readonly main: string; readonly checkout: string } | undefined => {
  if (!location.project.directory || !location.project.canonical) return undefined
  const main = slashes(canonicalRoot(location.project.canonical))
  const checkout = slashes(canonicalRoot(location.project.directory))
  return fold(main) === fold(checkout) ? undefined : { main, checkout }
}

const pattern = (from: string, to: string): RegExp => {
  const source = (value: string) => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&").replaceAll("/", String.raw`[\\/]`)
  // A worktree may sit inside the main checkout; its own paths must not be moved twice.
  const nested = fold(to).startsWith(`${fold(from)}/`) ? `(?!${source(to.slice(from.length))}(?![\\w.-]))` : ""
  return new RegExp(`(?<![\\w.-])${source(from)}${nested}(?![\\w.-])`, process.platform === "win32" ? "gi" : "g")
}

/** Rewrites every path under one root to the other, in all strings of a value. */
export const movePaths = (value: unknown, from: string, to: string): unknown => {
  const prefix = pattern(from, to)
  const move = (item: unknown): unknown => {
    if (typeof item === "string") return item.replace(prefix, () => to)
    if (Array.isArray(item)) return item.map(move)
    if (item === null || typeof item !== "object") return item
    return Object.fromEntries(Object.entries(item).map(([key, entry]) => [key, move(entry)]))
  }
  return move(value)
}
