import { expect, test } from "bun:test"
import { App } from "@opencode/core/app"

test("formats app metadata as a user agent", () => {
  expect(App.useragent(App.make({ name: "sdk", version: "1.2.3", channel: "beta" }))).toBe("opencode/beta/1.2.3/sdk")
})

test("reports the OpenCode release version for unreleased builds", () => {
  expect(App.useragent(App.make({ name: "cli", version: "26.12.6-dev.26da39b", channel: "dev" }))).toBe(
    "opencode/dev/26.12.6-dev.26da39b/cli",
  )
  expect(App.useragent(App.make({ name: "cli", version: "0.0.0-main-202612240522", channel: "main" }))).toMatch(
    /^opencode\/main\/[1-9]\d*\.\d+\.\d+\/cli$/,
  )
  expect(App.useragent(App.make({ name: "cli", version: "local", channel: "local" }))).toMatch(
    /^opencode\/local\/[1-9]\d*\.\d+\.\d+\/cli$/,
  )
})
