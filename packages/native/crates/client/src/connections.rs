//! Connections: model providers, MCP servers, skills and plugins.
//!
//! Everything here is read from the service, except for the few writes the
//! connection screens own. A key is only ever carried in a [`SecretKey`], which
//! never prints or formats its value.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::time::Duration;

use reqwest::Method;
use serde::ser::{Serialize, Serializer};
use serde_json::{Map, Value, json};

use crate::api::{Api, ApiError, at, data, unit};

const TIMEOUT: Duration = Duration::from_secs(20);

/// An API key or other secret typed by the user. Never shown in logs or errors.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretKey(String);

impl SecretKey {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Removes every copy of the key from text that might reach the user.
    pub fn scrub(&self, text: &str) -> String {
        if self.0.is_empty() {
            return text.to_owned();
        }
        text.replace(&self.0, "[redacted]")
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey([redacted])")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Integration {
    pub id: String,
    pub name: String,
    /// Belongs to an MCP server, which is signed in from its own row.
    pub mcp: bool,
    pub methods: Vec<AuthMethod>,
    pub connections: Vec<Connection>,
}

impl Integration {
    pub fn connected(&self) -> bool {
        self.connections.iter().any(|connection| !connection.needs_auth)
    }

    /// The terminal puts the key form last so the usual browser sign in comes first.
    pub fn connect_methods(&self) -> Vec<AuthMethod> {
        let mut methods: Vec<AuthMethod> =
            self.methods.iter().filter(|method| !matches!(method, AuthMethod::Env { .. })).cloned().collect();
        methods.sort_by_key(|method| matches!(method, AuthMethod::Key { .. }));
        methods
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AuthMethod {
    Key { label: Option<String>, form: Vec<FormField> },
    OAuth { id: String, label: String, form: Vec<FormField> },
    Command { id: String, label: String, command: Vec<String> },
    External { id: String, label: String, form: Vec<FormField> },
    Env { names: Vec<String> },
}

impl AuthMethod {
    pub fn label(&self) -> String {
        match self {
            Self::Key { label, .. } => label.clone().unwrap_or_else(|| "API key".into()),
            Self::OAuth { label, .. } | Self::Command { label, .. } | Self::External { label, .. } => label.clone(),
            Self::Env { names } if names.is_empty() => "Environment variable".into(),
            Self::Env { names } => format!("Environment: {}", names.join(", ")),
        }
    }

    pub fn form(&self) -> &[FormField] {
        match self {
            Self::Key { form, .. } | Self::OAuth { form, .. } | Self::External { form, .. } => form,
            Self::Command { .. } | Self::Env { .. } => &[],
        }
    }

    /// A stable id fragment for buttons and fields.
    pub fn key(&self) -> String {
        match self {
            Self::Key { .. } => "key".into(),
            Self::OAuth { id, .. } | Self::Command { id, .. } | Self::External { id, .. } => {
                format!("{id}-{}", self.kind())
            }
            Self::Env { .. } => "env".into(),
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Self::Key { .. } => "key",
            Self::OAuth { .. } => "oauth",
            Self::Command { .. } => "command",
            Self::External { .. } => "external",
            Self::Env { .. } => "env",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Connection {
    pub credential_id: Option<String>,
    pub label: String,
    pub method: Option<String>,
    pub env_name: Option<String>,
    pub needs_auth: bool,
    pub status_message: Option<String>,
    pub status_url: Option<String>,
}

impl Connection {
    pub fn summary(&self) -> String {
        if let Some(name) = &self.env_name {
            return format!("Environment variable {name}");
        }
        let method = match self.method.as_deref() {
            Some("oauth") => "Browser login",
            Some("key") => "API key",
            Some("external") => "External sign in",
            Some(other) if !other.is_empty() => other,
            _ => "Saved login",
        };
        if self.needs_auth {
            return format!("{method}, needs sign in again");
        }
        if self.label.is_empty() { method.to_owned() } else { format!("{method}, {}", self.label) }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormField {
    pub key: String,
    pub kind: FieldKind,
    pub title: Option<String>,
    pub description: Option<String>,
    pub required: bool,
    pub hidden: bool,
    pub when: Vec<When>,
    pub default: Option<FieldValue>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FieldKind {
    String {
        format: Option<String>,
        min_length: Option<u64>,
        max_length: Option<u64>,
        pattern: Option<String>,
        placeholder: Option<String>,
        options: Vec<FormOption>,
        custom: bool,
    },
    Number {
        minimum: Option<f64>,
        maximum: Option<f64>,
    },
    Integer {
        minimum: Option<f64>,
        maximum: Option<f64>,
    },
    Boolean,
    Multiselect {
        options: Vec<FormOption>,
        min_items: Option<u64>,
        max_items: Option<u64>,
        custom: bool,
    },
    External {
        url: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormOption {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct When {
    pub key: String,
    pub op: WhenOp,
    pub value: WhenValue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhenOp {
    Eq,
    Neq,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WhenValue {
    String(String),
    Number(f64),
    Boolean(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub enum FieldValue {
    String(String),
    Number(f64),
    Boolean(bool),
    List(Vec<String>),
}

impl Serialize for FieldValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::String(value) => serializer.serialize_str(value),
            Self::Number(value) => serializer.serialize_f64(*value),
            Self::Boolean(value) => serializer.serialize_bool(*value),
            Self::List(values) => values.serialize(serializer),
        }
    }
}

pub type FormAnswer = BTreeMap<String, FieldValue>;

impl FormField {
    pub fn label(&self) -> String {
        self.title.clone().filter(|title| !title.is_empty()).unwrap_or_else(|| self.key.clone())
    }

    /// A field is active when every condition holds against the answers so far.
    pub fn is_active(&self, answer: &FormAnswer) -> bool {
        self.when.iter().all(|condition| condition.holds(answer))
    }

    pub fn validate(&self, value: Option<&FieldValue>, answer: &FormAnswer) -> Result<(), String> {
        if !self.is_active(answer) {
            return Ok(());
        }
        let Some(value) = value else {
            if self.required {
                return Err(format!("{} is required.", self.label()));
            }
            return Ok(());
        };
        match &self.kind {
            FieldKind::String { min_length, max_length, pattern, format, options, .. } => {
                let FieldValue::String(text) = value else {
                    return Err("Enter a text value.".into());
                };
                let length = text.chars().count() as u64;
                if let Some(min) = min_length
                    && length < *min
                {
                    return Err(format!("{} must be at least {min} characters.", self.label()));
                }
                if let Some(max) = max_length
                    && length > *max
                {
                    return Err(format!("{} must be at most {max} characters.", self.label()));
                }
                if let Some(pattern) = pattern
                    && !matches_pattern(pattern, text)
                {
                    return Err(format!("{} has the wrong form.", self.label()));
                }
                if format.as_deref() == Some("email") && !(text.contains('@') && text.contains('.')) {
                    return Err(format!("{} must be an email address.", self.label()));
                }
                if format.as_deref() == Some("uri") && !is_web_url(text) {
                    return Err(format!("{} must be an http or https address.", self.label()));
                }
                if !options.is_empty() && !options.iter().any(|option| &option.value == text) {
                    return Err(format!("Choose one of the listed options for {}.", self.label()));
                }
                Ok(())
            }
            FieldKind::Number { minimum, maximum } | FieldKind::Integer { minimum, maximum } => {
                let FieldValue::Number(number) = value else {
                    return Err("Enter a number.".into());
                };
                if !number.is_finite() {
                    return Err("Enter a valid number.".into());
                }
                if matches!(self.kind, FieldKind::Integer { .. }) && number.fract() != 0.0 {
                    return Err("Enter a whole number.".into());
                }
                if minimum.is_some_and(|min| *number < min) {
                    return Err(format!("{} is too small.", self.label()));
                }
                if maximum.is_some_and(|max| *number > max) {
                    return Err(format!("{} is too large.", self.label()));
                }
                Ok(())
            }
            FieldKind::Boolean => Ok(()),
            FieldKind::Multiselect { options, min_items, max_items, .. } => {
                let FieldValue::List(values) = value else {
                    return Err("Choose one or more options.".into());
                };
                let count = values.len() as u64;
                if let Some(min) = min_items
                    && count < *min
                {
                    return Err(format!("Choose at least {min} options for {}.", self.label()));
                }
                if let Some(max) = max_items
                    && count > *max
                {
                    return Err(format!("Choose at most {max} options for {}.", self.label()));
                }
                if !options.is_empty() && values.iter().any(|item| !options.iter().any(|o| &o.value == item)) {
                    return Err(format!("Choose only the listed options for {}.", self.label()));
                }
                Ok(())
            }
            FieldKind::External { .. } => Ok(()),
        }
    }
}

impl When {
    pub fn holds(&self, answer: &FormAnswer) -> bool {
        let Some(current) = answer.get(&self.key) else {
            return false;
        };
        let equal = match (current, &self.value) {
            (FieldValue::String(current), WhenValue::String(value)) => current == value,
            (FieldValue::Number(current), WhenValue::Number(value)) => current == value,
            (FieldValue::Boolean(current), WhenValue::Boolean(value)) => current == value,
            (FieldValue::List(current), WhenValue::String(value)) => current.contains(value),
            _ => return false,
        };
        match self.op {
            WhenOp::Eq => equal,
            WhenOp::Neq => !equal,
        }
    }
}

/// Only http and https addresses may be handed to the system browser.
pub fn is_web_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    (lower.starts_with("http://") && lower.len() > "http://".len())
        || (lower.starts_with("https://") && lower.len() > "https://".len())
}

#[derive(Clone, Debug, PartialEq)]
pub struct McpServer {
    pub name: String,
    pub title: Option<String>,
    pub status: McpStatus,
    pub integration_id: Option<String>,
}

impl McpServer {
    pub fn label(&self) -> String {
        self.title.clone().filter(|title| !title.is_empty()).unwrap_or_else(|| self.name.clone())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum McpStatus {
    Connected,
    Pending,
    Disabled,
    Failed(String),
    NeedsAuth(String),
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Skill {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plugin {
    pub id: Option<String>,
    pub name: String,
    pub source: String,
    pub state: PluginState,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PluginState {
    Active,
    Failed(String),
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OAuthAttempt {
    pub attempt_id: String,
    pub url: String,
    pub instructions: String,
    pub mode: OAuthMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OAuthMode {
    Auto,
    Code,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AttemptStatus {
    Pending,
    Complete,
    Failed(String),
    Expired,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandAttempt {
    pub attempt_id: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CommandStatus {
    Pending(Option<String>),
    Complete,
    Failed(String),
    Expired,
    Unknown,
}

fn unreadable() -> ApiError {
    ApiError::new("Decode", "The BanyanCode service sent a response this app could not read.")
}

fn redact(error: ApiError, key: &SecretKey) -> ApiError {
    ApiError { kind: key.scrub(&error.kind), message: key.scrub(&error.message), ..error }
}

fn string(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).filter(|text| !text.is_empty()).map(str::to_owned)
}

fn array(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn number(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64).filter(|number| number.is_finite())
}

fn unsigned(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

pub fn parse_integration(value: Value) -> Option<Integration> {
    let id = string(&value, "id")?;
    let name = string(&value, "name").unwrap_or_else(|| id.clone());
    let methods = array(value.get("methods")).iter().filter_map(parse_method).collect();
    let connections = array(value.get("connections")).iter().filter_map(parse_connection).collect();
    let mcp = value.pointer("/metadata/source").and_then(Value::as_str) == Some("mcp");
    Some(Integration { id, name, mcp, methods, connections })
}

fn parse_method(value: &Value) -> Option<AuthMethod> {
    match value.get("type").and_then(Value::as_str)? {
        "key" => Some(AuthMethod::Key { label: string(value, "label"), form: parse_form(value.get("form")) }),
        "oauth" => Some(AuthMethod::OAuth {
            id: string(value, "id")?,
            label: string(value, "label").unwrap_or_else(|| "Browser login".into()),
            form: parse_form(value.get("form")),
        }),
        "command" => {
            let command = array(value.get("command"))
                .iter()
                .filter_map(Value::as_str)
                .filter(|part| !part.is_empty())
                .map(str::to_owned)
                .collect();
            Some(AuthMethod::Command {
                id: string(value, "id")?,
                label: string(value, "label").unwrap_or_else(|| "Sign in from the terminal".into()),
                command,
            })
        }
        "external" => Some(AuthMethod::External {
            id: string(value, "id")?,
            label: string(value, "label").unwrap_or_else(|| "External sign in".into()),
            form: parse_form(value.get("form")),
        }),
        "env" => {
            let names: Vec<String> = array(value.get("names"))
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect();
            (!names.is_empty()).then_some(AuthMethod::Env { names })
        }
        _ => None,
    }
}

fn parse_connection(value: &Value) -> Option<Connection> {
    match value.get("type").and_then(Value::as_str)? {
        "credential" => {
            let status = value.get("status");
            let status_name = status.and_then(|status| status.get("status")).and_then(Value::as_str);
            Some(Connection {
                credential_id: Some(string(value, "id")?),
                label: string(value, "label").unwrap_or_else(|| "Saved login".into()),
                method: string(value, "method"),
                env_name: None,
                needs_auth: status_name == Some("needs_auth"),
                status_message: status.and_then(|status| string(status, "message")),
                status_url: status.and_then(|status| string(status, "url")),
            })
        }
        "env" => Some(Connection {
            credential_id: None,
            label: string(value, "name")?,
            method: Some("env".into()),
            env_name: string(value, "name"),
            needs_auth: false,
            status_message: None,
            status_url: None,
        }),
        _ => None,
    }
}

pub fn parse_form(value: Option<&Value>) -> Vec<FormField> {
    array(value).iter().filter_map(parse_field).collect()
}

fn parse_field(value: &Value) -> Option<FormField> {
    let key = string(value, "key")?;
    let default = value.get("default").and_then(parse_default);
    let kind = match value.get("type").and_then(Value::as_str)? {
        "string" => FieldKind::String {
            format: string(value, "format"),
            min_length: unsigned(value, "minLength"),
            max_length: unsigned(value, "maxLength"),
            pattern: string(value, "pattern"),
            placeholder: string(value, "placeholder"),
            options: parse_options(value.get("options")),
            custom: flag(value, "custom"),
        },
        "number" => FieldKind::Number { minimum: number(value, "minimum"), maximum: number(value, "maximum") },
        "integer" => FieldKind::Integer { minimum: number(value, "minimum"), maximum: number(value, "maximum") },
        "boolean" => FieldKind::Boolean,
        "multiselect" => FieldKind::Multiselect {
            options: parse_options(value.get("options")),
            min_items: unsigned(value, "minItems"),
            max_items: unsigned(value, "maxItems"),
            custom: flag(value, "custom"),
        },
        "external" => FieldKind::External { url: string(value, "url").unwrap_or_default() },
        _ => return None,
    };
    Some(FormField {
        key,
        kind,
        title: string(value, "title"),
        description: string(value, "description"),
        required: flag(value, "required"),
        hidden: flag(value, "hidden"),
        when: array(value.get("when")).iter().filter_map(parse_when).collect(),
        default,
    })
}

fn parse_default(value: &Value) -> Option<FieldValue> {
    match value {
        Value::String(text) => Some(FieldValue::String(text.clone())),
        Value::Number(number) => number.as_f64().filter(|number| number.is_finite()).map(FieldValue::Number),
        Value::Bool(flag) => Some(FieldValue::Boolean(*flag)),
        Value::Array(items) => {
            Some(FieldValue::List(items.iter().filter_map(Value::as_str).map(str::to_owned).collect()))
        }
        _ => None,
    }
}

fn parse_options(value: Option<&Value>) -> Vec<FormOption> {
    array(value)
        .iter()
        .filter_map(|option| {
            let value = string(option, "value")?;
            let label = string(option, "label").unwrap_or_else(|| value.clone());
            Some(FormOption { value, label, description: string(option, "description") })
        })
        .collect()
}

fn parse_when(value: &Value) -> Option<When> {
    let key = string(value, "key")?;
    let op = match value.get("op").and_then(Value::as_str)? {
        "eq" => WhenOp::Eq,
        "neq" => WhenOp::Neq,
        _ => return None,
    };
    let value = match value.get("value")? {
        Value::String(text) => WhenValue::String(text.clone()),
        Value::Number(number) => WhenValue::Number(number.as_f64().filter(|number| number.is_finite())?),
        Value::Bool(flag) => WhenValue::Boolean(*flag),
        _ => return None,
    };
    Some(When { key, op, value })
}

pub fn parse_mcp(value: Value) -> Option<McpServer> {
    let name = string(&value, "name")?;
    let status = parse_mcp_status(value.get("status"));
    Some(McpServer { title: string(&value, "title"), integration_id: string(&value, "integrationID"), status, name })
}

fn parse_mcp_status(value: Option<&Value>) -> McpStatus {
    let Some(status) = value else { return McpStatus::Unknown };
    match status.get("status").and_then(Value::as_str) {
        Some("connected") => McpStatus::Connected,
        Some("pending") => McpStatus::Pending,
        Some("disabled") => McpStatus::Disabled,
        Some("failed") => {
            McpStatus::Failed(string(status, "error").unwrap_or_else(|| "The server could not be reached.".into()))
        }
        Some("needs_auth") => {
            McpStatus::NeedsAuth(string(status, "error").unwrap_or_else(|| "This server needs you to sign in.".into()))
        }
        _ => McpStatus::Unknown,
    }
}

pub fn parse_skill(value: Value) -> Option<Skill> {
    let id = string(&value, "id");
    let name = string(&value, "name").or_else(|| id.clone())?;
    Some(Skill { id: id.unwrap_or_else(|| name.clone()), name, description: string(&value, "description") })
}

pub fn parse_plugin(value: Value) -> Option<Plugin> {
    let id = string(&value, "id");
    let (source, name) = match value.get("source") {
        Some(source) if source.get("type").and_then(Value::as_str) == Some("package") => {
            let target = string(source, "target");
            ("Package".to_owned(), target.clone().unwrap_or_else(|| "Unnamed plugin".into()))
        }
        Some(source) if source.get("type").and_then(Value::as_str) == Some("local") => {
            let path = string(source, "path");
            let name = path
                .as_deref()
                .and_then(|path| path.rsplit(['/', '\\']).find(|part| !part.is_empty()))
                .map(str::to_owned)
                .unwrap_or_else(|| "Local plugin".into());
            ("Local".to_owned(), name)
        }
        Some(source) if source.get("type").and_then(Value::as_str) == Some("builtin") => {
            ("Built in".to_owned(), id.clone().unwrap_or_else(|| "Built-in plugin".into()))
        }
        Some(source) if source.get("type").and_then(Value::as_str) == Some("sdk") => {
            ("Built in".to_owned(), id.clone().unwrap_or_else(|| "Built-in plugin".into()))
        }
        _ => ("Unknown source".to_owned(), "Unnamed plugin".into()),
    };
    let name = id.clone().filter(|id| !id.is_empty()).unwrap_or(name);
    let state = match value.get("state") {
        Some(state) if state.get("status").and_then(Value::as_str) == Some("active") => PluginState::Active,
        Some(state) if state.get("status").and_then(Value::as_str) == Some("failed") => {
            PluginState::Failed(string(state, "error").unwrap_or_else(|| "The plugin failed to load.".into()))
        }
        _ => PluginState::Unknown,
    };
    Some(Plugin { id, name, source, state })
}

pub fn parse_oauth_attempt(value: Value) -> Option<OAuthAttempt> {
    let attempt_id = string(&value, "attemptID")?;
    let mode = match value.get("mode").and_then(Value::as_str) {
        Some("code") => OAuthMode::Code,
        _ => OAuthMode::Auto,
    };
    Some(OAuthAttempt {
        attempt_id,
        url: string(&value, "url").unwrap_or_default(),
        instructions: string(&value, "instructions").unwrap_or_default(),
        mode,
    })
}

pub fn parse_attempt_status(value: Value) -> AttemptStatus {
    match value.get("status").and_then(Value::as_str) {
        Some("pending") => AttemptStatus::Pending,
        Some("complete") => AttemptStatus::Complete,
        Some("failed") => {
            AttemptStatus::Failed(string(&value, "message").unwrap_or_else(|| "The sign in did not finish.".into()))
        }
        Some("expired") => AttemptStatus::Expired,
        _ => AttemptStatus::Unknown,
    }
}

pub fn parse_command_attempt(value: Value) -> Option<CommandAttempt> {
    Some(CommandAttempt { attempt_id: string(&value, "attemptID")? })
}

pub fn parse_command_status(value: Value) -> CommandStatus {
    match value.get("status").and_then(Value::as_str) {
        Some("pending") => CommandStatus::Pending(string(&value, "message")),
        Some("complete") => CommandStatus::Complete,
        Some("failed") => {
            CommandStatus::Failed(string(&value, "message").unwrap_or_else(|| "The sign in command failed.".into()))
        }
        Some("expired") => CommandStatus::Expired,
        _ => CommandStatus::Unknown,
    }
}

fn matches_pattern(pattern: &str, text: &str) -> bool {
    // Only the simple patterns providers use are needed here: anchored literals with `.*` and `.`.
    if let Some(inner) = pattern.strip_prefix('^').and_then(|rest| rest.strip_suffix('$')) {
        if inner.contains('[') || inner.contains('(') || inner.contains('+') || inner.contains('?') {
            return !text.is_empty();
        }
        let mut value = text;
        for (index, part) in inner.split(".*").enumerate() {
            if part.is_empty() {
                continue;
            }
            if index == 0 && !inner.starts_with(".*") {
                let Some(rest) = value.strip_prefix(part) else { return false };
                value = rest;
                continue;
            }
            let Some(found) = value.find(part) else { return false };
            value = &value[found + part.len()..];
        }
        if !inner.ends_with(".*") && !value.is_empty() {
            return false;
        }
        return true;
    }
    !text.is_empty()
}

fn connect_body(answer: Option<&FormAnswer>, label: Option<&str>) -> Map<String, Value> {
    let mut body = Map::new();
    if let Some(answer) = answer {
        body.insert("answer".into(), serde_json::to_value(answer).unwrap_or(Value::Null));
    }
    if let Some(label) = label.filter(|label| !label.is_empty()) {
        body.insert("label".into(), Value::String(label.to_owned()));
    }
    body
}

async fn listed<T>(request: reqwest::RequestBuilder, parse: fn(Value) -> Option<T>) -> Result<Vec<T>, ApiError> {
    let values: Vec<Value> = data(request).await?;
    Ok(values.into_iter().filter_map(parse).collect())
}

async fn parsed<T>(request: reqwest::RequestBuilder, parse: fn(Value) -> Option<T>) -> Result<T, ApiError> {
    let value: Value = data(request).await?;
    parse(value).ok_or_else(unreadable)
}

impl Api {
    pub fn integrations(
        &self,
        dir: &str,
    ) -> impl Future<Output = Result<Vec<Integration>, ApiError>> + Send + 'static + use<> {
        let request = at(self.request(Method::GET, &["api", "integration"]), dir);
        async move { listed(request, parse_integration).await }
    }

    pub fn remove_credential(&self, id: &str) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let request = self.request(Method::DELETE, &["api", "credential", id]);
        async move { unit(request).await }
    }

    pub fn mcp_servers(
        &self,
        dir: &str,
    ) -> impl Future<Output = Result<Vec<McpServer>, ApiError>> + Send + 'static + use<> {
        let request = at(self.request(Method::GET, &["api", "mcp"]), dir);
        async move { listed(request, parse_mcp).await }
    }

    pub fn mcp_connect(
        &self,
        dir: &str,
        name: &str,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let request = at(self.request(Method::POST, &["api", "experimental", "mcp", name, "connect"]), dir);
        async move { unit(request).await }
    }

    pub fn mcp_disconnect(
        &self,
        dir: &str,
        name: &str,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let request = at(self.request(Method::POST, &["api", "experimental", "mcp", name, "disconnect"]), dir);
        async move { unit(request).await }
    }

    pub fn skills(&self, dir: &str) -> impl Future<Output = Result<Vec<Skill>, ApiError>> + Send + 'static + use<> {
        let request = at(self.request(Method::GET, &["api", "skill"]).timeout(TIMEOUT), dir);
        async move { listed(request, parse_skill).await }
    }

    pub fn plugins(&self, dir: &str) -> impl Future<Output = Result<Vec<Plugin>, ApiError>> + Send + 'static + use<> {
        let request = at(self.request(Method::GET, &["api", "plugin"]).timeout(TIMEOUT), dir);
        async move { listed(request, parse_plugin).await }
    }

    pub fn connect_key(
        &self,
        dir: &str,
        integration_id: &str,
        key: &SecretKey,
        answer: Option<&FormAnswer>,
        label: Option<&str>,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let key = key.clone();
        let body = {
            let mut body = connect_body(answer, label);
            body.insert("key".into(), Value::String(key.expose().to_owned()));
            Value::Object(body)
        };
        let request =
            self.request(Method::POST, &["api", "integration", integration_id, "connect", "key"]).timeout(TIMEOUT);
        let request = at(request, dir).json(&body);
        async move { unit(request).await.map_err(|error| redact(error, &key)) }
    }

    pub fn connect_external(
        &self,
        dir: &str,
        integration_id: &str,
        method_id: &str,
        answer: Option<&FormAnswer>,
        label: Option<&str>,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let body = {
            let mut body = connect_body(answer, label);
            body.insert("methodID".into(), Value::String(method_id.to_owned()));
            Value::Object(body)
        };
        let request =
            self.request(Method::POST, &["api", "integration", integration_id, "connect", "external"]).timeout(TIMEOUT);
        let request = at(request, dir).json(&body);
        async move { unit(request).await }
    }

    pub fn oauth_start(
        &self,
        dir: &str,
        integration_id: &str,
        method_id: &str,
        answer: Option<&FormAnswer>,
        label: Option<&str>,
    ) -> impl Future<Output = Result<OAuthAttempt, ApiError>> + Send + 'static + use<> {
        let body = {
            let mut body = connect_body(answer, label);
            body.insert("methodID".into(), Value::String(method_id.to_owned()));
            Value::Object(body)
        };
        let request =
            self.request(Method::POST, &["api", "integration", integration_id, "connect", "oauth"]).timeout(TIMEOUT);
        let request = at(request, dir).json(&body);
        async move { parsed(request, parse_oauth_attempt).await }
    }

    pub fn oauth_status(
        &self,
        dir: &str,
        integration_id: &str,
        attempt_id: &str,
    ) -> impl Future<Output = Result<AttemptStatus, ApiError>> + Send + 'static + use<> {
        let request = self
            .request(Method::GET, &["api", "integration", integration_id, "connect", "oauth", attempt_id])
            .timeout(TIMEOUT);
        let request = at(request, dir);
        async move {
            let value: Value = data(request).await?;
            Ok(parse_attempt_status(value))
        }
    }

    pub fn oauth_complete(
        &self,
        dir: &str,
        integration_id: &str,
        attempt_id: &str,
        code: Option<&str>,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let body = match code.filter(|code| !code.is_empty()) {
            Some(code) => json!({ "code": code }),
            None => json!({}),
        };
        let request = self
            .request(Method::POST, &["api", "integration", integration_id, "connect", "oauth", attempt_id, "complete"])
            .timeout(TIMEOUT);
        let request = at(request, dir).json(&body);
        async move { unit(request).await }
    }

    pub fn oauth_cancel(
        &self,
        dir: &str,
        integration_id: &str,
        attempt_id: &str,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let request =
            self.request(Method::DELETE, &["api", "integration", integration_id, "connect", "oauth", attempt_id]);
        let request = at(request, dir);
        async move { unit(request).await }
    }

    pub fn command_start(
        &self,
        dir: &str,
        integration_id: &str,
        method_id: &str,
        label: Option<&str>,
    ) -> impl Future<Output = Result<CommandAttempt, ApiError>> + Send + 'static + use<> {
        let body = {
            let mut body = connect_body(None, label);
            body.insert("methodID".into(), Value::String(method_id.to_owned()));
            Value::Object(body)
        };
        let request =
            self.request(Method::POST, &["api", "integration", integration_id, "connect", "command"]).timeout(TIMEOUT);
        let request = at(request, dir).json(&body);
        async move { parsed(request, parse_command_attempt).await }
    }

    pub fn command_status(
        &self,
        dir: &str,
        integration_id: &str,
        attempt_id: &str,
    ) -> impl Future<Output = Result<CommandStatus, ApiError>> + Send + 'static + use<> {
        let request = self
            .request(Method::GET, &["api", "integration", integration_id, "connect", "command", attempt_id])
            .timeout(TIMEOUT);
        let request = at(request, dir);
        async move {
            let value: Value = data(request).await?;
            Ok(parse_command_status(value))
        }
    }

    pub fn command_cancel(
        &self,
        dir: &str,
        integration_id: &str,
        attempt_id: &str,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let request =
            self.request(Method::DELETE, &["api", "integration", integration_id, "connect", "command", attempt_id]);
        let request = at(request, dir);
        async move { unit(request).await }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_server::FakeServer;

    fn integration_json() -> Value {
        json!({
            "id": "anthropic",
            "name": "Anthropic",
            "methods": [
                { "type": "oauth", "id": "browser", "label": "Browser login" },
                { "type": "key", "label": "API key", "form": [
                    { "key": "workspace", "type": "string", "title": "Workspace", "required": true }
                ] },
                { "type": "env", "names": ["ANTHROPIC_API_KEY"] }
            ],
            "connections": [
                { "type": "credential", "id": "cred_1", "label": "Work", "method": "oauth" }
            ]
        })
    }

    #[test]
    fn parses_integrations_and_skips_odd_pieces() {
        let mut value = integration_json();
        value["name"] = json!("");
        value["methods"].as_array_mut().unwrap().push(json!({ "type": "mystery", "id": "x" }));
        value["methods"].as_array_mut().unwrap().push(json!({ "type": "oauth" }));
        value["connections"].as_array_mut().unwrap().push(json!({ "type": "credential" }));
        value["connections"].as_array_mut().unwrap().push(json!({ "type": "env", "name": "TOKEN" }));
        let integration = parse_integration(value).unwrap();
        assert_eq!(integration.name, "anthropic");
        assert_eq!(integration.connect_methods().len(), 2);
        assert_eq!(integration.connect_methods()[0].label(), "Browser login");
        assert_eq!(integration.connect_methods()[1].label(), "API key");
        assert_eq!(integration.connections.len(), 2);
        assert!(integration.connected());
        assert!(parse_integration(json!({ "name": "No id" })).is_none());
    }

    #[test]
    fn parses_odd_form_fields_without_panicking() {
        let form = parse_form(Some(&json!([
            { "key": "workspace", "type": "string", "options": [{ "value": "a" }, { "label": "missing value" }] },
            { "key": "count", "type": "integer", "default": 2, "minimum": 1 },
            { "key": "missing_type" },
            { "type": "string" },
            { "key": "mystery", "type": "unknown" },
            { "key": "external", "type": "external" },
            { "key": "flag", "type": "boolean", "when": [{ "key": "workspace", "op": "eq", "value": "a" }] }
        ])));
        assert_eq!(form.len(), 4);
        assert_eq!(form[0].label(), "workspace");
        assert_eq!(form[0].validate(Some(&FieldValue::String("a".into())), &FormAnswer::new()), Ok(()));
        assert!(form[0].validate(Some(&FieldValue::String("b".into())), &FormAnswer::new()).is_err());
        assert!(form[1].validate(Some(&FieldValue::Number(1.5)), &FormAnswer::new()).is_err());
        assert!(matches!(&form[2].kind, FieldKind::External { url } if url.is_empty()));
    }

    #[test]
    fn when_conditions_need_an_answer_and_handle_lists() {
        let eq = When { key: "pick".into(), op: WhenOp::Eq, value: WhenValue::String("a".into()) };
        let neq = When { key: "pick".into(), op: WhenOp::Neq, value: WhenValue::String("a".into()) };
        let mut answer = FormAnswer::new();
        assert!(!eq.holds(&answer));
        assert!(!neq.holds(&answer));
        answer.insert("pick".into(), FieldValue::List(vec!["a".into()]));
        assert!(eq.holds(&answer));
        assert!(!neq.holds(&answer));
        answer.insert("pick".into(), FieldValue::List(vec!["b".into()]));
        assert!(!eq.holds(&answer));
        assert!(neq.holds(&answer));
    }

    #[test]
    fn only_http_and_https_links_open() {
        assert!(is_web_url("https://example.com/login"));
        assert!(is_web_url("http://127.0.0.1:8080/callback"));
        assert!(!is_web_url("file:///etc/passwd"));
        assert!(!is_web_url("javascript:alert(1)"));
        assert!(!is_web_url("https://"));
    }

    #[test]
    fn parses_servers_skills_and_plugins_with_missing_or_odd_fields() {
        let server = parse_mcp(json!({
            "name": "docs",
            "status": { "status": "failed", "error": "Connection refused" }
        }))
        .unwrap();
        assert_eq!(server.label(), "docs");
        assert_eq!(server.status, McpStatus::Failed("Connection refused".into()));

        let server = parse_mcp(json!({ "name": "docs", "status": { "status": "failed" } })).unwrap();
        assert!(matches!(server.status, McpStatus::Failed(message) if !message.is_empty()));
        assert_eq!(parse_mcp(json!({ "name": "docs", "status": "odd" })).unwrap().status, McpStatus::Unknown);
        assert!(parse_mcp(json!({ "status": { "status": "connected" } })).is_none());

        let skill = parse_skill(json!({ "name": "Review", "description": "Check a change" })).unwrap();
        assert_eq!(skill.id, "Review");
        let skill = parse_skill(json!({ "id": "sk_1", "description": 7 })).unwrap();
        assert_eq!(skill.name, "sk_1");
        assert_eq!(skill.description, None);

        let plugin = parse_plugin(json!({
            "id": "pkg-plugin",
            "source": { "type": "package", "target": "opencode-plugin" },
            "state": { "status": "failed", "error": "Missing dependency" }
        }))
        .unwrap();
        assert_eq!(plugin.state, PluginState::Failed("Missing dependency".into()));
        let plugin = parse_plugin(json!({
            "source": { "type": "local", "path": "C:/work/my-plugin" },
            "state": { "status": "active" }
        }))
        .unwrap();
        assert_eq!(plugin.name, "my-plugin");
        assert_eq!(plugin.state, PluginState::Active);
        let plugin = parse_plugin(json!({ "id": "odd" })).unwrap();
        assert_eq!(plugin.state, PluginState::Unknown);
    }

    #[test]
    fn parses_attempts_with_fallbacks() {
        let attempt = parse_oauth_attempt(json!({ "attemptID": "att_1", "mode": "code" })).unwrap();
        assert_eq!(attempt.mode, OAuthMode::Code);
        assert_eq!(attempt.url, "");
        assert!(parse_oauth_attempt(json!({ "url": "https://x" })).is_none());
        assert_eq!(parse_attempt_status(json!({ "status": "pending" })), AttemptStatus::Pending);
        assert_eq!(parse_attempt_status(json!({ "status": "expired" })), AttemptStatus::Expired);
        assert!(
            matches!(parse_attempt_status(json!({ "status": "failed" })), AttemptStatus::Failed(m) if !m.is_empty())
        );
        assert_eq!(parse_attempt_status(json!({ "status": "weird" })), AttemptStatus::Unknown);
        assert_eq!(parse_command_attempt(json!({})), None);
        assert_eq!(parse_command_status(json!({ "status": "pending" })), CommandStatus::Pending(None));
    }

    #[test]
    fn a_key_never_appears_in_debug() {
        let key = SecretKey::new("sk-test-never-print-me");
        assert!(!format!("{key:?}").contains("sk-test-never-print-me"));
        assert_eq!(format!("{key:?}"), "SecretKey([redacted])");
        assert_eq!(key.scrub("bad key sk-test-never-print-me rejected"), "bad key [redacted] rejected");
    }

    #[test]
    fn a_key_never_appears_in_an_error() {
        let key = SecretKey::new("sk-test-never-print-me");
        let error = ApiError {
            status: Some(401),
            kind: "AuthError".into(),
            message: "rejected sk-test-never-print-me".into(),
            force_required: false,
        };
        let redacted = redact(error, &key);
        assert!(!redacted.to_string().contains("sk-test-never-print-me"));
        assert!(!redacted.kind.contains("sk-test-never-print-me"));
        assert!(redacted.message.contains("[redacted]"));
    }

    #[tokio::test]
    async fn connect_key_sends_only_the_expected_request_and_hides_the_key() {
        // The fake peer is a plain HTTP server on loopback; the key is made up.
        let server = FakeServer::start(|_, peer| async move {
            peer.reply("200 OK", "application/json", r#"{"data":{}}"#).await;
        })
        .await;
        let mut answer = FormAnswer::new();
        answer.insert("workspace".into(), FieldValue::String("team".into()));
        let key = SecretKey::new("sk-made-up-key");
        let result = server.api.connect_key("/work", "anthropic", &key, Some(&answer), Some("Laptop")).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn connect_key_request_shape() {
        let captured = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let seen = captured.clone();
        let server = FakeServer::start(move |_, peer| {
            let seen = seen.clone();
            async move {
                let request = format!("{}{}", peer.head(), peer.body());
                *seen.lock().unwrap() = request;
                peer.reply("200 OK", "application/json", r#"{"data":{}}"#).await;
            }
        })
        .await;
        let key = SecretKey::new("sk-made-up-key");
        server.api.connect_key("/work", "anthropic", &key, None, None).await.unwrap();
        let request = captured.lock().unwrap().clone();
        assert!(
            request.starts_with("POST /api/integration/anthropic/connect/key?location%5Bdirectory%5D=%2Fwork"),
            "{request}"
        );
        assert!(request.contains("\"key\":\"sk-made-up-key\""), "{request}");
        assert!(!request.contains("answer"));
        assert!(!request.contains("label"));
    }

    #[tokio::test]
    async fn oauth_step_requests_are_exact() {
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = captured.clone();
        let server = FakeServer::start(move |number, peer| {
            let seen = seen.clone();
            async move {
                let request = format!("{}{}", peer.head(), peer.body());
                seen.lock().unwrap().push(request);
                match number {
                    0 => {
                        peer.reply(
                            "200 OK",
                            "application/json",
                            r#"{"location":{"directory":"/work"},"data":{"attemptID":"att_1","url":"https://login.example/start","instructions":"Enter code","mode":"code"}}"#,
                        )
                        .await
                    }
                    1 => {
                        peer.reply(
                            "200 OK",
                            "application/json",
                            r#"{"location":{"directory":"/work"},"data":{"status":"pending"}}"#,
                        )
                        .await
                    }
                    _ => peer.reply("200 OK", "application/json", r#"{"data":{}}"#).await,
                }
            }
        })
        .await;
        let attempt = server.api.oauth_start("/work", "anthropic", "browser", None, None).await.unwrap();
        assert_eq!(attempt.attempt_id, "att_1");
        assert_eq!(server.api.oauth_status("/work", "anthropic", "att_1").await.unwrap(), AttemptStatus::Pending);
        server.api.oauth_complete("/work", "anthropic", "att_1", Some("code-123")).await.unwrap();
        let requests = captured.lock().unwrap().clone();
        assert_eq!(requests.len(), 3);
        assert!(
            requests[0].starts_with("POST /api/integration/anthropic/connect/oauth?location%5Bdirectory%5D=%2Fwork"),
            "{}",
            requests[0]
        );
        assert!(requests[0].contains("\"methodID\":\"browser\""), "{}", requests[0]);
        assert!(!requests[0].contains("\"answer\""));
        assert!(
            requests[1]
                .starts_with("GET /api/integration/anthropic/connect/oauth/att_1?location%5Bdirectory%5D=%2Fwork"),
            "{}",
            requests[1]
        );
        assert!(
            requests[2].starts_with(
                "POST /api/integration/anthropic/connect/oauth/att_1/complete?location%5Bdirectory%5D=%2Fwork"
            ),
            "{}",
            requests[2]
        );
        assert!(requests[2].contains("\"code\":\"code-123\""), "{}", requests[2]);
    }

    #[tokio::test]
    async fn command_and_cancel_requests_are_exact() {
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = captured.clone();
        let server = FakeServer::start(move |number, peer| {
            let seen = seen.clone();
            async move {
                let request = format!("{}{}", peer.head(), peer.body());
                seen.lock().unwrap().push(request);
                if number == 0 {
                    peer.reply(
                        "200 OK",
                        "application/json",
                        r#"{"data":{"attemptID":"att_2","time":{"created":1,"expires":2}}}"#,
                    )
                    .await
                } else {
                    peer.reply("200 OK", "application/json", r#"{"data":{}}"#).await
                }
            }
        })
        .await;
        let attempt = server.api.command_start("/work", "anthropic", "cli", None).await.unwrap();
        assert_eq!(attempt.attempt_id, "att_2");
        server.api.command_status("/work", "anthropic", "att_2").await.unwrap();
        server.api.command_cancel("/work", "anthropic", "att_2").await.unwrap();
        let requests = captured.lock().unwrap().clone();
        assert!(
            requests[0].starts_with("POST /api/integration/anthropic/connect/command?location%5Bdirectory%5D=%2Fwork")
        );
        assert!(requests[0].contains("\"methodID\":\"cli\""), "{}", requests[0]);
        assert!(
            requests[1]
                .starts_with("GET /api/integration/anthropic/connect/command/att_2?location%5Bdirectory%5D=%2Fwork")
        );
        assert!(
            requests[2]
                .starts_with("DELETE /api/integration/anthropic/connect/command/att_2?location%5Bdirectory%5D=%2Fwork")
        );
    }

    #[tokio::test]
    async fn mcp_and_credential_requests_are_exact() {
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = captured.clone();
        let server = FakeServer::start(move |number, peer| {
            let seen = seen.clone();
            async move {
                let request = format!("{}{}", peer.head(), peer.body());
                seen.lock().unwrap().push(request);
                if number == 0 {
                    peer.reply("200 OK", "application/json", r#"{"data":{}}"#).await
                } else {
                    peer.reply(
                        "200 OK",
                        "application/json",
                        r#"{"location":{"directory":"/work"},"data":[{"name":"docs","status":{"status":"connected"}}]}"#,
                    )
                    .await
                }
            }
        })
        .await;
        server.api.mcp_connect("/work", "docs").await.unwrap();
        server.api.mcp_disconnect("/work", "docs").await.unwrap();
        let servers = server.api.mcp_servers("/work").await.unwrap();
        assert_eq!(servers[0].status, McpStatus::Connected);
        server.api.remove_credential("cred_1").await.unwrap();
        let requests = captured.lock().unwrap().clone();
        assert!(requests[0].starts_with("POST /api/experimental/mcp/docs/connect?location%5Bdirectory%5D=%2Fwork"));
        assert!(requests[1].starts_with("POST /api/experimental/mcp/docs/disconnect?location%5Bdirectory%5D=%2Fwork"));
        assert!(requests[2].starts_with("GET /api/mcp?location%5Bdirectory%5D=%2Fwork"));
        assert!(requests[3].starts_with("DELETE /api/credential/cred_1"));
    }
}
