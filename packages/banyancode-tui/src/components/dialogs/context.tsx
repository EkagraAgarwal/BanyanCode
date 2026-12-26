import type { Context } from "@opencode/plugin/tui/context"
import type { ScrollBoxRenderable } from "@opentui/core"
import { useTerminalDimensions } from "../../terminal"
import { createMemo, For, Show } from "solid-js"
import { categorizeTokens, formatTokensCompact, largestToolResults } from "../../data/tokens"
import { palette } from "../../theme"
import { ContextBar, ContextLegend, contextWindow, modelInfo, usedPercent } from "../sidebar/context-breakdown"

/** At or above this share of the window the dialog suggests /compact. */
export const COMPACT_HINT_PERCENT = 70

/**
 * `/context`: the sidebar's context breakdown, reachable at any width, plus the
 * tool calls that weigh most, which compaction would free.
 */
export function ContextDialog(props: { readonly context: Context; readonly sessionID: string | undefined }) {
  const theme = () => palette(props.context.theme)
  const messages = createMemo(() => (props.sessionID ? props.context.data.session.message.list(props.sessionID) : []))
  const breakdown = createMemo(() => categorizeTokens(messages()))
  const model = createMemo(() => modelInfo(props.context, props.sessionID, breakdown()?.model))
  const limit = createMemo(() => contextWindow(props.context, props.sessionID, breakdown()?.model))
  const percent = createMemo(() => usedPercent(breakdown()?.total, limit()))
  const largest = createMemo(() => largestToolResults(messages(), 5))
  // Paths inside the project read shorter relative to it.
  const shortTarget = (target: string) => {
    const directory = (
      (props.sessionID ? props.context.data.session.get(props.sessionID)?.location : undefined) ??
      props.context.location
    )?.directory
    if (!directory) return target
    if (target === directory) return "."
    // Windows paths separate with a backslash.
    return target.startsWith(directory) && /^[\\/]/.test(target.slice(directory.length))
      ? target.slice(directory.length + 1)
      : target
  }
  const window = createMemo(() => {
    const max = limit()
    return max ? ` / ${formatTokensCompact(max)} tokens (${percent() ?? 0}%)` : " tokens, window unknown"
  })

  const dimensions = useTerminalDimensions()
  // The dialog starts a quarter of the way down; the title, its gap and the padding take 4 rows.
  // In a short terminal the body scrolls instead of running off the screen.
  const maxHeight = () => Math.max(3, dimensions().height - Math.ceil(dimensions().height / 4) - 4)
  let scroll: ScrollBoxRenderable | undefined
  props.context.keymap.layer(() => ({
    mode: "modal",
    commands: [
      { bind: "escape", title: "Close", group: "Dialog", run: () => props.context.ui.dialog.clear() },
      { bind: "up", title: "Scroll", group: "Dialog", run: () => scroll?.scrollBy(-1) },
      { bind: "down", title: "Scroll", group: "Dialog", run: () => scroll?.scrollBy(1) },
    ],
  }))

  return (
    <box paddingLeft={2} paddingRight={2} paddingBottom={1} gap={1}>
      <box flexDirection="row" justifyContent="space-between">
        <text fg={theme().text}>
          <b>Context</b>
        </text>
        <text fg={theme().muted} onMouseUp={() => props.context.ui.dialog.clear()}>
          esc
        </text>
      </box>
      <Show
        when={breakdown()}
        fallback={<text fg={theme().muted}>Nothing in context yet. The breakdown appears after the first reply.</text>}
      >
        {(value) => (
          <scrollbox
            ref={(element: ScrollBoxRenderable) => (scroll = element)}
            maxHeight={maxHeight()}
            contentOptions={{ gap: 1, paddingRight: 1 }}
            horizontalScrollbarOptions={{ visible: false }}
            verticalScrollbarOptions={{
              trackOptions: { backgroundColor: theme().background, foregroundColor: theme().border },
            }}
          >
            <box>
              <text fg={theme().text} wrapMode="none" truncate>
                {model()?.name ?? value().model?.id}
                <span style={{ fg: theme().muted }}>
                  {" · "}
                  {formatTokensCompact(value().total)}
                  {window()}
                </span>
              </text>
              <ContextBar theme={theme()} breakdown={value()} limit={limit()} />
              <ContextLegend theme={theme()} breakdown={value()} columns={dimensions().width >= 80 ? 2 : 1} />
            </box>
            <Show when={(percent() ?? 0) >= COMPACT_HINT_PERCENT}>
              <text fg={theme().warning} wrapMode="word">
                The window is {percent()}% full. Run /compact to summarize older messages and free space.
              </text>
            </Show>
            <Show when={largest().length > 0}>
              <box>
                <text fg={theme().text}>
                  <b>Largest tool results</b>
                </text>
                <For each={largest()}>
                  {(item) => (
                    <box flexDirection="row" gap={2} width="100%">
                      <text fg={theme().text} flexShrink={0} width={12} wrapMode="none" truncate>
                        {item.name}
                      </text>
                      <text fg={theme().muted} flexGrow={1} flexShrink={1} minWidth={0} wrapMode="none" truncate>
                        {shortTarget(item.target)}
                      </text>
                      <text fg={theme().text} flexShrink={0}>
                        ≈{formatTokensCompact(item.tokens)}
                      </text>
                    </box>
                  )}
                </For>
              </box>
            </Show>
            <text fg={theme().muted} wrapMode="word">
              Thinking and Output are counted; the rest is estimated from text size. Other is the remainder of the last
              prompt: system prompt, instructions and tool definitions.
            </text>
          </scrollbox>
        )}
      </Show>
    </box>
  )
}
