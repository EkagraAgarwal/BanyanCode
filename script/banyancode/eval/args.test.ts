import { describe, expect, test } from "bun:test"
import { parseArgs } from "./args"

describe("parseArgs", () => {
  test("fills defaults", () => {
    const options = parseArgs(["--model", "opencode-go/hy4-flash"])
    expect(options).toEqual({
      model: "opencode-go/hy4-flash",
      agent: "build",
      bin: "banyancode",
      tasks: undefined,
      repeat: 1,
      arms: [{ name: "default", config: {} }],
      out: "eval-results",
      timeoutMs: 600000,
      checkTimeoutMs: 300000,
    })
  })

  test("reads every flag, including --flag=value", () => {
    const options = parseArgs([
      "--model=provider/model#high",
      "--agent",
      "worker-local",
      "--bin",
      "./banyancode",
      "--tasks",
      "clean-*,broken-mean",
      "--repeat",
      "3",
      "--config-json",
      '{"banyancode_augment_read":false}',
      "--out",
      "tmp/results",
      "--timeout-ms",
      "1000",
      "--check-timeout-ms",
      "2000",
    ])
    expect(options).toMatchObject({
      model: "provider/model#high",
      agent: "worker-local",
      bin: "./banyancode",
      tasks: "clean-*,broken-mean",
      repeat: 3,
      out: "tmp/results",
      timeoutMs: 1000,
      checkTimeoutMs: 2000,
    })
    expect(options.arms).toEqual([{ name: "default", config: { banyancode_augment_read: false } }])
  })

  test("parses repeatable arms", () => {
    const options = parseArgs([
      "--model",
      "m",
      "--arm",
      'gateway-on={"banyancode_router":"rules"}',
      "--arm",
      "gateway-off={}",
    ])
    expect(options.arms).toEqual([
      { name: "gateway-on", config: { banyancode_router: "rules" } },
      { name: "gateway-off", config: {} },
    ])
  })

  test("merges the base config under every arm", () => {
    const options = parseArgs([
      "--model",
      "m",
      "--config-json",
      '{"agents":{"title":{"disabled":true}},"banyancode_tool_result_clear":{"enabled":true}}',
      "--arm",
      'clearing-off={"banyancode_tool_result_clear":{"enabled":false}}',
    ])
    expect(options.arms).toEqual([
      {
        name: "clearing-off",
        config: {
          agents: { title: { disabled: true } },
          banyancode_tool_result_clear: { enabled: false },
        },
      },
    ])
  })

  test("rejects bad input", () => {
    expect(() => parseArgs([])).toThrow("--model is required")
    expect(() => parseArgs(["--model", "m", "--repeat", "0"])).toThrow("--repeat must be an integer >= 1")
    expect(() => parseArgs(["--model", "m", "--nope", "1"])).toThrow("unknown flag: --nope")
    expect(() => parseArgs(["--model", "m", "--repeat", "1", "--repeat", "2"])).toThrow("duplicate flag: --repeat")
    expect(() => parseArgs(["--model"])).toThrow("--model needs a value")
    expect(() => parseArgs(["--model", "m", "--config-json", "[]"])).toThrow("--config-json must be a JSON object")
    expect(() => parseArgs(["--model", "m", "--config-json", "{"])).toThrow("--config-json is not valid JSON")
    expect(() => parseArgs(["--model", "m", "--arm", "nope"])).toThrow("--arm needs name=<json>")
    expect(() => parseArgs(["--model", "m", "--arm", "bad name={}"])).toThrow("invalid arm name")
    expect(() =>
      parseArgs(["--model", "m", "--arm", "same={}", "--arm", "same={}"]),
    ).toThrow("duplicate arm name: same")
  })
})
