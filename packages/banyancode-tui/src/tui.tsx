import type { ExperimentalSessionImportInput } from "@opencode/client"
import { Plugin } from "@opencode/plugin/tui"
import { Goal } from "@opencode/schema/goal"
import { createEffect, createRoot, on, Show } from "solid-js"
import { homedir } from "os"
import { PANEL, PANEL_NAMES, PLUGIN_ID, RAIL } from "./constants"
import { normalizeImportPath } from "./data/import-path"
import { createLive, type Live } from "./data/live"
import { createDismissedBranches } from "./data/dismissed"
import { directChildren, type MeshChild } from "./data/mesh"
import { createTicker } from "./motion"
import { TrunkPills, TrunkRail } from "./components/trunk/trunk"
import { encodeSessionImport, parseTranscript, transcriptToImport } from "./data/transcript"
import { CodegraphProgress } from "./components/status/codegraph-progress"
import { StatusPills } from "./components/status/pills"
import { SessionFooter, SessionHeader } from "./components/status/session-chrome"
import { AgentDetails } from "./components/inspector/agent-details"
import { TodoPanel } from "./components/inspector/todo"
import { AttentionStrip } from "./components/status/attention"
import { AgentsPanel } from "./components/sidebar/agents"
import { ContextBreakdownPanel } from "./components/sidebar/context-breakdown"
import { ContextDialog } from "./components/dialogs/context"
import { ModifiedFilesPanel } from "./components/sidebar/files"
import { PerformancePanel } from "./components/sidebar/performance"
import { ProviderUsagePanel } from "./components/sidebar/provider-usage"
import { SystemPanel } from "./components/sidebar/system-status"
import { ToolUsagePanel } from "./components/sidebar/tool-usage"
import { InspectorPage, InspectorPanel } from "./components/panels/inspector"
import { closeView, cycleView, openView } from "./components/panels/nav"
import { HomeStrip } from "./components/home/home-strip"
import { HomeStatus } from "./components/home/home-status"
import { Resume } from "./components/home/resume"
import { createGrowth } from "./components/home/growth"
import { BanyanHero } from "./components/home/hero"
import {
  applyVariantCommand,
  openAgentControl,
  openAgentModel,
  openMaxSubagents,
  openSmartSearch,
} from "./components/dialogs/actions"

/**
 * BanyanCode TUI plugin.
 *
 * v1 mounted every surface through `feature-plugins/builtins.ts`; v2 mounts
 * plugins through `Plugin.define` and the slot tree. This is the single entry
 * point: slot claims, router pages, and palette commands all live here so a
 * host registration is one import in `packages/tui/src/plugin/builtins.ts`.
 */
export default Plugin.define({
  id: PLUGIN_ID,
  setup(context) {
    const live = createLive(context)
    // One growth for the process: returning to home shows the finished tree.
    const growth = createGrowth({ animations: () => context.ui.animations() })
    // One 12 fps clock for every animated session surface, shared by the chrome
    // today and by Trunk and Grove next. It holds no timer while nothing moves.
    const ticker = createTicker({ animations: () => context.ui.animations() })
    // Dismissed failures are one in-memory set per root session, shared by the
    // rail, the narrow status row and the palette command.
    const dismissed = createDismissedBranches()
    // Settings BanyanCode ignores are told once per file and key. This is the one
    // config read at setup; the live location watch rereads it after /cd.
    const stopConfigNotices = createRoot((stop) => {
      const told = new Set<string>()
      createEffect(
        on(live.core.status, (status) => {
          if (status === undefined) return
          const home = homedir()
          const lines = [
            ...status.errors.map((entry) => ({
              id: `${entry.file}\0${entry.message}`,
              file: entry.file,
              text: entry.message,
              model: false,
            })),
            ...(status.notices ?? []).map((notice) => ({
              id: `${notice.file}\0${notice.key}`,
              file: notice.file,
              text: `"${notice.key}" ${notice.message}`,
              model: notice.kind === "model",
            })),
          ].filter((line) => !told.has(line.id))
          if (lines.length === 0) return
          for (const line of lines) told.add(line.id)
          // Each file is named once, above its settings.
          const shown = lines
            .slice(0, 3)
            .flatMap((line, index, all) => [
              ...(all[index - 1]?.file === line.file
                ? []
                : [`${line.file.startsWith(home) ? `~${line.file.slice(home.length)}` : line.file}:`]),
              `• ${line.text}`,
            ])
          context.ui.toast.show({
            title: noticeTitle(lines.filter((line) => line.model).length, lines.length),
            message: [
              ...shown,
              ...(lines.length > 3 ? [`and ${lines.length - 3} more (banyancode debug config)`] : []),
            ].join("\n"),
            variant: "warning",
            duration: 12000,
          })
        }),
      )
      return stop
    })
    void live.core.refresh()

    // --- sidebar (v1 order) --------------------------------------------------
    context.ui.slot({
      append: "sidebar.content",
      render: (input) => <AgentsPanel context={context} sessionID={input.sessionID} mesh={live.mesh} />,
    })
    context.ui.slot({
      append: "sidebar.content",
      render: (input) => <ContextBreakdownPanel context={context} sessionID={input.sessionID} />,
    })
    context.ui.slot({
      append: "sidebar.content",
      render: (input) => <PerformancePanel context={context} sessionID={input.sessionID} />,
    })
    context.ui.slot({
      append: "sidebar.content",
      render: () => <SystemPanel context={context} system={live.system} />,
    })
    context.ui.slot({
      append: "sidebar.content",
      render: (input) => <ProviderUsagePanel context={context} sessionID={input.sessionID} usage={live.usage} />,
    })
    context.ui.slot({
      append: "sidebar.content",
      render: (input) => (
        <ToolUsagePanel
          context={context}
          sessionID={input.sessionID}
          usage={live.usage}
          codegraph={live.codegraph}
        />
      ),
    })
    context.ui.slot({
      append: "sidebar.content",
      render: (input) => <ModifiedFilesPanel context={context} sessionID={input.sessionID} />,
    })

    // --- v1 session chrome ---------------------------------------------------
    context.ui.slot({
      append: "session.header",
      render: (input) => (
        <SessionHeader
          context={context}
          sessionID={input.sessionID}
          codegraph={live.codegraph}
          mesh={live.mesh}
          system={live.system}
          ticker={ticker}
        />
      ),
    })
    context.ui.slot({
      append: "session.footer",
      render: (input) => (
        <SessionFooter context={context} sessionID={input.sessionID} mesh={live.mesh} system={live.system} />
      ),
    })
    // --- B · Trunk -----------------------------------------------------------
    // The trunk rail is the left side column's content in the Trunk chat
    // layout, so the host's resize, collapse and persisted width still apply.
    context.ui.slot({
      replace: "session.rail",
      render: (input) => (
        <TrunkRail
          context={context}
          sessionID={input.sessionID}
          mesh={live.mesh}
          ticker={ticker}
          width={input.width}
          dismissed={dismissed}
          usage={live.usage}
        />
      ),
    })
    // Below the rail's threshold the host folds the same status onto the composer.
    context.ui.slot({
      replace: "session.composer.pills",
      render: (input) => (
        <TrunkPills context={context} sessionID={input.sessionID} mesh={live.mesh} ticker={ticker} dismissed={dismissed} />
      ),
    })
    context.ui.slot({
      append: "session.inspector",
      render: (input) => <AgentDetails context={context} sessionID={input.sessionID} live={live} />,
    })
    context.ui.slot({
      append: "session.inspector",
      render: (input) => <TodoPanel context={context} sessionID={input.sessionID} />,
    })

    // --- status surfaces ---------------------------------------------------
    // In a session the pills live in the header and footer above; the home screen has its own row.
    context.ui.slot({
      append: "home.footer.status",
      render: () => (
        <StatusPills context={context} codegraph={live.codegraph} mesh={live.mesh} system={live.system} />
      ),
    })
    // The home footer leads with the working directory and its branch.
    context.ui.slot({
      prepend: "home.footer.status",
      render: () => <HomeStatus context={context} />,
    })

    // --- home ----------------------------------------------------------------
    // The v2 home replaces the host splash: the banyan grows once per process.
    // Home's own rows pick the tier, so chrome the host draws above it is not spent on the tree.
    context.ui.slot({
      replace: "home.logo",
      render: (input) => <BanyanHero context={context} growth={growth} height={input.height} />,
    })

    // v1 attention strip. The host replaces the prompt (and with it the
    // prompt footer) while a permission or question is pending, so this slot
    // is the only surface that can carry the attention count at that moment.
    context.ui.slot({
      append: "session.composer.top",
      render: (input) => <AttentionStrip context={context} sessionID={input.sessionID} />,
    })

    // v1 home progress overlay, now without the tip row.
    context.ui.slot({
      append: "home.bottom",
      render: () => <HomeStrip context={context} codegraph={live.codegraph} />,
    })
    // The resume list, under the prompt. It measures against Home's own rows so it can never overlap the footer.
    context.ui.slot({
      append: "home.bottom",
      render: (input) => <Resume context={context} growth={growth} height={input.height} />,
    })

    // v1 floating codegraph overlay → v2 composer rail.
    context.ui.slot({
      append: "session.composer.top",
      render: (input) => <CodegraphProgress context={context} codegraph={live.codegraph} />,
    })

    // v1 inspector + tab views → one panel with a left rail.
    context.ui.slot({
      append: "session.panel",
      render: (panel) => (
        <Show when={PANEL_NAMES.has(panel.name)}>
          <InspectorPanel context={context} live={live} panel={panel} ticker={ticker} />
        </Show>
      ),
    })

    for (const item of RAIL) {
      context.ui.router.register({
        name: item.name,
        render: ({ data }) => <InspectorPage context={context} live={live} data={data} />,
      })
    }

    // --- commands ----------------------------------------------------------
    const notify = (message: string, variant: "info" | "success" | "warning" | "error" = "info") =>
      context.ui.toast.show({ message, variant })

    const report = (result: { ok: boolean; message?: string }, success: string) => {
      if (result.ok) notify(success, "success")
      else notify(result.message ?? "BanyanCode RPC is not available on this server", "warning")
    }

    // Parses the on/off/toggle argument these commands share. Undefined means it was not understood, and has been said so.
    const switchTo = (input: string | undefined, current: boolean, usage: string) => {
      const arg = (input ?? "").trim().toLowerCase()
      if (arg === "" || arg === "toggle") return !current
      if (arg === "on" || arg === "true") return true
      if (arg === "off" || arg === "false") return false
      notify(`Unknown argument "${arg}". Usage: ${usage}`, "warning")
      return undefined
    }

    // The rail's failed and killed branches for the active session, built from
    // the same helper the rail reads so "showing" means exactly what it draws.
    const failedBranches = (): { readonly rootID: string | undefined; readonly branches: readonly MeshChild[] } => {
      const route = context.ui.router.current()
      if (route.type !== "session") return { rootID: undefined, branches: [] }
      const rootID = context.data.session.root(route.sessionID)
      const root = live.mesh.root(rootID)
      if (root === undefined) return { rootID, branches: [] }
      return {
        rootID,
        branches: directChildren({ context, sessionID: rootID, root, killed: live.mesh.killed() }).filter(
          (child) => child.state === "failed",
        ),
      }
    }

    context.keymap.layer(() => ({
      mode: "global",
      commands: [
        {
          id: "banyancode.panel.close",
          title: "Close BanyanCode panel",
          bind: "escape",
          enabled: () => context.ui.panel.current() !== undefined || context.ui.router.current().type === "plugin",
          run() {
            closeView(context)
          },
        },
        // ctrl+] / ctrl+\ cycle CHAT → SESSIONS → AGENTS → CONFIG. v1's ctrl+[ is the escape byte in most terminals.
        {
          id: "tabs.next",
          title: "Next tab",
          description: "Next view",
          group: "Tabs",
          bind: "ctrl+]",
          palette: true,
          // The views belong to a session. On the home screen there's nothing to show them for.
          enabled: () => context.ui.router.current().type !== "home",
          async run() {
            cycleView(context, 1)
          },
        },
        {
          id: "tabs.previous",
          title: "Previous tab",
          description: "Previous view",
          group: "Tabs",
          bind: "ctrl+\\",
          palette: true,
          enabled: () => context.ui.router.current().type !== "home",
          async run() {
            cycleView(context, -1)
          },
        },
        {
          id: "codegraph.build",
          title: "Codegraph: build index",
          group: "Codegraph",
          palette: true,
          slash: { name: "codegraph-build", arguments: true, optionalArguments: true },
          async run(input) {
            const force = /(^|\s)--force(\s|$)/.test(input ?? "")
            report(await live.codegraph.start({ force }), "Codegraph build started")
          },
        },
        {
          id: "codegraph.cancel",
          title: "Codegraph: cancel build",
          group: "Codegraph",
          palette: true,
          slash: { name: "codegraph-cancel" },
          async run() {
            report(await live.codegraph.cancel(), "Codegraph build cancelled")
          },
        },
        {
          id: "codegraph.remove",
          title: "Codegraph: remove index",
          group: "Codegraph",
          palette: true,
          slash: { name: "codegraph-remove", arguments: true, optionalArguments: true },
          async run(input) {
            const dropFile = /(^|\s)--drop-file(\s|$)/.test(input ?? "")
            report(await live.codegraph.remove(dropFile), "Codegraph index removed")
          },
        },
        {
          id: "codegraph.force-kill",
          title: "Codegraph: force-kill a wedged build",
          group: "Codegraph",
          slash: { name: "codegraph-force-kill" },
          async run() {
            const result = await live.codegraph.forceKill()
            if (result.ok) notify(result.value.message, result.value.ok ? "success" : "warning")
            else notify(result.message, "warning")
          },
        },
        {
          id: "codegraph.open",
          title: "Codegraph: open graph explorer",
          group: "Codegraph",
          palette: true,
          run() {
            openView(context, PANEL.graph)
          },
        },
        {
          id: "codegraph.canvas",
          title: "Codegraph: open canvas",
          group: "Codegraph",
          palette: true,
          run() {
            openView(context, PANEL.canvas)
          },
        },
        {
          id: "banyancode.config",
          title: "BanyanCode: agent config",
          group: "BanyanCode",
          palette: true,
          run() {
            openView(context, PANEL.config)
          },
        },
        {
          // v1 id + slash: the control dialog with steer/kill, not the tab.
          id: "agent.tree",
          title: "Agent tree",
          description: "Steer or kill subagents",
          group: "BanyanCode",
          palette: true,
          slash: { name: "agent-tree" },
          async run() {
            await openAgentControl(context, live)
          },
        },
        {
          id: "agent.tree.panel",
          title: "Agent tree: full view",
          description: "Subagent tree panel",
          group: "BanyanCode",
          palette: true,
          run() {
            openView(context, PANEL.agents)
          },
        },
        {
          // Failed branches otherwise stay on the rail until the mesh drops the
          // agent. Dismissing hides the row only; the agent is untouched.
          id: "banyancode.dismiss-failed",
          title: "Dismiss failed branches",
          description: "Hide failed and killed rail branches without stopping their agents",
          group: "BanyanCode",
          palette: true,
          enabled: () => {
            const { rootID, branches } = failedBranches()
            return rootID !== undefined && branches.some((child) => !dismissed.isDismissed(rootID, child.sessionID))
          },
          run() {
            const { rootID, branches } = failedBranches()
            if (rootID === undefined) return
            dismissed.dismiss(rootID, branches.map((child) => child.sessionID))
          },
        },
        {
          id: "session.import",
          title: "Import session",
          description: "Import a session from a Markdown transcript file",
          group: "BanyanCode",
          slash: { name: "import", arguments: true },
          async run(input) {
            const raw = (input ?? "").trim()
            const path =
              raw === ""
                ? await context.ui.dialog.prompt({
                    title: "Path to transcript",
                    placeholder: "/path/to/session-xxxx.md",
                  })
                : raw
            if (path === undefined || path.trim() === "") {
              if (raw === "") notify("Usage: /import <path-to-transcript.md>", "warning")
              return
            }
            const directory = context.location?.directory
            if (directory === undefined) {
              notify("Import failed: no project is open", "error")
              return
            }
            try {
              const content = await Bun.file(normalizeImportPath(path, process.platform)).text()
              const parsed = parseTranscript(content)
              if (parsed.messages.length === 0) {
                notify("Import failed: transcript contained no user/assistant messages", "error")
                return
              }
              const data = transcriptToImport(parsed, { directory })
              const payload = encodeSessionImport(data)
              const imported = await context.client.experimental.session.import({
                ...payload,
                location: { directory },
              } as unknown as ExperimentalSessionImportInput)
              const count = data.messages.length
              notify(
                `Imported ${count} message${count === 1 ? "" : "s"} into "${imported.title ?? data.info.title}"`,
                "success",
              )
              context.ui.router.navigate({ type: "session", sessionID: imported.id })
            } catch (error) {
              notify(`Import failed: ${error instanceof Error ? error.message : String(error)}`, "error")
            }
          },
        },
        {
          id: "session.context",
          title: "Show what fills the context window",
          group: "Session",
          palette: true,
          slash: { name: "context" },
          run() {
            // On the home screen there is no session yet; the dialog says so instead of the prompt sending "/context".
            const route = context.ui.router.current()
            const sessionID = route.type === "session" ? route.sessionID : undefined
            context.ui.dialog.show(() => <ContextDialog context={context} sessionID={sessionID} />)
            context.ui.dialog.set({ size: "large" })
          },
        },
        {
          // v1 `agent.model` / `/agent-model`.
          id: "agent.model",
          title: "Pick model for orchestrator or subagent",
          group: "BanyanCode",
          palette: true,
          slash: { name: "agent-model" },
          async run() {
            await openAgentModel(context, live)
          },
        },
        {
          id: "search.smart",
          title: "Set up smart code search",
          group: "BanyanCode",
          palette: true,
          slash: { name: "smart-search" },
          async run() {
            await openSmartSearch(context, live)
          },
        },
        {
          // v1 `models.refresh`. v2 exposes no model-refresh RPC; re-syncing
          // the current location's host catalog is the available equivalent.
          id: "models.refresh",
          title: "Refresh models catalog",
          group: "BanyanCode",
          palette: true,
          slash: { name: "refresh-models" },
          async run() {
            const location = context.location
            if (!location) {
              notify("No location is ready yet", "warning")
              return
            }
            await context.data.location.model.sync(location)
            notify("Models catalog refreshed", "success")
          },
        },
        {
          // v1 `yolo.toggle`.
          id: "yolo.toggle",
          title: "Toggle YOLO mode",
          group: "BanyanCode",
          palette: true,
          slash: { name: "yolo", arguments: true, optionalArguments: true },
          async run(input) {
            if (live.system.yoloAvailability() === "unknown") await live.system.refreshYolo()
            const next = switchTo(input, live.system.yolo() === true, "/yolo <on|off|toggle>")
            if (next === undefined) return
            report(await live.system.setYolo(next), `YOLO mode ${next ? "enabled" : "disabled"}`)
          },
        },
        {
          // v1 `swarm.toggle`.
          id: "swarm.toggle",
          title: "Toggle swarm mode",
          group: "BanyanCode",
          palette: true,
          slash: { name: "swarm", arguments: true, optionalArguments: true },
          async run(input) {
            if (live.mesh.limits() === undefined) await live.mesh.refreshLimits()
            const next = switchTo(input, live.mesh.swarmMode() === true, "/swarm <on|off|toggle>")
            if (next === undefined) return
            report(await live.mesh.setLimits({ swarmMode: next }), `Swarm mode ${next ? "enabled" : "disabled"}`)
          },
        },
        {
          // v1 `subagents.max_subagents`.
          id: "subagents.max_subagents",
          title: "Set max concurrent subagents",
          group: "BanyanCode",
          palette: true,
          slash: { name: "max-subagents", arguments: true, optionalArguments: true },
          async run(input) {
            const text = (input ?? "").trim()
            if (text === "") {
              await openMaxSubagents(context, live)
              return
            }
            const value = Number(text)
            if (!Number.isInteger(value) || value < 1 || value > 20) {
              notify(`Max subagents must be a whole number from 1 to 20, got "${text}"`, "warning")
              return
            }
            report(await live.mesh.setLimits({ maxSubagents: value }), `Max subagents set to ${value}`)
          },
        },
        {
          id: "lsp.toggle",
          title: "Toggle LSP",
          group: "BanyanCode",
          palette: true,
          slash: { name: "lsp", arguments: true, optionalArguments: true },
          async run(input) {
            await live.system.refreshLsp()
            const next = switchTo(input, live.system.lsp()?.enabled === true, "/lsp <on|off|toggle>")
            if (next === undefined) return
            report(await live.core.update({ banyancode_lsp: next }), `LSP ${next ? "on" : "off"}`)
            await live.system.refreshLsp()
          },
        },
        {
          // Setting a goal is the server's /goal. Asking about one must not start a model turn.
          id: "goal.status",
          title: "Goal status",
          group: "BanyanCode",
          slash: {
            name: "goal",
            arguments: true,
            forwardToServer: (input) => !["", "status", "pause", "resume", "clear"].includes(input.trim().toLowerCase()),
          },
          run(input) {
            const text = (input ?? "").trim().toLowerCase()
            if (text === "") {
              notify("Usage: /goal <objective> | status | pause | resume | clear")
              return
            }
            const route = context.ui.router.current()
            if (route.type !== "session") {
              notify("No active goal")
              return
            }
            const sessionID = route.sessionID
            if (text === "status")
              return context.client
                .rpc(Goal.Definition)
                .get({ sessionID })
                .then(
                  (goal) => notify(goal ? `Goal (${goal.status}): ${goal.objective}` : "No active goal"),
                  () => notify("No active goal"),
                )
            const done = text === "pause" ? "Goal paused" : text === "resume" ? "Goal resumed" : "Goal cleared"
            return context.client.session.command({ sessionID, name: "goal", text }).then(
              () => notify(done, "success"),
              (error: unknown) => notify(error instanceof Error ? error.message : "Goal command failed", "warning"),
            )
          },
        },
        {
          // v1 `/thinking` (`/variant` and `/reasoning` are aliases).
          id: "thinking.set",
          title: "Set reasoning variant",
          group: "BanyanCode",
          slash: { name: "thinking", aliases: ["variant", "reasoning"], arguments: true },
          run(input) {
            applyVariantCommand(context, input ?? "")
          },
        },
        {
          id: "banyancode.sessions",
          title: "BanyanCode: sessions",
          group: "BanyanCode",
          palette: true,
          run() {
            openView(context, PANEL.sessions)
          },
        },
        {
          id: "banyancode.details",
          title: "BanyanCode: agent details",
          group: "BanyanCode",
          palette: true,
          run() {
            openView(context, PANEL.details)
          },
        },
        {
          id: "banyancode.todos",
          title: "BanyanCode: todo list",
          group: "BanyanCode",
          palette: true,
          run() {
            openView(context, PANEL.todos)
          },
        },
        {
          id: "banyancode.pending",
          title: "BanyanCode: pending actions",
          group: "BanyanCode",
          palette: true,
          run() {
            openView(context, PANEL.pending)
          },
        },
        {
          id: "banyancode.trace",
          title: "BanyanCode: intel trace",
          group: "BanyanCode",
          palette: true,
          run() {
            openView(context, PANEL.trace)
          },
        },
        {
          id: "banyancode.usage",
          title: "BanyanCode: provider usage",
          group: "BanyanCode",
          palette: true,
          run() {
            openView(context, PANEL.usage)
          },
        },
        {
          id: "banyancode.system",
          title: "BanyanCode: system status",
          group: "BanyanCode",
          palette: true,
          run() {
            openView(context, PANEL.system)
          },
        },
        {
          id: "usage.refresh",
          title: "Refresh provider usage",
          group: "BanyanCode",
          palette: true,
          async run() {
            await live.usage.refreshProviders(true)
            notify("Provider usage refreshed", "success")
          },
        },
      ],
    }))

    return () => {
      stopConfigNotices()
      growth.finish()
      ticker.dispose()
      live.dispose()
    }
  },
})

// An unavailable model is not ignored: another model runs in its place, which the message names.
function noticeTitle(models: number, total: number) {
  if (models === total) return models === 1 ? "Model not available" : "Models not available"
  if (models > 0) return "Config needs attention"
  return total === 1 ? "Config setting ignored" : "Config settings ignored"
}

export { createLive }
export type { Live }
