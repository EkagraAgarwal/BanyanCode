import { describe, expect, test } from "bun:test"
import { modelsCheck, render } from "../../src/commands/handlers/banyancode/doctor"

const free = [{ input: 0, output: 0 }]
const paid = [{ input: 3, output: 15 }]

describe("doctor", () => {
  test("no model fails and points at auth login", () => {
    const check = modelsCheck([])
    expect(check.status).toBe("fail")
    expect(check.fix).toContain("auth login")
  })

  test("only free models warn and say how to connect a provider", () => {
    const check = modelsCheck([
      { providerID: "opencode", cost: free },
      { providerID: "opencode", cost: free },
    ])
    expect(check).toMatchObject({ status: "warn", message: "2 models from 1 provider, all of them free" })
    expect(check.fix).toContain("auth login")
  })

  test("a paid model is ok", () => {
    expect(
      modelsCheck([
        { providerID: "opencode", cost: free },
        { providerID: "anthropic", cost: paid },
      ]),
    ).toEqual({ status: "ok", label: "models", message: "2 models from 2 providers" })
  })

  test("a model without a price is not counted as free", () => {
    expect(modelsCheck([{ providerID: "local", cost: [] }]).status).toBe("ok")
  })

  test("render aligns labels, wraps to the width and indents the fix", () => {
    const lines = render(
      [
        { status: "ok", label: "version", message: "1.2.3 (stable)" },
        {
          status: "warn",
          label: "code graph",
          message: "built for an older schema and needs a full rebuild before sessions can use it again",
          fix: "run `banyancode codegraph build`",
        },
      ],
      { width: 60, color: false },
    )
    expect(lines).toEqual([
      "ok    version     1.2.3 (stable)",
      "warn  code graph  built for an older schema and needs a full",
      "                  rebuild before sessions can use it again",
      "                  fix: run `banyancode codegraph build`",
    ])
    expect(lines.every((line) => line.length <= 60)).toBe(true)
  })

  test("render paints the status only when color is on", () => {
    const check = { status: "fail", label: "service", message: "port taken" } as const
    expect(render([check], { width: 80, color: false })[0]).not.toContain("\x1b[")
    const painted = render([check], { width: 80, color: true })[0]
    expect(painted).toContain("\x1b[")
    expect(Bun.stripANSI(painted)).toBe("fail  service  port taken")
  })
})
