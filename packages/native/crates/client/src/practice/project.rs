//! The made-up notes app the practice agents work on. None of these files exist on disk.

use serde_json::{Value, json};

use crate::model::*;

pub const PROJECT: &str = "prj_practice";
pub const PROVIDER: &str = "practice";
pub const MODEL: &str = "scripted";
pub const WRONG: &str = "src/login.ts";
pub const RIGHT: &str = "src/theme.ts";
pub const COLORS: &str = "src/colors.ts";
pub const COMMAND: &str = "npm test -- theme";

/// Each file with its size in bytes and the files it uses.
const FILES: [(&str, u32, &[&str]); 9] = [
    ("src/app.ts", 1_800, &[WRONG, "src/notes.ts", "src/settings.ts", RIGHT]),
    (WRONG, 2_400, &["src/storage.ts", RIGHT]),
    ("src/notes.ts", 3_100, &["src/storage.ts", "src/search.ts"]),
    ("src/search.ts", 1_200, &["src/storage.ts"]),
    ("src/settings.ts", 1_600, &[RIGHT, "src/storage.ts"]),
    ("src/storage.ts", 2_000, &[]),
    (RIGHT, 900, &[COLORS]),
    (COLORS, 700, &[]),
    ("tests/theme.test.ts", 800, &[RIGHT]),
];

const DIFF: &str = "\
--- a/src/theme.ts
+++ b/src/theme.ts
@@ -1,6 +1,14 @@
 import { dark, light } from \"./colors\";
 
-export function theme() {
-  return light;
+export type Choice = \"system\" | \"light\" | \"dark\";
+
+export function theme(choice: Choice, systemIsDark: boolean) {
+  if (choice === \"system\") return systemIsDark ? dark : light;
+  return choice === \"dark\" ? dark : light;
+}
+
+export function next(choice: Choice): Choice {
+  return choice === \"dark\" ? \"light\" : \"dark\";
 }
";

pub fn model() -> ModelRef {
    ModelRef { id: MODEL.into(), provider: PROVIDER.into(), variant: None }
}

pub fn models() -> Value {
    json!([{
        "id": MODEL,
        "providerID": PROVIDER,
        "name": "Scripted, no model",
        "enabled": true,
        "status": "active",
        "capabilities": { "tools": true, "input": ["text"], "output": ["text"] },
    }])
}

pub fn providers() -> Value {
    json!([{ "id": PROVIDER, "name": "Practice" }])
}

pub fn agents() -> Value {
    json!([
        { "id": "lead", "name": "Lead", "mode": "primary", "description": "Splits the work and reports back. Scripted." },
        { "id": "coder", "name": "Coder", "mode": "subagent", "description": "Changes the code. Scripted." },
        { "id": "scout", "name": "Scout", "mode": "subagent", "description": "Looks things up. Scripted." },
    ])
}

pub fn projects(directory: &str, now: Millis) -> Value {
    json!([{
        "id": PROJECT,
        "canonical": directory,
        "name": "Practice",
        "time": { "created": now, "updated": now, "active": now },
    }])
}

pub fn find(query: &str, limit: usize) -> Value {
    let needle = query.to_lowercase();
    FILES
        .iter()
        .filter(|(path, ..)| path.to_lowercase().contains(&needle))
        .take(limit)
        .map(|(path, ..)| json!({ "path": path, "type": "file" }))
        .collect()
}

pub fn graph_files() -> Value {
    FILES
        .iter()
        .map(|(path, size, _)| json!({ "id": path, "path": path, "language": "typescript", "sizeBytes": size }))
        .collect()
}

/// One symbol per file is enough for the map to connect them.
pub fn graph_nodes() -> Value {
    FILES
        .iter()
        .map(|(path, ..)| {
            json!({ "id": format!("{path}#main"), "fileID": path, "kind": "function", "name": path, "startLine": 1, "endLine": 20 })
        })
        .collect()
}

pub fn graph_edges() -> Value {
    FILES
        .iter()
        .flat_map(|(from, _, uses)| {
            uses.iter().map(move |to| {
                json!({
                    "id": format!("{from}>{to}"),
                    "fromNodeID": format!("{from}#main"),
                    "toNodeID": format!("{to}#main"),
                    "kind": "calls",
                })
            })
        })
        .collect()
}

pub fn diff() -> FileDiff {
    let count = |sign: char| DIFF.lines().skip(2).filter(|line| line.starts_with(sign)).count() as u32;
    FileDiff {
        file: RIGHT.into(),
        patch: DIFF.into(),
        additions: count('+'),
        deletions: count('-'),
        status: "modified".into(),
    }
}
