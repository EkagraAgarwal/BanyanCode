//! Settings page for the engine: helper limit, language servers, automatic
//! approval, smart search and the read-only fallback models.

use std::future::Future;

use banyan_client::engine::{self, ConfigView, LimitsView, LspView, ModelChoice, SmartSearchView, YoloView};
use banyan_client::{Api, ApiError};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Div, Entity, FontWeight, SharedString, Subscription, Window, div, px};
use serde_json::json;

use crate::state::{AppState, Signal};
use crate::theme::{self, Palette};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SmartField {
    Decision,
    Embedding,
}

pub struct EnginePage {
    state: Entity<AppState>,
    config: ConfigView,
    limits: LimitsView,
    lsp: Option<LspView>,
    yolo: Option<YoloView>,
    smart: Option<SmartSearchView>,
    loaded: bool,
    /// Smart search is saved as a whole, so it can only change once it was read.
    config_read: bool,
    busy: bool,
    error: Option<SharedString>,
    note: Option<SharedString>,
    confirm_yolo: bool,
    _subscriptions: Vec<Subscription>,
}

impl EnginePage {
    pub fn new(state: Entity<AppState>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.subscribe(&state, |_, _, signal: &Signal, cx| {
            if matches!(signal, Signal::Store(_)) {
                cx.notify();
            }
        })];
        let mut page = Self {
            state,
            config: ConfigView::default(),
            limits: LimitsView::default(),
            lsp: None,
            yolo: None,
            smart: None,
            loaded: false,
            config_read: false,
            busy: false,
            error: None,
            note: None,
            confirm_yolo: false,
            _subscriptions: subscriptions,
        };
        if page.demo(cx) {
            page.config = demo_config();
            page.limits = engine::parse_limits(&json!({
                "maxSubagents": 6,
                "maxSubagentsLimit": 20,
                "maxSubagentsDefault": 5
            }));
            page.lsp = Some(engine::parse_lsp(&json!({
                "enabled": true,
                "idleTimeoutMs": 300000,
                "servers": [
                    { "id": "rust-analyzer", "status": "connected", "languages": ["rust"] },
                    { "id": "typescript", "status": "configured", "languages": ["typescript", "tsx"] },
                    { "id": "gopls", "status": "error", "disabled": true, "disabledReason": "not installed" }
                ]
            })));
            page.yolo = Some(engine::parse_yolo(&json!({ "enabled": false, "env": false, "config": false })));
            page.smart = Some(engine::parse_smart_search(&json!({
                "enabled": true,
                "source": "setting",
                "decisionModel": "opencode-go/muse-ember-1.1",
                "embeddingModel": null,
                "decisionModels": ["opencode-go/muse-ember-1.1", "opencode-go/deepseek-v4.1-flash"],
                "embeddingModels": ["opencode-go/deepseek-v4.1-flash", "opencode-go/muse-ember-1.1"],
                "embedded": 124,
                "total": 180
            })));
            page.loaded = true;
            page.config_read = true;
            return page;
        }
        page.load(cx);
        page
    }

    fn demo(&self, cx: &App) -> bool {
        self.state.read(cx).demo.is_some()
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.demo(cx) {
            return;
        }
        let Some(api) = self.state.read(cx).api.clone() else {
            self.error = Some("The service is not connected.".into());
            cx.notify();
            return;
        };
        let directory = self.state.read(cx).directory.clone();
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (config, lsp, yolo, smart, limits) = futures::join!(
                api.config_get(&directory),
                api.lsp_status(&directory),
                api.yolo_get(&directory),
                api.smart_search(&directory),
                api.mesh_limits(&directory),
            );
            this.update(cx, |this, cx| {
                this.busy = false;
                let mut failures = Vec::new();
                match config {
                    Ok(value) => {
                        this.config = engine::parse_config_response(&value);
                        this.config_read = true;
                    }
                    Err(error) => failures.push(format!("config: {error}")),
                }
                match lsp {
                    Ok(value) => this.lsp = Some(engine::parse_lsp(&value)),
                    Err(error) => failures.push(format!("language servers: {error}")),
                }
                match yolo {
                    Ok(value) => this.yolo = Some(engine::parse_yolo(&value)),
                    Err(error) => failures.push(format!("automatic approval: {error}")),
                }
                match smart {
                    Ok(value) => this.smart = Some(engine::parse_smart_search(&value)),
                    Err(error) => failures.push(format!("smart search: {error}")),
                }
                match limits {
                    Ok(value) => this.limits = engine::parse_limits(&value),
                    Err(error) => failures.push(format!("helper limit: {error}")),
                }
                this.loaded = true;
                if failures.is_empty() {
                    this.error = None;
                } else {
                    this.error = Some(format!("Could not read the engine settings: {}.", failures.join("; ")).into());
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn send<F>(
        &mut self,
        what: &'static str,
        cx: &mut Context<Self>,
        request: impl FnOnce(Api, String) -> F + 'static,
        done: impl FnOnce(&mut Self, Result<serde_json::Value, ApiError>, &mut Context<Self>) + 'static,
    ) where
        F: Future<Output = Result<serde_json::Value, ApiError>> + 'static,
    {
        let Some(api) = self.state.read(cx).api.clone() else {
            self.error = Some(format!("Could not {what}: the service is not connected.").into());
            cx.notify();
            return;
        };
        let directory = self.state.read(cx).directory.clone();
        let request = request(api, directory);
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match answer {
                    Ok(value) => {
                        this.error = None;
                        this.note = None;
                        done(this, Ok(value), cx);
                    }
                    Err(error) => {
                        this.note = None;
                        this.error = Some(format!("Could not {what}: {error}").into());
                        done(this, Err(error), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_max(&mut self, value: u32, cx: &mut Context<Self>) {
        let value = value.clamp(1, 20);
        if self.demo(cx) {
            self.limits.max_subagents = value;
            self.note = Some(format!("Set the helper limit to {value} in the demo.").into());
            cx.notify();
            return;
        }
        self.send(
            "change the helper limit",
            cx,
            move |api, dir| api.mesh_limits_set(&dir, value),
            move |this, answer, _cx| match answer {
                Ok(value) => {
                    let parsed = engine::parse_limits_set(&value);
                    this.limits = parsed.limits;
                    if parsed.ok {
                        this.note = Some(format!("Set the helper limit to {value}.").into());
                    } else {
                        this.error = Some(
                            parsed
                                .error
                                .unwrap_or_else(|| "The service did not change the helper limit.".into())
                                .into(),
                        );
                    }
                }
                Err(_) => this.note = None,
            },
        );
    }

    fn set_swarm(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.demo(cx) {
            self.limits.swarm_mode = on;
            self.note = Some(
                if on { "Turned swarm mode on in the demo." } else { "Turned swarm mode off in the demo." }.into(),
            );
            cx.notify();
            return;
        }
        self.send(
            if on { "turn swarm mode on" } else { "turn swarm mode off" },
            cx,
            move |api, dir| api.swarm_mode_set(&dir, on),
            move |this, answer, _cx| match answer {
                Ok(value) => {
                    let parsed = engine::parse_limits_set(&value);
                    if parsed.ok {
                        this.limits = parsed.limits;
                        this.note = Some(if on { "Swarm mode is on." } else { "Swarm mode is off." }.into());
                    } else {
                        let reason = parsed.error.unwrap_or_else(|| "The service did not change swarm mode.".into());
                        this.error = Some(reason.into());
                    }
                }
                Err(_) => this.note = None,
            },
        );
    }

    fn set_lsp(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.demo(cx) {
            if let Some(lsp) = &mut self.lsp {
                lsp.enabled = on;
            }
            self.config.lsp = Some(on);
            self.note = Some(
                if on { "Turned language servers on in the demo." } else { "Turned language servers off in the demo." }
                    .into(),
            );
            cx.notify();
            return;
        }
        self.send(
            if on { "turn language servers on" } else { "turn language servers off" },
            cx,
            move |api, dir| api.config_update(&dir, json!({ "banyancode_lsp": on })),
            move |this, answer, cx| match answer {
                Ok(value) => {
                    this.config = engine::parse_config_response(&value);
                    this.note =
                        Some(if on { "Turned language servers on." } else { "Turned language servers off." }.into());
                    this.load(cx);
                }
                Err(_) => this.note = None,
            },
        );
    }

    fn set_yolo(&mut self, on: bool, cx: &mut Context<Self>) {
        self.confirm_yolo = false;
        if on && self.yolo.as_ref().is_some_and(|yolo| yolo.env) {
            cx.notify();
            return;
        }
        if self.demo(cx) {
            if let Some(yolo) = &mut self.yolo {
                yolo.enabled = on;
                yolo.config = on;
            }
            self.note = Some(
                if on {
                    "Turned automatic approval on in the demo."
                } else {
                    "Turned automatic approval off in the demo."
                }
                .into(),
            );
            cx.notify();
            return;
        }
        self.send(
            if on { "turn automatic approval on" } else { "turn automatic approval off" },
            cx,
            move |api, dir| api.yolo_set(&dir, on),
            move |this, answer, cx| match answer {
                Ok(value) => {
                    this.yolo = Some(engine::parse_yolo(&value));
                    this.note = Some(
                        if on {
                            "Automatic approval is on. Agents can run any command without asking."
                        } else {
                            "Automatic approval is off. Agents ask before commands."
                        }
                        .into(),
                    );
                    this.load(cx);
                }
                Err(_) => this.note = None,
            },
        );
    }

    fn set_smart_enabled(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.demo(cx) {
            self.config.smart_search.enabled = on;
            if let Some(smart) = &mut self.smart {
                smart.enabled = on;
                smart.source = if on { "setting".into() } else { "off".into() };
            }
            self.note = Some(
                if on { "Turned smart search on in the demo." } else { "Turned smart search off in the demo." }.into(),
            );
            cx.notify();
            return;
        }
        let patch = self.config.smart_search.with_enabled(on);
        self.send(
            if on { "turn smart search on" } else { "turn smart search off" },
            cx,
            move |api, dir| api.config_update(&dir, json!({ "banyancode_smart_search": patch })),
            move |this, answer, cx| match answer {
                Ok(value) => {
                    this.config = engine::parse_config_response(&value);
                    this.note = Some(if on { "Turned smart search on." } else { "Turned smart search off." }.into());
                    this.load(cx);
                }
                Err(_) => this.note = None,
            },
        );
    }

    fn set_smart_model(&mut self, field: SmartField, choice: ModelChoice, cx: &mut Context<Self>) {
        let what = match field {
            SmartField::Decision => "change the smart search picker model",
            SmartField::Embedding => "change the smart search embedding model",
        };
        if self.demo(cx) {
            match field {
                SmartField::Decision => match &choice {
                    ModelChoice::Auto => {
                        self.config.smart_search.decision_model = None;
                        self.config.smart_search.decision_off = false;
                    }
                    ModelChoice::Off => {
                        self.config.smart_search.decision_model = None;
                        self.config.smart_search.decision_off = true;
                    }
                    ModelChoice::Model(model) => {
                        self.config.smart_search.decision_model = Some(model.clone());
                        self.config.smart_search.decision_off = false;
                    }
                },
                SmartField::Embedding => match &choice {
                    ModelChoice::Auto => {
                        self.config.smart_search.embedding_model = None;
                        self.config.smart_search.embedding_off = false;
                    }
                    ModelChoice::Off => {
                        self.config.smart_search.embedding_model = None;
                        self.config.smart_search.embedding_off = true;
                    }
                    ModelChoice::Model(model) => {
                        self.config.smart_search.embedding_model = Some(model.clone());
                        self.config.smart_search.embedding_off = false;
                    }
                },
            }
            if let Some(smart) = &mut self.smart {
                match field {
                    SmartField::Decision => {
                        smart.decision_model = self.config.smart_search.decision_model.clone();
                    }
                    SmartField::Embedding => {
                        smart.embedding_model = self.config.smart_search.embedding_model.clone();
                    }
                }
            }
            self.note = Some("Saved the smart search model in the demo.".into());
            cx.notify();
            return;
        }
        let patch = match field {
            SmartField::Decision => self.config.smart_search.decision_patch(choice),
            SmartField::Embedding => self.config.smart_search.embedding_patch(choice),
        };
        self.send(
            what,
            cx,
            move |api, dir| api.config_update(&dir, json!({ "banyancode_smart_search": patch })),
            move |this, answer, cx| match answer {
                Ok(value) => {
                    this.config = engine::parse_config_response(&value);
                    this.note = Some("Saved the smart search model.".into());
                    this.load(cx);
                }
                Err(_) => this.note = None,
            },
        );
    }

    fn refresh_models(&mut self, cx: &mut Context<Self>) {
        if self.demo(cx) {
            self.note = Some("Refreshed the model list in the demo.".into());
            cx.notify();
            return;
        }
        self.state.update(cx, |state, cx| state.refresh_models(cx));
        self.note = Some("Read the model list again.".into());
        self.load(cx);
        cx.notify();
    }

    fn smart_row(&self, field: SmartField, p: Palette, cx: &mut Context<Self>) -> Div {
        let config = &self.config.smart_search;
        let status = self.smart.as_ref();
        let (title, current, off, models) = match field {
            SmartField::Decision => (
                "Model that picks context",
                config.decision_model.clone(),
                config.decision_off,
                status.map(|status| status.decision_models.clone()).unwrap_or_default(),
            ),
            SmartField::Embedding => (
                "Model that embeds files",
                config.embedding_model.clone(),
                config.embedding_off,
                status.map(|status| status.embedding_models.clone()).unwrap_or_default(),
            ),
        };
        let current_choice = if off {
            ModelChoice::Off
        } else {
            match current.clone() {
                Some(model) => ModelChoice::Model(model),
                None => ModelChoice::Auto,
            }
        };
        let mut options: Vec<(ModelChoice, String)> = vec![(ModelChoice::Auto, "Automatic".into())];
        for model in models {
            let choice = ModelChoice::Model(model.clone());
            if !options.iter().any(|(known, _)| known == &choice) {
                options.push((choice, model));
            }
        }
        if let Some(model) = current {
            let choice = ModelChoice::Model(model.clone());
            if !options.iter().any(|(known, _)| known == &choice) {
                options.push((choice, model));
            }
        }
        options.push((ModelChoice::Off, "None".into()));
        v_flex().gap_1().child(div().text_sm().text_color(p.muted).child(title)).child(
            h_flex().gap_1().flex_wrap().children(options.into_iter().map(|(choice, label)| {
                let selected = choice == current_choice;
                let button = Button::new(SharedString::from(format!("smart-{}-{label}", field_key(field))))
                    .small()
                    .label(label.clone())
                    .selected(selected);
                let button = if selected { button } else { button.ghost() };
                let choice = choice.clone();
                button.disabled(self.busy || !self.config_read).on_click(cx.listener(move |this, _, _, cx| {
                    this.set_smart_model(field, choice.clone(), cx);
                }))
            })),
        )
    }
}

fn field_key(field: SmartField) -> &'static str {
    match field {
        SmartField::Decision => "decision",
        SmartField::Embedding => "embedding",
    }
}

impl Render for EnginePage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let busy = self.busy;
        let note = self.note.clone().map(|note| div().text_sm().text_color(p.leaf).child(note));
        let error = self.error.clone().map(|error| {
            v_flex().gap_1().child(div().text_sm().text_color(p.coral).child(error)).child(
                Button::new("engine-retry")
                    .small()
                    .ghost()
                    .label("Try again")
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
            )
        });
        let status = if self.busy {
            Some("Talking to the service...".to_owned())
        } else if !self.loaded && self.error.is_none() {
            Some("Reading the engine settings...".to_owned())
        } else {
            None
        };
        let limit = self.limits.limit.clamp(1, 20);
        let max = self.limits.max_subagents.clamp(1, 20);
        let lsp = self.lsp.clone().unwrap_or_default();
        let yolo = self.yolo.clone().unwrap_or_default();
        let yolo_env = yolo.env;
        let smart = self.smart.clone().unwrap_or_default();
        let enabled = self.config.smart_search.enabled;
        let fallbacks = self.config.fallback_models.clone();
        // Dozens are known and start when a file needs them, so only those doing something are named.
        let lsp_active: Vec<&str> =
            lsp.servers.iter().filter(|server| server.status == "connected").map(|server| server.id.as_str()).collect();
        let lsp_line = match (lsp.servers.len(), lsp_active.is_empty()) {
            (0, _) => "No language servers are set up.".to_owned(),
            (known, true) => format!("{known} known, none running. They start when a file needs them."),
            (_, false) => format!("Running: {}.", lsp_active.join(", ")),
        };
        let lsp_errors: Vec<String> = lsp
            .servers
            .iter()
            .filter_map(|server| server.disabled_reason.clone().map(|reason| format!("{}: {reason}", server.id)))
            .collect();
        let smart_status = if smart.enabled {
            Some((format!("Indexed {} of {} files.", smart.embedded, smart.total), smart.problem.clone()))
        } else {
            None
        };
        let confirm_yolo = self.confirm_yolo && !yolo.env;
        let smart_problem = smart_status
            .as_ref()
            .and_then(|(_, problem)| problem.clone())
            .map(|problem| div().text_sm().text_color(p.amber).child(problem));
        let smart_line = smart_status.map(|(line, _)| line);
        v_flex()
            .gap_2()
            .pr_3()
            .pb_4()
            .child(div().pt_2().text_sm().font_weight(FontWeight::MEDIUM).child("Engine"))
            .child(
                div().text_sm().text_color(p.muted).child(
                    "How agents work. Changes apply to every project.",
                ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .items_center()
                    .child(
                        Button::new("engine-refresh")
                            .small()
                            .ghost()
                            .label("Refresh")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                    )
                    .child(
                        Button::new("engine-refresh-models")
                            .small()
                            .label("Refresh model list")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_models(cx))),
                    ),
            )
            .children(note)
            .children(error)
            .children(status.map(|status| div().text_sm().text_color(p.muted).child(status)))
            .child(heading("Most helpers at once", p))
            .child(hint("The highest number of helpers one request may run at the same time.", p))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .items_center()
                    .child(
                        Button::new("engine-max-less")
                            .small()
                            .icon(IconName::Minus)
                            .tooltip("One fewer")
                            .disabled(busy || max <= 1)
                            .on_click(cx.listener(move |this, _, _, cx| this.set_max(max - 1, cx))),
                    )
                    .child(div().w(px(28.)).text_center().text_sm().child(max.to_string()))
                    .child(
                        Button::new("engine-max-more")
                            .small()
                            .icon(IconName::Plus)
                            .tooltip("One more")
                            .disabled(busy || max >= limit)
                            .on_click(cx.listener(move |this, _, _, cx| this.set_max(max + 1, cx))),
                    ),
            )
            .child(heading("Swarm mode", p))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(theme::toggle(
                                "engine-swarm",
                                "Swarm mode",
                                self.limits.swarm_mode,
                                busy,
                                p,
                                {
                                    let view = cx.entity().downgrade();
                                    move |on, _, cx| {
                                        view.update(cx, |this, cx| this.set_swarm(on, cx)).ok();
                                    }
                                },
                            ))
                            .child(div().text_sm().child(if self.limits.swarm_mode { "On" } else { "Off" })),
                    )
                    .child(hint(
                        "Lets agents split a task across helpers that work at the same time.",
                        p,
                    )),
            )
            .child(heading("Language servers", p))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(theme::toggle(
                                "engine-lsp",
                                "Language servers",
                                lsp.enabled,
                                busy,
                                p,
                                {
                                    let view = cx.entity().downgrade();
                                    move |on, _, cx| {
                                        view.update(cx, |this, cx| this.set_lsp(on, cx)).ok();
                                    }
                                },
                            ))
                            .child(div().text_sm().child(if lsp.enabled { "On" } else { "Off" })),
                    )
                    .child(hint(
                        "Give agents definitions and diagnostics from installed language servers.",
                        p,
                    ))
                    .when(lsp.enabled, |column| column.child(hint(lsp_line, p)))
                    .children(lsp_errors.into_iter().map(|line| {
                        div().text_xs().text_color(p.amber).child(line)
                    })),
            )
            .child(heading("Approve everything automatically", p))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(theme::toggle(
                                "engine-yolo",
                                "Approve everything automatically",
                                yolo.enabled,
                                busy || yolo.env,
                                p,
                                {
                                    let view = cx.entity().downgrade();
                                    move |on, _, cx| {
                                        view.update(cx, |this, cx| {
                                            if on && !yolo_env {
                                                this.confirm_yolo = true;
                                                cx.notify();
                                            } else {
                                                this.set_yolo(on, cx);
                                            }
                                        })
                                        .ok();
                                    }
                                },
                            ))
                            .child(div().text_sm().child(if yolo.enabled { "On" } else { "Off" })),
                    )
                    .child(hint(
                        "Approves every command and edit without asking. Leave it off unless you trust the agent.",
                        p,
                    ))
                    .when(yolo.env, |column| {
                        column.child(
                            div().text_sm().text_color(p.amber).child(
                                "Forced on by BANYANCODE_YOLO_MODE in the environment. Change that variable to turn it off.",
                            ),
                        )
                    }),
            )
            .when(confirm_yolo, |page| {
                page.child(
                    v_flex()
                        .gap_2()
                        .p_3()
                        .rounded(p.corners.normal)
                        .border_1()
                        .border_color(p.amber)
                        .bg(p.raised)
                        .child(
                            div().text_sm().text_color(p.amber).child(
                                "Turning this on lets agents run any command without asking. Are you sure?",
                            ),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("engine-yolo-confirm")
                                        .small()
                                        .primary()
                                        .label("Let agents run any command")
                                        .disabled(busy)
                                        .on_click(cx.listener(|this, _, _, cx| this.set_yolo(true, cx))),
                                )
                                .child(
                                    Button::new("engine-yolo-cancel")
                                        .small()
                                        .ghost()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm_yolo = false;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .child(heading("Smart search", p))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(theme::toggle(
                                "engine-smart",
                                "Smart search",
                                enabled,
                                busy || !self.config_read,
                                p,
                                {
                                    let view = cx.entity().downgrade();
                                    move |on, _, cx| {
                                        view.update(cx, |this, cx| this.set_smart_enabled(on, cx)).ok();
                                    }
                                },
                            ))
                            .child(div().text_sm().child(if enabled { "On" } else { "Off" })),
                    )
                    .child(hint(
                        "Lets the service pick the files that matter before a search runs.",
                        p,
                    ))
                    .children(smart_line.map(|line| div().text_sm().text_color(p.muted).child(line)))
                    .children(smart_problem),
            )
            .child(self.smart_row(SmartField::Decision, p, cx))
            .child(self.smart_row(SmartField::Embedding, p, cx))
            .child(heading("Fallback models", p))
            .child(hint(
                "Read only here. Edit banyancode_fallback_models in banyancode.json to change them.",
                p,
            ))
            .children(if fallbacks.is_empty() {
                Some(div().text_sm().text_color(p.muted).child("No fallback models are set."))
            } else {
                None
            })
            .children(fallbacks.into_iter().map(move |model| {
                div()
                    .text_sm()
                    .text_color(p.text)
                    .child(model)
            }))
    }
}

fn demo_config() -> ConfigView {
    engine::parse_config(&json!({
        "banyancode_max_subagents": 6,
        "banyancode_lsp": true,
        "banyancode_yolo_mode": false,
        "banyancode_smart_search": {
            "enabled": true,
            "decision_model": "opencode-go/muse-ember-1.1"
        },
        "banyancode_fallback_models": ["opencode-go/deepseek-v4.1-flash", "opencode-go/muse-ember-1.1"]
    }))
}

fn heading(text: &'static str, p: Palette) -> Div {
    div().pt_2().text_sm().font_weight(FontWeight::MEDIUM).text_color(p.text).child(text)
}

fn hint(text: impl Into<SharedString>, p: Palette) -> Div {
    div().text_sm().text_color(p.muted).child(text.into())
}
