//! The server event stream.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use crate::model::Millis;

/// One event as the server frames it. The payload stays raw: the store reads only the fields it needs.
#[derive(Clone, Debug, Deserialize)]
pub struct Event {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub created: Millis,
    #[serde(default)]
    pub data: Arc<Value>,
    #[serde(default)]
    pub location: Option<crate::model::Location>,
}

impl Event {
    pub fn str(&self, key: &str) -> Option<&str> {
        self.data.get(key)?.as_str()
    }

    pub fn f64(&self, key: &str) -> Option<f64> {
        self.data.get(key)?.as_f64()
    }

    /// The value under `key`, or null.
    pub fn payload(&self, key: &str) -> Value {
        self.data.get(key).cloned().unwrap_or(Value::Null)
    }
}

/// What the stream task sends to the app.
#[derive(Clone, Debug)]
pub enum StreamItem {
    /// (Re)connected: state may have moved on, so refetch what is on screen.
    Connected,
    Event(Event),
    /// The connection dropped; the task keeps retrying.
    Disconnected { reason: String },
}
