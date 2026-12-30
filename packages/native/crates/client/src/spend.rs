//! What a session and its agents may cost, from the spending plugin's calls and events.

use serde_json::Value;

use crate::Id;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LimitSource {
    /// Set for this session only.
    Session,
    /// From the settings file, for every session.
    Config,
    #[default]
    None,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spend {
    pub root: Id,
    pub spent: f64,
    pub limit: Option<f64>,
    pub source: LimitSource,
    /// Agents that finished their step and wait because the limit is reached.
    pub waiting: Vec<Id>,
}

impl Spend {
    /// None for an answer that does not say which session it is about.
    pub fn parse(value: &Value) -> Option<Self> {
        let amount = |key: &str| value.get(key).and_then(Value::as_f64).filter(|amount| *amount >= 0.0);
        let waiting = value.get("waiting").and_then(Value::as_array);
        Some(Self {
            root: value.get("rootSessionID")?.as_str()?.into(),
            spent: amount("spent").unwrap_or(0.0),
            limit: amount("limit"),
            source: match value.get("source").and_then(Value::as_str) {
                Some("session") => LimitSource::Session,
                Some("config") => LimitSource::Config,
                _ => LimitSource::None,
            },
            waiting: waiting.into_iter().flatten().filter_map(Value::as_str).map(Id::from).collect(),
        })
    }
}

/// How far one press moves a limit of this size, so a press always means something.
fn stride(limit: f64) -> f64 {
    match limit {
        limit if limit < 1.0 => 0.25,
        limit if limit < 5.0 => 0.5,
        limit if limit < 20.0 => 1.0,
        limit if limit < 100.0 => 5.0,
        _ => 25.0,
    }
}

/// The next round amount above a limit.
pub fn raised(limit: f64) -> f64 {
    let stride = stride(limit);
    ((limit / stride + 1e-6).floor() + 1.0) * stride
}

/// The next round amount below a limit. It never reaches zero, which would stop everything at once.
pub fn lowered(limit: f64) -> f64 {
    let stride = stride(limit - 1e-6);
    (((limit / stride - 1e-6).ceil() - 1.0) * stride).max(0.25)
}

/// A first limit to offer: a round amount with room for as much again as is spent, and no less than a dollar.
pub fn suggested(spent: f64) -> f64 {
    let aim = spent * 2.0;
    if aim < 1.0 { 1.0 } else { raised(aim - 1e-6) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_an_answer() {
        let spend = Spend::parse(&json!({
            "rootSessionID": "ses_1", "spent": 1.25, "limit": 5, "source": "session", "waiting": ["ses_2"]
        }))
        .unwrap();
        assert_eq!(spend.limit, Some(5.0));
        assert_eq!(spend.source, LimitSource::Session);
        assert_eq!(spend.waiting, [Id::from("ses_2")]);
    }

    #[test]
    fn no_limit_is_not_a_limit_of_zero() {
        let spend = Spend::parse(&json!({ "rootSessionID": "ses_1", "spent": 0, "limit": null, "source": "none" }));
        assert_eq!(spend.unwrap().limit, None);
        assert_eq!(Spend::parse(&json!({ "spent": 3 })), None);
        assert_eq!(Spend::parse(&Value::Null), None);
    }

    #[test]
    fn a_press_lands_on_round_amounts_both_ways() {
        let up: Vec<f64> = std::iter::successors(Some(0.25), |at| Some(raised(*at))).take(9).collect();
        assert_eq!(up, [0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5]);
        for pair in up.windows(2) {
            assert_eq!(lowered(pair[1]), pair[0]);
        }
        assert_eq!((raised(5.0), lowered(5.0)), (6.0, 4.5));
        assert_eq!((raised(20.0), lowered(20.0)), (25.0, 19.0));
        // An amount typed by hand joins the round ones.
        assert_eq!((raised(1.37), lowered(1.37)), (1.5, 1.0));
        assert_eq!(lowered(0.25), 0.25);
    }

    #[test]
    fn a_first_limit_leaves_room() {
        assert_eq!(suggested(0.0), 1.0);
        assert_eq!(suggested(1.2), 2.5);
        assert!(suggested(37.0) >= 74.0);
    }
}
