**A desktop app.** BanyanCode Native draws your session as a voxel banyan tree: the lead agent is the trunk and every subagent grows its own island. It is written in Rust, has no web view, and works with the same service, sessions and logins as the terminal app. Windows x64 only for now, and still a preview. Get `banyancode-setup-windows-x64.exe` below, or run `banyancode desktop`.
- **Code map:** every file as a block, what uses it, and what a change can break.
- **Agents and Follow:** one row per agent, with stop and steer, and the file, code or command each one has in hand.
- **Review:** changes piece by piece with keep, undo and comments, checks, commit, push and pull request.
- **Time bar:** go back to any earlier moment of a session, or play how a file was written.
- **Setup without the command line:** models, agents, providers, MCP servers and Claude sign-in are in Settings. The setup version updates itself.

**Plans you can read.** Agents write plans as HTML pages with a linked to-do list. Steps tick off as the work goes on, and you can comment on one section, ask for changes or approve.

**A spending limit.** Set `banyancode_spending_limit`, or `/spending-limit 5` for one session. At the limit every agent finishes its step, pauses, and the session asks what to do. There is no limit unless you set one.

**Subagents wait for a free slot** for up to 10 minutes instead of being refused when the limit of parallel agents is reached. This applies to spawns from the main session.

**More complete code search.**
- `grep` and `glob` always read the real files. Before, some searches were answered from the code graph, which left files out without saying so. Set `banyancode_route_grep` or `banyancode_route_glob` to `true` for the old behaviour.
- The code graph no longer skips folders such as `packages/app`, `packages/web`, `layout` or `checkout`. Run a full rebuild once to pick up all of them.
- Rust: the graph follows `use` paths, types and methods between files.

**Fixes.**
- Opening a large folder, and the code graph's regular file check, no longer freeze the service.
- Windows: Review no longer lists files you did not touch because of line endings or links.
- Folders with plugins that load slowly get their models and providers.
- The orchestrator hands work to subagents by default.

**Removed:** the Electron desktop app inherited from OpenCode. BanyanCode Native replaces it.

**Known limits:**
- The desktop app has no macOS or Linux download yet. Its setup program is unsigned, so Windows may show a SmartScreen prompt.
- A session can pass its spending limit by one step per running agent, because a step's cost is known only when it ends.
- The code graph still misses some Rust links, for example through macros and chained calls. An empty caller list is a hint, not proof.
- After switching to a fallback model, a session stays on it until you change it with `/models`.
- Model access depends on your provider account and plan.
- Close BanyanCode before upgrading so an older background service does not keep serving requests.
