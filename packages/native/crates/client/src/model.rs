//! Wire types. Every field the app can live without is optional or defaulted.

use indexmap::IndexMap;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type Id = std::sync::Arc<str>;
/// Epoch milliseconds, as the server sends them.
pub type Millis = f64;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ModelRef {
    pub id: String,
    #[serde(rename = "providerID")]
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "variant")]
    pub variant: Option<String>,
}

/// The server stores "no variant" as `default` but leaves it out of events.
fn variant<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.filter(|variant| variant != "default"))
}

/// A value a newer server added reads as absent, so what holds it still shows.
fn known<'de, T: DeserializeOwned, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(deserializer)?).ok())
}

/// One part the app cannot read must not hide the rest of its message.
fn parts<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<Part>, D::Error> {
    let parts = Vec::<Value>::deserialize(deserializer)?;
    Ok(parts.into_iter().map(|part| serde_json::from_value(part).unwrap_or(Part::Unknown)).collect())
}

impl ModelRef {
    /// `provider/model` or `provider/model#variant`.
    pub fn label(&self) -> String {
        match &self.variant {
            Some(variant) => format!("{}/{}#{variant}", self.provider, self.id),
            None => format!("{}/{}", self.provider, self.id),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheTokens {
    pub read: f64,
    pub write: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tokens {
    pub input: f64,
    pub output: f64,
    pub reasoning: f64,
    pub cache: CacheTokens,
}

impl Tokens {
    pub fn total(&self) -> f64 {
        self.input + self.output + self.reasoning + self.cache.read + self.cache.write
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Location {
    pub directory: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionTime {
    pub created: Millis,
    pub updated: Millis,
    pub busy: Option<Millis>,
    pub idle: Option<Millis>,
    pub viewed: Option<Millis>,
    pub archived: Option<Millis>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Succeeded,
    Failed,
    Interrupted,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Revert {
    #[serde(rename = "messageID")]
    pub message: String,
    pub files: Vec<FileDiff>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: Id,
    #[serde(default, rename = "parentID")]
    pub parent: Option<Id>,
    #[serde(default, rename = "projectID")]
    pub project: String,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub model: Option<ModelRef>,
    #[serde(default)]
    pub cost: f64,
    #[serde(default)]
    pub tokens: Tokens,
    #[serde(default, deserialize_with = "known")]
    pub outcome: Option<Outcome>,
    #[serde(default)]
    pub time: SessionTime,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub metadata: IndexMap<String, Value>,
    #[serde(default)]
    pub revert: Option<Revert>,
    #[serde(default)]
    pub location: Location,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StructuredError {
    #[serde(rename = "type")]
    pub kind: String,
    pub message: String,
    pub status: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ToolContent {
    Text {
        text: String,
    },
    File {
        uri: String,
        #[serde(default)]
        mime: String,
        #[serde(default)]
        name: Option<String>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum ToolState {
    /// The model is still writing the raw JSON input.
    Streaming {
        #[serde(default)]
        input: String,
    },
    Running {
        #[serde(default)]
        input: Value,
        #[serde(default)]
        metadata: Value,
    },
    Completed {
        #[serde(default)]
        input: Value,
        #[serde(default)]
        content: Vec<ToolContent>,
        #[serde(default)]
        metadata: Value,
    },
    Error {
        #[serde(default)]
        input: Value,
        #[serde(default)]
        error: StructuredError,
        #[serde(default)]
        content: Vec<ToolContent>,
        #[serde(default)]
        metadata: Value,
    },
}

impl ToolState {
    pub fn input(&self) -> Option<&Value> {
        match self {
            ToolState::Streaming { .. } => None,
            ToolState::Running { input, .. } | ToolState::Completed { input, .. } | ToolState::Error { input, .. } => {
                Some(input)
            }
        }
    }

    pub fn metadata(&self) -> Option<&Value> {
        match self {
            ToolState::Streaming { .. } => None,
            ToolState::Running { metadata, .. }
            | ToolState::Completed { metadata, .. }
            | ToolState::Error { metadata, .. } => Some(metadata),
        }
    }

    pub fn is_live(&self) -> bool {
        matches!(self, ToolState::Streaming { .. } | ToolState::Running { .. })
    }

    /// All text output joined, for previews and search.
    pub fn text(&self) -> String {
        match self {
            ToolState::Completed { content, .. } | ToolState::Error { content, .. } => content
                .iter()
                .filter_map(|part| match part {
                    ToolContent::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PartTime {
    pub created: Millis,
    pub ran: Option<Millis>,
    pub completed: Option<Millis>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
#[allow(clippy::large_enum_variant)]
pub enum Part {
    Text {
        #[serde(default)]
        text: String,
    },
    Reasoning {
        #[serde(default)]
        text: String,
        #[serde(default)]
        time: Option<PartTime>,
    },
    // Boxed: a tool part carries its whole state, and every message would pay for that size.
    Tool(Box<ToolPart>),
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolPart {
    pub id: String,
    pub name: String,
    pub state: ToolState,
    #[serde(default)]
    pub time: PartTime,
}

/// What a tool call does, which decides its colour and its leaf on the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolKind {
    Read,
    Search,
    Edit,
    Shell,
    Verify,
    Web,
    Agent,
    Other,
}

impl ToolKind {
    pub fn of(name: &str) -> Self {
        match name {
            "read" | "list" | "look" | "repo" | "documents" => Self::Read,
            "grep" | "glob" | "code_find" | "codegraph" | "lsp" | "search" | "smart_search" => Self::Search,
            "edit" | "write" | "patch" | "apply_patch" | "multiedit" => Self::Edit,
            "shell" | "bash" | "terminal" | "execute" => Self::Shell,
            "verify" | "change_check" | "typecheck" | "test" | "lint" | "debug" | "banyan_test"
            | "banyan_typecheck" | "banyan_lint" | "banyan_compile" => Self::Verify,
            "webfetch" | "websearch" | "websearch_free" | "browser" => Self::Web,
            "task" | "subagent" | "spawn" | "mesh" => Self::Agent,
            other if other.contains("search") => Self::Search,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MessageTime {
    pub created: Millis,
    pub streamed: Option<Millis>,
    pub completed: Option<Millis>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshots {
    pub start: Option<String>,
    pub end: Option<String>,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: Id,
    #[serde(default)]
    pub time: MessageTime,
    #[serde(flatten)]
    pub body: MessageBody,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
// Assistant messages are the common case, so boxing them would cost an allocation to save little.
#[allow(clippy::large_enum_variant)]
pub enum MessageBody {
    #[serde(rename = "user")]
    User {
        #[serde(default)]
        text: String,
        #[serde(default)]
        files: Vec<Attachment>,
    },
    #[serde(rename = "assistant")]
    Assistant(Assistant),
    #[serde(rename = "synthetic")]
    Synthetic {
        #[serde(default)]
        text: String,
        #[serde(default)]
        description: Option<String>,
    },
    #[serde(rename = "system")]
    System {
        #[serde(default)]
        text: String,
        #[serde(default)]
        description: Option<String>,
    },
    #[serde(rename = "skill")]
    Skill {
        #[serde(default)]
        name: String,
    },
    #[serde(rename = "shell")]
    Shell {
        #[serde(default)]
        command: String,
        #[serde(default)]
        status: String,
        #[serde(default)]
        exit: Option<f64>,
        #[serde(default)]
        output: Option<ShellOutput>,
        #[serde(default, rename = "shellID")]
        shell: String,
    },
    #[serde(rename = "compaction")]
    Compaction {
        #[serde(default)]
        status: String,
        #[serde(default)]
        reason: String,
        #[serde(default)]
        summary: String,
    },
    #[serde(rename = "idle")]
    Idle {
        #[serde(default, deserialize_with = "known")]
        outcome: Option<Outcome>,
        #[serde(default)]
        error: Option<StructuredError>,
    },
    #[serde(rename = "agent-switched")]
    AgentSwitched {
        #[serde(default)]
        agent: String,
    },
    #[serde(rename = "model-switched")]
    ModelSwitched { model: ModelRef },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellOutput {
    pub output: String,
    pub truncated: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Attachment {
    pub name: Option<String>,
    pub mime: String,
    /// Base64. Empty when only the name is known.
    pub data: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Assistant {
    pub agent: String,
    pub model: ModelRef,
    #[serde(deserialize_with = "parts")]
    pub content: Vec<Part>,
    pub snapshot: Option<Snapshots>,
    pub finish: Option<String>,
    pub cost: Option<f64>,
    pub tokens: Option<Tokens>,
    pub error: Option<StructuredError>,
    pub retry: Option<Retry>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Retry {
    pub attempt: u32,
    pub at: Millis,
    pub error: StructuredError,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileDiff {
    pub file: String,
    pub patch: String,
    pub additions: u32,
    pub deletions: u32,
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PermissionRequest {
    pub id: String,
    #[serde(rename = "sessionID")]
    pub session: Id,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub resources: Vec<String>,
    #[serde(default)]
    pub save: Option<Vec<String>>,
    #[serde(default)]
    pub metadata: Value,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionReply {
    Once,
    Always,
    Reject,
}

/// A question the agent is waiting on. Fields stay raw because the form view owns their kinds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FormInfo {
    pub id: String,
    #[serde(rename = "sessionID")]
    pub session: Id,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub metadata: Value,
    #[serde(default)]
    pub fields: Vec<FormField>,
    /// The folder this question belongs to. Set by the store for a server-wide
    /// question, which is filed under no session.
    #[serde(default)]
    pub location: Option<Location>,
}

impl FormInfo {
    pub const GLOBAL: &str = "global";

    pub fn is_global(&self) -> bool {
        &*self.session == Self::GLOBAL
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FormField {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub required: bool,
    pub hidden: bool,
    pub placeholder: Option<String>,
    pub options: Vec<FormOption>,
    pub custom: bool,
    pub default: Option<Value>,
    pub url: Option<String>,
    /// All must hold for the field to be asked.
    pub when: Vec<FormWhen>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FormWhen {
    /// An earlier field's key.
    pub key: String,
    /// `eq` or `neq`.
    pub op: String,
    pub value: Value,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FormOption {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InboxItem {
    pub id: Id,
    #[serde(rename = "sessionID")]
    pub session: Id,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub payload: Value,
    #[serde(default)]
    pub delivery: String,
    #[serde(default)]
    pub time: MessageTime,
}

impl InboxItem {
    pub fn text(&self) -> &str {
        self.payload.get("text").and_then(Value::as_str).unwrap_or_default()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentInfo {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub mode: String,
    pub hidden: bool,
    pub color: Option<String>,
    pub model: Option<ModelRef>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelLimit {
    pub context: f64,
    pub output: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelCost {
    pub input: f64,
    pub output: f64,
    pub cache: CacheTokens,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelVariant {
    pub id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelCapabilities {
    pub tools: bool,
    pub input: Vec<String>,
    pub output: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelInfo {
    pub id: String,
    #[serde(rename = "providerID")]
    pub provider: String,
    pub name: String,
    pub family: Option<String>,
    pub enabled: bool,
    pub status: String,
    pub limit: ModelLimit,
    pub cost: Vec<ModelCost>,
    pub variants: Vec<ModelVariant>,
    pub capabilities: ModelCapabilities,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderInfo {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CommandInfo {
    pub name: String,
    pub description: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectTime {
    pub created: Millis,
    pub updated: Millis,
    pub active: Millis,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub id: String,
    pub canonical: String,
    pub name: Option<String>,
    pub vcs: Option<String>,
    pub time: ProjectTime,
}

impl Project {
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or_else(|| {
            self.canonical.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(&self.canonical)
        })
    }
}

/// A part of what a command printed. There is more while `cursor` is below `size`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellPage {
    pub output: String,
    pub cursor: u64,
    pub size: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileEntry {
    pub path: String,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VcsFile {
    pub file: String,
    pub additions: u32,
    pub deletions: u32,
    pub status: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meter {
    pub percent: f64,
    pub limited: bool,
    #[serde(rename = "resetsAt")]
    pub resets_at: Millis,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GoLimits {
    pub rolling: Meter,
    pub weekly: Meter,
    pub monthly: Meter,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageLimits {
    pub go: Option<GoLimits>,
}

/// One agent in the live tree the `banyancode.mesh` RPC reports.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MeshNode {
    #[serde(rename = "sessionID")]
    pub session: String,
    #[serde(rename = "parentID")]
    pub parent: Option<String>,
    pub title: Option<String>,
    pub agent: Option<String>,
    pub model: Option<ModelRef>,
    /// running, retry, idle, failed, interrupted or unknown.
    pub state: String,
    pub cost: f64,
    pub tokens: Tokens,
    #[serde(rename = "createdAt")]
    pub created: Millis,
    #[serde(rename = "updatedAt")]
    pub updated: Millis,
    #[serde(rename = "lastActivityAt")]
    pub last_activity: Option<Millis>,
    pub children: Vec<MeshNode>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GraphFile {
    pub id: String,
    pub path: String,
    pub language: String,
    #[serde(rename = "sizeBytes")]
    pub size: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GraphNode {
    pub id: String,
    #[serde(rename = "fileID")]
    pub file: String,
    pub kind: String,
    pub name: String,
    pub signature: Option<String>,
    #[serde(rename = "startLine")]
    pub start_line: u32,
    #[serde(rename = "endLine")]
    pub end_line: u32,
    #[serde(rename = "inDegree")]
    pub in_degree: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GraphEdge {
    pub id: String,
    #[serde(rename = "fromNodeID")]
    pub from: String,
    #[serde(rename = "toNodeID")]
    pub to: String,
    pub kind: String,
}

impl GraphEdge {
    /// The symbol that uses, then the one it uses. The service writes most
    /// edges this way round, but "tested_by" runs from the code to its test.
    pub fn uses(&self) -> (&str, &str) {
        if self.kind == "tested_by" {
            return (&self.to, &self.from);
        }
        (&self.from, &self.to)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlastRadius {
    #[serde(rename = "directCallers")]
    pub direct_callers: u32,
    #[serde(rename = "transitiveCallers")]
    pub transitive_callers: u32,
    #[serde(rename = "filesAffected")]
    pub files_affected: u32,
    #[serde(rename = "testsToRun")]
    pub tests_to_run: u32,
    pub risk: String,
    pub resolved: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VerifyResult {
    /// running, passed, failed or errored.
    pub status: String,
    pub summary: Value,
    #[serde(rename = "durationMs")]
    pub duration_ms: f64,
    #[serde(rename = "cacheHit")]
    pub cache_hit: bool,
    #[serde(rename = "rawOutput")]
    pub raw_output: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerInfo {
    pub version: String,
    pub pid: u32,
    pub hostname: Option<String>,
    pub urls: Vec<String>,
}

/// A single-use code that lets another device connect to this service.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PairingCode {
    pub code: String,
    pub expires_in: u64,
}

#[cfg(test)]
mod tests {
    use super::{GraphEdge, ToolKind};

    #[test]
    fn a_test_uses_the_code_it_tests() {
        let edge = |kind: &str| GraphEdge { id: "e".into(), from: "a".into(), to: "b".into(), kind: kind.into() };
        assert_eq!(edge("imports").uses(), ("a", "b"));
        assert_eq!(edge("tested_by").uses(), ("b", "a"));
    }

    #[test]
    fn the_check_tools_are_verify() {
        for name in ["banyan_test", "banyan_typecheck", "banyan_lint", "banyan_compile"] {
            assert_eq!(ToolKind::of(name), ToolKind::Verify, "{name}");
        }
    }
}
