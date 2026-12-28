//! The playbooks that ship with the app.

use super::{Check, Limits, OnFail, Playbook, Step, Variable};

fn ask(name: &str, hint: &str, default: &str) -> Variable {
    Variable { name: name.into(), hint: hint.into(), default: (!default.is_empty()).then(|| default.into()) }
}

fn step(title: &str, prompt: &str, checks: Vec<Check>, on_fail: OnFail) -> Step {
    Step { title: title.into(), prompt: prompt.into(), checks, on_fail }
}

fn passes(command: &str) -> Check {
    Check::CommandPasses { command: command.into() }
}

fn reply(text: &str) -> Check {
    Check::ReplyHas { text: text.into() }
}

fn limits(dollars: f64, minutes: f64, rounds: u32) -> Limits {
    Limits { dollars: Some(dollars), minutes: Some(minutes), rounds: Some(rounds), stall: true }
}

pub fn all() -> Vec<Playbook> {
    vec![fix_until_green(), red_then_green(), small_refactor(), stranger(), upgrade()]
}

fn fix_until_green() -> Playbook {
    Playbook {
        name: "Fix until green".into(),
        about: "Runs one command, fixes what it reports, and repeats until it passes.".into(),
        variables: vec![ask("command", "The command that has to pass", "bun test")],
        steps: vec![
            step(
                "Fix what fails",
                "Run `{{command}}` on its own, without a pipe or anything after it.\n\nIf it fails, find the cause of the first failure and fix that cause in the code. Do not skip, delete or loosen a test, and do not silence an error. Then run `{{command}}` again as the last thing you do.",
                vec![passes("{{command}}")],
                OnFail::Retry { times: 6 },
            ),
            step(
                "Say what changed",
                "`{{command}}` passes now. List each cause you found and the file where you fixed it, one line each. If you changed a test, name it and say why the old one was wrong. Change nothing in this step.",
                vec![],
                OnFail::Stop,
            ),
        ],
        limits: limits(3.0, 45.0, 10),
    }
}

fn red_then_green() -> Playbook {
    Playbook {
        name: "Red then green".into(),
        about: "Writes a test that fails for the right reason first, then fixes the code without touching the test."
            .into(),
        variables: vec![
            ask("bug", "What goes wrong, and what should happen", ""),
            ask("test_file", "The test file to write in", ""),
            ask("command", "The command that runs only that file", "bun test {{test_file}}"),
        ],
        steps: vec![
            step(
                "Write a failing test",
                "There is a bug: {{bug}}\n\nWrite one test in `{{test_file}}` that shows it. Change no other file and do not fix the bug yet. Then run `{{command}}` on its own. The test has to fail because of the bug, not because of a typo, a missing import or a wrong path.",
                vec![
                    Check::CommandFails { command: "{{command}}".into() },
                    Check::OnlyUnder { folder: "{{test_file}}".into() },
                ],
                OnFail::Retry { times: 2 },
            ),
            step(
                "Check the reason",
                "Quote the line of the failure output that proves the test fails because of the bug. If it proves that, end your answer with the words RIGHT REASON. If it fails for another reason, say what that is instead, and change nothing.",
                vec![reply("RIGHT REASON")],
                OnFail::Goto { step: 0 },
            ),
            step(
                "Fix the code",
                "Now fix the bug in the code with the smallest change that is right. Do not edit `{{test_file}}`: it describes what should happen. Run `{{command}}` on its own as the last thing you do.",
                vec![passes("{{command}}"), Check::Untouched { path: "{{test_file}}".into() }],
                OnFail::Retry { times: 4 },
            ),
        ],
        limits: limits(3.0, 40.0, 12),
    }
}

fn small_refactor() -> Playbook {
    Playbook {
        name: "Small safe refactor".into(),
        about:
            "Starts from passing tests, agrees on a plan with you, stays in one folder and ends with the same tests."
                .into(),
        variables: vec![
            ask("goal", "What should be better afterwards", ""),
            ask("area", "The only folder it may edit", "src"),
            ask("command", "The command that proves nothing broke", "bun test"),
        ],
        steps: vec![
            step(
                "Start from green",
                "Before any change, run `{{command}}` on its own and tell me the result. Change nothing, even if it fails.",
                vec![passes("{{command}}")],
                OnFail::Stop,
            ),
            step(
                "Plan",
                "Goal: {{goal}}\n\nRead the code in `{{area}}` and write a plan of at most five small moves. Each one has to keep the behaviour exactly as it is. Name the files and who calls them. List anything you noticed but will leave alone. Change nothing yet.",
                vec![Check::AskMe { question: "Is this the plan you want?".into() }],
                OnFail::Retry { times: 3 },
            ),
            step(
                "Make the moves",
                "Carry out the plan, one move at a time. Edit files under `{{area}}` only. Do not change what the code does, its public names or its tests. Run `{{command}}` on its own as the last thing you do.",
                vec![passes("{{command}}"), Check::OnlyUnder { folder: "{{area}}".into() }],
                OnFail::Retry { times: 3 },
            ),
            step(
                "Types still hold",
                "Read your own diff once. Remove leftovers: unused imports, dead code, comments about the change. If there are none, say so and change nothing.",
                vec![Check::Typecheck],
                OnFail::Retry { times: 2 },
            ),
        ],
        limits: limits(4.0, 45.0, 12),
    }
}

fn stranger() -> Playbook {
    Playbook {
        name: "Review your own diff as a stranger".into(),
        about: "The agent reads its change as if someone else wrote it, then proves or drops each finding.".into(),
        variables: vec![ask("command", "The command that has to pass at the end", "bun test")],
        steps: vec![
            step(
                "Read it cold",
                "Run `git diff` and read the whole change as if a stranger sent it and you have to answer for merging it. Do not defend it. Write a numbered list of what could be wrong: cases it misses, errors it hides, callers it breaks, claims the code does not support. For each one give the file, the line and the input that would show it. Change nothing.",
                vec![],
                OnFail::Stop,
            ),
            step(
                "Prove or drop",
                "Go through your list. For each point, prove it with a command, a test or the exact lines, or drop it and say why it does not hold. Write PROVEN or DROPPED beside each number. Change nothing yet. End with the words REVIEW COMPLETE.",
                vec![reply("REVIEW COMPLETE")],
                OnFail::Retry { times: 1 },
            ),
            step(
                "You choose",
                "List only the proven points, worst first, one line each, with the fix you would make.",
                vec![Check::AskMe { question: "Should the agent fix these?".into() }],
                OnFail::Stop,
            ),
            step(
                "Fix the proven ones",
                "Fix the proven points, worst first, and nothing else. Run `{{command}}` on its own as the last thing you do.",
                vec![passes("{{command}}")],
                OnFail::Retry { times: 3 },
            ),
        ],
        limits: limits(3.0, 40.0, 10),
    }
}

fn upgrade() -> Playbook {
    Playbook {
        name: "Upgrade a dependency".into(),
        about: "Reads what changed before it upgrades, then follows the breakage until types and tests hold.".into(),
        variables: vec![
            ask("package", "The package to upgrade", ""),
            ask("version", "The version to move to", "latest"),
            ask("command", "The command that has to pass", "bun test"),
        ],
        steps: vec![
            step(
                "Find what breaks",
                "We want to move `{{package}}` to {{version}}. Find the version in use now and every place in this project that uses it. Read the release notes or the changelog between the two versions. List the breaking changes that touch our uses, and say so if you could not find the notes. Change nothing yet.",
                vec![Check::AskMe { question: "Go ahead with the upgrade?".into() }],
                OnFail::Stop,
            ),
            step(
                "Upgrade",
                "Upgrade `{{package}}` to {{version}} with the project's own package manager, so the lock file follows. Upgrade nothing else. Then adapt the code to the breaking changes you listed. Do not pin old types, add casts or turn a rule off to get past an error.",
                vec![Check::Typecheck],
                OnFail::Retry { times: 4 },
            ),
            step(
                "Prove it works",
                "Run `{{command}}` on its own. If something fails because of the upgrade, fix our use of the package and run it again as the last thing you do.",
                vec![passes("{{command}}")],
                OnFail::Retry { times: 4 },
            ),
            step(
                "Write it down",
                "Write a short note for the commit: old and new version, what we had to change and why, and what to watch after release. Change nothing.",
                vec![],
                OnFail::Stop,
            ),
        ],
        limits: limits(5.0, 60.0, 14),
    }
}

#[cfg(test)]
mod tests {
    use super::super::BUILT_IN;
    use super::*;

    #[test]
    fn every_shipped_playbook_can_run_and_declares_what_it_uses() {
        for book in all() {
            assert_eq!(book.problem(), None, "{}", book.name);
            let used = book.used();
            for variable in &used {
                assert!(!variable.hint.is_empty(), "{} uses an undeclared {}", book.name, variable.name);
                assert!(!BUILT_IN.iter().any(|(name, _)| *name == variable.name));
            }
            assert_eq!(used.len(), book.variables.len(), "{} declares a variable it does not use", book.name);
            assert!(book.limits.rounds.is_some_and(|rounds| rounds as usize > book.steps.len()));
        }
    }
}
