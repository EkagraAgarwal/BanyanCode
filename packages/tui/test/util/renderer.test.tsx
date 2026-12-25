import { expect, test } from "bun:test"
import { testRender } from "@opentui/solid"
import { For } from "solid-js"
import { useTerminalDimensions } from "../../src/util/renderer"

test("components share one resize listener and follow the terminal size", async () => {
  function Size() {
    const dimensions = useTerminalDimensions()
    return (
      <text>
        {dimensions().width}x{dimensions().height}
      </text>
    )
  }

  const app = await testRender(
    () => (
      <box>
        <For each={Array.from({ length: 20 })}>{() => <Size />}</For>
      </box>
    ),
    { width: 40, height: 24 },
  )

  try {
    const before = app.renderer.listenerCount("resize")
    await app.renderOnce()
    expect(app.captureCharFrame()).toContain("40x24")
    expect(before).toBe(1)

    app.resize(60, 30)
    await app.renderOnce()
    expect(app.captureCharFrame()).toContain("60x30")
    expect(app.captureCharFrame()).not.toContain("40x24")
    expect(app.renderer.listenerCount("resize")).toBe(before)
  } finally {
    app.renderer.destroy()
  }
})
