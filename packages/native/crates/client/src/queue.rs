//! Agents the lead has asked for that wait for a free slot, from the mesh plugin.

use serde_json::Value;

use crate::{Id, Millis};

#[derive(Clone, Debug, PartialEq)]
pub struct Waiter {
    /// The tool call that asked for it.
    pub call: String,
    /// The session that asked for it.
    pub session: Id,
    pub agent: String,
    /// What it is for, in a few words.
    pub task: Option<String>,
    pub since: Millis,
}

/// Oldest first, as the service gives them. An entry without its call or session is left out.
pub fn parse(value: &Value) -> Vec<Waiter> {
    let text = |entry: &Value, key: &str| {
        entry.get(key).and_then(Value::as_str).filter(|text| !text.trim().is_empty()).map(str::to_owned)
    };
    let waiting = value.get("waiting").and_then(Value::as_array).into_iter().flatten();
    waiting
        .filter_map(|entry| {
            Some(Waiter {
                call: text(entry, "callID")?,
                session: text(entry, "sessionID")?.as_str().into(),
                agent: text(entry, "agent").unwrap_or_else(|| "agent".to_owned()),
                task: text(entry, "description"),
                since: entry.get("since").and_then(Value::as_f64).unwrap_or(0.0),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_what_the_service_says() {
        let waiting = parse(&json!({ "waiting": [
            { "callID": "call_1", "sessionID": "ses_1", "agent": "coder", "description": "Write the tests", "since": 12 },
            { "callID": "call_2", "sessionID": "ses_1", "agent": "scout", "description": " ", "since": 20 },
            { "agent": "coder" },
        ] }));
        assert_eq!(waiting.len(), 2);
        assert_eq!((waiting[0].task.as_deref(), waiting[0].since), (Some("Write the tests"), 12.0));
        assert_eq!((waiting[1].agent.as_str(), waiting[1].task.as_deref()), ("scout", None));
        assert_eq!(parse(&Value::Null), []);
    }
}
