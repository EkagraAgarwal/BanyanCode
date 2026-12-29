//! A canned race for demo mode: lanes that progress on a timer and finish
//! with small diffs, so the race board can be driven without a server.

use banyan_client::model::FileDiff;

pub struct DemoLane {
    pub label: String,
    pub model: String,
    pub agent: String,
    pub words: String,
    pub lines: Vec<String>,
    pub diffs: Vec<FileDiff>,
    pub cost: f64,
    pub checks: Option<String>,
    pub elapsed_s: u64,
    pub done: bool,
    step: usize,
}

pub struct DemoRace {
    pub task: String,
    pub lanes: Vec<DemoLane>,
    pub winner: Option<usize>,
}

const LANES: [(&str, &str, &str); 3] = [
    ("Lane 1", "muse-ember-1.1", "orchestrator"),
    ("Lane 2", "deepseek-v4.1-flash", "coder"),
    ("Lane 3", "gpt-5.2-mini", "writer"),
];

const STEPS: [[(&str, &str); 5]; 3] = [
    [
        ("Thinking", "Reading the login route first."),
        ("Reading login.tsx", "Found the redirect in the form handler."),
        ("Editing login.tsx", "Passing next through the session cookie."),
        ("Checking the code", "Running the type check on the changed file."),
        ("Done", "Redirect now goes to the page you asked for."),
    ],
    [
        ("Thinking", "Looking at how the form posts."),
        ("Searching session", "The callback drops the next parameter."),
        ("Editing session.ts", "Keeping next in the cookie, with a fallback."),
        ("Editing login.tsx", "Reading next back after sign in."),
        ("Done", "Same fix, smaller change."),
    ],
    [
        ("Thinking", "Reading the auth files."),
        ("Reading auth.ts", "The helper already builds safe paths."),
        ("Editing auth.ts", "Reusing the helper for the redirect."),
        ("Checking the code", "Tests pass on the helper."),
        ("Done", "Redirect fixed through the shared helper."),
    ],
];

fn canned_diff(lane: usize) -> Vec<FileDiff> {
    let make = |file: &str, patch: &str, additions: u32, deletions: u32| FileDiff {
        file: file.to_owned(),
        patch: patch.to_owned(),
        additions,
        deletions,
        status: "modified".to_owned(),
    };
    match lane {
        0 => vec![make(
            "src/login.tsx",
            "--- a/src/login.tsx\n+++ b/src/login.tsx\n@@ -8,3 +8,6 @@\n const next = form.get(\"next\") ?? \"/\";\n-redirect(\"/\")\n+redirect(next)\n",
            4,
            1,
        )],
        1 => vec![
            make(
                "src/login.tsx",
                "--- a/src/login.tsx\n+++ b/src/login.tsx\n@@ -8,3 +8,5 @@\n const next = form.get(\"next\") ?? \"/\";\n-redirect(\"/\")\n+redirect(safeNext(next))\n",
                3,
                1,
            ),
            make(
                "src/session.ts",
                "--- a/src/session.ts\n+++ b/src/session.ts\n@@ -4,2 +4,4 @@\n export const cookie = \"session\"\n+export function safeNext(next: string) { return next.startsWith(\"/\") ? next : \"/\"; }\n",
                2,
                0,
            ),
        ],
        _ => vec![make(
            "src/auth.ts",
            "--- a/src/auth.ts\n+++ b/src/auth.ts\n@@ -3,2 +3,4 @@\n-redirect(\"/\")\n+redirect(afterLogin(next))\n",
            5,
            1,
        )],
    }
}

impl DemoRace {
    pub fn start(task: String, count: usize) -> Self {
        let lanes = (0..count.clamp(1, 3))
            .map(|ix| {
                let (label, model, agent) = LANES[ix];
                DemoLane {
                    label: label.to_owned(),
                    model: model.to_owned(),
                    agent: agent.to_owned(),
                    words: "Waiting to start".to_owned(),
                    lines: Vec::new(),
                    diffs: Vec::new(),
                    cost: 0.0,
                    checks: None,
                    elapsed_s: 0,
                    done: false,
                    step: 0,
                }
            })
            .collect();
        Self { task, lanes, winner: None }
    }

    pub fn running(&self) -> bool {
        self.lanes.iter().any(|lane| !lane.done)
    }

    /// Advances every unfinished lane by one step of its script.
    pub fn tick(&mut self) {
        for (ix, lane) in self.lanes.iter_mut().enumerate() {
            if lane.done {
                continue;
            }
            let script = &STEPS[ix % STEPS.len()];
            let (words, line) = script[lane.step.min(script.len() - 1)];
            lane.words = words.to_owned();
            lane.lines.push(line.to_owned());
            lane.elapsed_s += 6 + ix as u64 * 2;
            lane.cost += 0.04 + ix as f64 * 0.02;
            lane.step += 1;
            if lane.step >= script.len() {
                lane.done = true;
                lane.words = "Done".to_owned();
                lane.diffs = canned_diff(ix);
            }
        }
    }

    pub fn run_checks(&mut self, lane: usize) {
        if let Some(lane) = self.lanes.get_mut(lane) {
            lane.checks = Some(if lane.done { "Checks passed".to_owned() } else { "Still running".to_owned() });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fleet_demo_race_finishes_with_diffs() {
        let mut race = DemoRace::start("Fix the redirect".to_owned(), 3);
        assert!(race.running());
        for _ in 0..5 {
            race.tick();
        }
        assert!(!race.running());
        assert!(race.lanes.iter().all(|lane| lane.done));
        assert!(race.lanes.iter().all(|lane| !lane.diffs.is_empty()));
        assert_eq!(race.lanes[0].words, "Done");
    }
}
