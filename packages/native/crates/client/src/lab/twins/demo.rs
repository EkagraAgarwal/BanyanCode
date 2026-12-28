//! Two invented attempts at one task, because the demo project has no alike sessions of its own.

use serde_json::{Value, json};

use crate::model::{Id, Millis};
use crate::store::Store;

const TITLE: &str = "Make the booking expiry tests steady";
const PROMPT: &str = "The booking expiry suite fails about one run in five. Find out why and make the timing steady.";
const EXPIRY: &str = "src/bookings/expiry.ts";
const TESTS: &str = "src/bookings/expiry.test.ts";
const CLOCK: &str = "src/lib/clock.ts";
const SETUP: &str = "test/setup.ts";

/// Agent, start in seconds, length in seconds, tool, its target, worked.
type Call = (usize, u32, u32, &'static str, &'static str, bool);

struct Script {
    id: &'static str,
    model: &'static str,
    /// Minutes before now.
    ago: f64,
    /// Title, first and last second, cost and tokens of the lead and its helpers.
    agents: &'static [(&'static str, u32, u32, f64, f64)],
    calls: &'static [Call],
}

const LEFT: Script = Script {
    id: "ses_twin_ember",
    model: "muse-ember-1.1",
    ago: 52.0,
    agents: &[(TITLE, 0, 396, 0.61, 214_000.0), ("Find every timer in the suite", 48, 151, 0.13, 46_000.0)],
    calls: &[
        (0, 9, 6, "read", TESTS, true),
        (0, 18, 5, "read", EXPIRY, true),
        (0, 26, 4, "grep", "setTimeout|Date.now", true),
        (0, 44, 3, "task", "Find every timer in the suite", true),
        (1, 55, 6, "grep", "useFakeTimers", true),
        (1, 66, 5, "read", "src/bookings/holds.test.ts", true),
        (1, 78, 7, "read", SETUP, true),
        (1, 92, 6, "code_find", "advanceTimers", true),
        (1, 110, 9, "read", "src/lib/dates.ts", true),
        (0, 71, 22, "shell", "bun test expiry --rerun-each 20", false),
        (0, 160, 14, "write", CLOCK, true),
        (0, 180, 16, "edit", EXPIRY, true),
        (0, 203, 15, "edit", TESTS, true),
        (0, 224, 12, "edit", SETUP, true),
        (0, 242, 28, "shell", "bun test expiry --rerun-each 20", false),
        (0, 276, 13, "edit", TESTS, true),
        (0, 294, 31, "shell", "bun test expiry --rerun-each 50", true),
        (0, 330, 21, "typecheck", "tsc", true),
    ],
};

const RIGHT: Script = Script {
    id: "ses_twin_flash",
    model: "deepseek-v4.1-flash",
    ago: 51.6,
    agents: &[
        (TITLE, 0, 574, 0.31, 388_000.0),
        ("Reproduce the failure", 38, 190, 0.09, 102_000.0),
        ("Rewrite the expiry tests", 205, 498, 0.13, 171_000.0),
    ],
    calls: &[
        (0, 7, 4, "read", TESTS, true),
        (0, 14, 4, "read", EXPIRY, true),
        (0, 21, 3, "grep", "expire", true),
        (0, 34, 3, "task", "Reproduce the failure", true),
        (1, 44, 25, "shell", "bun test expiry", true),
        (1, 73, 41, "shell", "bun test expiry --rerun-each 20", false),
        (1, 120, 5, "read", "src/bookings/holds.ts", true),
        (1, 131, 44, "shell", "bun test expiry --rerun-each 40", false),
        (0, 60, 8, "websearch", "vitest fake timers flaky", true),
        (0, 196, 3, "task", "Rewrite the expiry tests", true),
        (2, 214, 5, "read", TESTS, true),
        (2, 225, 13, "edit", TESTS, true),
        (2, 244, 12, "edit", SETUP, true),
        (2, 262, 30, "shell", "bun test expiry --rerun-each 20", false),
        (2, 298, 12, "write", CLOCK, true),
        (2, 315, 14, "edit", EXPIRY, false),
        (2, 335, 14, "edit", EXPIRY, true),
        (2, 355, 13, "edit", TESTS, true),
        (2, 374, 33, "shell", "bun test expiry --rerun-each 20", false),
        (2, 412, 12, "edit", "src/bookings/holds.ts", true),
        (2, 430, 15, "edit", TESTS, true),
        (2, 450, 38, "shell", "bun test expiry --rerun-each 50", true),
        (0, 510, 24, "typecheck", "tsc", true),
        (0, 540, 20, "lint", "src/bookings", true),
    ],
};

/// The two sessions with their steps, in a store of their own.
pub fn store(now: Millis) -> (Store, [Id; 2]) {
    let mut store = Store::default();
    let ids = [LEFT, RIGHT].map(|script| play(&mut store, &script, now));
    (store, ids)
}

fn play(store: &mut Store, script: &Script, now: Millis) -> Id {
    let start = now - script.ago * 60_000.0;
    let at = |second: u32| start + f64::from(second) * 1000.0;
    for (ix, &(title, from, to, cost, tokens)) in script.agents.iter().enumerate() {
        let id = agent(script, ix);
        let model = json!({ "id": script.model, "providerID": "demo" });
        let used = json!({ "input": tokens });
        let info = json!({
            "id": id, "title": title, "projectID": "proj_harbor", "model": model, "cost": cost, "tokens": used,
            "parentID": (ix > 0).then(|| agent(script, 0)), "outcome": "succeeded",
            "time": { "created": at(from), "updated": at(to) }, "location": { "directory": "C:\\work\\harbor" },
        });
        let calls: Vec<Call> = script.calls.iter().filter(|call| call.0 == ix).copied().collect();
        let mut messages = vec![json!({
            "id": format!("{id}_ask"), "type": if ix == 0 { "user" } else { "synthetic" },
            "text": if ix == 0 { PROMPT } else { title }, "time": { "created": at(from) },
        })];
        // A step for every few calls, the way a model works, so the cost grows along the way.
        let turns: Vec<&[Call]> = calls.chunks(3).collect();
        for (turn, calls) in turns.iter().enumerate() {
            let begin = if turn == 0 { from + 1 } else { calls[0].1 - 1 };
            let end = turns.get(turn + 1).map_or(to, |next| next[0].1 - 1);
            let share = 1.0 / turns.len() as f64;
            messages.push(json!({
                "id": format!("{id}_{turn}"), "type": "assistant", "agent": "coder", "model": model,
                "time": { "created": at(begin), "completed": at(end) },
                "cost": cost * share, "tokens": { "input": tokens * share },
                "content": calls.iter().map(|call| tool(&id, call, start)).collect::<Vec<_>>(),
            }));
        }
        store.set_sessions(serde_json::from_value(info).into_iter().collect());
        let messages = messages.into_iter().filter_map(|message| serde_json::from_value(message).ok()).collect();
        store.set_messages(&id.into(), messages, None);
    }
    script.id.into()
}

fn agent(script: &Script, ix: usize) -> String {
    if ix == 0 { script.id.to_owned() } else { format!("{}_{ix}", script.id) }
}

fn tool(id: &str, &(_, from, length, name, target, worked): &Call, start: Millis) -> Value {
    let input = match name {
        "read" | "write" | "edit" => json!({ "path": target }),
        "shell" | "typecheck" | "lint" => json!({ "command": target }),
        "task" => json!({ "description": target }),
        _ => json!({ "query": target }),
    };
    let state = if worked {
        json!({ "status": "completed", "input": input })
    } else {
        json!({ "status": "error", "input": input, "error": { "message": "It failed" } })
    };
    let created = start + f64::from(from) * 1000.0;
    json!({
        "type": "tool", "id": format!("{id}_{from}"), "name": name, "state": state,
        "time": { "created": created, "completed": created + f64::from(length) * 1000.0 },
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Attempt, Kin, pairs, verdict};
    use super::*;

    #[test]
    fn the_demo_is_a_race_with_a_clear_result() {
        let now = 1_000_000_000.0;
        let (store, [left, right]) = store(now);
        let found = pairs(&store, Some("proj_harbor"), 5);
        assert_eq!((&found[0].left, &found[0].right, found[0].kin), (&left, &right, Kin::Race));
        let (a, b) = (Attempt::of(&store, &left, now), Attempt::of(&store, &right, now));
        assert_eq!((a.steps.len(), b.steps.len()), (LEFT.calls.len(), RIGHT.calls.len()));
        assert_eq!(
            verdict(&a, &b),
            "The left one finished 3 minutes sooner and cost 40 percent more. 4 files were edited by both."
        );
    }
}
