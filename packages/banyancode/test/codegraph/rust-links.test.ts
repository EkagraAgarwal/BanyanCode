import { describe, expect, test } from "bun:test"
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { Effect } from "effect"
import { Storage } from "../../src/storage/index.js"
import { make as makeIndexer } from "../../src/codegraph/codegraph-indexer.js"
import { make as makeRepo } from "../../src/codegraph/codegraph-repo.js"
import { blankRust, mentionsIn, useLeaves } from "../../src/codegraph/rust-links.js"

const PROJECT = {
  "Cargo.toml": `[workspace]\nmembers = ["app", "client"]\n`,
  "client/Cargo.toml": `[package]\nname = "banyan-client"\n`,
  "client/src/lib.rs": `mod api;\npub use api::Api;\npub fn connect() {}\n`,
  "client/src/api.rs": `pub struct Api;\nimpl Api {\n    pub fn new() -> Self { Api }\n    pub fn list_sessions(&self) {}\n}\n`,
  "app/Cargo.toml": `[package]\nname = "app"\n`,
  "app/src/main.rs": `mod settings;\nmod theme;\nmod views;\nfn main() { views::open(); }\n`,
  "app/src/settings.rs": `pub struct Settings;
impl Settings {
    pub fn new() -> Self { Settings }
    pub fn surface_opacity(&self) -> f32 { 0.5 }
    pub fn len(&self) -> usize { 1 }
}
`,
  "app/src/theme.rs": `use crate::settings::Settings;
pub struct Palette { pub bg: u32 }
impl Palette {
    pub fn sheer(color: u32, settings: &Settings) -> f32 { settings.surface_opacity() }
}
pub fn install() {}
`,
  "app/src/views/mod.rs": `mod shell;
pub fn open() { shell::root(); }
`,
  "app/src/views/shell.rs": `use super::super::theme::{self, Palette};
use banyan_client::{connect as dial, Api};
use std::sync::Arc;
pub struct Shell;
impl Shell {
    fn paint(&self) {
        ${"// padding so the use below is past the part a node keeps\n        ".repeat(90)}
        let bg = Palette::sheer(1, &settings);
    }
    fn draw(&self) { self.paint(); }
}
pub fn root() {
    theme::install();
    dial();
    let api = Api::new();
    api.list_sessions();
    let words: Vec<u32> = Vec::new();
    words.len();
    let install = 1;
    div().paint(install);
    // Settings::new() in a comment, and "theme::install()" in a string
}
`,
}

const build = async (change?: Record<string, string>) => {
  const root = await mkdtemp(join(tmpdir(), "banyancode-rust-links-"))
  const save = async (files: Record<string, string>) => {
    for (const [path, text] of Object.entries(files)) {
      await mkdir(join(root, path, ".."), { recursive: true })
      await writeFile(join(root, path), text)
    }
  }
  await save(PROJECT)
  try {
    return await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const storage = yield* Storage.open({ projectRoot: root, env: {} })
          const repo = makeRepo(storage)
          const indexer = yield* makeIndexer(repo, storage)
          yield* indexer.index({ root })
          if (change !== undefined) {
            yield* Effect.promise(() => save(change))
            yield* indexer.applyChanges({ root, addedOrChanged: Object.keys(change).map((path) => join(root, path)), removed: [] })
          }
          const nodes = new Map((yield* repo.listAllNodes()).map((node) => [node.id, node]))
          const files = new Map(
            (yield* repo.listAllFiles()).map((file) => [file.id, file.path.replaceAll("\\", "/").split("/src/").at(-1)!]),
          )
          // Cargo.toml nodes carry the temporary folder's name; only Rust is compared.
          const rust = (id: string) => files.get(nodes.get(id)!.fileID)!.endsWith(".rs")
          const name = (id: string) => {
            const node = nodes.get(id)!
            return node.kind === "file" ? files.get(node.fileID)! : `${files.get(node.fileID)}:${node.name}`
          }
          return (yield* repo.listAllEdges()).filter((edge) => rust(edge.fromNodeID)).map((edge) => `${name(edge.fromNodeID)} ${edge.kind} ${name(edge.toNodeID)}`)
        }),
      ),
    )
  } finally {
    await rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 })
  }
}

describe("rust links", () => {
  test("follow use paths, types, values and re-exports across files and crates", async () => {
    const edges = await build()
    for (const edge of [
      "main.rs:main calls views/mod.rs:open",
      "views/mod.rs:open calls views/shell.rs:root",
      "views/shell.rs:paint calls theme.rs:sheer",
      "views/shell.rs:draw calls views/shell.rs:paint",
      "theme.rs:sheer calls settings.rs:surface_opacity",
      "theme.rs:sheer references settings.rs:Settings",
      "views/shell.rs:root calls theme.rs:install",
      "views/shell.rs:root calls lib.rs:connect",
      "views/shell.rs:root calls api.rs:new",
      "views/shell.rs:root calls api.rs:list_sessions",
      "views/shell.rs imports theme.rs",
      "theme.rs imports settings.rs",
      "main.rs imports views/mod.rs",
    ])
      expect(edges).toContain(edge)
    // `Vec::new()`, `words.len()`, and names in comments or strings are not this project's.
    expect(edges).not.toContain("views/shell.rs:root calls views/shell.rs:paint")
    expect(edges.filter((edge) => /(calls|references) settings\.rs:(new|len)$/.test(edge))).toEqual([])
  })

  test("survive an update of the file they point to", async () => {
    const before = await build()
    const after = await build({ "app/src/theme.rs": `\n${PROJECT["app/src/theme.rs"]}` })
    expect(after.toSorted()).toEqual(before.toSorted())
  })

  test("read the syntax", () => {
    expect(blankRust(`a("x//", 'c', r#"y"z"#) /* /* n */ b */ 'life`)).toBe(`a(     ,    ,         )                 'life`)
    expect(useLeaves("crate::{a::{self, B as C}, d::*}")).toEqual([
      { path: ["crate", "a"], local: "a" },
      { path: ["crate", "a", "B"], local: "C" },
      { path: ["crate", "d", "*"], local: "*" },
    ])
    expect(mentionsIn("cx.global::<Settings>().width(..end)").map((m) => `${m.receiver ?? ""}${m.before}${m.name}${m.call ? "()" : ""}`)).toEqual([
      "cx",
      "cx.global()",
      "Settings",
      ".width()",
      "end",
    ])
  })
})
