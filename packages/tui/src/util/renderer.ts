import { RendererControlState, type CliRenderer } from "@opentui/core"
import { useRenderer } from "@opentui/solid"
import { createSignal, type Accessor } from "solid-js"

type TitleRenderer = Pick<CliRenderer, "isDestroyed" | "controlState" | "setTerminalTitle">

// OpenTUI rejects terminal control from suspend() until resume() completes, e.g. while $EDITOR runs.
export function setTerminalTitle(renderer: TitleRenderer, title: string) {
  if (renderer.isDestroyed || renderer.controlState === RendererControlState.EXPLICIT_SUSPENDED) return
  renderer.setTerminalTitle(title)
}

export function destroyRenderer(renderer: TitleRenderer & Pick<CliRenderer, "destroy">) {
  if (renderer.isDestroyed) return
  setTerminalTitle(renderer, "")
  renderer.destroy()
}

// OpenTUI's useTerminalDimensions adds one resize listener per call, and a wide session mounts enough
// components to pass the renderer's listener limit. Every caller shares one signal per renderer instead.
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
