import { createMemo, For } from "solid-js"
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
  { command: "tabs.next", label: "Next view: chat, sessions, agents, config" },
  { command: "input.newline", label: "New line in the prompt" },
  { command: "prompt.history.search", label: "Search earlier prompts" },
  { command: "session.interrupt", label: "Stop the agent" },
]

export function DialogHelp() {
  const dialog = useDialog()
  const theme = useTheme().surface("dialog")
  const shortcuts = Keymap.useShortcuts()
  const rows = createMemo(() =>
    ESSENTIALS.flatMap((row) => {
      const key = shortcuts.get(row.command)
      return key ? [{ key, label: row.label }] : []
    }),
  )
  const keyWidth = createMemo(() => Math.max(0, ...rows().map((row) => row.key.length)) + 2)

  Keymap.createLayer(() => ({
    mode: "modal",
    commands: [
      { bind: "return", title: "Close help", group: "Dialog", run: () => dialog.clear() },
      { bind: "escape", title: "Close help", group: "Dialog", run: () => dialog.clear() },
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
      <box gap={1}>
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
          <span style={{ fg: theme.text.base }}>@</span> for files,{" "}
          <span style={{ fg: theme.text.base }}>!</span> for shell.
        </text>
      </box>
    </DialogLayout>
  )
}
