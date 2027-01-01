<div align="center">

# BanyanCode

### A coding agent with a team and a map.
*It queries the code graph instead of reading through it.*

**Parallel subagents. Tree-sitter code graph. Free web research.**
In your terminal or on your desktop — built on [OpenCode](https://github.com/anomalyco/opencode).

[![npm version](https://img.shields.io/npm/v/banyancode?style=flat-square&color=cb3837)](https://www.npmjs.com/package/banyancode)
[![GitHub release](https://img.shields.io/github/v/release/EkagraAgarwal/BanyanCode?style=flat-square&color=blue)](https://github.com/EkagraAgarwal/BanyanCode/releases/latest)
[![License](https://img.shields.io/github/license/EkagraAgarwal/BanyanCode?style=flat-square)](https://github.com/EkagraAgarwal/BanyanCode/blob/main/LICENSE)
[![Platforms](https://img.shields.io/badge/platforms-linux%20%7C%20macOS%20%7C%20windows-blue?style=flat-square)](#installation)

</div>

---

<p align="center">
  <img src="./assets/desktop.gif" alt="The BanyanCode desktop app: a session grows as a voxel banyan tree while time is dragged forward, the code map lights up what a change can break, agents write code side by side, and a plan and a diff scroll past" width="100%" />
</p>

<p align="center">
  <sub>The <b>desktop app</b>, recorded with its built-in demo session. Try it yourself: <code>banyancode desktop</code> on Windows.</sub>
</p>

---

## At a glance

- **Tools over tokens.** Agents query the code graph for callers, tests, and blast radius — they don't read 500 lines to guess at them.
- **A team, not a chat window.** An orchestrator fans work out to parallel specialist subagents and watches them work, live.
- **Checks its own work.** Agents run your tests, type checker and linter, see runtime values with `debug`, and screenshot the pages they build with `look`.
- **Research without leaving the terminal.** A free, keyless web researcher agent, cited and in-loop with the coding work.

---

## What is BanyanCode?

BanyanCode is an **open-source terminal coding agent** for serious software engineering. It's built on [OpenCode](https://github.com/anomalyco/opencode) and extends it with an **orchestrator-led subagent mesh**, a **Tree-sitter code graph**, and a **free web researcher** — all wired into one fast, keyboard-driven TUI.

You ask for a refactor, migration, debug, or research-heavy implementation. BanyanCode decomposes it, fans work out to **specialist subagents in parallel**, gives every agent the context it needs from the code graph, watches them work in real time, and **verifies** the result — treating a full-file read as a last resort, not a first instinct.

> **One prompt. A coordinated engineering team that knows what it's touching before it touches it.**

---

## Philosophy: tools over tokens

> If an agent has to read 500+ contiguous lines to understand a function, that isn't context. It's cost.

Reading whole files burns tokens and floods the context window — and it still doesn't answer the one question that matters before an edit ships: *what breaks?* `grep` finds text. It doesn't find structure. An agent that "read the file" can still ship a change that quietly breaks three callers in three other directories, because reading a function tells you nothing about who's calling it.

BanyanCode's rule is simple: **structural questions get structural tools, not eyeballs.** Before touching a symbol, agents run `change_check` for a decision-ready answer — callers, tests, docs, configs, risk — in a single query, instead of paging through files hoping to spot the dependency by hand. `read` still exists for the moments it's genuinely the right tool. It's just no longer the default.

---

## The Three Pillars

### 1. Parallel Subagent Mesh

The orchestrator decomposes your task and dispatches specialist agents — `scout`, `coder`, `explore`, `researcher`, `reviewer` — **concurrently**. They share state over a typed message bus, request help from each other, report progress, and surface results in a unified agent tree. A user-configurable cap keeps concurrency bounded so nothing runs away with your resources. A spawn from the root session that arrives at the cap waits for a slot to free instead of failing, for up to 10 minutes. Spawns from a subagent are still refused at once.

<p align="center">
  <img src="./assets/subagent.png" alt="BanyanCode AGENTS tab in the Trace view: each subagent on a shared timeline with token activity and tool calls, beside a panel of tokens by branch and returned summaries" width="100%" />
</p>

<p align="center">
  <sub>The <b>AGENTS</b> tab: every subagent on one timeline, live or replayed. Switch to Roots for a map of the files they touch, or Stream for a merged log.</sub>
</p>

### 2. Tree-Sitter Code Graph — know before you touch

`/codegraph-build` (or the `codegraph` tool) indexes your repository into a **queryable graph of symbols, callers, dependents, tests, configs, routes, and impact**. Every agent gets structural context, not just file names or grep hits. Before any edit, agents run `change_check` and `repo` (trace, impact, tests) to **know what breaks before they touch the code** — no 500-line read required.

<p align="center">
  <img src="./assets/agents.png" alt="BanyanCode Chat view: a transcript of parallel subagent results, with context, usage and tool panels on the left and agent details on the right" width="100%" />
</p>

<p align="center">
  <sub>The <b>Chat</b> view: the transcript in the middle, with context, usage and agent details alongside.</sub>
</p>

> **See the system, not just the file.**

### 3. Free Web Researcher

When the answer isn't in the repo, a `researcher` subagent hits the web through **DuckDuckGo HTML** — **no API key, no rate-limit bill**. Findings return with citations your agents can act on, inside the same loop as the implementation work.

> **Research the web without leaving the terminal.**

---

## Why BanyanCode

| The problem with single-agent coding | What BanyanCode does instead |
|---|---|
| One model is a bottleneck on every task | **Fan work out to specialists** — explore, implement, research, review in parallel |
| Parallel sessions don't coordinate | **Orchestrator-led mesh** with typed peer messaging and live progress |
| Full-file reads burn tokens and still miss the blast radius | **Structural tools** return exact callers, dependents, tests, and risk in one query |
| Research breaks the coding flow | **Built-in cited web researcher** that runs as a subagent |
| Parallel work becomes opaque | **Live TUI activity** with agent tree, status pills, and review hooks |

Use it for **refactors, migrations, debugging, codebase onboarding, research-heavy implementation, and autonomous software engineering** — anywhere one conversation isn't enough.

---

## The Toolbelt

Every subagent draws from the same toolbelt, organized by job, called only when the task actually needs them. Structural questions go to structural tools; `read` is there when nothing else fits. The main agent reaches most BanyanCode tools through Code Mode's `execute` tool, so their definitions stay out of its prompt.

<details>
<summary><b>Expand full tool reference</b></summary>

<br>

**Code Intelligence** — the code graph, queried instead of read

| Tool | Purpose |
|---|---|
| `codegraph` | Report code graph index status, or build / rebuild the index for the workspace |
| `code_find` | Locate a symbol's definition, callers, dependents, impact, or file |
| `repo` | One repository tool: query, explain, trace, impact, tests, symbols, relationships, ownership and slices |
| `change_check` | Preflight before an edit (callers, tests, docs, configs, risk) or blast radius after it |
| `safe_rename` | Generate every call-site edit for a symbol rename, plus the tests to run |

**File & Code**

| Tool | Purpose |
|---|---|
| `read` | Read a file or directory, with line numbers and offset/limit. Word, PowerPoint and Excel files come back as text, and so do PDFs when the model cannot view them |
| `write` | Write or overwrite a file |
| `edit` | Exact string replacement (`oldString` → `newString`) |
| `glob` | Fast file pattern matching (e.g. `**/*.ts`) |
| `grep` | Regex content search across files |

**Execution & Testing**

| Tool | Purpose |
|---|---|
| `shell` | Run shell commands — git, npm, build, etc. |
| `banyan_test` | Run `bun test <path>` with parsed pass/fail/skip counts |
| `banyan_typecheck` / `banyan_lint` / `banyan_compile` | Run the project's type checker or linter, or check that a file still bundles |
| `debug` | Run a program once and see runtime values at chosen lines (Node, Bun, Python) |
| `look` | Screenshot a page the agent built and measure its layout |
| `system_status` / `systeminfo` | CPU, memory, GPU, VRAM, and platform info |

**Subagent Mesh**

| Tool | Purpose |
|---|---|
| `subagent` | Launch subagents, in the foreground or background — coder, explore, scout, researcher |
| `mesh_control` | Checkin, steer, kill, plan-for, or dispatch a reviewer subagent |
| `mesh_subscribe` | Live stream of peer subagent messages |
| `mesh_status` | Snapshot of which subagents are active, idle or disconnected |
| `subagent_message` | Send request/inform/answer/poll/steer/checkpoint/plan/kill to peers |
| `shared_memory` | Key-value store shared by the lead agent and its subagents within a session |
| `board` | Shared board of every coding agent in this git repo on this machine: who is active, which files each edits, short notes; plus teammates' recently pushed branches |

**Web & Research**

| Tool | Purpose |
|---|---|
| `websearch` | Web search through DuckDuckGo by default — no key, no quota |
| `webfetch` | Fetch a URL as markdown, text, or HTML |

**Planning & Goals**

| Tool | Purpose |
|---|---|
| `goal` | Set, track, review, complete, block, or cancel session goals |
| `todowrite` | Structured task list with priorities and status |
| `skill` | Load specialized skill instructions (e.g. `effect`, `customize-opencode`) |

**Tool Discovery**

| Tool | Purpose |
|---|---|
| `banyan_tool_search` | Discover warm/cold-tier tools by query |

</details>

---

## The Workflow

```text
┌─────────────────────────────────────────────────────────────┐
│  Prompt                                                     │
│    └─► Orchestrator                                         │
│         ├─► Scout       explores the repository             │
│         ├─► Explore     maps the architecture               │
│         ├─► Researcher  checks external knowledge            │
│         ├─► Coder       implements the change                │
│         ├─► Reviewer    inspects the diff                    │
│         └─► Code graph  verifies structure and impact        │
│                      └─► merged, reviewable result           │
└─────────────────────────────────────────────────────────────┘
```

Every loop is: **trigger → context → plan → execute → verify → repeat.**

---

## The Desktop App

A native app written in Rust, with no web view. It uses the same service, sessions and logins as the terminal, so you can switch between them at any time. **Preview, Windows x64 only for now.**

- **Grove:** the session as a tree, with an island for every subagent.
- **Code map:** every file as a block, what uses it, and what a change can break.
- **Agents and Follow:** stop or steer any agent, and watch what each one has in hand.
- **Plan and Review:** approve plans section by section, and keep, undo or comment on each change.
- **Time bar:** look at any earlier moment of a session.

Run `banyancode desktop`, or get `banyancode-setup-windows-x64.exe` from the [latest release](https://github.com/EkagraAgarwal/BanyanCode/releases/latest). The setup is not signed yet, so Windows may show a SmartScreen prompt. More in the [desktop app guide](./packages/native/README.md).

---

## The TUI

<p align="center">
  <img src="./assets/front.png" alt="BanyanCode Home screen: a banyan tree above the BANYANCODE wordmark, the prompt, and a list of recent sessions to resume" width="100%" />
</p>

<p align="center">
  <sub>The <b>Home</b> screen: type a prompt, or pick up one of your recent sessions.</sub>
</p>

Built on **Solid.js + OpenTUI** — fast, keyboard-driven, terminal-native. Four tabs, a sidebar full of live widgets, and a command palette that puts every action one keystroke away.

- **`CHAT`** — prompt, conversation, live tool calls, live synthesis
- **`AGENTS`** — visual hierarchy tree of the entire mesh with parent-child edges, status, token use, and magnitude bars
- **`SESSIONS`** — root and subagent sessions with rename, continue, delete
- **`CONFIG`** — subagent management and per-agent prompt editor

**Sidebar widgets**: active agents, performance (TTFT, tokens/sec), context, system status (CPU/RAM/GPU/VRAM with health bars), MCP connections, attached files.

---

## Installation

```bash
# macOS / Linux
curl -fsSL https://raw.githubusercontent.com/EkagraAgarwal/BanyanCode/main/install | bash

# Windows
irm https://raw.githubusercontent.com/EkagraAgarwal/BanyanCode/main/install.ps1 | iex

# Package managers
npm i -g banyancode@latest          # npm
bun add -g banyancode                # Bun (fastest)
pnpm add -g banyancode               # pnpm
yarn global add banyancode           # yarn
```

Runs on **Linux, macOS, and Windows** across **12 platform targets** (x64/arm64, glibc/musl, baseline variants). Run `banyancode` from any project directory — it opens in the current workspace and starts building an incremental code graph as you work.

---

## Commands

Type `/` in the TUI to browse every command. The core workflow:

| Command | Purpose |
|---|---|
| `/init` | Set up `AGENTS.md` for the workspace. |
| `/review` | Review uncommitted changes, commits, branches, or pull requests. |
| `/codegraph-build` | Build or refresh the Tree-sitter code graph. |
| `/repository-query` | Repository search through the graph; also `/repository-explain`, `-trace`, `-impact`, `-tests`, `-symbols`, `-relationships` and `-ownership`. |
| `/websearch-free` | Run the free DuckDuckGo researcher agent. |
| `/smart-search` | Turn smart code search on or off and pick its models. |
| `/max-subagents` | Set the mesh concurrency ceiling (1–20). |
| `/lsp` | Toggle built-in language servers. |
| `/yolo` | Toggle automatic permission approval. |

From a terminal, `banyancode desktop [folder]` opens the desktop app for a folder.
Use `--path` to print where the desktop app is.

---

## Configuration

BanyanCode is its **own product** — it uses `banyancode.json`, never `opencode.json`. Both products can install side by side and never read or write each other's files.

```json
{
  "banyancode_lsp": true,
  "banyancode_max_subagents": 10,
  "agent": {
    "coder": { "model": "minimax-coding-plan/MiniMax-M3" },
    "scout": { "model": "minimax-coding-plan/MiniMax-M3" },
    "researcher": { "model": "minimax-coding-plan/MiniMax-M3" }
  }
}
```

| Key | Default | Purpose |
|---|---:|---|
| `banyancode_lsp` | on, no downloads | Report errors after each edit from language servers already installed (on PATH or in the project). `true` also lets built-ins download missing servers; `false` turns it off. |
| `banyancode_max_subagents` | `5` | Cap concurrent subagents (1–20). |
| `banyancode_spending_limit` | (none) | Spending limit in US dollars for a whole session tree. Agents finish their current step, then wait until the limit is raised, removed for the session, or the agents are stopped. The total can end a little above the limit. |
| `banyancode_yolo_mode` | `false` | Auto-approve all permissions (including dangerous). |
| `banyancode_disable_websearch` | `false` | Turn off the free DuckDuckGo web search. |
| `banyancode_plans` | `true` | Let agents write an HTML plan with a linked to-do list, shown on the desktop app's Plan tab and saved as a page for the browser. |
| `banyancode_board` | `true` | Share presence, file claims and notes with other coding agents in this git repo on this machine. |
| `banyancode_team` | `true` | Show teammates' recently pushed branches and warn on edits to files they also change. Runs `git fetch` of the existing remote at most every 5 minutes, into private refs that leave your `origin/*` branches alone. |
| `banyancode_notify` | off | Message your phone when a long run ends or a question waits. See below. |
| `banyancode_codegraph_watch_enabled` | `true` | Update the code graph as files change. |
| `banyancode_smart_search` | off | Improve plain-language code search with online models. See below. |
| `banyancode_fallback_models` | off | Models to continue with when a model hits its usage limit. See below. |

### Fallback models

A usage limit normally ends the session, which is worst for a long task or a subagent nobody is watching. List the models to continue with, best first:

```json
{
  "banyancode_fallback_models": ["opencode/deepseek-v4.1-flash-free", "local/my-model"]
}
```

When the current model reaches a usage limit or runs out of balance, the session switches to the first model in the list that is available and has not failed recently, and repeats the failed step there. A rate limit or an outage counts after four failed attempts in a row, or when the provider asks to wait longer than a minute. The switch and its reason are shown in the session. It stays on that model until you change it with `/models`; new sessions start with your usual model.

It is off until you list models, because another model can cost money and is sent your code. `provider/model#variant` picks a variant.

### Smart code search

Plain-language searches such as "where are sessions resumed after a restart" are ranked on your machine. Smart search can improve that ranking with two online models:

- A **decision model** puts the best matches first. It is sent the search text, file paths and symbol names.
- An **embedding model** finds code by meaning. It is sent the source of indexed functions, classes and types, up to 1,000 characters each. Test files are skipped. Vectors are stored in the project database, and only new or changed code is sent again.

It is off by default. In our tests it ranked files better, but agents did not finish tasks measurably better with it. Turn it on with `/smart-search`, or in `banyancode.json`. With an OpenCode Go plan its calls count toward that plan:

```json
{
  "banyancode_smart_search": {
    "enabled": true,
    "decision_model": "opencode-go/gemini-decision-2",
    "embedding_model": "opencode-go/qwen3-embedding-8b"
  }
}
```

Add `"read_sections": true` to use the decision model for large files too. When an agent opens a code file longer than 800 lines, it gets the file's outline plus the parts it most likely needs. The model is sent the task, the agent's last message and the file's symbol names, but not the source.

Set either model to `false` to use only the other one. When a model does not answer, search uses the local ranking.

### Messages to your phone

Set `banyancode_notify` in your global `banyancode.json` (`~/.config/banyancode/`) to hear about long runs when you are away from the computer:

```json
{
  "banyancode_notify": { "url": "https://ntfy.sh/<a name nobody can guess>", "min_seconds": 120 }
}
```

You get a message when a run of at least `min_seconds` finishes, fails or stops, and when a permission request or question has waited 30 seconds for an answer. Runs you stop yourself, subagents, and tasks another agent delegated stay quiet. Run `banyancode notify` to send a test message.

| Service | Address |
|---|---|
| [ntfy](https://ntfy.sh) app, no account needed | `https://ntfy.sh/<topic>` |
| Telegram | `https://api.telegram.org/bot<token>/sendMessage?chat_id=<id>` |
| Discord or Slack | The webhook address of the channel |
| Anything else | A web address that accepts a POST with `title`, `body` and `text` as JSON |

A message has the session title, the project folder's name, and the duration or error. It goes only to the address you set. A project's own config cannot set it, so a cloned repository cannot send your session titles anywhere.

---

## Data & Privacy

Project data stays on your machine, in one SQLite database per project under BanyanCode's data directory (run `banyancode codegraph path` to print it):

```text
~/.local/share/banyancode/projects/
└── banyancode-<hash>.db   # code graph, search index, subagent messages and plans, verification runs, tool usage
```

To keep paths out of the code graph, list them in `.banyancode/ignore` in the project. Global BanyanCode data lives under `~/.config/banyancode/` and `~/.local/share/banyancode/`. BanyanCode **never reads or writes OpenCode configuration or data.**

The agent board lives in the repository's git directory (`.git/banyancode-board/`), so every worktree and every process on this machine sees it. It is never sent anywhere.

**Teammates on other machines.** For a team where each person works on their own branch of one GitHub (or any git) remote, BanyanCode reads what the others already pushed: every remote branch with commits in the last 3 days, its last author and age, and the files it changes against the main branch. `banyancode team` prints that list and marks the files you change too (committed, uncommitted or new). For those branches it also says which files would conflict if you merged them right now, which git works out in memory without touching your checkout (Git 2.38 or newer). It needs no server, so anyone can run it, and so can Claude Code or Codex. Through `banyancode mcp serve` the same view is the `banyan_team` tool, and `banyan_claim` warns about such files. In BanyanCode, an edit to a file a teammate's branch also changes gets a one-time warning (never a block), and the AGENTS view lists the branches. There is no server or account and nothing is uploaded: the only network use is `git fetch` of your existing remote, at most every 5 minutes, without tags. It writes to `refs/banyancode/<remote>/`, never to your `origin/*` branches, so `git push --force-with-lease` keeps protecting commits you have not fetched. Branches where every commit is yours (by git email) and branches already merged, squash merges included, are left out. Turn it off with `"banyancode_team": false`. Limits: it sees only pushed commits, a single-branch or shallow clone sees no other branches, and notes on the board stay on one machine.

**Telemetry.** Release builds send an anonymous ping on first run and a weekly heartbeat. It carries a random install ID, the version and channel, OS, CPU architecture, install method and whether it runs in CI; no prompts, code, paths, project names or models. Turn it off with `banyancode telemetry off` (writes `"banyancode_telemetry": "off"` to your global `banyancode.json`), or set `BANYANCODE_TELEMETRY=off` or `DO_NOT_TRACK=1`. `banyancode telemetry status` shows the current setting. Agent-efficiency events (`banyancode telemetry agent-report`) are stored locally and never sent.

---

## Development

BanyanCode uses Bun and a Turborepo monorepo. **Tests must be run from a package directory, never the repo root.**

```bash
bun install
bun run lint
bun typecheck

# run package tests (never from root)
cd packages/core && bun test
cd packages/banyancode && bun test
cd packages/tui && bun test
```

See [`ARCHITECTURE.md`](./ARCHITECTURE.md) for the full service topology, package layout, and runtime composition.

---

## Built On

- [OpenCode](https://github.com/anomalyco/opencode) — the TUI / CLI runtime BanyanCode is built on
- [Effect](https://effect.website) — type-safe service architecture (`@opencode/core`)
- [Tree-Sitter](https://tree-sitter.github.io) — incremental code parsing
- [DuckDuckGo HTML](https://duckduckgo.com/html/) — free web search
- [SQLite](https://sqlite.org) — embedded project database

## License

[MIT](./LICENSE)
