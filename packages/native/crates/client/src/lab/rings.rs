//! A session cut into turns: one message of the user and all the work until the next.

use crate::model::{Message, MessageBody, Millis, Outcome, Part, ToolKind, ToolState};

/// The tool with which an agent asks the user something.
const QUESTION: &str = "question";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Call {
    pub kind: ToolKind,
    pub failed: bool,
    /// The agent stopped to ask the user.
    pub asked: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Turn {
    /// What the user wrote. Empty when the loaded messages begin in the middle of a turn.
    pub text: String,
    pub start: Millis,
    /// The last thing that finished in it.
    pub end: Millis,
    /// In the order they were made.
    pub calls: Vec<Call>,
    pub cost: f64,
    pub tokens: f64,
    /// The turn itself stopped with an error, beyond any failed call.
    pub broke: bool,
    /// Made up for the demo.
    pub sample: bool,
}

impl Turn {
    pub fn failed(&self) -> usize {
        self.calls.iter().filter(|call| call.failed).count()
    }

    pub fn asked(&self) -> usize {
        self.calls.iter().filter(|call| call.asked).count()
    }

    /// The first words of the message, on one line.
    pub fn words(&self, most: usize) -> String {
        let line = self.text.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.chars().count() <= most {
            return line;
        }
        let cut: String = line.chars().take(most).collect();
        let whole = cut.rsplit_once(' ').map_or(cut.as_str(), |(whole, _)| whole);
        format!("{}...", whole.trim_end_matches([',', '.', ':']))
    }
}

/// The turns of a transcript up to `moment`, oldest first.
pub fn turns(messages: &[Message], moment: Option<Millis>) -> Vec<Turn> {
    let seen = |at: Millis| moment.is_none_or(|moment| at <= moment);
    let mut turns: Vec<Turn> = Vec::new();
    for message in messages.iter().filter(|message| seen(message.time.created)) {
        let at = message.time.created;
        if let MessageBody::User { text, .. } = &message.body {
            turns.push(Turn { text: text.clone(), start: at, end: at, ..Turn::default() });
            continue;
        }
        if turns.is_empty() {
            turns.push(Turn { start: at, end: at, ..Turn::default() });
        }
        let Some(turn) = turns.last_mut() else { continue };
        if let MessageBody::Idle { outcome: Some(Outcome::Failed), .. } = &message.body {
            turn.broke = true;
        }
        let MessageBody::Assistant(assistant) = &message.body else { continue };
        for part in &assistant.content {
            let Part::Tool(tool) = part else { continue };
            if !seen(tool.time.created) {
                continue;
            }
            let done = tool.time.completed.filter(|done| seen(*done));
            turn.end = turn.end.max(tool.time.created).max(done.unwrap_or(0.0));
            let asked = tool.name == QUESTION;
            let failed = !asked && done.is_some() && matches!(tool.state, ToolState::Error { .. });
            turn.calls.push(Call { kind: ToolKind::of(&tool.name), failed, asked });
        }
        // Money and tokens are only known once the step is over.
        let Some(done) = message.time.completed.filter(|done| seen(*done)) else { continue };
        turn.end = turn.end.max(done);
        turn.cost += assistant.cost.unwrap_or(0.0);
        turn.tokens += assistant.tokens.map_or(0.0, |tokens| tokens.total());
        turn.broke |= assistant.error.is_some();
    }
    turns
}

fn times(count: usize, one: &str, many: &str) -> String {
    if count == 1 { format!("1 {one}") } else { format!("{count} {many}") }
}

/// What the rings show, in one or two plain sentences.
pub fn story(turns: &[Turn]) -> String {
    let steps: usize = turns.iter().map(|turn| turn.calls.len()).sum();
    let failures: usize = turns.iter().map(Turn::failed).sum();
    let asked: usize = turns.iter().map(Turn::asked).sum();
    // The first of equals, because the earlier turn is the more surprising one.
    let most = |count: fn(&Turn) -> usize| {
        turns
            .iter()
            .enumerate()
            .rev()
            .max_by_key(|(_, turn)| count(turn))
            .map_or((0, 0), |(ix, turn)| (ix + 1, count(turn)))
    };
    let mut parts = Vec::new();
    match turns.len() {
        0 => return "No turns yet. The first message you send starts the first ring.".into(),
        1 if steps == 0 => return "One turn so far, and no steps in it yet.".into(),
        1 => parts.push(format!("One turn so far, with {}.", times(steps, "step", "steps"))),
        count if steps == 0 => parts.push(format!("{count} turns of talk, and no tool was used.")),
        count => {
            let (turn, top) = most(|turn| turn.calls.len());
            parts.push(format!("{count} turns. Turn {turn} did the most, with {top} of {steps} steps."));
        }
    }
    if steps > 0 {
        let (turn, top) = most(Turn::failed);
        parts.push(match failures {
            0 => "Nothing failed.".into(),
            _ if turns.len() == 1 => format!("{} failed.", times(failures, "of them", "of them")),
            1 => format!("The one failure is in turn {turn}."),
            _ if top == failures => format!("All {failures} failures are in turn {turn}."),
            _ if top * 2 > failures => format!("Failures cluster in turn {turn}, with {top} of {failures}."),
            _ => {
                let hurt = turns.iter().filter(|turn| turn.failed() > 0).count();
                format!("The {failures} failures are spread over {hurt} turns.")
            }
        });
    }
    if asked > 0 {
        parts.push(format!(
            "It stopped to ask you {}.",
            if asked == 1 { "once".into() } else { format!("{asked} times") }
        ));
    }
    parts.join(" ")
}

/// Made-up earlier turns for the demo session, which has only one of its own.
pub fn demo(start: Millis) -> Vec<Turn> {
    // Letters: r read, s search, e edit, b shell, v verify, w web, a agent, q question. Capitals failed.
    const TURNS: [(&str, &str, f64); 8] = [
        ("What does harbor use for sign-in today? Just look, do not change anything.", "srrsr", 4.0),
        ("Write down how sessions are created and where they end.", "rrre", 5.0),
        ("Rename the session helpers so the names say what they do.", "sreeqeeev", 14.0),
        ("Now move the cookie settings into one file.", "rreeVev", 9.0),
        ("Tests hang on CI since the last change, find out why.", "bBrBsrBBerBVbeBev", 31.0),
        ("Thanks. Add a test that would have caught it.", "rev", 6.0),
        ("Compare passkey libraries we could use and tell me which one you would pick.", "wwwswrwqw", 12.0),
        ("Prepare the database for storing passkeys.", "rseeebBev", 16.0),
    ];
    let mut at = start - 130.0 * 60_000.0;
    TURNS
        .iter()
        .map(|(text, calls, minutes)| {
            let begun = at;
            at += (minutes + 3.0) * 60_000.0;
            let call = |letter: char| Call {
                kind: match letter.to_ascii_lowercase() {
                    'r' => ToolKind::Read,
                    's' => ToolKind::Search,
                    'e' => ToolKind::Edit,
                    'b' => ToolKind::Shell,
                    'v' => ToolKind::Verify,
                    'w' => ToolKind::Web,
                    'a' => ToolKind::Agent,
                    _ => ToolKind::Other,
                },
                failed: letter.is_ascii_uppercase(),
                asked: letter == 'q',
            };
            let calls: Vec<Call> = calls.chars().map(call).collect();
            let tokens = 9_000.0 + calls.len() as f64 * 11_500.0;
            Turn {
                text: (*text).to_owned(),
                start: begun,
                end: begun + minutes * 60_000.0,
                calls,
                cost: tokens * 2.4 / 1e6,
                tokens,
                broke: false,
                sample: true,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn transcript() -> Vec<Message> {
        let user =
            |id: &str, at: f64, text: &str| json!({"id": id, "type": "user", "text": text, "time": {"created": at}});
        let tool = |id: &str, name: &str, status: &str, at: f64| json!({"type": "tool", "id": id, "name": name, "state": {"status": status}, "time": {"created": at, "completed": at + 5.0}});
        let work = |id: &str, at: f64, done: f64, content: Vec<serde_json::Value>| {
            json!({"id": id, "type": "assistant", "agent": "a", "model": {"id": "m", "providerID": "p"}, "content": content, "cost": 0.5,
                "tokens": {"input": 100.0, "output": 10.0}, "time": {"created": at, "completed": done}})
        };
        let all = vec![
            work("m0", 1.0, 5.0, vec![]),
            user("u1", 10.0, "First   ask,\nin two lines"),
            work("m1", 11.0, 40.0, vec![tool("a", "read", "completed", 12.0), tool("b", "shell", "error", 20.0)]),
            work("m2", 41.0, 60.0, vec![tool("c", "question", "error", 45.0)]),
            user("u2", 100.0, "Second"),
            work("m3", 101.0, 140.0, vec![tool("d", "edit", "completed", 110.0)]),
        ];
        all.into_iter().map(|message| serde_json::from_value(message).unwrap()).collect()
    }

    #[test]
    fn a_turn_runs_until_the_next_message() {
        let turns = turns(&transcript(), None);
        assert_eq!(turns.iter().map(|turn| turn.calls.len()).collect::<Vec<_>>(), [0, 3, 1]);
        assert_eq!((turns[1].failed(), turns[1].asked()), (1, 1));
        assert_eq!((turns[1].start, turns[1].end, turns[1].cost), (10.0, 60.0, 1.0));
        assert_eq!(turns[1].words(40), "First ask, in two lines");
        assert_eq!(turns[1].words(14), "First ask, in...");
    }

    #[test]
    fn the_past_knows_nothing_newer() {
        let past = turns(&transcript(), Some(22.0));
        assert_eq!(past.len(), 2);
        // The second call had begun, but nobody knew yet that it would fail.
        assert_eq!((past[1].calls.len(), past[1].failed(), past[1].cost), (2, 0, 0.0));
        assert!(past.iter().all(|turn| turn.end <= 22.0));
        assert!(turns(&transcript(), Some(0.0)).is_empty());
    }

    #[test]
    fn the_story_names_the_busiest_and_the_worst_turn() {
        let demo = demo(1e9);
        assert_eq!(
            story(&demo),
            "8 turns. Turn 5 did the most, with 17 of 63 steps. Failures cluster in turn 5, with 7 of 9. It stopped to ask you 2 times."
        );
        assert_eq!(story(&demo[..1]), "One turn so far, with 5 steps. Nothing failed.");
        assert_eq!(
            story(&demo[3..5]),
            "2 turns. Turn 2 did the most, with 17 of 24 steps. Failures cluster in turn 2, with 7 of 8."
        );
        assert!(story(&[]).starts_with("No turns"));
        assert!(demo.windows(2).all(|pair| pair[0].end < pair[1].start) && demo.last().unwrap().end < 1e9);
    }
}
