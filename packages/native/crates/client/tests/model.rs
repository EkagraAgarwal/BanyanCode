//! Wire types read from a server that is newer than this app.

use banyan_client::{Message, MessageBody, Outcome, SessionInfo};
use serde_json::json;

#[test]
fn an_unknown_outcome_does_not_hide_its_session() {
    let session: SessionInfo =
        serde_json::from_value(json!({ "id": "s", "title": "kept", "outcome": "evaporated" })).unwrap();
    assert_eq!((session.title.as_deref(), session.outcome), (Some("kept"), None));
    let failed: SessionInfo = serde_json::from_value(json!({ "id": "s", "outcome": "failed" })).unwrap();
    assert_eq!(failed.outcome, Some(Outcome::Failed));
    let idle: Message = serde_json::from_value(json!({ "id": "m", "type": "idle", "outcome": "evaporated" })).unwrap();
    assert_eq!(idle.body, MessageBody::Idle { outcome: None, error: None });
}
