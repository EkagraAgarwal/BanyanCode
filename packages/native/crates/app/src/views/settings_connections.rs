//! Connections settings: model providers, MCP servers, skills and plugins.

use std::collections::BTreeMap;
use std::future::Future;
use std::time::Duration;

use banyan_client::connections::{
    AttemptStatus, AuthMethod, CommandStatus, Connection, FieldKind, FieldValue, FormAnswer, FormField, Integration,
    McpServer, McpStatus, OAuthAttempt, OAuthMode, Plugin, PluginState, SecretKey, Skill, is_web_url,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, Entity, FontWeight, SharedString, Subscription, Window, div, px};

use crate::settings::Settings;
use crate::state::AppState;
use crate::theme::Palette;
use crate::views::terminal::CLAUDE;

const POLL: Duration = Duration::from_millis(900);

/// The terminal puts these first too.
const POPULAR: [&str; 6] = ["opencode", "opencode-go", "openai", "github-copilot", "anthropic", "google"];

const BUILT_IN: &str = "Built in";

/// Providers listed before searching. The service knows more than a hundred.
const SHOWN: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Providers,
    Mcp,
    Skills,
    Plugins,
}

impl Part {
    pub const ALL: [(Self, &'static str); 4] = [
        (Self::Providers, "Providers"),
        (Self::Mcp, "MCP servers"),
        (Self::Skills, "Skills"),
        (Self::Plugins, "Plugins"),
    ];

    fn key(self) -> &'static str {
        match self {
            Self::Providers => "providers",
            Self::Mcp => "mcp",
            Self::Skills => "skills",
            Self::Plugins => "plugins",
        }
    }
}

enum Loaded<T> {
    Loading,
    Ready(T),
    Failed(String),
}

impl<T> Loaded<T> {
    fn from_result(result: Result<T, banyan_client::ApiError>) -> Self {
        match result {
            Ok(value) => Self::Ready(value),
            Err(error) => Self::Failed(error.message),
        }
    }
}

enum FlowSubject {
    Provider,
    Mcp,
}

struct ConnectFlow {
    integration_id: String,
    integration_name: String,
    subject: FlowSubject,
    methods: Vec<AuthMethod>,
    step: FlowStep,
    error: Option<String>,
    busy: bool,
}

enum FlowStep {
    Choose,
    Form {
        method: AuthMethod,
        answer: FormAnswer,
        inputs: BTreeMap<String, Entity<InputState>>,
        _subscriptions: Vec<Subscription>,
    },
    Key {
        label: String,
        answer: Option<FormAnswer>,
    },
    OAuth {
        label: String,
        attempt: OAuthAttempt,
    },
    Command {
        label: String,
        attempt_id: String,
        command: Vec<String>,
        message: Option<String>,
    },
    Working(String),
}

struct DemoData {
    integrations: Vec<Integration>,
    mcp: Vec<McpServer>,
    skills: Vec<Skill>,
    plugins: Vec<Plugin>,
}

pub struct ConnectionsView {
    state: Entity<AppState>,
    part: Part,
    demo: bool,
    integrations: Loaded<Vec<Integration>>,
    mcp: Loaded<Vec<McpServer>>,
    skills: Loaded<Vec<Skill>>,
    plugins: Loaded<Vec<Plugin>>,
    provider_search: Entity<InputState>,
    skill_search: Entity<InputState>,
    key_input: Entity<InputState>,
    code_input: Entity<InputState>,
    flow: Option<ConnectFlow>,
    pending: Option<String>,
    confirm: Option<String>,
    error: Option<(String, String)>,
    note: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl ConnectionsView {
    pub fn new(state: Entity<AppState>, part: Part, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let demo = state.read(cx).demo.is_some();
        let provider_search = cx.new(|cx| InputState::new(window, cx).placeholder("Search providers"));
        let skill_search = cx.new(|cx| InputState::new(window, cx).placeholder("Search skills"));
        let key_input = cx.new(|cx| InputState::new(window, cx).placeholder("API key").masked(true));
        let code_input = cx.new(|cx| InputState::new(window, cx).placeholder("Code from the browser"));
        let subscriptions = vec![
            cx.subscribe(&provider_search, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&skill_search, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&key_input, window, |view, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    view.submit_key(window, cx);
                }
            }),
            cx.subscribe_in(&code_input, window, |view, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    view.finish_oauth_code(window, cx);
                }
            }),
            cx.observe_global_in::<Settings>(window, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
        ];
        let mut view = Self {
            state,
            part,
            demo,
            integrations: Loaded::Loading,
            mcp: Loaded::Loading,
            skills: Loaded::Loading,
            plugins: Loaded::Loading,
            provider_search,
            skill_search,
            key_input,
            code_input,
            flow: None,
            pending: None,
            confirm: None,
            error: None,
            note: None,
            _subscriptions: subscriptions,
        };
        if demo {
            view.load_demo();
        } else {
            view.refresh(cx);
        }
        view
    }

    pub fn show_part(&mut self, part: Part, cx: &mut Context<Self>) {
        self.part = part;
        self.note = None;
        self.error = None;
        self.confirm = None;
        cx.notify();
    }

    fn load_demo(&mut self) {
        let data = demo_data();
        self.integrations = Loaded::Ready(data.integrations);
        self.mcp = Loaded::Ready(data.mcp);
        self.skills = Loaded::Ready(data.skills);
        self.plugins = Loaded::Ready(data.plugins);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.demo {
            self.load_demo();
            cx.notify();
            return;
        }
        let Some(api) = self.state.read(cx).api.clone() else {
            let away = "The BanyanCode service is not connected.";
            self.integrations = Loaded::Failed(away.into());
            self.mcp = Loaded::Failed(away.into());
            self.skills = Loaded::Failed(away.into());
            self.plugins = Loaded::Failed(away.into());
            cx.notify();
            return;
        };
        let directory = self.state.read(cx).directory.clone();
        self.integrations = Loaded::Loading;
        self.mcp = Loaded::Loading;
        self.skills = Loaded::Loading;
        self.plugins = Loaded::Loading;
        cx.spawn(async move |this, cx| {
            let (integrations, mcp, skills, plugins) = futures::join!(
                api.integrations(&directory),
                api.mcp_servers(&directory),
                api.skills(&directory),
                api.plugins(&directory),
            );
            this.update(cx, |view, cx| {
                view.integrations = Loaded::from_result(integrations);
                view.mcp = Loaded::from_result(mcp);
                view.skills = Loaded::from_result(skills);
                view.plugins = Loaded::from_result(plugins);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn reload_catalog(&mut self, cx: &mut Context<Self>) {
        if self.demo {
            return;
        }
        self.state.update(cx, |state, cx| state.refresh_models(cx));
    }

    fn action<F>(&mut self, scope: String, message: String, cx: &mut Context<Self>, future: F)
    where
        F: Future<Output = Result<(), String>> + 'static,
    {
        if self.demo {
            self.note = Some("Changes are not saved in the demo.".into());
            cx.notify();
            return;
        }
        self.error = None;
        self.note = None;
        self.pending = Some(scope.clone());
        cx.spawn(async move |this, cx| {
            let result = future.await;
            this.update(cx, |view, cx| {
                if view.pending.as_deref() == Some(scope.as_str()) {
                    view.pending = None;
                }
                match result {
                    Ok(()) => {
                        view.note = Some(message);
                        view.reload_catalog(cx);
                        view.refresh(cx);
                    }
                    Err(error) => {
                        view.error = Some((scope, error));
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn error_for(&self, scope: &str) -> Option<&str> {
        self.error.as_ref().filter(|(key, _)| key == scope).map(|(_, message)| message.as_str())
    }

    fn integration_for<'a>(integrations: &'a [Integration], id: &str) -> Option<&'a Integration> {
        integrations.iter().find(|integration| integration.id == id)
    }

    fn start_connect(&mut self, id: &str, subject: FlowSubject, window: &mut Window, cx: &mut Context<Self>) {
        let integrations = match &self.integrations {
            Loaded::Ready(integrations) => integrations.clone(),
            _ => Vec::new(),
        };
        let Some(integration) = Self::integration_for(&integrations, id).cloned() else {
            self.error = Some(("connect".into(), "No sign in methods were found for this connection.".into()));
            cx.notify();
            return;
        };
        let methods = integration.connect_methods();
        // Connecting only records that the user chose Claude Code. A login it lost comes back through its own command.
        if integration.id == CLAUDE && !integration.connections.is_empty() && !integration.connected() {
            window.close_all_dialogs(cx);
            self.state.update(cx, |state, cx| state.sign_in_to_claude(cx));
            return;
        }
        if methods.is_empty() {
            self.error = Some((
                "connect".into(),
                format!("{} does not offer a way to sign in from this app.", integration.name),
            ));
            cx.notify();
            return;
        }
        self.note = None;
        self.error = None;
        self.confirm = None;
        let only = (methods.len() == 1).then(|| methods[0].clone());
        self.flow = Some(ConnectFlow {
            integration_id: integration.id.clone(),
            integration_name: integration.name,
            subject,
            methods,
            step: FlowStep::Choose,
            error: None,
            busy: false,
        });
        if let Some(method) = only {
            self.pick_method(method, window, cx);
        }
        cx.notify();
    }

    fn close_flow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flow = None;
        self.key_input.update(cx, |input, cx| input.set_value("", window, cx));
        self.code_input.update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn finish_flow(&mut self, cx: &mut Context<Self>) {
        self.note = self.flow.take().map(|flow| format!("{} is connected.", flow.integration_name));
        self.reload_catalog(cx);
        self.refresh(cx);
        cx.notify();
    }

    fn pick_method(&mut self, method: AuthMethod, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(flow) = &mut self.flow {
            flow.error = None;
        }
        let form = method.form().to_vec();
        if form.iter().any(|field| !field.hidden) {
            let mut answer = FormAnswer::new();
            let mut inputs = BTreeMap::new();
            let mut subscriptions = Vec::new();
            for field in &form {
                if field.hidden {
                    if let Some(default) = &field.default {
                        answer.insert(field.key.clone(), default.clone());
                    }
                    continue;
                }
                match &field.kind {
                    FieldKind::String { options, .. } if !options.is_empty() => {
                        if let Some(FieldValue::String(default)) = &field.default {
                            answer.insert(field.key.clone(), FieldValue::String(default.clone()));
                        }
                    }
                    FieldKind::Boolean => {
                        if let Some(FieldValue::Boolean(default)) = &field.default {
                            answer.insert(field.key.clone(), FieldValue::Boolean(*default));
                        }
                    }
                    FieldKind::Multiselect { .. } => {
                        if let Some(FieldValue::List(default)) = &field.default {
                            answer.insert(field.key.clone(), FieldValue::List(default.clone()));
                        }
                    }
                    FieldKind::String { .. } | FieldKind::Number { .. } | FieldKind::Integer { .. } => {
                        let default = match &field.default {
                            Some(FieldValue::String(text)) => text.clone(),
                            Some(FieldValue::Number(number)) => number.to_string(),
                            _ => String::new(),
                        };
                        let placeholder = field.label();
                        let input =
                            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(default));
                        subscriptions.push(cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                            if matches!(event, InputEvent::Change) {
                                cx.notify();
                            }
                        }));
                        inputs.insert(field.key.clone(), input);
                    }
                    FieldKind::External { .. } => {
                        if let Some(FieldValue::Boolean(default)) = &field.default {
                            answer.insert(field.key.clone(), FieldValue::Boolean(*default));
                        }
                    }
                }
            }
            if let Some(flow) = &mut self.flow {
                flow.step = FlowStep::Form { method, answer, inputs, _subscriptions: subscriptions };
                flow.busy = false;
                cx.notify();
            }
            return;
        }
        self.start_method(method, None, window, cx);
    }

    fn start_method(
        &mut self,
        method: AuthMethod,
        answer: Option<FormAnswer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.demo {
            match method {
                AuthMethod::Key { label, .. } => {
                    self.key_input.update(cx, |input, cx| {
                        input.set_value("", window, cx);
                        input.focus(window, cx);
                    });
                    if let Some(flow) = &mut self.flow {
                        flow.step = FlowStep::Key { label: label.unwrap_or_else(|| "API key".into()), answer };
                        flow.error = None;
                    }
                    cx.notify();
                    return;
                }
                AuthMethod::OAuth { label, .. } => {
                    if let Some(flow) = &mut self.flow {
                        flow.step = FlowStep::OAuth {
                            label,
                            attempt: OAuthAttempt {
                                attempt_id: "demo".into(),
                                url: "https://example.com/sign-in".into(),
                                instructions: "Use the sample account to finish signing in.".into(),
                                mode: OAuthMode::Auto,
                            },
                        };
                        flow.error = None;
                    }
                    cx.notify();
                    return;
                }
                AuthMethod::Command { label, command, .. } => {
                    if let Some(flow) = &mut self.flow {
                        flow.step = FlowStep::Command {
                            label,
                            attempt_id: "demo".into(),
                            command,
                            message: Some("Waiting for the command to finish.".into()),
                        };
                        flow.error = None;
                    }
                    cx.notify();
                    return;
                }
                _ => {
                    if let Some(flow) = &mut self.flow {
                        flow.error = Some("Changes are not saved in the demo.".into());
                    }
                    cx.notify();
                    return;
                }
            }
        }
        let Some(flow) = &self.flow else { return };
        let integration_id = flow.integration_id.clone();
        let Some(api) = self.state.read(cx).api.clone() else {
            if let Some(flow) = &mut self.flow {
                flow.error = Some("The BanyanCode service is not connected.".into());
            }
            cx.notify();
            return;
        };
        let directory = self.state.read(cx).directory.clone();
        let answer = answer.filter(|answer| !answer.is_empty());
        match method {
            AuthMethod::Key { label, .. } => {
                self.key_input.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                    input.focus(window, cx);
                });
                self.code_input.update(cx, |input, cx| input.set_value("", window, cx));
                if let Some(flow) = &mut self.flow {
                    flow.step = FlowStep::Key { label: label.unwrap_or_else(|| "API key".into()), answer };
                    flow.busy = false;
                    flow.error = None;
                }
                cx.notify();
            }
            AuthMethod::OAuth { id, label, .. } => {
                let request = api.oauth_start(&directory, &integration_id, &id, answer.as_ref(), None);
                if let Some(flow) = &mut self.flow {
                    flow.step = FlowStep::Working(format!("Starting {label}"));
                    flow.busy = true;
                    flow.error = None;
                }
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let result = request.await;
                    this.update(cx, |view, cx| {
                        let Some(flow) = &mut view.flow else { return };
                        flow.busy = false;
                        match result {
                            Ok(attempt) => {
                                let label = flow
                                    .methods
                                    .iter()
                                    .find(
                                        |method| matches!(method, AuthMethod::OAuth { id: other, .. } if *other == id),
                                    )
                                    .map(AuthMethod::label)
                                    .unwrap_or_else(|| "Browser login".into());
                                flow.step = FlowStep::OAuth { label, attempt: attempt.clone() };
                                flow.error = None;
                                view.poll_oauth(integration_id, attempt.attempt_id, cx);
                            }
                            Err(error) => {
                                flow.step = FlowStep::Choose;
                                flow.error = Some(error.message);
                            }
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            AuthMethod::Command { id, label, command } => {
                let request = api.command_start(&directory, &integration_id, &id, None);
                if let Some(flow) = &mut self.flow {
                    flow.step = FlowStep::Working(format!("Starting {label}"));
                    flow.busy = true;
                    flow.error = None;
                }
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let result = request.await;
                    this.update(cx, |view, cx| {
                        let Some(flow) = &mut view.flow else { return };
                        flow.busy = false;
                        match result {
                            Ok(attempt) => {
                                flow.step = FlowStep::Command {
                                    label,
                                    attempt_id: attempt.attempt_id.clone(),
                                    command,
                                    message: None,
                                };
                                flow.error = None;
                                view.poll_command(integration_id, attempt.attempt_id, cx);
                            }
                            Err(error) => {
                                flow.step = FlowStep::Choose;
                                flow.error = Some(error.message);
                            }
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            AuthMethod::External { id, label, .. } => {
                let request = api.connect_external(&directory, &integration_id, &id, answer.as_ref(), None);
                if let Some(flow) = &mut self.flow {
                    flow.step = FlowStep::Working(format!("Connecting with {label}"));
                    flow.busy = true;
                    flow.error = None;
                }
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let result = request.await;
                    this.update(cx, |view, cx| {
                        let Some(flow) = &mut view.flow else { return };
                        flow.busy = false;
                        match result {
                            Ok(()) => view.finish_flow(cx),
                            Err(error) => {
                                flow.step = FlowStep::Choose;
                                flow.error = Some(error.message);
                                cx.notify();
                            }
                        }
                    })
                    .ok();
                })
                .detach();
            }
            AuthMethod::Env { .. } => {
                if let Some(flow) = &mut self.flow {
                    flow.error = Some("Set the environment variable in your shell and restart the app.".into());
                }
                cx.notify();
            }
        }
    }

    fn submit_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(flow) = &self.flow else { return };
        let FlowStep::Form { method, answer, inputs, .. } = &flow.step else { return };
        let method = method.clone();
        let mut collected = answer.clone();
        let mut failure = None;
        for field in method.form() {
            match &field.kind {
                FieldKind::String { options, .. } if !options.is_empty() => {}
                FieldKind::Boolean => {
                    if field.is_active(&collected) && !collected.contains_key(&field.key) {
                        collected.insert(field.key.clone(), FieldValue::Boolean(false));
                    }
                }
                FieldKind::Multiselect { .. } => {
                    if field.is_active(&collected) && !collected.contains_key(&field.key) {
                        collected.insert(field.key.clone(), FieldValue::List(Vec::new()));
                    }
                }
                FieldKind::External { .. } => {
                    if field.is_active(&collected) && !collected.contains_key(&field.key) {
                        collected.insert(field.key.clone(), FieldValue::Boolean(false));
                    }
                }
                FieldKind::String { .. } | FieldKind::Number { .. } | FieldKind::Integer { .. } => {
                    let Some(input) = inputs.get(&field.key) else { continue };
                    let text = input.read(cx).value().to_string();
                    let text = text.trim().to_string();
                    if field.is_active(&collected) && !text.is_empty() {
                        match &field.kind {
                            FieldKind::Number { .. } | FieldKind::Integer { .. } => match text.parse::<f64>() {
                                Ok(number) => {
                                    collected.insert(field.key.clone(), FieldValue::Number(number));
                                }
                                Err(_) => {
                                    failure = Some(format!("{} must be a number.", field.label()));
                                }
                            },
                            _ => {
                                collected.insert(field.key.clone(), FieldValue::String(text));
                            }
                        }
                    }
                    if failure.is_some() {
                        break;
                    }
                }
            }
        }
        if failure.is_none() {
            for field in method.form() {
                if !field.is_active(&collected) {
                    collected.remove(&field.key);
                    continue;
                }
                if let Err(message) = field.validate(collected.get(&field.key), &collected) {
                    failure = Some(message);
                    break;
                }
                if field.required {
                    match (&field.kind, collected.get(&field.key)) {
                        (FieldKind::Multiselect { min_items, .. }, Some(FieldValue::List(items)))
                            if items.is_empty() && min_items.is_none() =>
                        {
                            failure = Some(format!("Choose at least one option for {}.", field.label()));
                            break;
                        }
                        (FieldKind::External { .. }, Some(FieldValue::Boolean(true))) => {}
                        (FieldKind::External { .. }, _) => {
                            failure = Some(format!("Open the link for {} and mark it done.", field.label()));
                            break;
                        }
                        _ => {}
                    }
                }
                if let (FieldKind::External { .. }, Some(FieldValue::Boolean(false))) =
                    (&field.kind, collected.get(&field.key))
                {
                    collected.remove(&field.key);
                }
            }
        }
        if let Some(message) = failure {
            if let Some(flow) = &mut self.flow {
                flow.error = Some(message);
            }
            cx.notify();
            return;
        }
        let answer = (!collected.is_empty()).then_some(collected);
        self.start_method(method, answer, window, cx);
    }

    fn submit_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(flow) = &self.flow else { return };
        let FlowStep::Key { label, answer } = &flow.step else { return };
        let label = label.clone();
        let answer = answer.clone();
        let integration_id = flow.integration_id.clone();
        let value = self.key_input.read(cx).value().to_string();
        // The field is cleared before the request leaves, so the key is not kept around.
        self.key_input.update(cx, |input, cx| input.set_value("", window, cx));
        let value = value.trim().to_string();
        if value.is_empty() {
            if let Some(flow) = &mut self.flow {
                flow.error = Some("Enter an API key.".into());
            }
            cx.notify();
            return;
        }
        if self.demo {
            if let Some(flow) = &mut self.flow {
                flow.error = Some("Changes are not saved in the demo.".into());
            }
            cx.notify();
            return;
        }
        let Some(api) = self.state.read(cx).api.clone() else {
            if let Some(flow) = &mut self.flow {
                flow.error = Some("The BanyanCode service is not connected.".into());
            }
            cx.notify();
            return;
        };
        let directory = self.state.read(cx).directory.clone();
        let key = SecretKey::new(value);
        let request = api.connect_key(&directory, &integration_id, &key, answer.as_ref(), None);
        drop(key);
        if let Some(flow) = &mut self.flow {
            flow.busy = true;
            flow.error = None;
            flow.step = FlowStep::Working(format!("Saving {label}"));
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |view, cx| {
                let Some(flow) = &mut view.flow else { return };
                flow.busy = false;
                match result {
                    Ok(()) => view.finish_flow(cx),
                    Err(error) => {
                        flow.error = Some(error.message);
                        flow.step = FlowStep::Key { label, answer };
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn finish_oauth_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(flow) = &self.flow else { return };
        let FlowStep::OAuth { attempt, .. } = &flow.step else { return };
        let integration_id = flow.integration_id.clone();
        let attempt_id = attempt.attempt_id.clone();
        let code = self.code_input.read(cx).value().to_string();
        self.code_input.update(cx, |input, cx| input.set_value("", window, cx));
        let code = code.trim().to_string();
        if code.is_empty() {
            if let Some(flow) = &mut self.flow {
                flow.error = Some("Enter the code shown in your browser.".into());
            }
            cx.notify();
            return;
        }
        if self.demo {
            if let Some(flow) = &mut self.flow {
                flow.error = Some("Changes are not saved in the demo.".into());
            }
            cx.notify();
            return;
        }
        let Some(api) = self.state.read(cx).api.clone() else { return };
        let directory = self.state.read(cx).directory.clone();
        let request = api.oauth_complete(&directory, &integration_id, &attempt_id, Some(&code));
        if let Some(flow) = &mut self.flow {
            flow.busy = true;
            flow.error = None;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |view, cx| {
                let Some(flow) = &mut view.flow else { return };
                flow.busy = false;
                match result {
                    Ok(()) => view.poll_oauth(integration_id, attempt_id, cx),
                    Err(error) => flow.error = Some(error.message),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn cancel_flow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let attempt = self.flow.as_ref().and_then(|flow| match &flow.step {
            FlowStep::OAuth { attempt, .. } => Some((flow.integration_id.clone(), attempt.attempt_id.clone(), true)),
            FlowStep::Command { attempt_id, .. } => Some((flow.integration_id.clone(), attempt_id.clone(), false)),
            _ => None,
        });
        self.close_flow(window, cx);
        let Some((integration_id, attempt_id, oauth)) = attempt else { return };
        if self.demo {
            return;
        }
        let Some(api) = self.state.read(cx).api.clone() else { return };
        let directory = self.state.read(cx).directory.clone();
        if oauth {
            let request = api.oauth_cancel(&directory, &integration_id, &attempt_id);
            cx.spawn(async move |_, _| {
                let _ = request.await;
            })
            .detach();
            return;
        }
        let request = api.command_cancel(&directory, &integration_id, &attempt_id);
        cx.spawn(async move |_, _| {
            let _ = request.await;
        })
        .detach();
    }

    fn poll_oauth(&mut self, integration_id: String, attempt_id: String, cx: &mut Context<Self>) {
        let Some(api) = self.state.read(cx).api.clone() else { return };
        let directory = self.state.read(cx).directory.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let still = this
                    .update(cx, |view, _| {
                        view.flow.as_ref().is_some_and(|flow| {
                            matches!(&flow.step, FlowStep::OAuth { attempt, .. } if attempt.attempt_id == attempt_id)
                        })
                    })
                    .unwrap_or(false);
                if !still {
                    return;
                }
                if let Ok(status) = api.oauth_status(&directory, &integration_id, &attempt_id).await {
                    let done = this
                        .update(cx, |view, cx| match status {
                            AttemptStatus::Pending => {
                                cx.notify();
                                false
                            }
                            AttemptStatus::Complete => {
                                view.finish_flow(cx);
                                true
                            }
                            AttemptStatus::Expired => {
                                if let Some(flow) = &mut view.flow {
                                    flow.error = Some("The sign in timed out. Start again.".into());
                                }
                                cx.notify();
                                true
                            }
                            AttemptStatus::Failed(message) => {
                                if let Some(flow) = &mut view.flow {
                                    flow.error = Some(message);
                                }
                                cx.notify();
                                true
                            }
                            AttemptStatus::Unknown => {
                                if let Some(flow) = &mut view.flow {
                                    flow.error = Some("The sign in stopped answering.".into());
                                }
                                cx.notify();
                                true
                            }
                        })
                        .unwrap_or(true);
                    if done {
                        return;
                    }
                }
            }
        })
        .detach();
    }

    fn poll_command(&mut self, integration_id: String, attempt_id: String, cx: &mut Context<Self>) {
        let Some(api) = self.state.read(cx).api.clone() else { return };
        let directory = self.state.read(cx).directory.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let still = this
                    .update(cx, |view, _| {
                        view.flow.as_ref().is_some_and(|flow| {
                            matches!(&flow.step, FlowStep::Command { attempt_id: other, .. } if *other == attempt_id)
                        })
                    })
                    .unwrap_or(false);
                if !still {
                    return;
                }
                if let Ok(status) = api.command_status(&directory, &integration_id, &attempt_id).await {
                    let done = this
                        .update(cx, |view, cx| match status {
                            CommandStatus::Pending(message) => {
                                if let Some(FlowStep::Command { message: current, .. }) =
                                    view.flow.as_mut().map(|flow| &mut flow.step)
                                {
                                    *current = message;
                                }
                                cx.notify();
                                false
                            }
                            CommandStatus::Complete => {
                                view.finish_flow(cx);
                                true
                            }
                            CommandStatus::Expired => {
                                if let Some(flow) = &mut view.flow {
                                    flow.error = Some("The sign in timed out. Start again.".into());
                                }
                                cx.notify();
                                true
                            }
                            CommandStatus::Failed(message) => {
                                if let Some(flow) = &mut view.flow {
                                    flow.error = Some(message);
                                }
                                cx.notify();
                                true
                            }
                            CommandStatus::Unknown => {
                                if let Some(flow) = &mut view.flow {
                                    flow.error = Some("The sign in stopped answering.".into());
                                }
                                cx.notify();
                                true
                            }
                        })
                        .unwrap_or(true);
                    if done {
                        return;
                    }
                }
            }
        })
        .detach();
    }

    fn disconnect_credential(&mut self, scope: String, credential_id: String, cx: &mut Context<Self>) {
        if self.confirm.as_deref() != Some(scope.as_str()) {
            self.confirm = Some(scope);
            cx.notify();
            return;
        }
        self.confirm = None;
        let Some(api) = self.state.read(cx).api.clone() else {
            if self.demo {
                self.note = Some("Changes are not saved in the demo.".into());
                cx.notify();
            }
            return;
        };
        self.action(scope, "Disconnected.".into(), cx, async move {
            api.remove_credential(&credential_id).await.map_err(|error| error.message)
        });
    }

    fn mcp_action(&mut self, name: String, connect: bool, cx: &mut Context<Self>) {
        let scope = format!("mcp-{name}");
        if !connect {
            if self.confirm.as_deref() != Some(scope.as_str()) {
                self.confirm = Some(scope);
                cx.notify();
                return;
            }
            self.confirm = None;
        }
        let Some(api) = self.state.read(cx).api.clone() else {
            if self.demo {
                self.note = Some("Changes are not saved in the demo.".into());
                cx.notify();
            }
            return;
        };
        let directory = self.state.read(cx).directory.clone();
        let message = if connect { format!("{name} was asked to connect.") } else { format!("{name} is off.") };
        let request_name = name.clone();
        self.action(scope, message, cx, async move {
            let result = if connect {
                api.mcp_connect(&directory, &request_name).await
            } else {
                api.mcp_disconnect(&directory, &request_name).await
            };
            result.map_err(|error| error.message)
        });
    }

    fn toggle_form_value(&mut self, key: String, value: String, mode: ToggleMode, cx: &mut Context<Self>) {
        let Some(FlowStep::Form { answer, .. }) = self.flow.as_mut().map(|flow| &mut flow.step) else { return };
        match mode {
            ToggleMode::Single => {
                answer.insert(key, FieldValue::String(value));
            }
            ToggleMode::Many => {
                let mut items = match answer.get(&key) {
                    Some(FieldValue::List(items)) => items.clone(),
                    _ => Vec::new(),
                };
                if let Some(index) = items.iter().position(|item| item == &value) {
                    items.remove(index);
                } else {
                    items.push(value);
                }
                answer.insert(key, FieldValue::List(items));
            }
            ToggleMode::Boolean => {
                let current = matches!(answer.get(&key), Some(FieldValue::Boolean(true)));
                answer.insert(key, FieldValue::Boolean(!current));
            }
        }
        cx.notify();
    }

    fn render_status<T>(&self, loaded: &Loaded<T>, what: &str, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        match loaded {
            Loaded::Loading => v_flex()
                .py_2()
                .child(div().text_sm().text_color(p.muted).child(format!("Loading {what}...")))
                .into_any_element(),
            Loaded::Failed(message) => v_flex()
                .gap_2()
                .py_2()
                .child(div().text_sm().text_color(p.coral).child(format!("Could not load {what}: {message}")))
                .child(
                    Button::new(SharedString::from(format!("retry-{what}")))
                        .small()
                        .label("Try again")
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                )
                .into_any_element(),
            Loaded::Ready(_) => div().into_any_element(),
        }
    }

    /// Built from the ways to sign in, like the terminal's list. The service's own provider list
    /// only has the ones that already work.
    fn providers_page(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Loaded::Ready(integrations) = &self.integrations else {
            return self.render_status(&self.integrations, "providers", p, cx);
        };
        let query = self.provider_search.read(cx).value().trim().to_lowercase();
        let rank = |id: &str| POPULAR.iter().position(|popular| *popular == id).unwrap_or(POPULAR.len());
        let mut listed: Vec<&Integration> = integrations.iter().filter(|integration| !integration.mcp).collect();
        listed.sort_by_cached_key(|integration| (rank(&integration.id), integration.name.to_lowercase()));
        let (connected, mut available): (Vec<_>, Vec<_>) =
            listed.into_iter().partition(|integration| !integration.connections.is_empty());
        let matches = |integration: &&Integration| {
            integration.name.to_lowercase().contains(&query) || integration.id.to_lowercase().contains(&query)
        };
        available.retain(matches);
        // Right after connecting, the search still names the provider that moved to the list above.
        let nothing = available.is_empty() && !connected.iter().any(matches);
        let found = available.len();
        let shown = if query.is_empty() { SHOWN } else { SHOWN * 3 };
        let more = found.saturating_sub(shown);
        available.truncate(shown);
        let connecting = self.flow.as_ref().map(|flow| flow.integration_id.as_str());
        // The provider being connected stays in view whatever is searched for.
        if let Some(open) = integrations.iter().find(|integration| Some(integration.id.as_str()) == connecting)
            && !open.mcp
            && open.connections.is_empty()
            && !available.iter().any(|integration| integration.id == open.id)
        {
            available.insert(0, open);
        }
        v_flex()
            .child(heading("Connected", p))
            .when(connected.is_empty(), |column| column.child(hint("No providers are connected yet.", p)))
            .children(connected.into_iter().map(|integration| self.provider_row(integration, p, cx)))
            .child(heading("Add a provider", p).pt_4())
            .child(div().w(px(280.)).py_1().child(Input::new(&self.provider_search).id("provider-search").small()))
            .when(nothing, |column| {
                column.child(hint(
                    if query.is_empty() { "Every provider is connected." } else { "No providers match that search." },
                    p,
                ))
            })
            .children(available.into_iter().map(|integration| self.provider_row(integration, p, cx)))
            .when(more > 0, |column| column.child(hint(format!("{more} more. Search to find them."), p).pt_2()))
            .into_any_element()
    }

    fn provider_row(&self, integration: &Integration, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let id = integration.id.clone();
        let methods = integration.connect_methods();
        let connected = !integration.connections.is_empty();
        let signing_in = self.flow.as_ref().is_some_and(|flow| flow.integration_id == id);
        let label = if integration.connections.iter().any(|connection| connection.needs_auth) {
            "Sign in again"
        } else if connected {
            "Add another"
        } else {
            "Connect"
        };
        let env = integration.methods.iter().find_map(|method| match method {
            AuthMethod::Env { names } => Some(format!("Set {} before starting BanyanCode", names.join(" or "))),
            _ => None,
        });
        let logins = integration.connections.iter().map(|connection| {
            // An unnamed login is labelled with the provider's own name.
            let mut shown = connection.clone();
            if shown.label == integration.name {
                shown.label.clear();
            }
            let summary = shown.summary();
            let row = h_flex()
                .gap_2()
                .items_center()
                .child(div().flex_1().min_w_0().truncate().text_sm().text_color(p.muted).child(summary));
            let help = connection.status_message.clone().filter(|_| connection.needs_auth);
            let with_help = |row: Div| {
                v_flex().gap_1().child(row).children(help.map(|help| div().text_sm().text_color(p.amber).child(help)))
            };
            let Some(credential) = connection.credential_id.clone() else { return with_help(row) };
            let scope = format!("cred-{credential}");
            let busy = self.pending.as_deref() == Some(scope.as_str());
            let confirming = self.confirm.as_deref() == Some(scope.as_str());
            let error = self.error_for(&scope).map(str::to_owned);
            let row =
                row.when_some(error, |row, message| row.child(div().text_sm().text_color(p.coral).child(message)));
            with_help(
                row.child(
                    Button::new(SharedString::from(format!("disconnect-{credential}")))
                        .small()
                        .ghost()
                        .label(match (busy, confirming) {
                            (true, _) => "Disconnecting...",
                            (_, true) => "Really disconnect?",
                            _ => "Disconnect",
                        })
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.disconnect_credential(scope.clone(), credential.clone(), cx)
                        })),
                ),
            )
        });
        v_flex()
            .id(SharedString::from(format!("provider-{id}")))
            .gap_1()
            .py_2()
            .border_b_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(integration.name.clone()),
                    )
                    .when(methods.is_empty() && !connected, |row| {
                        row.children(env.map(|env| div().text_sm().text_color(p.muted).child(env)))
                    })
                    // Claude Code has one login, so there is no other account to add.
                    .when(!methods.is_empty() && !signing_in && !(id == CLAUDE && integration.connected()), |row| {
                        let button = Button::new(SharedString::from(format!("connect-{id}"))).small().label(label);
                        let button = if connected && label == "Add another" { button.ghost() } else { button };
                        row.child(button.on_click(cx.listener(move |this, _, window, cx| {
                            this.cancel_flow(window, cx);
                            this.start_connect(&id, FlowSubject::Provider, window, cx);
                        })))
                    }),
            )
            .children(logins)
            .when(signing_in, |row| row.children(self.flow_panel(p, cx)))
            .into_any_element()
    }

    fn flow_panel(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let flow = self.flow.as_ref()?;
        let title = match &flow.subject {
            FlowSubject::Mcp => format!("Sign in to {}", flow.integration_name),
            FlowSubject::Provider => format!("Connect {}", flow.integration_name),
        };
        let error = flow.error.clone();
        let busy = flow.busy;
        let mut panel = v_flex()
            .id("connections-flow")
            .gap_2()
            .p_3()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                    .child(
                        Button::new("flow-close")
                            .small()
                            .ghost()
                            .label("Close")
                            .on_click(cx.listener(|this, _, window, cx| this.cancel_flow(window, cx))),
                    ),
            )
            .when_some(error, |column, message| column.child(div().text_sm().text_color(p.coral).child(message)));
        let step = self.flow.as_ref().map(|flow| &flow.step);
        let Some(step) = step else { return Some(panel.into_any_element()) };

        panel = match step {
            FlowStep::Choose => {
                let methods = self.flow.as_ref().map(|flow| flow.methods.clone()).unwrap_or_default();
                let buttons = methods.into_iter().map(|method| {
                    let label = method.label();
                    let key = method.key();
                    Button::new(SharedString::from(format!("method-{key}")))
                        .small()
                        .label(label)
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_method(method.clone(), window, cx);
                        }))
                });
                panel.child(hint("Choose how to sign in.", p)).child(h_flex().gap_1().flex_wrap().children(buttons))
            }
            FlowStep::Working(message) => panel.child(div().text_sm().text_color(p.muted).child(message.clone())),
            FlowStep::Key { label, .. } => panel
                .child(div().text_sm().text_color(p.muted).child(format!("Enter your {label}.")))
                .child(div().w(px(320.)).child(Input::new(&self.key_input).id("key-input").small()))
                .child(
                    h_flex().gap_2().child(
                        Button::new("key-submit")
                            .small()
                            .label("Connect")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| this.submit_key(window, cx))),
                    ),
                ),
            FlowStep::Form { method, answer, inputs, .. } => {
                let fields = method.form().to_vec();
                let mut form_column = panel.child(hint("Fill in these details to continue.", p));
                for field in fields {
                    if field.hidden || !field.is_active(answer) {
                        continue;
                    }
                    let mut field_column = v_flex().gap_1().py_1().child(
                        h_flex().gap_1().child(div().text_sm().child(field.label())).when(field.required, |row| {
                            row.child(div().text_xs().text_color(p.faint).child("Required"))
                        }),
                    );
                    if let Some(description) = &field.description {
                        field_column = field_column.child(hint(description.clone(), p));
                    }
                    match &field.kind {
                        FieldKind::String { options, .. } if !options.is_empty() => {
                            let selected = match answer.get(&field.key) {
                                Some(FieldValue::String(value)) => value.clone(),
                                _ => String::new(),
                            };
                            field_column = field_column.child(h_flex().gap_1().flex_wrap().children(
                                options.iter().map(|option| {
                                    let key = field.key.clone();
                                    let value = option.value.clone();
                                    let active = selected == value;
                                    let button =
                                        Button::new(SharedString::from(format!("field-{key}-{}", option.value)))
                                            .small()
                                            .label(option.label.clone());
                                    let button = if active { button.selected(true) } else { button.ghost() };
                                    button.on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_form_value(key.clone(), value.clone(), ToggleMode::Single, cx);
                                    }))
                                }),
                            ));
                        }
                        FieldKind::String { .. } | FieldKind::Number { .. } | FieldKind::Integer { .. } => {
                            if let Some(input) = inputs.get(&field.key) {
                                field_column = field_column.child(
                                    div()
                                        .w(px(320.))
                                        .child(Input::new(input).id(format!("field-input-{}", field.key)).small()),
                                );
                            }
                        }
                        FieldKind::Boolean => {
                            let active = matches!(answer.get(&field.key), Some(FieldValue::Boolean(true)));
                            let key = field.key.clone();
                            field_column = field_column.child(
                                Button::new(SharedString::from(format!("field-{key}-toggle")))
                                    .small()
                                    .label(if active { "Yes" } else { "No" })
                                    .selected(active)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_form_value(key.clone(), String::new(), ToggleMode::Boolean, cx);
                                    })),
                            );
                        }
                        FieldKind::Multiselect { options, .. } => {
                            let selected = match answer.get(&field.key) {
                                Some(FieldValue::List(items)) => items.clone(),
                                _ => Vec::new(),
                            };
                            field_column = field_column.child(h_flex().gap_1().flex_wrap().children(
                                options.iter().map(|option| {
                                    let key = field.key.clone();
                                    let value = option.value.clone();
                                    let active = selected.contains(&value);
                                    let button =
                                        Button::new(SharedString::from(format!("field-{key}-{}", option.value)))
                                            .small()
                                            .label(option.label.clone());
                                    let button = if active { button.selected(true) } else { button.ghost() };
                                    button.on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_form_value(key.clone(), value.clone(), ToggleMode::Many, cx);
                                    }))
                                }),
                            ));
                        }
                        FieldKind::External { url } => {
                            let done = matches!(answer.get(&field.key), Some(FieldValue::Boolean(true)));
                            let key = field.key.clone();
                            let mut row = h_flex().gap_2().items_center();
                            if is_web_url(url) {
                                let link = url.clone();
                                row = row.child(
                                    Button::new(SharedString::from(format!("field-open-{key}")))
                                        .small()
                                        .label("Open link")
                                        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&link))),
                                );
                            }
                            row = row.child(
                                Button::new(SharedString::from(format!("field-done-{key}")))
                                    .small()
                                    .label(if done { "Done" } else { "Mark as done" })
                                    .selected(done)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_form_value(key.clone(), String::new(), ToggleMode::Boolean, cx);
                                    })),
                            );
                            field_column = field_column.child(row);
                        }
                    }
                    form_column = form_column.child(field_column);
                }
                form_column.child(
                    h_flex().gap_2().child(
                        Button::new("form-submit")
                            .small()
                            .label("Continue")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| this.submit_form(window, cx))),
                    ),
                )
            }
            FlowStep::OAuth { label, attempt } => {
                let mut column = panel.child(
                    div().text_sm().text_color(p.muted).child(format!("{label}: finish signing in in your browser.")),
                );
                if !attempt.instructions.is_empty() {
                    column = column.child(div().text_sm().child(attempt.instructions.clone()));
                }
                if !attempt.url.is_empty() {
                    column = column.child(div().text_sm().text_color(p.muted).child(attempt.url.clone()));
                }
                let link = attempt.url.clone();
                let valid = is_web_url(&link);
                let mut row = h_flex().gap_2().items_center();
                if valid {
                    row = row.child(
                        Button::new("oauth-open")
                            .small()
                            .label("Open in browser")
                            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&link))),
                    );
                }
                row = row.child(
                    Button::new("oauth-cancel")
                        .small()
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, window, cx| this.cancel_flow(window, cx))),
                );
                column = column.child(row);
                if attempt.mode == OAuthMode::Code {
                    column =
                        column.child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(div().w(px(280.)).child(Input::new(&self.code_input).id("code-input").small()))
                                .child(
                                    Button::new("oauth-finish").small().label("Finish").disabled(busy).on_click(
                                        cx.listener(|this, _, window, cx| this.finish_oauth_code(window, cx)),
                                    ),
                                ),
                        );
                }
                column
            }
            FlowStep::Command { label, command, message, .. } => {
                let mut column = panel.child(
                    div().text_sm().text_color(p.muted).child(format!("{label}: waiting for the sign in to finish.")),
                );
                if !command.is_empty() {
                    column = column.child(div().text_sm().text_color(p.text).child(command.join(" ")));
                }
                if let Some(message) = message {
                    column = column.child(div().text_sm().text_color(p.muted).child(message.clone()));
                }
                column.child(
                    Button::new("command-cancel")
                        .small()
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, window, cx| this.cancel_flow(window, cx))),
                )
            }
        };
        Some(panel.into_any_element())
    }

    fn mcp_page(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if !matches!(self.mcp, Loaded::Ready(_)) || !matches!(self.integrations, Loaded::Ready(_)) {
            let status = match &self.integrations {
                Loaded::Failed(message) => div()
                    .text_sm()
                    .text_color(p.coral)
                    .child(format!("Could not load sign in methods: {message}"))
                    .into_any_element(),
                _ => self.render_status(&self.mcp, "MCP servers", p, cx),
            };
            return v_flex().gap_2().child(status).into_any_element();
        }
        let Loaded::Ready(servers) = &self.mcp else { return div().into_any_element() };
        let Loaded::Ready(integrations) = &self.integrations else { return div().into_any_element() };
        if servers.is_empty() {
            return v_flex()
                .gap_2()
                .child(hint("No MCP servers are configured for this folder.", p))
                .into_any_element();
        }
        let mut servers = servers.clone();
        servers.sort_by_key(|server| server.label().to_lowercase());
        let rows = servers.into_iter().map(|server| {
            let scope = format!("mcp-{}", server.name);
            let busy = self.pending.as_deref() == Some(scope.as_str());
            let confirming = self.confirm.as_deref() == Some(scope.as_str());
            let error = self.error_for(&scope).map(str::to_owned);
            let signing_in =
                self.flow.as_ref().is_some_and(|flow| Some(&flow.integration_id) == server.integration_id.as_ref());
            let (status_text, status_color, reason) = match &server.status {
                McpStatus::Connected => ("Connected", p.leaf, None),
                McpStatus::Pending => ("Connecting", p.muted, None),
                McpStatus::Disabled => ("Off", p.muted, None),
                McpStatus::Failed(reason) => ("Failed", p.coral, Some(reason.clone())),
                McpStatus::NeedsAuth(reason) => ("Needs login", p.amber, Some(reason.clone())),
                McpStatus::Unknown => ("Status unknown", p.muted, None),
            };
            let mut actions = h_flex().gap_2().items_center();
            match &server.status {
                McpStatus::Connected | McpStatus::Pending => {
                    let name = server.name.clone();
                    actions = actions.child(
                        Button::new(SharedString::from(format!("mcp-disconnect-{}", server.name)))
                            .small()
                            .label(if busy {
                                "Disconnecting..."
                            } else if confirming {
                                "Really disconnect?"
                            } else {
                                "Disconnect"
                            })
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.mcp_action(name.clone(), false, cx);
                            })),
                    );
                }
                McpStatus::NeedsAuth(_) => {
                    if let Some(integration_id) = server.integration_id.clone() {
                        let known = Self::integration_for(integrations, &integration_id)
                            .is_some_and(|integration| !integration.connect_methods().is_empty());
                        if known {
                            actions = actions.child(
                                Button::new(SharedString::from(format!("mcp-login-{}", server.name)))
                                    .small()
                                    .label("Log in")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.cancel_flow(window, cx);
                                        this.start_connect(&integration_id, FlowSubject::Mcp, window, cx);
                                    })),
                            );
                        } else {
                            let name = server.name.clone();
                            actions = actions.child(
                                Button::new(SharedString::from(format!("mcp-connect-{}", server.name)))
                                    .small()
                                    .label("Connect")
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.mcp_action(name.clone(), true, cx);
                                    })),
                            );
                        }
                    } else {
                        let name = server.name.clone();
                        actions = actions.child(
                            Button::new(SharedString::from(format!("mcp-connect-{}", server.name)))
                                .small()
                                .label("Connect")
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.mcp_action(name.clone(), true, cx);
                                })),
                        );
                    }
                    let name = server.name.clone();
                    actions = actions.child(
                        Button::new(SharedString::from(format!("mcp-disconnect-{}", server.name)))
                            .small()
                            .ghost()
                            .label(if confirming { "Really disconnect?" } else { "Disconnect" })
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.mcp_action(name.clone(), false, cx);
                            })),
                    );
                }
                McpStatus::Failed(_) | McpStatus::Disabled | McpStatus::Unknown => {
                    let name = server.name.clone();
                    actions = actions.child(
                        Button::new(SharedString::from(format!("mcp-connect-{}", server.name)))
                            .small()
                            .label(if busy { "Connecting..." } else { "Connect" })
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.mcp_action(name.clone(), true, cx);
                            })),
                    );
                }
            }
            v_flex()
                .id(SharedString::from(format!("mcp-{}", server.name)))
                .gap_1()
                .py_2()
                .border_b_1()
                .border_color(p.line)
                .child(
                    h_flex()
                        .gap_3()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(server.label()),
                        )
                        .child(div().flex_none().text_sm().text_color(status_color).child(status_text))
                        .child(actions),
                )
                .when_some(reason, |column, reason| {
                    column.child(div().text_sm().text_color(p.muted).line_clamp(3).text_ellipsis().child(reason))
                })
                .when_some(error, |column, message| column.child(div().text_sm().text_color(p.coral).child(message)))
                .when(signing_in, |row| row.children(self.flow_panel(p, cx)))
        });
        v_flex().children(rows).into_any_element()
    }

    fn skills_page(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Loaded::Ready(skills) = &self.skills else {
            let status = self.render_status(&self.skills, "skills", p, cx);
            return v_flex().gap_2().child(status).into_any_element();
        };
        let query = self.skill_search.read(cx).value().to_string().to_lowercase();
        let mut skills = skills.clone();
        skills.sort_by_key(|skill| skill.name.to_lowercase());
        let filtered: Vec<Skill> = skills
            .into_iter()
            .filter(|skill| {
                query.is_empty()
                    || skill.name.to_lowercase().contains(&query)
                    || skill
                        .description
                        .as_deref()
                        .is_some_and(|description| description.to_lowercase().contains(&query))
            })
            .collect();
        let count = filtered.len();
        let rows = filtered.into_iter().map(|skill| {
            v_flex()
                .id(SharedString::from(format!("skill-{}", skill.id)))
                .gap_1()
                .py_2()
                .border_b_1()
                .border_color(p.line)
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(skill.name))
                .when_some(skill.description, |column, description| {
                    column.child(div().text_sm().text_color(p.muted).child(description))
                })
                .into_any_element()
        });
        v_flex()
            .gap_2()
            .child(div().w(px(280.)).child(Input::new(&self.skill_search).id("skill-search").small()))
            .when(count == 0, |column| {
                column.child(hint(
                    if query.is_empty() {
                        "No skills are loaded for this folder."
                    } else {
                        "No skills match that search."
                    },
                    p,
                ))
            })
            .children(rows)
            .into_any_element()
    }

    fn plugins_page(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Loaded::Ready(plugins) = &self.plugins else {
            let status = self.render_status(&self.plugins, "plugins", p, cx);
            return v_flex().gap_2().child(status).into_any_element();
        };
        // Dozens ship with BanyanCode. They only matter here when one breaks.
        let (mut plugins, working): (Vec<Plugin>, Vec<Plugin>) = plugins
            .iter()
            .cloned()
            .partition(|plugin| plugin.source != BUILT_IN || !matches!(plugin.state, PluginState::Active));
        plugins.sort_by_key(|plugin| plugin.name.to_lowercase());
        let none = plugins.is_empty();
        let rows = plugins.into_iter().map(|plugin| {
            let (state, color, reason) = match plugin.state {
                PluginState::Active => ("Active", p.leaf, None),
                PluginState::Failed(reason) => ("Failed", p.coral, Some(reason)),
                PluginState::Unknown => ("Status unknown", p.muted, None),
            };
            v_flex()
                .id(SharedString::from(format!("plugin-{}", plugin.name)))
                .gap_1()
                .py_2()
                .border_b_1()
                .border_color(p.line)
                .child(
                    h_flex()
                        .gap_3()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(plugin.name),
                        )
                        .child(div().flex_none().text_sm().text_color(p.muted).child(plugin.source))
                        .child(div().flex_none().text_sm().text_color(color).child(state)),
                )
                .when_some(reason, |column, reason| {
                    column.child(div().text_sm().text_color(p.muted).line_clamp(3).text_ellipsis().child(reason))
                })
        });
        v_flex()
            .when(none, |column| column.child(hint("You have not added any plugins.", p)))
            .children(rows)
            .when(!working.is_empty(), |column| {
                column.child(hint(format!("{} built-in plugins are working.", working.len()), p).pt_2())
            })
            .into_any_element()
    }
}

enum ToggleMode {
    Single,
    Many,
    Boolean,
}

impl Render for ConnectionsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let tabs = Part::ALL.map(|(part, label)| {
            let button = Button::new(SharedString::from(format!("connections-tab-{}", part.key())))
                .small()
                .label(label)
                .selected(self.part == part)
                .on_click(cx.listener(move |this, _, _, cx| this.show_part(part, cx)));
            if self.part == part { button } else { button.ghost() }
        });
        let page = match self.part {
            Part::Providers => self.providers_page(p, cx),
            Part::Mcp => self.mcp_page(p, cx),
            Part::Skills => self.skills_page(p, cx),
            Part::Plugins => self.plugins_page(p, cx),
        };
        v_flex()
            .gap_2()
            .pr_3()
            .pb_4()
            .child(
                h_flex().gap_1().items_center().flex_wrap().children(tabs).child(div().flex_1()).child(
                    Button::new("connections-refresh")
                        .small()
                        .ghost()
                        .label("Refresh")
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                ),
            )
            .when_some(self.note.clone(), |column, note| column.child(div().text_sm().text_color(p.muted).child(note)))
            .when_some(self.error_for("connect").map(str::to_owned), |column, message| {
                column.child(div().text_sm().text_color(p.coral).child(message))
            })
            .child(page)
    }
}

fn demo_oauth_method() -> AuthMethod {
    AuthMethod::OAuth { id: "browser".into(), label: "Browser login".into(), form: Vec::new() }
}

fn heading(text: &'static str, p: Palette) -> Div {
    div().pt_2().text_sm().font_weight(FontWeight::MEDIUM).text_color(p.text).child(text)
}

fn hint(text: impl Into<SharedString>, p: Palette) -> Div {
    div().text_sm().text_color(p.muted).child(text.into())
}

fn demo_data() -> DemoData {
    let integrations = vec![
        Integration {
            id: "anthropic".into(),
            name: "Anthropic".into(),
            mcp: false,
            methods: vec![
                AuthMethod::Key { label: Some("API key".into()), form: Vec::new() },
                AuthMethod::Env { names: vec!["ANTHROPIC_API_KEY".into()] },
            ],
            connections: vec![Connection {
                credential_id: Some("cred-demo-anthropic".into()),
                label: "Work laptop".into(),
                method: Some("key".into()),
                env_name: None,
                needs_auth: false,
                status_message: None,
                status_url: None,
            }],
        },
        Integration {
            id: "google".into(),
            name: "Google".into(),
            mcp: false,
            methods: vec![demo_oauth_method()],
            connections: vec![Connection {
                credential_id: Some("cred-demo-google".into()),
                label: "personal@example.com".into(),
                method: Some("oauth".into()),
                env_name: None,
                needs_auth: false,
                status_message: None,
                status_url: None,
            }],
        },
        Integration {
            id: "openai".into(),
            name: "OpenAI".into(),
            mcp: false,
            methods: vec![AuthMethod::Key { label: Some("API key".into()), form: Vec::new() }],
            connections: Vec::new(),
        },
        Integration {
            id: "groq".into(),
            name: "Groq".into(),
            mcp: false,
            methods: vec![AuthMethod::External {
                id: "console".into(),
                label: "Sign in at console.groq.com".into(),
                form: vec![FormField {
                    key: "account".into(),
                    kind: FieldKind::String {
                        format: None,
                        min_length: None,
                        max_length: None,
                        pattern: None,
                        placeholder: Some("Account email".into()),
                        options: Vec::new(),
                        custom: false,
                    },
                    title: Some("Account email".into()),
                    description: Some("Used only in the sign in window.".into()),
                    required: true,
                    hidden: false,
                    when: Vec::new(),
                    default: None,
                }],
            }],
            connections: Vec::new(),
        },
        Integration {
            id: "mistral".into(),
            name: "Mistral".into(),
            mcp: false,
            methods: vec![AuthMethod::Command {
                id: "device".into(),
                label: "Sign in from a command".into(),
                command: vec!["mistral".into(), "login".into()],
            }],
            connections: Vec::new(),
        },
        Integration {
            id: "ollama".into(),
            name: "Ollama".into(),
            mcp: false,
            methods: vec![AuthMethod::Env { names: vec!["OLLAMA_HOST".into()] }],
            connections: Vec::new(),
        },
        Integration {
            id: "github".into(),
            name: "GitHub".into(),
            mcp: true,
            methods: vec![demo_oauth_method()],
            connections: Vec::new(),
        },
    ];
    let mcp = vec![
        McpServer {
            name: "docs".into(),
            title: Some("Docs search".into()),
            status: McpStatus::Connected,
            integration_id: None,
        },
        McpServer { name: "filesystem".into(), title: None, status: McpStatus::Connected, integration_id: None },
        McpServer {
            name: "github".into(),
            title: Some("GitHub".into()),
            status: McpStatus::NeedsAuth("Sign in again to continue.".into()),
            integration_id: Some("github".into()),
        },
        McpServer {
            name: "postgres".into(),
            title: Some("Postgres".into()),
            status: McpStatus::Failed("Connection refused on port 5432.".into()),
            integration_id: None,
        },
        McpServer {
            name: "linear".into(),
            title: Some("Linear".into()),
            status: McpStatus::Disabled,
            integration_id: None,
        },
    ];
    let skills = vec![
        Skill {
            id: "review".into(),
            name: "review".into(),
            description: Some("Review a change for bugs and missing tests.".into()),
        },
        Skill {
            id: "commit".into(),
            name: "commit".into(),
            description: Some("Write a clear commit message from the staged diff.".into()),
        },
        Skill {
            id: "test-writer".into(),
            name: "test-writer".into(),
            description: Some("Add focused tests for the code that changed.".into()),
        },
        Skill {
            id: "release-notes".into(),
            name: "release-notes".into(),
            description: Some("Summarise what users will notice in this release.".into()),
        },
        Skill {
            id: "docs".into(),
            name: "docs".into(),
            description: Some("Keep the README and guides in step with the code.".into()),
        },
    ];
    let plugins = vec![
        Plugin {
            id: Some("builtin".into()),
            name: "builtin".into(),
            source: "Built in".into(),
            state: PluginState::Active,
        },
        Plugin {
            id: Some("opencode-git".into()),
            name: "opencode-git".into(),
            source: "Package".into(),
            state: PluginState::Active,
        },
        Plugin {
            id: Some("team-hooks".into()),
            name: "team-hooks".into(),
            source: "Local".into(),
            state: PluginState::Failed("Could not read the plugin entry file.".into()),
        },
        Plugin {
            id: Some("notify".into()),
            name: "notify".into(),
            source: "Package".into(),
            state: PluginState::Active,
        },
    ];
    DemoData { integrations, mcp, skills, plugins }
}
