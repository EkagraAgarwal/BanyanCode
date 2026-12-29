//! The goal plugin's state, decoded leniently from its RPC output and events.

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoalStatus {
    Active,
    Paused,
    Complete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoalState {
    pub objective: String,
    pub status: GoalStatus,
    pub reason: Option<String>,
    pub rounds: u32,
    pub max_rounds: u32,
}

impl GoalState {
    pub fn label(&self) -> &'static str {
        match self.status {
            GoalStatus::Active => "Goal",
            GoalStatus::Paused => "Goal paused",
            GoalStatus::Complete => "Goal met",
        }
    }
}

/// A null, a missing field or a field of the wrong type gives no goal instead of an error.
pub fn parse_goal(value: &Value) -> Option<GoalState> {
    let object = value.as_object()?;
    let objective = object.get("objective")?.as_str()?.trim();
    if objective.is_empty() {
        return None;
    }
    let status = match object.get("status")?.as_str()? {
        "active" => GoalStatus::Active,
        "paused" => GoalStatus::Paused,
        "complete" => GoalStatus::Complete,
        _ => return None,
    };
    Some(GoalState {
        objective: objective.to_owned(),
        status,
        reason: object
            .get("reason")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned),
        rounds: count(object.get("rounds")),
        max_rounds: count(object.get("maxRounds")),
    })
}

fn count(value: Option<&Value>) -> u32 {
    value.and_then(Value::as_u64).and_then(|value| u32::try_from(value).ok()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_a_goal() {
        let goal = parse_goal(&json!({
            "id": "g1",
            "objective": " Ship the thing ",
            "status": "paused",
            "reason": " waiting on review ",
            "rounds": 2,
            "maxRounds": 5,
            "updatedAt": 10
        }))
        .unwrap();
        assert_eq!(goal.objective, "Ship the thing");
        assert_eq!(goal.status, GoalStatus::Paused);
        assert_eq!(goal.reason.as_deref(), Some("waiting on review"));
        assert_eq!(goal.rounds, 2);
        assert_eq!(goal.max_rounds, 5);
        assert_eq!(goal.label(), "Goal paused");
    }

    #[test]
    fn odd_answers_give_no_goal() {
        assert_eq!(parse_goal(&Value::Null), None);
        assert_eq!(parse_goal(&json!("goal")), None);
        assert_eq!(parse_goal(&json!({})), None);
        assert_eq!(parse_goal(&json!({ "objective": "x" })), None);
        assert_eq!(parse_goal(&json!({ "objective": "x", "status": "unknown" })), None);
        assert_eq!(parse_goal(&json!({ "objective": 3, "status": "active" })), None);
        assert_eq!(parse_goal(&json!({ "objective": "  ", "status": "active" })), None);
        let goal = parse_goal(
            &json!({ "objective": "x", "status": "complete", "rounds": "two", "maxRounds": -1, "reason": 5 }),
        );
        assert_eq!(
            goal,
            Some(GoalState {
                objective: "x".into(),
                status: GoalStatus::Complete,
                reason: None,
                rounds: 0,
                max_rounds: 0,
            })
        );
    }
}
