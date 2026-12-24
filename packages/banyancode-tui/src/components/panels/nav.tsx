import type { Context } from "@opencode/plugin/tui/context"
import { useTerminalDimensions } from "@opentui/solid"
import { For, Show } from "solid-js"
import { PANEL, type PanelName } from "../../constants"
import { palette } from "../../theme"

export type ViewKey = "chat" | "sessions" | "agents" | "config"

export const VIEW_TABS: ReadonlyArray<{
  readonly key: ViewKey
  readonly label: string
  readonly panel?: PanelName
}> = [
  { key: "chat", label: "CHAT" },
  { key: "sessions", label: "SESSIONS", panel: PANEL.sessions },
  { key: "agents", label: "AGENTS", panel: PANEL.agents },
  { key: "config", label: "CONFIG", panel: PANEL.config },
]

/**
 * Columns from one label start to the next: the label, the two padding columns
 * an active segment would use, and one column of actual gap.
 */
const TAB_STEP = 3

export interface TabColumn {
  readonly key: ViewKey
  readonly label: string
  /** Column of the first label character. */
  readonly labelStart: number
  /** Column of the first heavy segment character: one left of the label. */
  readonly segmentStart: number
  /** Segment width in cells, including one padding column each side. */
  readonly width: number
}

/**
 * Stable tab geometry so the canopy rule can draw the active segment on the
 * exact columns its label occupies. Row 0 renders labels from these columns and
 * row 1 draws from the same numbers; neither measures the other.
 */
export function tabColumns(start: number): TabColumn[] {
  const columns: TabColumn[] = []
  let x = start
  for (const tab of VIEW_TABS) {
    columns.push({
      key: tab.key,
      label: tab.label,
      labelStart: x,
      segmentStart: x - 1,
      width: tab.label.length + 2,
    })
    x += tab.label.length + TAB_STEP
  }
  return columns
}

/** First column after the last label. */
export function tabsEnd(columns: readonly TabColumn[]): number {
  const last = columns.at(-1)
  if (!last) return 0
  return last.labelStart + last.label.length
}

/** Which v1 tab is active for a panel name. */
export function viewKeyForPanel(name: string | undefined): ViewKey {
  if (name === PANEL.sessions) return "sessions"
  if (name === PANEL.agents) return "agents"
  if (name === PANEL.config) return "config"
  return "chat"
}

/**
 * Views that take the whole main area. The host hides its side columns while
 * one is open, so the Agents tab is full-bleed in either chat layout.
 */
export function bleeds(name: PanelName): boolean {
  return name === PANEL.agents
}

export function openView(
  context: Context,
  name: PanelName,
  // The v1 tabs replaced the transcript. Everything else opens beside the session.
  presentation: "panel" | "fullscreen" | "main" = VIEW_TABS.some((tab) => tab.panel === name) ? "main" : "panel",
) {
  const route = context.ui.router.current()
  const sessionID = route.type === "session" ? route.sessionID : undefined
  if (sessionID !== undefined && context.ui.panel.open(name, { presentation, bleed: bleeds(name) })) return
  context.ui.router.navigate({ type: "plugin", name, data: { view: name, sessionID } })
}

export function closeView(context: Context) {
  context.ui.panel.close()
  const route = context.ui.router.current()
  if (route.type !== "plugin") return
  const sessionID = typeof route.data?.sessionID === "string" ? route.data.sessionID : undefined
  if (sessionID !== undefined) {
    context.ui.router.navigate({ type: "session", sessionID })
    return
  }
  context.ui.router.navigate({ type: "home" })
}

export function selectView(context: Context, key: ViewKey) {
  if (key === "chat") {
    closeView(context)
    return
  }
  const tab = VIEW_TABS.find((item) => item.key === key)
  if (tab?.panel) openView(context, tab.panel)
}

/** ctrl+] / ctrl+\ cycle CHAT → SESSIONS → AGENTS → CONFIG (v1 used ctrl+[, which terminals send as escape). */
export function cycleView(context: Context, delta: 1 | -1) {
  const route = context.ui.router.current()
  const current = viewKeyForPanel(
    context.ui.panel.current()?.name ?? (route.type === "plugin" ? route.name : undefined),
  )
  const index = VIEW_TABS.findIndex((tab) => tab.key === current)
  const next = VIEW_TABS[(index + delta + VIEW_TABS.length) % VIEW_TABS.length]!
  selectView(context, next.key)
}

/**
 * The v1 `session_main_tabs` row, expressed through v2's `session.panel`.
 * Rendered inside the BanyanCode panel (the panel is the v2 replacement for
 * the old full-screen tabs), and also on the router page.
 */
export function SessionTabs(props: {
  readonly context: Context
  readonly active: ViewKey
  readonly onSelect?: (key: ViewKey) => void
}) {
  const theme = () => palette(props.context.theme)
  const dimensions = useTerminalDimensions()
  return (
    <box
      flexDirection="row"
      flexShrink={0}
      gap={0}
      justifyContent="center"
      paddingLeft={2}
      paddingRight={2}
      border={["bottom"]}
      borderColor={theme().border}
      width="100%"
    >
      <For each={VIEW_TABS}>
        {(tab) => (
          <box
            onMouseDown={() => (props.onSelect ? props.onSelect(tab.key) : selectView(props.context, tab.key))}
            paddingLeft={2}
            paddingRight={2}
            border={props.active === tab.key ? ["bottom"] : []}
            borderColor={theme().primary}
          >
            <text fg={props.active === tab.key ? theme().primary : theme().muted}>{tab.label}</text>
          </box>
        )}
      </For>
      {/* The header names the key only from 110 columns; below that the hint sits beside the tabs while it fits. */}
      <Show when={dimensions().width >= TAB_HINT_MIN_WIDTH && dimensions().width < 110}>
        <text position="absolute" right={2} top={0} fg={theme().muted}>
          ctrl+] tabs
        </text>
      </Show>
    </box>
  )
}

/** Below this the centred tabs and the right-aligned hint would touch. */
const TAB_HINT_MIN_WIDTH = 72
