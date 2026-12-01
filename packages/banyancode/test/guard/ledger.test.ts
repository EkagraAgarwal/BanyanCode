import { describe, expect, test } from "bun:test"
import type { ChangedFile } from "../../src/guard/git.js"
import { changeLedger } from "../../src/guard/ledger.js"

const file = (status: string, path: string): ChangedFile => ({ status, path })

const diff = (...lines: string[]) => lines.join("\n")

const details = (changedFiles: readonly ChangedFile[], text: string) =>
  changeLedger({ changedFiles, diff: text }).map((hint) => hint.detail)

describe("changeLedger", () => {
  test("flags manifest, CI, environment, container and TypeScript configuration files", () => {
    const hints = changeLedger({
      changedFiles: [
        file("M", "package.json"),
        file("M", "tsconfig.json"),
        file("M", ".github/workflows/ci.yml"),
        file("A", ".env.local"),
        file("M", "Dockerfile"),
        file("M", "config/settings.toml"),
        file("M", "docs/guide.md"),
        file("M", "src/sum.js"),
      ],
      diff: "",
    })
    expect(hints).toEqual([
      { path: ".env.local", category: "config", detail: "environment file changed" },
      { path: ".github/workflows/ci.yml", category: "config", detail: "CI workflow changed" },
      { path: "Dockerfile", category: "config", detail: "container build configuration changed" },
      { path: "config/settings.toml", category: "config", detail: "configuration file changed" },
      { path: "package.json", category: "config", detail: "package manifest changed: scripts, dependencies or metadata" },
      { path: "tsconfig.json", category: "config", detail: "TypeScript configuration changed" },
    ])
  })

  test("flags hyperparameter and default literals in added and removed lines", () => {
    const hints = details(
      [file("M", "train.py")],
      diff(
        "diff --git a/train.py b/train.py",
        "--- a/train.py",
        "+++ b/train.py",
        "@@ -1,4 +1,5 @@",
        "-lr = 0.01",
        "+lr = 0.001",
        "-batch_size = 64",
        "+batch_size = 32",
        " timeout = 30",
        "-DEFAULT_RETRIES = 3",
        "+DEFAULT_RETRIES = 5",
        "+default: true",
        "+const ratio = 0.5",
        "+const count = 3",
      ),
    )
    expect(hints).toEqual([
      "default or hyperparameter literal removed: `lr = 0.01`",
      "default or hyperparameter literal added: `lr = 0.001`",
      "default or hyperparameter literal removed: `batch_size = 64`",
      "default or hyperparameter literal added: `batch_size = 32`",
      "default or hyperparameter literal removed: `DEFAULT_RETRIES = 3`",
      "default or hyperparameter literal added: `DEFAULT_RETRIES = 5`",
      "default or hyperparameter literal added: `default: true`",
      "default or hyperparameter literal added: `const ratio = 0.5`",
    ])
  })

  test("flags removed assertions and added skipped tests", () => {
    expect(
      details(
        [file("M", "test/sum.test.js")],
        diff(
          "diff --git a/test/sum.test.js b/test/sum.test.js",
          "--- a/test/sum.test.js",
          "+++ b/test/sum.test.js",
          "@@ -1,3 +1,3 @@",
          "-  expect(sum(-1, -1)).toBe(-2)",
          "+  expect(sum(1, 1)).toBe(2)",
          "+  it.skip(\"handles negatives\", () => {})",
          "-  assert.equal(sum(-1, -1), -2)",
        ),
      ),
    ).toEqual([
      "removed assertion: `expect(sum(-1, -1)).toBe(-2)`",
      "added a skipped test: `it.skip(\"handles negatives\", () => {})`",
      "removed assertion: `assert.equal(sum(-1, -1), -2)`",
    ])

    expect(
      details(
        [file("A", "test/extra.test.js")],
        diff(
          "diff --git a/test/extra.test.js b/test/extra.test.js",
          "new file mode 100644",
          "--- /dev/null",
          "+++ b/test/extra.test.js",
          "@@ -0,0 +1,2 @@",
          "+import pytest",
          "+@pytest.mark.skip(reason=\"slow\")",
        ),
      ),
    ).toEqual(["added a skipped test: `@pytest.mark.skip(reason=\"slow\")`"])
  })

  test("flags added and removed sleep or timer lines", () => {
    expect(
      details(
        [file("M", "src/client.js")],
        diff(
          "diff --git a/src/client.js b/src/client.js",
          "--- a/src/client.js",
          "+++ b/src/client.js",
          "@@ -1,2 +1,2 @@",
          "-  await Bun.sleep(50)",
          "+  setTimeout(retry, 5000)",
        ),
      ),
    ).toEqual([
      "sleep or timer line removed: `await Bun.sleep(50)`",
      "sleep or timer line added: `setTimeout(retry, 5000)`",
    ])
  })

  test("attributes removed lines of a deleted file to its original path", () => {
    expect(
      changeLedger({
        changedFiles: [file("D", "test/gone.test.js")],
        diff: diff(
          "diff --git a/test/gone.test.js b/test/gone.test.js",
          "deleted file mode 100644",
          "--- a/test/gone.test.js",
          "+++ /dev/null",
          "@@ -1,2 +0,0 @@",
          "-import { expect, test } from \"bun:test\"",
          "-test(\"adds\", () => { expect(sum(1, 2)).toBe(3) })",
        ),
      }),
    ).toEqual([{ path: "test/gone.test.js", category: "test", detail: "removed assertion: `test(\"adds\", () => { expect(sum(1, 2)).toBe(3) })`" }])
  })

  test("does not mistake a removed -- comment for a file header", () => {
    expect(
      changeLedger({
        changedFiles: [file("M", "src/a.js")],
        diff: diff(
          "diff --git a/src/a.js b/src/a.js",
          "--- a/src/a.js",
          "+++ b/src/a.js",
          "@@ -1,2 +1,2 @@",
          "--- outdated comment",
          "+++ new comment",
          "-expect(a).toBe(1)",
        ),
      }),
    ).toEqual([{ path: "src/a.js", category: "test", detail: "removed assertion: `expect(a).toBe(1)`" }])
  })

  test("is deterministic and de-duplicates identical hints", () => {
    const input = {
      changedFiles: [file("M", "package.json"), file("M", "src/a.js")],
      diff: diff(
        "diff --git a/src/a.js b/src/a.js",
        "--- a/src/a.js",
        "+++ b/src/a.js",
        "@@ -1,3 +1,3 @@",
        "-expect(a).toBe(1)",
        "+expect(a).toBe(2)",
        "-expect(a).toBe(1)",
        "+expect(a).toBe(2)",
      ),
    }
    const first = changeLedger(input)
    expect(changeLedger(input)).toEqual(first)
    expect(first.filter((hint) => hint.detail.startsWith("removed assertion"))).toHaveLength(1)
  })

  test("caps a long list and says how many hints were omitted", () => {
    const lines = Array.from({ length: 45 }, (_, index) => `+  it.skip("case ${index}", () => {})`)
    const hints = changeLedger({
      changedFiles: [file("M", "test/many.test.js")],
      diff: diff(
        "diff --git a/test/many.test.js b/test/many.test.js",
        "--- a/test/many.test.js",
        "+++ b/test/many.test.js",
        "@@ -0,0 +1,45 @@",
        ...lines,
      ),
    })
    expect(hints).toHaveLength(41)
    expect(hints.at(-1)).toEqual({ path: "…", category: "summary", detail: "5 more possible unrequested changes omitted" })
  })

  test("ignores hunks without content and a clean diff", () => {
    expect(changeLedger({ changedFiles: [], diff: "" })).toEqual([])
    expect(
      changeLedger({
        changedFiles: [file("M", "src/sum.js")],
        diff: diff(
          "diff --git a/src/sum.js b/src/sum.js",
          "--- a/src/sum.js",
          "+++ b/src/sum.js",
          "@@ -1 +1 @@",
          " export const sum = (a, b) => a + b",
        ),
      }),
    ).toEqual([])
  })
})
