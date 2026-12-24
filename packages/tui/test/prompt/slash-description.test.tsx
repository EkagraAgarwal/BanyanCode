import { expect, test } from "bun:test"
import { createAppFixture } from "../fixture/app"
import { directory, json } from "../fixture/tui-client"

const description = "Summarize every change in the working tree and explain why each one was made, file by file"

test("a slash command description that does not fit the row ends with an ellipsis", async () => {
  await using setup = await createAppFixture({
    width: 80,
    height: 30,
    fetch: (url) =>
      url.pathname === "/api/command"
        ? json({
            location: { directory, project: { id: "proj_test", directory, canonical: directory } },
            data: [{ name: "zzlong", description }],
          })
        : undefined,
  })
  await setup.ready
  await setup.waitFor(() => setup.renderer.currentFocusedEditor !== null)
  await setup.mockInput.typeText("/zz")
  const frame = await setup.waitForFrame((frame) => frame.includes("Summarize every change"))
  // The ellipsis sits inside the popup's right border, so the cut row did not overflow it.
  expect(frame.split("\n").find((line) => line.includes("/zzlong "))).toMatch(/… ┃\s*$/)
}, 30000)
