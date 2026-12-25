import type { ScrollBoxRenderable } from "@opentui/core"
import { useTerminalDimensions } from "../util/renderer"
import { createMemo, For } from "solid-js"
import { useNewDesigns } from "../config"
import { Keymap } from "../context/keymap"
import { useTheme } from "../context/theme"
import { DialogHeader, DialogLayout, useDialog } from "./dialog"

// The keys a first-time user needs. Each row shows the binding the keymap really has, so a
// rebound or unbound command reads correctly; a command with no binding is left out.
const ESSENTIALS = [
  { command: "command.palette.show", label: "All commands" },
  { command: "model.list", label: "Switch model" },
  { command: "agent.mode.toggle", label: "Build or plan mode" },
  { command: "agent.cycle", label: "Next agent" },
  { command: "session.new", label: "New session" },
  { command: "session.list", label: "Sessions" },
  { command: "tabs.next", label: "Next view" },
  { command: "tabs.previous", label: "Previous view" },
  { command: "input.newline", label: "New line in the prompt" },
  { command: "prompt.history.search", label: "Search earlier prompts" },
  // Off while the agent is idle, which is when people read help, so it is listed regardless.
  { command: "session.interrupt", label: "Stop the agent", always: true },
]

export function DialogHelp() {
  const dialog = useDialog()
  const theme = useTheme().surface("dialog")
  const shortcuts = Keymap.useShortcuts()
  // Registered, because this dialog's own modal layer puts the app's commands out of reach.
  const commands = Keymap.useCommands("registered")
  const rows = createMemo(() => {
    // A command that is off here, like the view keys on the home screen, would only mislead.
    const enabled = new Set(
      commands().flatMap((command) =>
        (typeof command.enabled === "function" ? command.enabled() : (command.enabled ?? true)) ? [command.id] : [],
      ),
    )
    return ESSENTIALS.flatMap((row) => {
      const key = shortcuts.get(row.command)
      return key && (row.always || enabled.has(row.command)) ? [{ key, label: row.label }] : []
    })
  })
  const keyWidth = createMemo(() => Math.max(0, ...rows().map((row) => row.key.length)) + 2)
  const dimensions = useTerminalDimensions()
  const newDesigns = useNewDesigns()
  // The dialog starts a quarter of the way down and spends 6 rows (7 with the new designs' footer band) on
  // padding, title and footer. In a shorter terminal the list scrolls instead of running off the screen.
  const maxHeight = () => Math.max(3, dimensions().height - Math.ceil(dimensions().height / 4) - (newDesigns() ? 7 : 6))
  let scroll: ScrollBoxRenderable | undefined

  Keymap.createLayer(() => ({
    mode: "modal",
    commands: [
      { bind: "return", title: "Close help", group: "Dialog", run: () => dialog.clear() },
      { bind: "escape", title: "Close help", group: "Dialog", run: () => dialog.clear() },
      { bind: "up", title: "Scroll help", group: "Dialog", run: () => scroll?.scrollBy(-1) },
      { bind: "down", title: "Scroll help", group: "Dialog", run: () => scroll?.scrollBy(1) },
    ],
  }))

  return (
    <DialogLayout
      header={<DialogHeader title="Help" closeLabel="esc/enter" />}
      footer={{ actions: { primary: [{ title: "ok", key: "enter", onTrigger: () => dialog.clear() }] } }}
      legacyFooter={
        <box flexDirection="row" justifyContent="flex-end">
          <box
            paddingLeft={3}
            paddingRight={3}
            backgroundColor={theme.background.action.primary.focused}
            onMouseUp={() => dialog.clear()}
          >
            <text fg={theme.text.action.primary.focused}>ok</text>
          </box>
        </box>
      }
    >
      <scrollbox
        ref={(element: ScrollBoxRenderable) => (scroll = element)}
        maxHeight={maxHeight()}
        contentOptions={{ gap: 1 }}
        horizontalScrollbarOptions={{ visible: false }}
        verticalScrollbarOptions={{
          trackOptions: { backgroundColor: theme.background.base, foregroundColor: theme.scrollbar.base },
        }}
      >
        <box>
          <For each={rows()}>
            {(row) => (
              <box flexDirection="row">
                <text fg={theme.text.base} width={keyWidth()} flexShrink={0} wrapMode="none">
                  {row.key}
                </text>
                <text fg={theme.text.muted}>{row.label}</text>
              </box>
            )}
          </For>
        </box>
        <text fg={theme.text.muted}>
          Type <span style={{ fg: theme.text.base }}>/</span> for commands,{" "}
          <span style={{ fg: theme.text.base }}>@</span> for files, <span style={{ fg: theme.text.base }}>!</span> for
          shell.
        </text>
      </scrollbox>
    </DialogLayout>
  )
}
