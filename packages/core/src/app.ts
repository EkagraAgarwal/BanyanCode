export * as App from "./app.js"

import { Context, Layer } from "effect"
import { makeGlobalNode } from "@opencode/util/effect/app-node"
import pkg from "../package.json"

export interface Info {
  readonly name: string
  readonly version: string
  readonly channel: string
}

export const Metadata = Context.Reference<Info>("@opencode/App", {
  defaultValue: () => make(),
})

export function make(input: Partial<Info> = {}): Info {
  return {
    name: input.name ?? "opencode",
    version: input.version ?? "unknown",
    channel: input.channel ?? "unknown",
  }
}

export function useragent(app: Info) {
  // The OpenCode gateway gates free models on this version: it refuses builds it reads as outdated, such as the
  // `0.0.0-<branch>-<build>` of unreleased builds, and gives unparseable ones such as `local` a tighter free limit.
  // Builds without a release version report the OpenCode release they derive from instead.
  const version = /^[1-9]\d*\.\d+\.\d+/.test(app.version) ? app.version : pkg.version
  return `opencode/${app.channel}/${version}/${app.name}`
}

export const layer = (input?: Partial<Info>) => Layer.succeed(Metadata, make(input))

export const configured = (input?: Partial<Info>) =>
  makeGlobalNode({ service: Metadata, layer: layer(input), deps: [] })

export const node = configured()
