import { Board } from "@banyancode/plugin/board"
import { Team } from "@banyancode/plugin/team"
import { Effect } from "effect"
import { EOL } from "node:os"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"

// `banyancode team`: what teammates change on the branches they pushed, from git alone. No server
// is needed, so Claude Code, Codex or a person can run it in any clone.
export default Runtime.handler(
  Commands.commands.team,
  Effect.fn("cli.team")(function* (input) {
    const where = Board.locate(process.cwd())
    if (where === undefined) {
      process.stderr.write(`Not inside a git repository.${EOL}`)
      process.exitCode = 1
      return
    }
    // Asked for by hand, so fetch unless the last fetch is under a minute old.
    const snapshot = yield* Effect.promise(() =>
      Team.refresh(where, input.offline ? { scanEvery: 0, fetch: false } : { scanEvery: 0, fetchEvery: 60_000 }),
    )
    const mine = snapshot === undefined ? undefined : yield* Effect.promise(() => Team.mine(where, snapshot))
    const conflicts =
      snapshot === undefined || mine === undefined
        ? undefined
        : yield* Effect.promise(() => Team.conflicts(where, Team.others(snapshot, where), mine))
    process.stdout.write(
      Team.render({
        snapshot,
        ...(where.branch ? { branch: where.branch } : {}),
        ...(mine ? { mine } : {}),
        ...(conflicts ? { conflicts } : {}),
      }) + EOL,
    )
  }),
)
