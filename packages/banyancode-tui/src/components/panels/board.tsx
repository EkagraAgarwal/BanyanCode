import type { Context } from "@opencode/plugin/tui/context"
import { Board } from "@banyancode/plugin/board"
import { Team } from "@banyancode/plugin/team"
import { createSignal, For, onCleanup, Show } from "solid-js"
import { palette } from "../../theme"

const REFRESH_MS = 5_000
/** Reading the team view runs two git commands for the local changes, so it refreshes less often. */
const TEAM_REFRESH_MS = 15_000
// The agent tree below needs the room, so a crowded board shows the most recent few.
const SHOWN = 3

/**
 * Other agents working in this git repository on this machine, read straight
 * from the shared board (`@banyancode/plugin/board`), then teammates' recent
 * pushed branches from the cached team view (`@banyancode/plugin/team`; the
 * server plugin does the fetching). Each part renders nothing when empty.
 */
export function OtherAgents(props: { readonly context: Context; readonly sessionID: string }) {
  const theme = () => palette(props.context.theme)
  const locate = () => {
    const directory = props.context.location?.directory
    return directory === undefined ? undefined : Board.locate(directory)
  }
  const read = () => {
    const where = locate()
    if (where === undefined) return []
    return Board.read(where.dir).filter((entry) => !entry.id.endsWith(`-${props.sessionID}`))
  }
  const [others, setOthers] = createSignal(read())
  const timer = setInterval(() => setOthers(read()), REFRESH_MS)
  const [team, setTeam] = createSignal<{ readonly branches: Team.Branch[]; readonly mine: ReadonlySet<string> }>()
  const readTeam = async () => {
    const where = locate()
    const snapshot = where === undefined ? undefined : Team.cached(where)
    const branches = where === undefined || snapshot === undefined ? [] : Team.others(snapshot, where)
    if (where === undefined || snapshot === undefined || branches.length === 0) return setTeam(undefined)
    setTeam({ branches, mine: await Team.mine(where, snapshot) })
  }
  void readTeam()
  const teamTimer = setInterval(() => void readTeam(), TEAM_REFRESH_MS)
  onCleanup(() => {
    clearInterval(timer)
    clearInterval(teamTimer)
  })

  return (
    <>
      <Show when={others().length > 0}>
        <box flexDirection="column" paddingLeft={2} paddingRight={2} paddingTop={1} paddingBottom={1} flexShrink={0}>
          <text fg={theme().muted}>OTHER AGENTS IN THIS REPO</text>
          <For each={others().slice(0, SHOWN)}>
            {(entry) => (
              <box flexDirection="column">
                <text fg={theme().text} wrapMode="none">
                  {entry.name}
                  <span style={{ fg: theme().muted }}>
                    {[entry.branch, entry.task]
                      .filter(Boolean)
                      .map((part) => ` · ${part}`)
                      .join("")}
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
      <Show when={team()}>
        {(view) => (
          <box flexDirection="column" paddingLeft={2} paddingRight={2} paddingTop={1} paddingBottom={1} flexShrink={0}>
            <text fg={theme().muted}>TEAMMATE BRANCHES</text>
            <For each={view().branches.slice(0, SHOWN)}>
              {(branch) => {
                const shared = () => branch.files.filter((file) => view().mine.has(file))
                return (
                  <box flexDirection="column">
                    <text fg={theme().text} wrapMode="none">
                      {branch.name}
                      <span style={{ fg: theme().muted }}>
                        {` · ${branch.author} · ${Board.ago(Date.now() - branch.at)} · ${branch.total} file${branch.total === 1 ? "" : "s"}`}
                      </span>
                    </text>
                    <Show when={shared().length > 0}>
                      <text fg={theme().warning} wrapMode="none">
                        {`  also yours: ${shared().slice(0, 3).join(", ")}${shared().length > 3 ? ` +${shared().length - 3}` : ""}`}
                      </text>
                    </Show>
                  </box>
                )
              }}
            </For>
            <Show when={view().branches.length > SHOWN}>
              <text
                fg={theme().muted}
              >{`  and ${view().branches.length - SHOWN} more; banyancode team lists all`}</text>
            </Show>
          </box>
        )}
      </Show>
    </>
  )
}
