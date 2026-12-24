/** @jsxImportSource @opentui/solid */
import { testRender } from "@opentui/solid"
import { expect, test } from "bun:test"
import { ConfigProvider } from "../../src/config"
import { Keymap } from "../../src/context/keymap"
import { ThemeProvider } from "../../src/context/theme"
import { DialogProvider } from "../../src/ui/dialog"
import { DialogHelp } from "../../src/ui/dialog-help"
import { ToastProvider } from "../../src/ui/toast"
import { emptyThemeSource, tmpdir } from "../fixture/fixture"
import { TestTuiContexts } from "../fixture/tui-environment"
import { createTuiResolvedConfig } from "../fixture/tui-runtime"

// Stands in for the app: registers a few of the commands the help lists, with their configured keys.
function Commands() {
  Keymap.createLayer(() => ({
    commands: [
      { id: "command.palette.show", title: "Commands", run: () => {} },
      { id: "model.list", title: "Switch model", run: () => {} },
      { id: "session.new", title: "New session", run: () => {} },
      { id: "input.newline", title: "New line", run: () => {} },
      { id: "prompt.history.search", title: "Search prompt history", run: () => {} },
    ],
  }))
  return null
}

for (const width of [60, 120]) {
  test(`help lists the registered essentials with their keys at ${width} columns`, async () => {
    await using temporary = await tmpdir()
    const app = await testRender(
      () => (
        <TestTuiContexts directory={temporary.path} paths={{ state: temporary.path }}>
          <ConfigProvider config={createTuiResolvedConfig({ keybinds: { "model.list": "f2" } })}>
            <ThemeProvider mode="dark" source={emptyThemeSource}>
              <Keymap.Provider>
                <ToastProvider>
                  <DialogProvider>
                    <Commands />
                    <DialogHelp />
                  </DialogProvider>
                </ToastProvider>
              </Keymap.Provider>
            </ThemeProvider>
          </ConfigProvider>
        </TestTuiContexts>
      ),
      { width, height: 24, kittyKeyboard: true },
    )

    try {
      app.renderer.start()
      await app.waitForFrame((frame) => frame.includes("Switch model") && frame.includes("Type / for commands"))
      const frame = app.captureCharFrame()
      expect(frame).toMatch(/ctrl\+p\s+All commands/)
      expect(frame).toMatch(/f2\s+Switch model/)
      expect(frame).toMatch(/ctrl\+x n\s+New session/)
      expect(frame).toMatch(/shift\+enter\s+New line in the prompt/)
      expect(frame).toMatch(/ctrl\+x h\s+Search earlier prompts/)
      // Not registered here, so there is no key to show.
      expect(frame).not.toContain("Next view")
      expect(frame).not.toContain("Stop the agent")
    } finally {
      app.renderer.destroy()
    }
  })
}
