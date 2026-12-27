import { expect, test } from "bun:test"
import path from "node:path"
import { verifyArtifact } from "../../script/verify-artifact"
import { tmpRoot } from "./fixture"

test("only the drawing package itself is kept out of a build, not text that names it", async () => {
  const root = await tmpRoot()
  const pdfReader = path.join(root, "pdf-reader.js")
  await Bun.write(pdfReader, 'throw Error("@napi-rs/canvas is not available in this environment")')
  await verifyArtifact(pdfReader)

  const loader = path.join(root, "loader.js")
  await Bun.write(loader, "require('@napi-rs/canvas-linux-x64-gnu')")
  await expect(verifyArtifact(loader)).rejects.toThrow("forbidden simulation payload")

  const external = path.join(root, "external.js")
  await Bun.write(external, 'import { createCanvas } from "@napi-rs/canvas"')
  await expect(verifyArtifact(external)).rejects.toThrow("forbidden simulation payload")
})
