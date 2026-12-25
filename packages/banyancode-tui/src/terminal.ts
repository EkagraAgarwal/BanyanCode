import type { CliRenderer } from "@opentui/core"
import { useRenderer } from "@opentui/solid"
import { createSignal, type Accessor } from "solid-js"

// OpenTUI's useTerminalDimensions adds one resize listener per call, and a wide session mounts enough
// components to pass the renderer's listener limit. Every caller shares one signal per renderer instead.
// Same hook as useTerminalDimensions in @opencode/tui (util/renderer.ts), which this package cannot import.
const terminalDimensions = new WeakMap<CliRenderer, Accessor<{ width: number; height: number }>>()

export function useTerminalDimensions() {
  const renderer = useRenderer()
  const existing = terminalDimensions.get(renderer)
  if (existing) return existing
  const [dimensions, setDimensions] = createSignal({ width: renderer.width, height: renderer.height })
  renderer.on("resize", (width: number, height: number) => setDimensions({ width, height }))
  terminalDimensions.set(renderer, dimensions)
  return dimensions
}
