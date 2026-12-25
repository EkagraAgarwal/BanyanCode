import { useTerminalDimensions } from "../util/renderer"
import { createMemo, onMount } from "solid-js"
import { unwrap } from "solid-js/store"
import { DIALOG_LIST_INSET, dialogWidth, useDialog } from "../ui/dialog"
import { DialogSelect, dialogSelectContentWidth } from "../ui/dialog-select"
import { Locale } from "../util/locale"
import { useTheme } from "../context/theme"
import type { PromptInfo } from "../prompt/history"

// Takes the history from the composer: dialogs render above the prompt history provider.
export function DialogPromptHistory(props: { history: PromptInfo[]; onSelect: (entry: PromptInfo) => void }) {
  const dialog = useDialog()
  const theme = useTheme().surface("dialog")
  const dimensions = useTerminalDimensions()

  onMount(() => dialog.setSize("large"))

  // Newest first. A prompt sent or cleared again shows once, as its newest entry.
  const entries = createMemo(() => {
    const seen = new Set<string>()
    return props.history.toReversed().filter((entry) => {
      const key = `${entry.mode ?? "normal"}:${entry.text}`
      if (seen.has(key)) return false
      seen.add(key)
      return true
    })
  })

  const options = createMemo(() => {
    const width = dialogSelectContentWidth(Math.min(dialogWidth("large"), dimensions().width - 2))
    return entries().map((entry, index) => {
      const title = entry.text.replace(/\s+/g, " ").trim()
      const lines = entry.text.split("\n").length
      const files = entry.files?.length ?? 0
      const footer = [
        entry.mode === "shell" ? "shell" : undefined,
        lines > 1 ? `${lines} lines` : undefined,
        files > 0 ? `${files} ${files === 1 ? "file" : "files"}` : undefined,
      ]
        .filter(Boolean)
        .join(" · ")
      return {
        title,
        titleView: <>{Locale.truncateWidth(title, Math.max(1, width - (footer ? footer.length + 1 : 0)))}</>,
        value: index,
        footer: footer || undefined,
      }
    })
  })

  return (
    <DialogSelect
      title="Prompt history"
      placeholder="Search prompt history"
      options={options()}
      // Every word must appear, in any order. Fuzzy matching finds a scattered match in almost any long prompt.
      search={(query) => {
        const words = query.toLowerCase().split(/\s+/).filter(Boolean)
        return options().filter((option) => words.every((word) => option.title.toLowerCase().includes(word)))
      }}
      emptyView={
        <box paddingLeft={DIALOG_LIST_INSET} paddingRight={DIALOG_LIST_INSET}>
          <text fg={theme.text.muted}>No prompts yet. Prompts you send show up here.</text>
        </box>
      }
      noMatchView={
        <box paddingLeft={DIALOG_LIST_INSET} paddingRight={DIALOG_LIST_INSET}>
          <text fg={theme.text.muted}>No earlier prompt matches</text>
        </box>
      }
      onSelect={(option) => {
        const entry = entries()[option.value]
        dialog.clear()
        // A copy, so editing the restored prompt does not change the history entry.
        if (entry) props.onSelect(structuredClone(unwrap(entry)))
      }}
    />
  )
}
