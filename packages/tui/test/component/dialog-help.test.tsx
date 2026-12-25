/** @jsxImportSource @opentui/solid */
import { testRender } from "@opentui/solid"
import { expect, test } from "bun:test"
import { onMount, type JSX } from "solid-js"
import { ConfigProvider } from "../../src/config"
import { Keymap } from "../../src/context/keymap"
import { ThemeProvider } from "../../src/context/theme"
import { DialogProvider, useDialog } from "../../src/ui/dialog"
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

// The view keys come from the BanyanCode plugin, which turns them off on the home screen.
function ViewCommands(props: { inSession: () => boolean }) {
  Keymap.createLayer(() => ({
    mode: "global",
    commands: [
      { id: "tabs.next", title: "Next tab", bind: "ctrl+]", enabled: props.inSession, run: () => {} },
      { id: "tabs.previous", title: "Previous tab", bind: "ctrl+\\", enabled: props.inSession, run: () => {} },
    ],
  }))
  return null
}

// Opens help the way the app does, inside the dialog frame, so the terminal height applies.
function OpenHelp() {
  const dialog = useDialog()
  onMount(() => dialog.replace(() => <DialogHelp />))
  return null
}

async function renderHelp(
  temporary: { path: string },
  size: { width: number; height: number },
  body: () => JSX.Element,
) {
  return testRender(
    () => (
      <TestTuiContexts directory={temporary.path} paths={{ state: temporary.path }}>
        <ConfigProvider config={createTuiResolvedConfig({})}>
          <ThemeProvider mode="dark" source={emptyThemeSource}>
            <Keymap.Provider>
              <ToastProvider>
                <DialogProvider>{body()}</DialogProvider>
              </ToastProvider>
            </Keymap.Provider>
          </ThemeProvider>
        </ConfigProvider>
      </TestTuiContexts>
    ),
    { ...size, kittyKeyboard: true },
  )
}

for (const inSession of [true, false]) {
  test(`help lists ${inSession ? "both view keys in a session" : "no view keys on the home screen"}`, async () => {
    await using temporary = await tmpdir()
    const app = await renderHelp(temporary, { width: 80, height: 24 }, () => (
      <>
        <Commands />
        <ViewCommands inSession={() => inSession} />
        <OpenHelp />
      </>
    ))

    try {
      app.renderer.start()
      await app.waitForFrame((frame) => frame.includes("Switch model"))
      const frame = app.captureCharFrame()
      if (inSession) {
        expect(frame).toMatch(/ctrl\+\]\s+Next view/)
        expect(frame).toMatch(/ctrl\+\\\s+Previous view/)
        return
      }
      expect(frame).not.toContain("view")
    } finally {
      app.renderer.destroy()
    }
  })
}

// Every essential registered, as in a session.
function AllCommands() {
  Keymap.createLayer(() => ({
    commands: [
      "command.palette.show",
      "model.list",
      "agent.mode.toggle",
      "agent.cycle",
      "session.new",
      "session.list",
      "input.newline",
      "prompt.history.search",
      "session.interrupt",
    ].map((id) => ({ id, title: id, run: () => {} })),
  }))
  return null
}

test("help scrolls in a 60x20 terminal and keeps its footer on screen", async () => {
  await using temporary = await tmpdir()
  const app = await renderHelp(temporary, { width: 60, height: 20 }, () => (
    <>
      <AllCommands />
      <ViewCommands inSession={() => true} />
      <OpenHelp />
    </>
  ))

  try {
    app.renderer.start()
    await app.waitForFrame((frame) => frame.includes("All commands"))
    const first = app.captureCharFrame()
    expect(first).toMatch(/^\s+ok\s*$/m)
    expect(first).not.toContain("Type / for commands")
    Array.from({ length: 6 }).forEach(() => app.mockInput.pressArrow("down"))
    await app.waitForFrame((frame) => frame.includes("Type / for commands"))
    const last = app.captureCharFrame()
    expect(last).toMatch(/^\s+ok\s*$/m)
    expect(last).toContain("Stop the agent")
    expect(last).not.toContain("All commands")
  } finally {
    app.renderer.destroy()
  }
})

test("help lists the stop key while the agent is idle", async () => {
  await using temporary = await tmpdir()
  const app = await renderHelp(temporary, { width: 80, height: 24 }, () => (
    <>
      <Commands />
      <IdleInterrupt />
      <OpenHelp />
    </>
  ))

  try {
    app.renderer.start()
    await app.waitForFrame((frame) => frame.includes("Switch model"))
    expect(app.captureCharFrame()).toMatch(/escape\s+Stop the agent/)
  } finally {
    app.renderer.destroy()
  }
})

// The prompt turns session.interrupt on only while the agent runs.
function IdleInterrupt() {
  Keymap.createLayer(() => ({
    commands: [{ id: "session.interrupt", title: "Interrupt", enabled: () => false, run: () => {} }],
  }))
  return null
}
