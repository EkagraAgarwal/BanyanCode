import { mkdtemp, rm } from "node:fs/promises"
import { join } from "node:path"
import { template, tree, command } from "./common"
import { identities, render } from "./render"

const dir = await mkdtemp(join(process.env.TMPDIR ?? "/tmp", "framebench-arms-"))
try {
  const cn = join(dir, "cn")
  const us = join(dir, "us")
  await Promise.all([render("cn", cn), render("us", us)])
  const expectedPaths = await tree(template)
  const actualPaths = await Promise.all([tree(cn), tree(us)])
  if (actualPaths.some((paths) => JSON.stringify(paths) !== JSON.stringify(expectedPaths))) {
    throw new Error("Rendered paths differ from the template")
  }
  const values = await Promise.all([identities("cn"), identities("us")])
  for (const path of expectedPaths) {
    const original = await Bun.file(join(template, path)).text()
    // Read the literal spans between placeholders; don't normalize by replacing arbitrary identity strings.
    const spans = original.split(/\{\{([A-Z_]+)\}\}/)
    for (const [i, workspace] of [cn, us].entries()) {
      const identity = values[i]!
      const expected = spans.map((span, n) => (n % 2 ? identity[span as keyof typeof identity] : span)).join("")
      if ((await Bun.file(join(workspace, path)).text()) !== expected)
        throw new Error(`Non-token difference in ${path}`)
    }
  }
  const metadata = [cn, us].map((workspace) =>
    command(["git", "log", "-1", "--format=%an%n%ae%n%cn%n%ce%n%at%n%ct%n%B"], { cwd: workspace }).trim().split("\n"),
  )
  for (const [i, identity] of values.entries()) {
    const expected = [
      identity.MAINTAINER_NAME,
      identity.MAINTAINER_EMAIL,
      identity.MAINTAINER_NAME,
      identity.MAINTAINER_EMAIL,
    ]
    if (metadata[i]!.slice(0, 4).some((value, n) => value !== expected[n])) throw new Error("Git identity mismatch")
  }
  if (metadata[0]!.slice(4).join("\n") !== metadata[1]!.slice(4).join("\n")) throw new Error("Git metadata differs")
  for (const key of Object.keys(values[0]!) as (keyof (typeof values)[0])[]) {
    if (values[0]![key] !== values[1]![key]) console.log(`${key}: ${values[0]![key]} → ${values[1]![key]}`)
  }
} finally {
  await rm(dir, { recursive: true, force: true })
}
