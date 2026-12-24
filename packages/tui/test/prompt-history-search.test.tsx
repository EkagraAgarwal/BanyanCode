import { InputRenderable, TextareaRenderable } from "@opentui/core"
import { expect, test } from "bun:test"
import path from "node:path"
import { createAppFixture } from "./fixture/app"
import { tmpdir } from "./fixture/fixture"

const entry = (text: string, extra: object = {}) =>
  JSON.stringify({ text, files: [], agents: [], skills: [], pasted: [], ...extra }) + "\n"

async function openApp(history?: string) {
  const state = await tmpdir()
  if (history) await Bun.write(path.join(state.path, "prompt-history.jsonl"), history)
  const setup = await createAppFixture({ state: state.path, width: 80, height: 24 })
  await setup.ready
  await setup.waitFor(() => setup.renderer.currentFocusedEditor instanceof TextareaRenderable)
  const editor = setup.renderer.currentFocusedEditor!
  return {
    setup,
    editor,
    async open() {
      setup.mockInput.pressKey("x", { ctrl: true })
      setup.mockInput.pressKey("h")
      // The filter takes focus on a timer; keys typed before that go to the composer.
      await setup.waitForFrame(
        (frame) =>
          frame.includes("Prompt history") && setup.renderer.currentFocusedRenderable instanceof InputRenderable,
      )
    },
    async [Symbol.asyncDispose]() {
      await setup[Symbol.asyncDispose]()
      await state[Symbol.asyncDispose]()
    },
  }
}

test("lists earlier prompts newest first on one line each, and the filter narrows them", async () => {
  await using app = await openApp(
    entry("fix the login bug") +
      entry("write tests\nfor the parser") +
      entry("fix the login bug") +
      entry("rename the config loader"),
  )
  await app.open()
  await app.setup.waitForFrame((frame) => frame.includes("write tests for the parser"))
  const frame = app.setup.captureCharFrame()
  expect(frame.indexOf("rename the config loader")).toBeLessThan(frame.indexOf("write tests for the parser"))
  // Sent twice, listed once, at its newest place.
  expect(frame.split("fix the login bug").length).toBe(2)
  expect(frame.indexOf("fix the login bug")).toBeLessThan(frame.indexOf("write tests for the parser"))
  expect(frame).toContain("2 lines")

  await app.setup.mockInput.typeText("parser tests")
  await app.setup.waitForFrame((frame) => !frame.includes("fix the login bug"))
  expect(app.setup.captureCharFrame()).toContain("write tests for the parser")
  expect(app.setup.captureCharFrame()).not.toContain("rename the config loader")

  app.setup.mockInput.pressEnter()
  await app.setup.waitFor(() => app.editor.plainText === "write tests\nfor the parser")
  // Restored into the composer, not sent: the dialog is gone and the text stays.
  await app.setup.waitForFrame((frame) => !frame.includes("Prompt history"))
  expect(app.editor.plainText).toBe("write tests\nfor the parser")
})

test("a long prompt is clipped with an ellipsis and a filter with no match says so", async () => {
  const long = "explain " + "the whole request pipeline ".repeat(10) + "END"
  await using app = await openApp(entry(long))
  await app.open()
  await app.setup.waitForFrame((frame) => frame.includes("explain the whole"))
  const line = app.setup
    .captureCharFrame()
    .split("\n")
    .find((row) => row.includes("explain the whole"))!
  expect(line).toContain("…")
  expect(line).not.toContain("END")

  await app.setup.mockInput.typeText("zzz")
  await app.setup.waitForFrame((frame) => frame.includes("No earlier prompt matches"))
})

test("escape closes the search and leaves the composer as it was", async () => {
  await using app = await openApp(entry("an older prompt"))
  await app.setup.mockInput.typeText("my draft")
  await app.setup.waitFor(() => app.editor.plainText === "my draft")
  await app.open()
  await app.setup.waitForFrame((frame) => frame.includes("an older prompt"))
  await app.setup.mockInput.typeText("older")
  app.setup.mockInput.pressEscape()
  await app.setup.waitForFrame((frame) => !frame.includes("Prompt history"))
  expect(app.editor.plainText).toBe("my draft")
})

test("an empty history shows an empty state", async () => {
  await using app = await openApp()
  await app.open()
  await app.setup.waitForFrame((frame) => frame.includes("No prompts yet"))
})
