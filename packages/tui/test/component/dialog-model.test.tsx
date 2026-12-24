import { expect, test } from "bun:test"
import { CliRenderEvents, InputRenderable } from "@opentui/core"
import { once } from "node:events"
import { DialogModel } from "../../src/component/dialog-model"
import { model, renderLocal } from "../fixture/local"

test("picking a model with variants closes the picker and keeps the default variant", async () => {
  await using setup = await renderLocal({ models: [model("first"), model("second", ["low", "high"])] })
  setup.dialog.replace(() => <DialogModel />)
  await setup.waitForFrame((frame) => frame.includes("Select model") && frame.includes("second"))
  // The dialog paints before its deferred filter focus is ready for typing.
  if (!(setup.renderer.currentFocusedRenderable instanceof InputRenderable))
    await once(setup.renderer, CliRenderEvents.FOCUSED_RENDERABLE)
  await setup.mockInput.typeText("second")
  await setup.renderOnce()
  setup.mockInput.pressEnter()
  await setup.waitFor(() => setup.dialog.stack.length === 0)
  await setup.renderOnce()
  expect(setup.captureCharFrame()).not.toContain("Select variant")
  expect(setup.local.model.current()).toMatchObject({ providerID: "provider", modelID: "second" })
  expect(setup.local.model.variant.current()).toBeUndefined()
})
