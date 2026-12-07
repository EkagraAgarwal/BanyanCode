/**
 * Model-facing text formatters, ported from v1
 * `packages/core/src/tool/repository-format.ts`. Same sections, same
 * truncation at 50 items, so tool answers read the same as v1.
 */

import type { ArchitecturalSlice, GraphFile, GraphNode, Outline, RepositoryContext } from "./types.js"

const MAX_ITEMS_PER_OUTPUT = 50

/** `fileID -> repo-relative path`, built once per tool call from `port.listFiles()`. */
export type FilePathMap = ReadonlyMap<string, string>

/**
 * Graph file rows carry an absolute path; model-facing text must carry the
 * repo-relative path an edit will see. Mirrors `buildPathCandidates`/outline
 * normalization (accepts both slash styles, tolerates an absent root).
 */
export const repoRelativePath = (filePath: string, indexedRoot?: string): string => {
  const normalized = filePath.replace(/\\/g, "/")
  if (!indexedRoot) return normalized
  const root = indexedRoot.replace(/\\/g, "/").replace(/\/+$/, "")
  if (root.length === 0 || normalized === root) return normalized
  return normalized.startsWith(root + "/") ? normalized.slice(root.length + 1) : normalized
}

export const buildFilePathMap = (files: readonly GraphFile[], indexedRoot?: string): FilePathMap =>
  new Map(files.map((file) => [file.id, repoRelativePath(file.path, indexedRoot)]))

const truncate = (value: string, max: number): string =>
  value.length <= max ? value : value.slice(0, Math.max(0, max - 1)) + "\u2026"

const renderNodeLine = (node: GraphNode, pathByID?: FilePathMap): string => {
  const location = pathByID?.get(node.fileID) ?? node.fileID
  return `${node.kind} ${node.name} (${location}:${node.startLine}-${node.endLine})`
}

const renderFileLine = (file: { id: string; path: string; language?: string }, pathByID?: FilePathMap): string => {
  const path = pathByID?.get(file.id) ?? repoRelativePath(file.path)
  return `${path}${file.language ? ` [${file.language}]` : ""}`
}

const renderNodesBlock = (nodes: readonly GraphNode[], header: string, pathByID?: FilePathMap): string => {
  if (nodes.length === 0) return `${header}: none.`
  const visible = nodes.slice(0, MAX_ITEMS_PER_OUTPUT)
  const remaining = nodes.length - visible.length
  return `${header} (${nodes.length}):\n${visible.map((node) => renderNodeLine(node, pathByID)).join("\n")}${
    remaining > 0 ? `\n... and ${remaining} more.` : ""
  }`
}

const renderFilesBlock = (files: readonly GraphFile[], header: string, pathByID?: FilePathMap): string => {
  if (files.length === 0) return `${header}: none.`
  const visible = files.slice(0, MAX_ITEMS_PER_OUTPUT)
  const remaining = files.length - visible.length
  return `${header} (${files.length}):\n${visible.map((file) => renderFileLine(file, pathByID)).join("\n")}${
    remaining > 0 ? `\n... and ${remaining} more.` : ""
  }`
}

const statusBlock = (value: {
  status?: "success" | "partial" | "failed"
  reason?: string
  recoveryHint?: string
  fallbackUsed?: boolean
  diagnostics?: readonly { kind: string; message: string }[]
}): string[] => {
  const lines: string[] = []
  if (value.status) {
    lines.push(`Status: ${value.status.toUpperCase()}`)
    if (value.reason) lines.push(`Reason: ${value.reason}`)
    if (value.recoveryHint) lines.push(`Recovery Hint: ${value.recoveryHint}`)
    if (value.fallbackUsed) lines.push(`[Note: resolved via Context.Service tag fallback]`)
  }
  if (value.diagnostics && value.diagnostics.length > 0) {
    lines.push("Diagnostics:")
    for (const diagnostic of value.diagnostics) lines.push(`  [${diagnostic.kind}] ${diagnostic.message}`)
  }
  return lines.length > 0 ? [lines.join("\n")] : []
}

export const formatArchitecturalSlice = (slice: ArchitecturalSlice, pathByID?: FilePathMap): string =>
  [
    ...statusBlock(slice),
    truncate(slice.summary, 600),
    renderNodesBlock(slice.entrypoints, "Entrypoints", pathByID),
    renderNodesBlock(slice.directCallers, "Direct callers", pathByID),
    renderNodesBlock(slice.transitiveDependents, "Top transitive dependents", pathByID),
    ...((slice.moreAvailable?.dependents ?? 0) > 0
      ? [`(${slice.moreAvailable?.dependents} more transitive dependents not shown; pass limit: <N> to see more)`]
      : []),
    renderNodesBlock(slice.importantSymbols, "Important symbols", pathByID),
    renderNodesBlock(slice.routes, "Routes", pathByID),
    renderNodesBlock(slice.relatedTests, "Related tests", pathByID),
    renderFilesBlock(slice.relatedDocs, "Related docs", pathByID),
    renderFilesBlock(slice.configs, "Configs", pathByID),
    `Dependencies (${slice.dependencies.length}): ${
      slice.dependencies.length === 0
        ? "none"
        : slice.dependencies
            .slice(0, MAX_ITEMS_PER_OUTPUT)
            .map((dependency) => `${dependency.name}${dependency.version ? `@${dependency.version}` : ""}`)
            .join(", ")
    }`,
  ].join("\n\n")

export const formatRepositoryContext = (ctx: RepositoryContext, pathByID?: FilePathMap): string => {
  const ownership = ctx.git.ownership
  const ownershipLines: string[] = []
  if (ownership.length === 0) {
    ownershipLines.push("Ownership: none.")
  } else {
    const visible = ownership.slice(0, MAX_ITEMS_PER_OUTPUT)
    const remaining = ownership.length - visible.length
    ownershipLines.push(
      `Ownership (${ownership.length}):\n${visible.map((entry) => `  ${entry.path}: ${entry.count} commit(s)`).join("\n")}${
        remaining > 0 ? `\n... and ${remaining} more.` : ""
      }`,
    )
  }

  return [
    ...statusBlock(ctx),
    `Repository query: ${ctx.query}`,
    renderNodesBlock(ctx.symbols, "Symbols", pathByID),
    renderFilesBlock(ctx.files, "Files", pathByID),
    renderNodesBlock(ctx.tests, "Tests", pathByID),
    renderFilesBlock(ctx.docs, "Docs", pathByID),
    renderFilesBlock(ctx.configs, "Configs", pathByID),
    renderNodesBlock(ctx.graph.nodes, "Graph nodes", pathByID),
    `Graph edges: ${ctx.graph.edges.length}.`,
    ctx.git.recentCommits.length === 0
      ? "Recent commits: none."
      : `Recent commits (${ctx.git.recentCommits.length}):\n${ctx.git.recentCommits
          .slice(0, MAX_ITEMS_PER_OUTPUT)
          .map((commit) => `  ${commit.sha} ${truncate(commit.subject, 100)}`)
          .join("\n")}${ctx.git.recentCommits.length > MAX_ITEMS_PER_OUTPUT ? "\n... and more." : ""}`,
    ...ownershipLines,
  ].join("\n\n")
}

export const formatNodesList = (nodes: readonly GraphNode[], header: string, pathByID?: FilePathMap): string =>
  renderNodesBlock(nodes, header, pathByID)

export const formatOutline = (outline: Outline, displayPath?: string): string => {
  const lines = [
    outline.header,
    `path=${displayPath ?? outline.path}${outline.language ? ` language=${outline.language}` : ""}`,
    `symbols (${outline.symbols.length}${outline.truncated ? ", truncated" : ""}):`,
    ...outline.symbols.map(
      (symbol) =>
        `  ${symbol.kind} ${symbol.name} (${symbol.startLine}-${symbol.endLine})${symbol.signature ? ` ${symbol.signature}` : ""}`,
    ),
  ]
  return lines.join("\n")
}

export const formatOwnership = (owner: string | undefined, count: number): string =>
  owner
    ? `Owner: ${owner}\nCommits touching this path: ${count}`
    : `No owner found for this path (0 commits in the indexed history). If a path is provided, ensure the workspace is a git repository with commit history.`
