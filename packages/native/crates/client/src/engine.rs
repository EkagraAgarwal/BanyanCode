//! Engine settings and agent configuration over the service RPCs.
//!
//! Every call returns the raw RPC output and every parse is lenient, so a
//! newer or older service cannot crash a settings page.

use std::collections::BTreeMap;
use std::future::Future;

use serde_json::{Map, Value, json};

use crate::Api;
use crate::ApiError;
use crate::model::ModelRef;

pub const AGENT_NAME_MAX: usize = 64;
pub const MAX_SUBAGENTS_LIMIT: u32 = 20;
pub const DEFAULT_MAX_SUBAGENTS: u32 = 5;

/// RPC calls the service already exposes for the agents and engine settings.
impl Api {
    pub fn config_get(&self, dir: &str) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        self.rpc::<Value>(Some(dir.to_owned()), "banyancode", "config.get", json!({}))
    }

    pub fn config_update(
        &self,
        dir: &str,
        patch: Value,
    ) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        self.rpc::<Value>(Some(dir.to_owned()), "banyancode", "config.update", json!({ "config": patch }))
    }

    pub fn smart_search(&self, dir: &str) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        self.rpc::<Value>(Some(dir.to_owned()), "banyancode.intel", "smartSearch", json!({}))
    }

    pub fn lsp_status(&self, dir: &str) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        self.rpc::<Value>(Some(dir.to_owned()), "banyancode.system", "lsp.status", json!({}))
    }

    pub fn yolo_get(&self, dir: &str) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        self.rpc::<Value>(Some(dir.to_owned()), "banyancode.system", "yolo.get", json!({}))
    }

    pub fn yolo_set(
        &self,
        dir: &str,
        enabled: bool,
    ) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        self.rpc::<Value>(Some(dir.to_owned()), "banyancode.system", "yolo.set", json!({ "enabled": enabled }))
    }

    pub fn mesh_limits(&self, dir: &str) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        self.rpc::<Value>(Some(dir.to_owned()), "banyancode.mesh", "limits.get", json!({}))
    }

    pub fn mesh_limits_set(
        &self,
        dir: &str,
        max_subagents: u32,
    ) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        self.rpc::<Value>(
            Some(dir.to_owned()),
            "banyancode.mesh",
            "limits.set",
            json!({ "maxSubagents": max_subagents }),
        )
    }

    pub fn agent_model(
        &self,
        dir: &str,
        name: &str,
        model: Option<&ModelRef>,
    ) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        self.agent_override(dir, agent_model_input(name, model))
    }

    pub fn agent_enabled(
        &self,
        dir: &str,
        name: &str,
        enabled: bool,
    ) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        self.agent_override(dir, agent_enabled_input(name, enabled))
    }

    pub fn agent_thinking(
        &self,
        dir: &str,
        name: &str,
        thinking: Option<&str>,
        model: Option<&ModelRef>,
    ) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        self.agent_override(dir, agent_thinking_input(name, thinking, model))
    }

    fn agent_override(
        &self,
        dir: &str,
        input: Value,
    ) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        self.rpc::<Value>(Some(dir.to_owned()), "banyancode.system", "config.agentOverride", input)
    }

    pub fn agent_prompt(
        &self,
        dir: &str,
        name: &str,
        prompt: &str,
    ) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        self.rpc::<Value>(
            Some(dir.to_owned()),
            "banyancode.system",
            "config.agentPrompt",
            json!({ "name": name, "prompt": prompt }),
        )
    }

    pub fn agent_save(
        &self,
        dir: &str,
        agent: &NewAgent,
    ) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        self.rpc::<Value>(Some(dir.to_owned()), "banyancode.system", "config.agentSave", agent_save_input(agent))
    }
}

pub fn agent_model_input(name: &str, model: Option<&ModelRef>) -> Value {
    let model = match model {
        Some(model) => json!({ "providerID": model.provider, "modelID": model.id }),
        None => Value::Null,
    };
    json!({ "name": name, "model": model })
}

pub fn agent_enabled_input(name: &str, enabled: bool) -> Value {
    json!({ "name": name, "enabled": enabled })
}

/// A variant in the config wins over the thinking level, so setting a level clears it. `model` is
/// the agent's own model from the config, whose `#variant` would win as well.
pub fn agent_thinking_input(name: &str, thinking: Option<&str>, model: Option<&ModelRef>) -> Value {
    let mut input = json!({ "name": name, "thinking": thinking, "variant": null });
    if let Some(model) = model.filter(|model| model.variant.is_some()) {
        input["model"] = json!({ "providerID": model.provider, "modelID": model.id });
    }
    input
}

#[derive(Clone, Debug, Default)]
pub struct NewAgent {
    pub name: String,
    pub description: String,
    /// `primary` for a main agent, `subagent` for a helper.
    pub mode: String,
    pub model: Option<ModelRef>,
    pub prompt: String,
}

pub fn agent_save_input(agent: &NewAgent) -> Value {
    let mut input = Map::new();
    input.insert("name".into(), json!(agent.name));
    if !agent.description.trim().is_empty() {
        input.insert("description".into(), json!(agent.description));
    }
    if !agent.mode.is_empty() {
        input.insert("mode".into(), json!(agent.mode));
    }
    if let Some(model) = &agent.model {
        input.insert("model".into(), json!({ "providerID": model.provider, "modelID": model.id }));
    }
    if !agent.prompt.trim().is_empty() {
        input.insert("prompt".into(), json!(agent.prompt));
    }
    Value::Object(input)
}

/// The server's `AgentName` rule: 1 to 64 of letters, digits, `.`, `_`, `-`.
pub fn valid_agent_name(name: &str) -> bool {
    agent_name_problem(name).is_none()
}

pub fn agent_name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return Some("Type a name for the agent.");
    }
    if name.len() > AGENT_NAME_MAX {
        return Some("Agent names are at most 64 characters.");
    }
    if !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')) {
        return Some("Agent names allow letters, digits, '.', '_' and '-' only.");
    }
    None
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConfigView {
    pub agents: BTreeMap<String, AgentConfigView>,
    pub thinking_default: String,
    pub smart_search: SmartSearchConfig,
    pub max_subagents: Option<u32>,
    pub lsp: Option<bool>,
    pub fallback_models: Vec<String>,
}

impl Default for ConfigView {
    fn default() -> Self {
        Self {
            agents: BTreeMap::new(),
            thinking_default: "medium".into(),
            smart_search: SmartSearchConfig::default(),
            max_subagents: None,
            lsp: None,
            fallback_models: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgentConfigView {
    pub enabled: Option<bool>,
    pub description: Option<String>,
    pub model: Option<ModelRef>,
    pub thinking: Option<String>,
    pub variant: Option<String>,
    pub prompt: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SmartSearchConfig {
    pub enabled: bool,
    /// The model as written in the config: absent means automatic, `false` means off.
    pub decision_model: Option<String>,
    pub decision_off: bool,
    pub embedding_model: Option<String>,
    pub embedding_off: bool,
    /// Every key, so an update keeps `read_sections` and anything newer.
    pub raw: Map<String, Value>,
}

impl SmartSearchConfig {
    pub fn with_enabled(&self, enabled: bool) -> Value {
        let mut raw = self.raw.clone();
        raw.insert("enabled".into(), json!(enabled));
        Value::Object(raw)
    }

    pub fn decision_patch(&self, choice: ModelChoice) -> Value {
        self.patch("decision_model", choice)
    }

    pub fn embedding_patch(&self, choice: ModelChoice) -> Value {
        self.patch("embedding_model", choice)
    }

    fn patch(&self, key: &str, choice: ModelChoice) -> Value {
        let mut raw = self.raw.clone();
        match choice {
            ModelChoice::Auto => {
                raw.remove(key);
            }
            ModelChoice::Off => {
                raw.insert(key.into(), json!(false));
            }
            ModelChoice::Model(model) => {
                raw.insert(key.into(), json!(model));
            }
        }
        Value::Object(raw)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ModelChoice {
    Auto,
    Off,
    Model(String),
}

/// The `config` object inside `config.get` or `config.update`.
pub fn parse_config_response(value: &Value) -> ConfigView {
    match value.get("config") {
        Some(config) => parse_config(config),
        None => ConfigView::default(),
    }
}

/// The `Info` object returned by `config.agentOverride` and `config.agentPrompt`.
pub fn parse_config(value: &Value) -> ConfigView {
    let root = value.as_object();
    let agent_fields = root.and_then(|root| root.get("agent")).and_then(Value::as_object);
    let agents = agent_fields
        .map(|fields| {
            fields
                .iter()
                .filter_map(|(name, entry)| {
                    let entry = entry.as_object()?;
                    if name.is_empty() {
                        return None;
                    }
                    Some((name.clone(), parse_agent_config(entry)))
                })
                .collect()
        })
        .unwrap_or_default();
    let fallback_models = root
        .and_then(|root| root.get("banyancode_fallback_models"))
        .and_then(Value::as_array)
        .map(|models| models.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default();
    ConfigView {
        agents,
        thinking_default: str_field(root, "banyancode_thinking_default")
            .filter(|level| !level.is_empty())
            .unwrap_or_else(|| "medium".into()),
        smart_search: parse_smart_search_config(root.and_then(|root| root.get("banyancode_smart_search"))),
        max_subagents: root
            .and_then(|root| root.get("banyancode_max_subagents"))
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
            .map(|value| clamp_subagents(value.trunc() as i64)),
        lsp: root.and_then(|root| root.get("banyancode_lsp")).and_then(Value::as_bool),
        fallback_models,
    }
}

fn parse_agent_config(entry: &Map<String, Value>) -> AgentConfigView {
    AgentConfigView {
        enabled: entry.get("enabled").and_then(Value::as_bool),
        description: str_field(Some(entry), "description"),
        model: entry.get("model").and_then(parse_model),
        thinking: str_field(Some(entry), "thinking").filter(|level| !level.is_empty()),
        variant: str_field(Some(entry), "variant").filter(|variant| !variant.is_empty()),
        prompt: str_field(Some(entry), "prompt"),
    }
}

fn parse_model(value: &Value) -> Option<ModelRef> {
    let text = value.as_str()?;
    let (provider, id) = text.split_once('/')?;
    let (id, variant) = match id.split_once('#') {
        Some((id, variant)) => (id, Some(variant.to_owned()).filter(|variant| !variant.is_empty())),
        None => (id, None),
    };
    if provider.is_empty() || id.is_empty() {
        return None;
    }
    Some(ModelRef { id: id.to_owned(), provider: provider.to_owned(), variant })
}

fn parse_smart_search_config(value: Option<&Value>) -> SmartSearchConfig {
    let Some(raw) = value.and_then(Value::as_object) else {
        return SmartSearchConfig::default();
    };
    let decision = raw.get("decision_model");
    let embedding = raw.get("embedding_model");
    SmartSearchConfig {
        enabled: raw.get("enabled").and_then(Value::as_bool).unwrap_or(false),
        decision_model: decision.and_then(Value::as_str).filter(|model| !model.is_empty()).map(str::to_owned),
        decision_off: decision.and_then(Value::as_bool) == Some(false),
        embedding_model: embedding.and_then(Value::as_str).filter(|model| !model.is_empty()).map(str::to_owned),
        embedding_off: embedding.and_then(Value::as_bool) == Some(false),
        raw: raw.clone(),
    }
}

fn clamp_subagents(value: i64) -> u32 {
    value.clamp(1, i64::from(MAX_SUBAGENTS_LIMIT)) as u32
}

#[derive(Clone, Debug, PartialEq)]
pub struct LimitsView {
    pub max_subagents: u32,
    pub limit: u32,
    pub default: u32,
    pub swarm_mode: bool,
}

impl Default for LimitsView {
    fn default() -> Self {
        Self {
            max_subagents: DEFAULT_MAX_SUBAGENTS,
            limit: MAX_SUBAGENTS_LIMIT,
            default: DEFAULT_MAX_SUBAGENTS,
            swarm_mode: false,
        }
    }
}

pub fn parse_limits(value: &Value) -> LimitsView {
    let number = |key: &str| value.get(key).and_then(Value::as_f64).filter(|number| number.is_finite());
    let limit =
        number("maxSubagentsLimit").map(|number| clamp_subagents(number.trunc() as i64)).unwrap_or(MAX_SUBAGENTS_LIMIT);
    let default = number("maxSubagentsDefault")
        .map(|number| clamp_subagents(number.trunc() as i64))
        .unwrap_or(DEFAULT_MAX_SUBAGENTS)
        .min(limit);
    let max_subagents =
        number("maxSubagents").map(|number| clamp_subagents(number.trunc() as i64)).unwrap_or(default).min(limit);
    let swarm_mode = value.get("swarmMode").and_then(Value::as_bool).unwrap_or(false);
    LimitsView { max_subagents, limit, default, swarm_mode }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct LimitsSetView {
    pub ok: bool,
    pub error: Option<String>,
    pub limits: LimitsView,
}

pub fn parse_limits_set(value: &Value) -> LimitsSetView {
    LimitsSetView {
        ok: value.get("ok").and_then(Value::as_bool).unwrap_or(false),
        error: str_field(value.as_object(), "error"),
        limits: value.get("limits").map(parse_limits).unwrap_or_default(),
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct LspServerView {
    pub id: String,
    pub status: String,
    pub languages: Vec<String>,
    pub inert: bool,
    pub disabled: bool,
    pub disabled_reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct LspView {
    pub enabled: bool,
    pub idle_timeout_ms: Option<u64>,
    pub servers: Vec<LspServerView>,
}

pub fn parse_lsp(value: &Value) -> LspView {
    let servers = value
        .get("servers")
        .and_then(Value::as_array)
        .map(|servers| {
            servers
                .iter()
                .filter_map(|server| {
                    let server = server.as_object()?;
                    let id = str_field(Some(server), "id")?;
                    Some(LspServerView {
                        id,
                        status: str_field(Some(server), "status").unwrap_or_else(|| "configured".into()),
                        languages: server
                            .get("languages")
                            .and_then(Value::as_array)
                            .map(|languages| languages.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                            .unwrap_or_default(),
                        inert: server.get("inert").and_then(Value::as_bool).unwrap_or(false),
                        disabled: server.get("disabled").and_then(Value::as_bool).unwrap_or(false),
                        disabled_reason: str_field(Some(server), "disabledReason"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    LspView {
        enabled: value.get("enabled").and_then(Value::as_bool).unwrap_or(false),
        idle_timeout_ms: value
            .get("idleTimeoutMs")
            .and_then(Value::as_f64)
            .filter(|ms| ms.is_finite() && *ms >= 0.0)
            .map(|ms| ms.trunc() as u64),
        servers,
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct YoloView {
    pub enabled: bool,
    pub env: bool,
    pub config: bool,
}

pub fn parse_yolo(value: &Value) -> YoloView {
    let flag = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
    YoloView { enabled: flag("enabled"), env: flag("env"), config: flag("config") }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct SmartSearchView {
    pub enabled: bool,
    pub source: String,
    pub decision_model: Option<String>,
    pub embedding_model: Option<String>,
    pub decision_models: Vec<String>,
    pub embedding_models: Vec<String>,
    pub embedded: u64,
    pub total: u64,
    pub problem: Option<String>,
}

pub fn parse_smart_search(value: &Value) -> SmartSearchView {
    let count = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_f64)
            .filter(|number| number.is_finite() && *number >= 0.0)
            .map(|number| number.trunc() as u64)
            .unwrap_or(0)
    };
    let models = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_array)
            .map(|models| models.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default()
    };
    SmartSearchView {
        enabled: value.get("enabled").and_then(Value::as_bool).unwrap_or(false),
        source: str_field(value.as_object(), "source").unwrap_or_else(|| "off".into()),
        decision_model: str_field(value.as_object(), "decisionModel").filter(|model| !model.is_empty()),
        embedding_model: str_field(value.as_object(), "embeddingModel").filter(|model| !model.is_empty()),
        decision_models: models("decisionModels"),
        embedding_models: models("embeddingModels"),
        embedded: count("embedded"),
        total: count("total"),
        problem: str_field(value.as_object(), "problem").filter(|problem| !problem.is_empty()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedAgent {
    pub file_path: String,
}

pub fn parse_saved_agent(value: &Value) -> Result<SavedAgent, String> {
    let object = value.as_object().ok_or_else(|| "The service did not say the agent was saved.".to_owned())?;
    if object.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(str_field(Some(object), "error")
            .or_else(|| str_field(Some(object), "message"))
            .unwrap_or_else(|| "The service did not save the agent.".into()));
    }
    Ok(SavedAgent { file_path: str_field(Some(object), "filePath").unwrap_or_default() })
}

fn str_field(map: Option<&Map<String, Value>>, key: &str) -> Option<String> {
    map?.get(key)?.as_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use super::*;
    use crate::fake_server::FakeServer;

    fn model(provider: &str, id: &str) -> ModelRef {
        ModelRef { id: id.into(), provider: provider.into(), variant: None }
    }

    #[test]
    fn config_answers_survive_missing_and_odd_fields() {
        let empty = parse_config_response(&json!({}));
        assert_eq!(empty, ConfigView { thinking_default: "medium".into(), ..Default::default() });
        assert!(parse_config_response(&json!({ "config": "nope" })).agents.is_empty());

        let parsed = parse_config_response(&json!({
            "config": {
                "agent": {
                    "coder": {
                        "enabled": true,
                        "model": "opencode-go/muse-ember-1.1",
                        "thinking": "high",
                        "prompt": "Be brief.",
                    },
                    "scout": { "model": 17, "enabled": "yes", "thinking": "", "prompt": false },
                    "bad": "not an object",
                    "slashless": { "model": "just-a-model" },
                    "leading": { "model": "/model" },
                    "nested": { "model": "openrouter/anthropic/claude" },
                    "": { "enabled": true }
                },
                "banyancode_thinking_default": "",
                "banyancode_max_subagents": "many",
                "banyancode_lsp": { "rust": true },
                "banyancode_smart_search": {
                    "enabled": "true",
                    "decision_model": 5,
                    "embedding_model": false,
                    "read_sections": true
                },
                "banyancode_fallback_models": ["a/b", 7, null, "c/d"]
            },
            "errors": ["ignored"]
        }));
        assert_eq!(parsed.agents.len(), 5);
        let coder = &parsed.agents["coder"];
        assert_eq!(coder.enabled, Some(true));
        assert_eq!(coder.model, Some(model("opencode-go", "muse-ember-1.1")));
        assert_eq!(coder.thinking.as_deref(), Some("high"));
        assert_eq!(coder.prompt.as_deref(), Some("Be brief."));
        let scout = &parsed.agents["scout"];
        assert_eq!(scout.enabled, None);
        assert_eq!(scout.model, None);
        assert_eq!(scout.thinking, None);
        assert_eq!(scout.prompt, None);
        assert_eq!(parsed.agents["slashless"].model, None);
        assert_eq!(parsed.agents["leading"].model, None);
        assert_eq!(parsed.agents["nested"].model, Some(model("openrouter", "anthropic/claude")));
        assert_eq!(parsed.thinking_default, "medium");
        assert_eq!(parsed.max_subagents, None);
        assert_eq!(parsed.lsp, None);
        assert_eq!(parsed.fallback_models, ["a/b", "c/d"]);
        assert!(!parsed.smart_search.enabled);
        assert_eq!(parsed.smart_search.decision_model, None);
        assert!(!parsed.smart_search.decision_off);
        assert!(parsed.smart_search.embedding_off);
        assert_eq!(parsed.smart_search.raw.get("read_sections"), Some(&json!(true)));
    }

    #[test]
    fn config_keeps_smart_search_values_and_unknown_keys_on_update() {
        let parsed = parse_config(&json!({
            "agent": {
                "coder": { "variant": "max", "model": "p/m" }
            },
            "banyancode_max_subagents": 99,
            "banyancode_smart_search": {
                "enabled": true,
                "decision_model": "a/b",
                "embedding_model": "c/d",
                "read_sections": false
            }
        }));
        assert_eq!(parsed.agents["coder"].variant.as_deref(), Some("max"));
        assert_eq!(parsed.agents["coder"].thinking, None);
        assert_eq!(parsed.max_subagents, Some(20));
        let pinned = parse_config(&json!({ "agent": { "reviewer": { "model": "p/m#max" } } }));
        let pinned = pinned.agents["reviewer"].model.clone().unwrap();
        assert_eq!((pinned.id.as_str(), pinned.variant.as_deref()), ("m", Some("max")));
        let smart = &parsed.smart_search;
        assert!(smart.enabled);
        assert_eq!(smart.decision_model.as_deref(), Some("a/b"));
        assert_eq!(smart.embedding_model.as_deref(), Some("c/d"));
        assert_eq!(
            smart.with_enabled(false),
            json!({
                "enabled": false,
                "decision_model": "a/b",
                "embedding_model": "c/d",
                "read_sections": false
            })
        );
        assert_eq!(
            smart.decision_patch(ModelChoice::Auto),
            json!({
                "enabled": true,
                "embedding_model": "c/d",
                "read_sections": false
            })
        );
        assert_eq!(
            smart.embedding_patch(ModelChoice::Off),
            json!({
                "enabled": true,
                "decision_model": "a/b",
                "embedding_model": false,
                "read_sections": false
            })
        );
        assert_eq!(
            smart.embedding_patch(ModelChoice::Model("x/y".into())),
            json!({
                "enabled": true,
                "decision_model": "a/b",
                "embedding_model": "x/y",
                "read_sections": false
            })
        );
    }

    #[test]
    fn agent_names_follow_the_server_rule() {
        for good in ["coder", "scout-2", "my_agent.v2", "A", &"a".repeat(64)] {
            assert!(valid_agent_name(good), "{good}");
            assert_eq!(agent_name_problem(good), None);
        }
        for (bad, expected) in [
            ("", "Type a name for the agent."),
            ("two words", "Agent names allow letters, digits, '.', '_' and '-' only."),
            ("a/b", "Agent names allow letters, digits, '.', '_' and '-' only."),
            ("café", "Agent names allow letters, digits, '.', '_' and '-' only."),
        ] {
            assert!(!valid_agent_name(bad), "{bad}");
            assert_eq!(agent_name_problem(bad), Some(expected), "{bad}");
        }
        let long = "a".repeat(65);
        assert_eq!(agent_name_problem(&long), Some("Agent names are at most 64 characters."));
    }

    #[test]
    fn engine_answers_survive_missing_and_odd_fields() {
        assert_eq!(parse_limits(&json!({})), LimitsView::default());
        assert_eq!(
            parse_limits(&json!({ "maxSubagents": -3, "maxSubagentsLimit": 50, "maxSubagentsDefault": "x" })),
            LimitsView { max_subagents: 1, limit: 20, default: 5, swarm_mode: false }
        );
        assert_eq!(
            parse_limits(&json!({ "maxSubagents": 9, "maxSubagentsLimit": 12, "maxSubagentsDefault": 12 })),
            LimitsView { max_subagents: 9, limit: 12, default: 12, swarm_mode: false }
        );
        assert!(parse_limits(&json!({ "swarmMode": true })).swarm_mode);
        let bad = parse_limits_set(&json!({ "ok": false, "error": "Max subagents must be between 1 and 20" }));
        assert!(!bad.ok);
        assert_eq!(bad.error.as_deref(), Some("Max subagents must be between 1 and 20"));
        assert!(parse_limits_set(&Value::Null).limits == LimitsView::default());

        let lsp = parse_lsp(&json!({
            "enabled": true,
            "idleTimeoutMs": -1,
            "servers": [
                { "id": "rust", "status": "connected", "languages": ["rust", 4] },
                { "status": "missing id" },
                { "id": "ts", "disabled": true, "disabledReason": "not installed", "inert": "yes" }
            ]
        }));
        assert!(lsp.enabled);
        assert_eq!(lsp.idle_timeout_ms, None);
        assert_eq!(lsp.servers.len(), 2);
        assert_eq!(lsp.servers[0].languages, ["rust"]);
        assert!(!lsp.servers[1].inert);
        assert!(lsp.servers[1].disabled);
        assert_eq!(lsp.servers[1].disabled_reason.as_deref(), Some("not installed"));
        assert!(!parse_lsp(&json!({ "enabled": "yes" })).enabled);

        assert_eq!(
            parse_yolo(&json!({ "enabled": true, "env": true })),
            YoloView { enabled: true, env: true, config: false }
        );
        assert_eq!(parse_yolo(&Value::Null), YoloView::default());

        let smart = parse_smart_search(&json!({
            "enabled": true,
            "source": "setting",
            "decisionModel": "a/b",
            "decisionModels": ["a/b", 3, null],
            "embeddingModels": "nope",
            "embedded": 4.9,
            "total": -2,
            "problem": "Index is stale"
        }));
        assert!(smart.enabled);
        assert_eq!(smart.decision_model.as_deref(), Some("a/b"));
        assert_eq!(smart.decision_models, ["a/b"]);
        assert!(smart.embedding_models.is_empty());
        assert_eq!(smart.embedded, 4);
        assert_eq!(smart.total, 0);
        assert_eq!(smart.problem.as_deref(), Some("Index is stale"));
        assert_eq!(parse_smart_search(&Value::Null).source, "off");

        assert!(parse_saved_agent(&json!({ "ok": true, "filePath": "/x/coder.md" })).is_ok());
        assert_eq!(parse_saved_agent(&Value::Null).unwrap_err(), "The service did not say the agent was saved.");
        assert_eq!(
            parse_saved_agent(&json!({ "ok": false, "error": "Invalid agent name." })).unwrap_err(),
            "Invalid agent name."
        );
    }

    #[test]
    fn inputs_spell_out_set_clear_and_toggle() {
        let reference = model("anthropic", "claude-sonnet-4.5");
        assert_eq!(
            agent_model_input("coder", Some(&reference)),
            json!({ "name": "coder", "model": { "providerID": "anthropic", "modelID": "claude-sonnet-4.5" } })
        );
        assert_eq!(agent_model_input("coder", None), json!({ "name": "coder", "model": null }));
        assert_eq!(agent_enabled_input("coder", true), json!({ "name": "coder", "enabled": true }));
        assert_eq!(agent_enabled_input("coder", false), json!({ "name": "coder", "enabled": false }));
        assert_eq!(
            agent_thinking_input("coder", Some("high"), Some(&reference)),
            json!({ "name": "coder", "thinking": "high", "variant": null })
        );
        let pinned = ModelRef { variant: Some("max".into()), ..reference.clone() };
        assert_eq!(
            agent_thinking_input("coder", None, Some(&pinned)),
            json!({
                "name": "coder",
                "thinking": null,
                "variant": null,
                "model": { "providerID": "anthropic", "modelID": "claude-sonnet-4.5" }
            })
        );
        assert_eq!(
            agent_save_input(&NewAgent {
                name: "docs".into(),
                description: "Writes guides".into(),
                mode: "primary".into(),
                model: Some(reference),
                prompt: "Keep it short.".into(),
            }),
            json!({
                "name": "docs",
                "description": "Writes guides",
                "mode": "primary",
                "model": { "providerID": "anthropic", "modelID": "claude-sonnet-4.5" },
                "prompt": "Keep it short."
            })
        );
        assert_eq!(
            agent_save_input(&NewAgent { name: "docs".into(), ..Default::default() }),
            json!({ "name": "docs" })
        );
    }

    type Sent = Arc<Mutex<Vec<(String, Value)>>>;
    type Answer = Pin<Box<dyn Future<Output = ()> + Send>>;

    fn call(output: Value, request: impl FnOnce(Api) -> Answer) -> (String, Value) {
        let sent: Sent = Arc::new(Mutex::new(Vec::new()));
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let sink = sent.clone();
            let body = json!({ "output": output }).to_string();
            let server = FakeServer::start(move |_, peer| {
                let sink = sink.clone();
                let body = body.clone();
                Box::pin(async move {
                    let head = peer.head().to_owned();
                    let input: Value = serde_json::from_str(peer.body()).unwrap_or(Value::Null);
                    sink.lock().unwrap().push((head, input));
                    peer.reply("200 OK", "application/json", &body).await;
                }) as Answer
            })
            .await;
            let _ = request(server.api.clone()).await;
            let sent = sent.lock().unwrap();
            sent.first().cloned().expect("one request")
        })
    }

    fn path(head: &str) -> &str {
        head.lines().next().and_then(|line| line.split_whitespace().nth(1)).unwrap_or_default()
    }

    #[test]
    fn set_clear_and_toggles_send_the_right_rpc() {
        let reference = model("anthropic", "claude-sonnet-4.5");
        let set = call(json!({ "agent": { "coder": { "model": "anthropic/claude-sonnet-4.5" } } }), |api| {
            let request = api.agent_model("/work", "coder", Some(&reference));
            Box::pin(async move {
                request.await.unwrap();
            })
        });
        assert!(set.0.starts_with("POST /api/rpc/banyancode.system/config.agentOverride?"));
        assert!(set.0.contains("location%5Bdirectory%5D=%2Fwork") || set.0.contains("location[directory]=/work"));
        assert_eq!(
            set.1,
            json!({ "input": {
            "name": "coder",
            "model": { "providerID": "anthropic", "modelID": "claude-sonnet-4.5" }
        } })
        );

        let clear = call(json!({ "agent": {} }), |api| {
            let request = api.agent_model("/work", "coder", None);
            Box::pin(async move {
                request.await.unwrap();
            })
        });
        assert_eq!(clear.1, json!({ "input": { "name": "coder", "model": null } }));

        let on = call(json!({ "agent": {} }), |api| {
            let request = api.agent_enabled("/work", "coder", true);
            Box::pin(async move {
                request.await.unwrap();
            })
        });
        assert_eq!(on.1, json!({ "input": { "name": "coder", "enabled": true } }));

        let off = call(json!({ "agent": {} }), |api| {
            let request = api.agent_enabled("/work", "coder", false);
            Box::pin(async move {
                request.await.unwrap();
            })
        });
        assert_eq!(off.1, json!({ "input": { "name": "coder", "enabled": false } }));

        let prompt = call(json!({ "agent": {} }), |api| {
            let request = api.agent_prompt("/work", "coder", "Be brief.");
            Box::pin(async move {
                request.await.unwrap();
            })
        });
        assert!(path(&prompt.0).starts_with("/api/rpc/banyancode.system/config.agentPrompt"));
        assert_eq!(prompt.1, json!({ "input": { "name": "coder", "prompt": "Be brief." } }));

        let saved = call(json!({ "ok": true, "filePath": "/x/docs.md" }), |api| {
            let agent = NewAgent {
                name: "docs".into(),
                description: "Writes guides".into(),
                mode: "subagent".into(),
                model: Some(reference),
                prompt: "Keep it short.".into(),
            };
            Box::pin(async move {
                let value = api.agent_save("/work", &agent).await.unwrap();
                assert_eq!(parse_saved_agent(&value).unwrap().file_path, "/x/docs.md");
            })
        });
        assert!(path(&saved.0).starts_with("/api/rpc/banyancode.system/config.agentSave"));
        assert_eq!(saved.1["input"]["mode"], "subagent");
        assert_eq!(saved.1["input"]["model"]["modelID"], "claude-sonnet-4.5");
        assert_eq!(saved.1["input"]["prompt"], "Keep it short.");
    }

    #[test]
    fn engine_calls_target_their_rpc_methods() {
        let limits = call(json!({ "maxSubagents": 8, "maxSubagentsLimit": 20, "maxSubagentsDefault": 5 }), |api| {
            let request = api.mesh_limits("/work");
            Box::pin(async move {
                request.await.unwrap();
            })
        });
        assert!(path(&limits.0).starts_with("/api/rpc/banyancode.mesh/limits.get"));
        assert_eq!(limits.1, json!({ "input": {} }));

        let set = call(json!({ "ok": true, "limits": { "maxSubagents": 7 } }), |api| {
            let request = api.mesh_limits_set("/work", 7);
            Box::pin(async move {
                request.await.unwrap();
            })
        });
        assert!(path(&set.0).starts_with("/api/rpc/banyancode.mesh/limits.set"));
        assert_eq!(set.1, json!({ "input": { "maxSubagents": 7 } }));

        let lsp = call(json!({ "enabled": false }), |api| {
            let request = api.config_update("/work", json!({ "banyancode_lsp": false }));
            Box::pin(async move {
                request.await.unwrap();
            })
        });
        assert!(path(&lsp.0).starts_with("/api/rpc/banyancode/config.update"));
        assert_eq!(lsp.1, json!({ "input": { "config": { "banyancode_lsp": false } } }));

        let yolo = call(json!({ "enabled": true, "env": false, "config": true }), |api| {
            let request = api.yolo_set("/work", true);
            Box::pin(async move {
                request.await.unwrap();
            })
        });
        assert!(path(&yolo.0).starts_with("/api/rpc/banyancode.system/yolo.set"));
        assert_eq!(yolo.1, json!({ "input": { "enabled": true } }));

        let smart = call(json!({ "enabled": true, "source": "setting" }), |api| {
            let request = api.smart_search("/work");
            Box::pin(async move {
                request.await.unwrap();
            })
        });
        assert!(path(&smart.0).starts_with("/api/rpc/banyancode.intel/smartSearch"));
        assert_eq!(smart.1, json!({ "input": {} }));
    }
}
