import { expect, test } from "bun:test"
import { EventEmitter } from "node:events"
import { createTuiAttention } from "../src/attention"
import { Config } from "../src/config"

function setup(input: Config.Info = {}) {
  const sent: { message: string; title?: string }[] = []
  const renderer = Object.assign(new EventEmitter(), {
    isDestroyed: false,
    triggerNotification(message: string, title?: string) {
      sent.push({ message, title })
      return true
    },
  })
  const attention = createTuiAttention({
    renderer,
    config: Config.resolve(input, { terminalSuspend: true }),
  })
  return { attention, renderer, sent }
}

test("sends a terminal notification by default once the terminal loses focus", async () => {
  const harness = setup()

  const unknown = await harness.attention.notify({ message: "Finished — Demo", notification: { when: "blurred" } })
  harness.renderer.emit("blur")
  const blurred = await harness.attention.notify({ message: "Finished — Demo", notification: { when: "blurred" } })

  expect(unknown.skipped).toBe("focus_unknown")
  expect(blurred.notification).toBe(true)
  expect(harness.sent).toEqual([{ message: "Finished — Demo", title: "BanyanCode" }])
})

test("sends a long run's notification without focus reports, unless notifications are off", async () => {
  const on = setup()
  const off = setup({ attention: { notifications: false } })

  await on.attention.notify({ message: "Finished — Demo", notification: { when: "always" } })
  const skipped = await off.attention.notify({ message: "Finished — Demo", notification: { when: "always" } })

  expect(on.sent).toEqual([{ message: "Finished — Demo", title: "BanyanCode" }])
  expect(skipped.skipped).toBe("attention_disabled")
  expect(off.sent).toEqual([])
})
