import type { Context } from "@opencode/plugin/tui/context"
import { Board } from "@banyancode/plugin/board"
import { createSignal, For, onCleanup, Show } from "solid-js"
import { palette } from "../../theme"

const REFRESH_MS = 5_000
// The agent tree below needs the room, so a crowded board shows the most recent few.
const SHOWN = 3

/**
 * Other agents working in this git repository on this machine, read straight
 * from the shared board (`@banyancode/plugin/board`). Renders nothing while
 * this session is alone, or when the repo lives on another machine.
 */
export function OtherAgents(props: { readonly context: Context; readonly sessionID: string }) {
  const theme = () => palette(props.context.theme)
  const read = () => {
    const directory = props.context.location?.directory
    const where = directory === undefined ? undefined : Board.locate(directory)
    if (where === undefined) return []
    return Board.read(where.dir).filter((entry) => !entry.id.endsWith(`-${props.sessionID}`))
  }
  const [others, setOthers] = createSignal(read())
  const timer = setInterval(() => setOthers(read()), REFRESH_MS)
  onCleanup(() => clearInterval(timer))

  return (
    <Show when={others().length > 0}>
      <box flexDirection="column" paddingLeft={2} paddingRight={2} paddingTop={1} paddingBottom={1} flexShrink={0}>
        <text fg={theme().muted}>OTHER AGENTS IN THIS REPO</text>
        <For each={others().slice(0, SHOWN)}>
          {(entry) => (
            <box flexDirection="column">
              <text fg={theme().text} wrapMode="none">
                {entry.name}
                <span style={{ fg: theme().muted }}>
                  {[entry.branch, entry.task].filter(Boolean).map((part) => ` · ${part}`).join("")}
                </span>
              </text>
              <Show when={entry.claims.length > 0}>
                <text fg={theme().muted} wrapMode="none">
                  {"  editing "}
                  {entry.claims
                    .slice(0, 4)
                    .map((claim) => claim.path)
                    .join(", ")}
                  {entry.claims.length > 4 ? ` +${entry.claims.length - 4}` : ""}
                </text>
              </Show>
            </box>
          )}
        </For>
        <Show when={others().length > SHOWN}>
          <text fg={theme().muted}>{`  and ${others().length - SHOWN} more; the board tool lists all`}</text>
        </Show>
      </box>
    </Show>
  )
}
