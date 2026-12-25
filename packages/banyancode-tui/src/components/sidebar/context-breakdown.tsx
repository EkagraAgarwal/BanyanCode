import type { Context } from "@opencode/plugin/tui/context"
import type { BoxRenderable } from "@opentui/core"
import { createMemo, createSignal, For, Show } from "solid-js"
import {
  allocateBarWidths,
  cacheHitPercent,
  categorizeTokens,
  formatTokensCompact,
  type TokenBreakdown,
} from "../../data/tokens"
import { formatMoney } from "../../data/format"
import { palette, type Palette } from "../../theme"

// Rendered only until the row reports its real width through onSizeChange.
const BAR_WIDTH = 24

type SegmentColor = "muted" | "accent" | "info" | "success" | "warning" | "primary"

interface Segment {
  readonly key: string
  readonly label: string
  readonly tokens: number
  readonly color: SegmentColor
}

export function tokenSegments(breakdown: TokenBreakdown): Segment[] {
  return [
    { key: "user", label: "User", tokens: breakdown.userMessages, color: "muted" },
    { key: "thinking", label: "Thinking", tokens: breakdown.thinking, color: "accent" },
    // Residual bucket: system prompt, tool definitions, agent prompt and
    // anything the heuristics could not attribute to a named call.
    { key: "prompt", label: "Other", tokens: breakdown.prompt, color: "info" },
    { key: "files", label: "Files", tokens: breakdown.files, color: "success" },
    { key: "tools", label: "Tools", tokens: breakdown.tools, color: "warning" },
    { key: "subagents", label: "Subagents", tokens: breakdown.subagents, color: "muted" },
    { key: "output", label: "Output", tokens: breakdown.output, color: "primary" },
  ]
}

export function segmentColor(theme: Palette, color: SegmentColor) {
  if (color === "accent") return theme.accent
  if (color === "info") return theme.info
  if (color === "success") return theme.success
  if (color === "warning") return theme.warning
  if (color === "primary") return theme.primary
  return theme.muted
}

/**
 * Ported from v1 `feature-plugins/sidebar/context.tsx`: a stacked bar, one row per
 * token category, and the session's cost. It replaces the host's compact panel.
 */
export function ContextBreakdownPanel(props: { readonly context: Context; readonly sessionID: string }) {
  const theme = () => palette(props.context.theme)
  const messages = createMemo(() => props.context.data.session.message.list(props.sessionID))
  const breakdown = createMemo(() => categorizeTokens(messages()))
  const cost = createMemo(() => props.context.data.session.cost(props.sessionID))
  // Free models spend nothing, but their cache hit share still shows how much of each prompt was reused.
  const spend = createMemo(() => {
    const tokens = props.context.data.session.get(props.sessionID)?.tokens
    const hit = tokens ? cacheHitPercent(tokens) : undefined
    return [
      cost() > 0 ? `${formatMoney(cost())} spent` : undefined,
      hit === undefined ? undefined : `${hit}% cache hit`,
    ]
      .filter((part) => part !== undefined)
      .join(" · ")
  })
  const limit = createMemo(() => contextWindow(props.context, props.sessionID, breakdown()?.model))
  const percent = createMemo(() => usedPercent(breakdown()?.total, limit()))
  return (
    <Show when={breakdown()}>
      {(value) => (
        <box flexDirection="column" gap={0}>
          <box flexDirection="row" gap={1} alignItems="center">
            <text fg={theme().primary}>
              <b>CONTEXT</b>
            </text>
            <text fg={theme().muted}>
              {formatTokensCompact(value().total)}
              <Show when={limit()}>
                {(max) => (
                  <>
                    {" "}
                    / {formatTokensCompact(max())} ({percent() ?? 0}%)
                  </>
                )}
              </Show>
            </text>
          </box>
          <ContextBar theme={theme()} breakdown={value()} limit={limit()} />
          <ContextLegend theme={theme()} breakdown={value()} />
          <Show when={spend()}>
            <text fg={theme().muted}>{spend()}</text>
          </Show>
        </box>
      )}
    </Show>
  )
}

/** The catalog entry of the model that ran the session's last step, from the session's location. */
export function modelInfo(context: Context, sessionID: string | undefined, model: TokenBreakdown["model"]) {
  if (!model) return undefined
  const session = sessionID ? context.data.session.get(sessionID) : undefined
  return context.data.location.model
    .list(session?.location ?? context.location)
    ?.find((item) => item.providerID === model.providerID && item.id === model.id)
}

export function contextWindow(context: Context, sessionID: string | undefined, model: TokenBreakdown["model"]) {
  const window = modelInfo(context, sessionID, model)?.limit.context
  return window && window > 0 ? window : undefined
}

export function usedPercent(total: number | undefined, limit: number | undefined) {
  if (!total || !limit) return undefined
  return Math.round((total / limit) * 100)
}

/**
 * One row, one colour per category. It stretches to its container's width and
 * reallocates its integer columns whenever that width changes.
 */
export function ContextBar(props: {
  readonly theme: Palette
  readonly breakdown: TokenBreakdown
  readonly limit: number | undefined
}) {
  const [barWidth, setBarWidth] = createSignal(BAR_WIDTH)
  const bar = createMemo(() => {
    const width = barWidth()
    const active = tokenSegments(props.breakdown).filter((segment) => segment.tokens > 0)
    const widths = allocateBarWidths(active, props.breakdown.total, props.limit ?? props.breakdown.total, width)
    const used = widths.reduce((sum, item) => sum + item, 0)
    return {
      segments: active.map((segment, index) => ({ ...segment, width: widths[index] ?? 0 })),
      empty: Math.max(0, width - used),
    }
  })
  return (
    <box
      flexDirection="row"
      width="100%"
      height={1}
      onSizeChange={function (this: BoxRenderable) {
        setBarWidth(this.width)
      }}
    >
      <For each={bar().segments}>
        {(segment) => (
          <box
            width={segment.width}
            flexShrink={0}
            height={1}
            backgroundColor={segmentColor(props.theme, segment.color)}
          />
        )}
      </For>
      <box width={bar().empty} flexShrink={0} height={1} backgroundColor={props.theme.surfaceHigh} />
    </box>
  )
}

/** One row per category with tokens; `columns` lays the rows out side by side where there is room. */
export function ContextLegend(props: {
  readonly theme: Palette
  readonly breakdown: TokenBreakdown
  readonly columns?: number
}) {
  const columns = () => props.columns ?? 1
  return (
    <box flexDirection="row" flexWrap="wrap" width="100%">
      <For each={tokenSegments(props.breakdown).filter((segment) => segment.tokens > 0)}>
        {(segment) => (
          <box
            flexDirection="row"
            justifyContent="space-between"
            width={`${100 / columns()}%`}
            paddingRight={columns() > 1 ? 3 : 0}
          >
            <box flexDirection="row" gap={1}>
              <text fg={segmentColor(props.theme, segment.color)}>■</text>
              <text fg={props.theme.text}>{segment.label}</text>
            </box>
            <box flexDirection="row" gap={1}>
              <text fg={props.theme.text}>{formatTokensCompact(segment.tokens)}</text>
              <text fg={props.theme.muted}>
                {props.breakdown.total === 0 ? "0.0" : ((segment.tokens / props.breakdown.total) * 100).toFixed(1)}%
              </text>
            </box>
          </box>
        )}
      </For>
    </box>
  )
}
