//! Settings page for every agent: model, thinking, on or off, instructions and
//! adding a new agent. Changes apply to every project.

use std::future::Future;

use banyan_client::engine::{self, ConfigView, NewAgent};
use banyan_client::{AgentInfo, Api, ApiError, ModelRef};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Disableable, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Div, Entity, FontWeight, Role, SharedString, Subscription, Window, div, px};

use crate::state::{AppState, Signal};
use crate::theme::{self, Palette};
use crate::views::model_list;

#[derive(Clone, PartialEq)]
enum Picking {
    Agent(String),
    New,
}

pub struct AgentsPage {
    state: Entity<AppState>,
    config: ConfigView,
    loaded: bool,
    busy: bool,
    error: Option<SharedString>,
    note: Option<SharedString>,
    picking: Option<Picking>,
    search: Entity<InputState>,
    thinking_for: Option<String>,
    prompt_for: Option<String>,
    prompt: Entity<TextareaState>,
    adding: bool,
    new_name: Entity<InputState>,
    new_description: Entity<InputState>,
    new_instructions: Entity<TextareaState>,
    new_mode: String,
    new_model: Option<ModelRef>,
    save_error: Option<SharedString>,
    demo_added: Vec<AgentInfo>,
    _subscriptions: Vec<Subscription>,
}

impl AgentsPage {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models"));
        let prompt = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 8));
        let new_name = cx.new(|cx| InputState::new(window, cx).placeholder("Name, for example docs"));
        let new_description = cx.new(|cx| InputState::new(window, cx).placeholder("What this agent does"));
        let new_instructions =
            cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 6).placeholder("Instructions for this agent"));
        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe(&state, |_, _, signal: &Signal, cx| {
            if matches!(signal, Signal::Store(_)) {
                cx.notify();
            }
        }));
        subscriptions.push(cx.subscribe_in(&search, window, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        }));
        subscriptions.push(cx.subscribe_in(&new_name, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.save_error = None;
                cx.notify();
            }
        }));
        let demo = state.read(cx).demo.is_some();
        let mut page = Self {
            state: state.clone(),
            config: ConfigView::default(),
            loaded: false,
            busy: false,
            error: None,
            note: None,
            picking: None,
            search,
            thinking_for: None,
            prompt_for: None,
            prompt,
            adding: false,
            new_name,
            new_description,
            new_instructions,
            new_mode: "subagent".into(),
            new_model: None,
            save_error: None,
            demo_added: Vec::new(),
            _subscriptions: subscriptions,
        };
        if demo {
            page.config = demo_config();
            page.loaded = true;
            return page;
        }
        state.update(cx, |state, cx| state.refresh_agents(cx));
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
        let request = api.config_get(&directory);
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match answer {
                    Ok(value) => {
                        this.config = engine::parse_config_response(&value);
                        this.loaded = true;
                        this.error = None;
                    }
                    Err(error) => this.error = Some(format!("Could not read the agents: {error}").into()),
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

    fn refresh_agents(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.refresh_agents(cx));
    }

    fn set_model(&mut self, id: String, model: Option<ModelRef>, cx: &mut Context<Self>) {
        self.picking = None;
        if self.demo(cx) {
            let saved = model.is_some();
            self.config.agents.entry(id).or_default().model = model;
            self.note =
                Some(if saved { "Saved the model in the demo." } else { "Cleared the model in the demo." }.into());
            cx.notify();
            return;
        }
        let name = id.clone();
        let request_model = model.clone();
        self.send(
            if model.is_some() { "save the model" } else { "clear the model" },
            cx,
            move |api, dir| api.agent_model(&dir, &name, request_model.as_ref()),
            move |this, answer, cx| match answer {
                Ok(value) => {
                    this.config = engine::parse_config(&value);
                    this.refresh_agents(cx);
                    this.note = Some(
                        if this.config.agents.get(&id).and_then(|agent| agent.model.as_ref()).is_some() {
                            "Saved the model."
                        } else {
                            "Cleared the model."
                        }
                        .into(),
                    );
                }
                Err(_) => this.note = None,
            },
        );
    }

    fn set_enabled(&mut self, id: String, enabled: bool, cx: &mut Context<Self>) {
        if self.demo(cx) {
            self.config.agents.entry(id).or_default().enabled = Some(enabled);
            self.note = Some(
                if enabled { "Turned the agent on in the demo." } else { "Turned the agent off in the demo." }.into(),
            );
            cx.notify();
            return;
        }
        let name = id.clone();
        self.send(
            if enabled { "turn the agent on" } else { "turn the agent off" },
            cx,
            move |api, dir| api.agent_enabled(&dir, &name, enabled),
            move |this, answer, cx| match answer {
                Ok(value) => {
                    this.config = engine::parse_config(&value);
                    this.refresh_agents(cx);
                    this.note = Some(if enabled { "Turned the agent on." } else { "Turned the agent off." }.into());
                }
                Err(_) => this.note = None,
            },
        );
    }

    /// `None` goes back to the default level.
    fn set_thinking(&mut self, id: String, level: Option<String>, cx: &mut Context<Self>) {
        self.thinking_for = None;
        if self.demo(cx) {
            self.config.agents.entry(id).or_default().thinking = level;
            self.note = Some("Saved the thinking level in the demo.".into());
            cx.notify();
            return;
        }
        let model = self.config.agents.get(&id).and_then(|config| config.model.clone());
        self.send(
            "save the thinking level",
            cx,
            move |api, dir| api.agent_thinking(&dir, &id, level.as_deref(), model.as_ref()),
            move |this, answer, cx| {
                if let Ok(value) = answer {
                    this.config = engine::parse_config(&value);
                    this.refresh_agents(cx);
                    this.note = Some("Saved the thinking level.".into());
                }
            },
        );
    }

    fn open_prompt(&mut self, agent: &AgentInfo, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.config.agents.get(&agent.id).and_then(|config| config.prompt.clone()).unwrap_or_default();
        self.prompt.update(cx, |input, cx| input.set_value(current, window, cx));
        self.close_panels();
        self.prompt_for = Some(agent.id.clone());
        cx.notify();
    }

    fn save_prompt(&mut self, id: String, cx: &mut Context<Self>) {
        let prompt = self.prompt.read(cx).value().to_string();
        self.prompt_for = None;
        if self.demo(cx) {
            self.config.agents.entry(id).or_default().prompt = Some(prompt);
            self.note = Some("Saved the instructions in the demo.".into());
            cx.notify();
            return;
        }
        let name = id.clone();
        self.send(
            "save the instructions",
            cx,
            move |api, dir| api.agent_prompt(&dir, &name, &prompt),
            move |this, answer, cx| match answer {
                Ok(value) => {
                    this.config = engine::parse_config(&value);
                    this.refresh_agents(cx);
                    this.note = Some("Saved the instructions.".into());
                }
                Err(_) => this.note = None,
            },
        );
    }

    fn open_picker(&mut self, picking: Picking, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |input, cx| input.set_value("", window, cx));
        self.close_panels();
        self.picking = Some(picking);
        cx.notify();
    }

    /// One panel is open at a time, so the list stays short.
    fn close_panels(&mut self) {
        self.picking = None;
        self.thinking_for = None;
        self.prompt_for = None;
    }

    fn pick(&mut self, owner: &str, model: ModelRef, cx: &mut Context<Self>) {
        if owner == "new" {
            self.new_model = Some(model);
            self.picking = None;
            cx.notify();
            return;
        }
        self.set_model(owner.to_owned(), Some(model), cx);
    }

    fn reset_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_name.update(cx, |input, cx| input.set_value("", window, cx));
        self.new_description.update(cx, |input, cx| input.set_value("", window, cx));
        self.new_instructions.update(cx, |input, cx| input.set_value("", window, cx));
        self.new_mode = "subagent".into();
        self.new_model = None;
        self.save_error = None;
    }

    fn save_new(&mut self, cx: &mut Context<Self>) {
        let name = self.new_name.read(cx).value().trim().to_owned();
        if let Some(problem) = engine::agent_name_problem(&name) {
            self.save_error = Some(problem.into());
            cx.notify();
            return;
        }
        let agent = NewAgent {
            name: name.clone(),
            description: self.new_description.read(cx).value().trim().to_owned(),
            mode: self.new_mode.clone(),
            model: self.new_model.clone(),
            prompt: self.new_instructions.read(cx).value().to_string(),
        };
        if self.demo(cx) {
            self.demo_added.push(AgentInfo {
                id: name.clone(),
                name: name.clone(),
                description: (!agent.description.is_empty()).then(|| agent.description.clone()),
                mode: agent.mode.clone(),
                hidden: false,
                color: None,
                model: agent.model.clone(),
            });
            self.adding = false;
            self.picking = None;
            self.note = Some(format!("Saved agent {name} in the demo.").into());
            cx.notify();
            return;
        }
        self.save_error = None;
        let label = name.clone();
        self.send(
            "save the agent",
            cx,
            move |api, dir| api.agent_save(&dir, &agent),
            move |this, answer, cx| match answer {
                Ok(value) => match engine::parse_saved_agent(&value) {
                    Ok(_) => {
                        this.adding = false;
                        this.picking = None;
                        this.save_error = None;
                        this.note = Some(format!("Saved agent {label}.").into());
                        this.refresh_agents(cx);
                        this.reload_config(cx);
                    }
                    Err(problem) => this.save_error = Some(problem.into()),
                },
                Err(error) => this.save_error = Some(format!("The service could not save the agent: {error}").into()),
            },
        );
    }

    fn reload_config(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.state.read(cx).api.clone() else { return };
        let directory = self.state.read(cx).directory.clone();
        let request = api.config_get(&directory);
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |this, cx| {
                match answer {
                    Ok(value) => this.config = engine::parse_config_response(&value),
                    Err(error) => this.error = Some(format!("Could not read the agents: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn picker(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let query = self.search.read(cx).value().to_string();
        let rows = {
            let state = self.state.read(cx);
            model_list::rows(state, &query)
        };
        let owner = match &self.picking {
            Some(Picking::New) => "new".to_owned(),
            Some(Picking::Agent(id)) => id.clone(),
            None => return div(),
        };
        let mut items: Vec<AnyElement> = Vec::new();
        for row in rows {
            if row.heading {
                items.push(
                    div()
                        .px_2()
                        .pt_2()
                        .pb_1()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.faint)
                        .child(row.label)
                        .into_any_element(),
                );
                continue;
            }
            let Some(model) = row.model else { continue };
            let id = SharedString::from(format!("pick-{owner}-{}-{}", model.provider, model.id));
            let label = if row.detail.is_empty() { row.label } else { format!("{} ({})", row.label, row.detail) };
            let owner = owner.clone();
            items.push(
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(SharedString::from(label.clone()))
                    .tab_index(0)
                    .px_2()
                    .py_1()
                    .rounded(p.corners.normal)
                    .cursor_pointer()
                    .text_sm()
                    .hover(|row| row.bg(p.lifted))
                    .focus_visible(|row| row.bg(p.lifted))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(&owner, model.clone(), cx)))
                    .into_any_element(),
            );
        }
        let list: AnyElement = if items.is_empty() {
            div().px_2().py_2().text_sm().text_color(p.muted).child("No models match.").into_any_element()
        } else {
            div()
                .id("model-picker-list")
                .max_h(px(190.))
                .overflow_y_scroll()
                .child(v_flex().children(items))
                .into_any_element()
        };
        v_flex()
            .gap_1()
            .p_2()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line)
            .bg(p.bg)
            .child(Input::new(&self.search).small())
            .child(list)
    }

    fn agent_card(&self, agent: AgentInfo, p: Palette, cx: &mut Context<Self>) -> gpui_kit::Stateful<Div> {
        let config = self.config.agents.get(&agent.id).cloned().unwrap_or_default();
        let enabled = config.enabled.unwrap_or(true);
        let model = config.model.clone().or_else(|| agent.model.clone());
        let is_override = config.model.is_some();
        let model_text = match &model {
            Some(model) => {
                let state = self.state.read(cx);
                let name = state.store.model(model).map(|known| known.name.clone()).unwrap_or_else(|| model.id.clone());
                let provider = state
                    .store
                    .providers
                    .iter()
                    .find(|provider| provider.id == model.provider)
                    .map(|provider| provider.name.clone())
                    .unwrap_or_else(|| model.provider.clone());
                format!("{name} ({provider})")
            }
            None => "Uses the session's model".into(),
        };
        // Only helpers can be off, and the service lists one that is off without its real role.
        let helper = agent.mode == "subagent" || !enabled;
        // The service reads them in this order. Only helpers use the default level from the config.
        let set = config
            .variant
            .clone()
            .or_else(|| config.model.as_ref().and_then(|model| model.variant.clone()))
            .or_else(|| config.thinking.clone());
        let thinking = match (&set, helper) {
            (Some(level), _) => level.clone(),
            (None, true) => format!("{} (default)", self.config.thinking_default),
            (None, false) => "default".to_owned(),
        };
        let mut levels: Vec<String> = model
            .as_ref()
            .and_then(|model| self.state.read(cx).store.model(model))
            .map(|known| known.variants.iter().map(|variant| variant.id.clone()).collect())
            .unwrap_or_default();
        if levels.is_empty() {
            levels = ["off", "low", "medium", "high", "max"].map(str::to_owned).to_vec();
        }
        levels.extend(set.iter().filter(|level| !levels.contains(level)).cloned().collect::<Vec<_>>());
        let has_model = model.is_some();
        let role = if helper { "Helper" } else { "Main agent" };
        let has_prompt = config.prompt.as_ref().is_some_and(|prompt| !prompt.trim().is_empty());
        // The service names its own agents "coder" next to the host's "Build".
        let mut letters = if agent.name.is_empty() { agent.id.chars() } else { agent.name.chars() };
        let name: String = letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect();
        let about = match agent.description.as_deref().filter(|text| !text.is_empty()) {
            Some(text) => format!("{role} · {text}"),
            None => role.to_owned(),
        };
        let id = agent.id.clone();
        let picking = self.picking.as_ref() == Some(&Picking::Agent(id.clone()));
        let thinking_open = self.thinking_for.as_ref() == Some(&id);
        let editing = self.prompt_for.as_ref() == Some(&id);
        let view = cx.entity().downgrade();
        let key = |part: &str| SharedString::from(format!("agent-{part}-{id}"));
        let choose_model = {
            let id = id.clone();
            Button::new(key("model"))
                .small()
                .label(model_text)
                .tooltip("Change the model")
                .selected(picking)
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if picking {
                        this.close_panels();
                        cx.notify();
                        return;
                    }
                    this.open_picker(Picking::Agent(id.clone()), window, cx);
                }))
        };
        let choose_thinking = {
            let id = id.clone();
            Button::new(key("thinking"))
                .small()
                .label(format!("Thinking: {thinking}"))
                .tooltip("Change how long it thinks")
                .selected(thinking_open)
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_panels();
                    this.thinking_for = (!thinking_open).then(|| id.clone());
                    cx.notify();
                }))
        };
        let edit_prompt = {
            let agent = agent.clone();
            Button::new(key("prompt"))
                .small()
                .ghost()
                .label(if has_prompt { "Own instructions" } else { "Instructions" })
                .selected(editing)
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if editing {
                        this.close_panels();
                        cx.notify();
                        return;
                    }
                    this.open_prompt(&agent, window, cx);
                }))
        };
        let toggle = {
            let id = id.clone();
            theme::toggle(key("enabled"), SharedString::from(format!("Use {name}")), enabled, self.busy, p, {
                move |on, _, cx| {
                    view.update(cx, |this, cx| this.set_enabled(id.clone(), on, cx)).ok();
                }
            })
        };
        v_flex()
            .id(SharedString::from(format!("agent-card-{id}")))
            .gap_2()
            .py_3()
            .border_b_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if enabled { p.text } else { p.muted })
                                    .child(name),
                            )
                            .child(div().text_sm().text_color(p.muted).line_clamp(2).text_ellipsis().child(about)),
                    )
                    // The service only lets helpers be turned off.
                    .when(helper, |row| row.child(toggle)),
            )
            .when(enabled, |card| {
                card.child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(choose_model)
                        .when(has_model, |row| row.child(choose_thinking))
                        .child(edit_prompt),
                )
            })
            .when(enabled && picking, |card| {
                let id = id.clone();
                card.child(self.picker(p, cx)).when(is_override, |card| {
                    card.child(
                        h_flex().child(
                            Button::new(key("clear"))
                                .small()
                                .ghost()
                                .label("Clear the model set here")
                                .disabled(self.busy)
                                .on_click(cx.listener(move |this, _, _, cx| this.set_model(id.clone(), None, cx))),
                        ),
                    )
                })
            })
            .when(enabled && thinking_open, |card| {
                card.child(h_flex().gap_1().flex_wrap().children(
                    std::iter::once(None).chain(levels.into_iter().map(Some)).map(|level| {
                        let selected = level == set;
                        let label = level.clone().unwrap_or_else(|| "default".to_owned());
                        let button = Button::new(key(&format!("think-{label}"))).small().label(label);
                        let button = if selected { button.selected(true) } else { button.ghost() };
                        let id = id.clone();
                        button.disabled(self.busy).on_click(cx.listener(move |this, _, _, cx| {
                            this.set_thinking(id.clone(), level.clone(), cx);
                        }))
                    }),
                ))
            })
            .when(enabled && editing, |card| {
                let id = id.clone();
                card.child(
                    v_flex()
                        .gap_2()
                        .child(div().text_sm().text_color(p.muted).child(
                            "These replace the agent's built-in instructions. Leave it empty to use the built-in ones.",
                        ))
                        .child(Textarea::new(&self.prompt))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new(key("prompt-save"))
                                        .small()
                                        .primary()
                                        .label("Save instructions")
                                        .disabled(self.busy)
                                        .on_click(cx.listener(move |this, _, _, cx| this.save_prompt(id.clone(), cx))),
                                )
                                .child(Button::new(key("prompt-cancel")).small().ghost().label("Cancel").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.close_panels();
                                        cx.notify();
                                    }),
                                )),
                        ),
                )
            })
    }

    fn add_form(&self, p: Palette, cx: &mut Context<Self>) -> gpui_kit::Stateful<Div> {
        let model_text = match &self.new_model {
            Some(model) => {
                let state = self.state.read(cx);
                let name = state.store.model(model).map(|known| known.name.clone()).unwrap_or_else(|| model.id.clone());
                format!("{name} ({})", model.provider)
            }
            None => "Uses the session's model".into(),
        };
        let mode_button = |label: &'static str, value: &'static str, cx: &mut Context<Self>| {
            let selected = self.new_mode == value;
            let button = Button::new(SharedString::from(format!("new-agent-mode-{value}")))
                .small()
                .label(label)
                .selected(selected);
            let button = if selected { button } else { button.ghost() };
            let mode = value.to_owned();
            button.on_click(cx.listener(move |this, _, _, cx| {
                this.new_mode = mode.clone();
                cx.notify();
            }))
        };
        let picking_new = self.picking == Some(Picking::New);
        let save_error = self.save_error.clone().map(|error| div().text_sm().text_color(p.coral).child(error));
        v_flex()
            .id("add-agent-form")
            .gap_2()
            .p_3()
            .rounded(p.corners.large)
            .border_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child("Add an agent"))
            .child(
                div()
                    .text_sm()
                    .text_color(p.muted)
                    .child("New agents are saved to your BanyanCode config and are available in every project."),
            )
            .child(div().text_sm().text_color(p.muted).child("Name"))
            .child(Input::new(&self.new_name).small())
            .child(div().text_sm().text_color(p.muted).child("Description"))
            .child(Input::new(&self.new_description).small())
            .child(div().text_sm().text_color(p.muted).child("Role"))
            .child(
                h_flex()
                    .gap_1()
                    .child(mode_button("Main agent", "primary", cx))
                    .child(mode_button("Helper", "subagent", cx)),
            )
            .child(div().text_sm().text_color(p.muted).child("Model"))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .items_center()
                    .child(div().text_sm().child(model_text))
                    .child(
                        Button::new("new-agent-pick")
                            .small()
                            .label(if picking_new {
                                "Close model list"
                            } else if self.new_model.is_some() {
                                "Change model"
                            } else {
                                "Pick model"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.picking == Some(Picking::New) {
                                    this.picking = None;
                                    cx.notify();
                                } else {
                                    this.open_picker(Picking::New, window, cx);
                                }
                            })),
                    )
                    .child(
                        Button::new("new-agent-clear")
                            .small()
                            .ghost()
                            .label("Clear model")
                            .disabled(self.new_model.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.new_model = None;
                                cx.notify();
                            })),
                    ),
            )
            .when(picking_new, |form| form.child(self.picker(p, cx)))
            .child(div().text_sm().text_color(p.muted).child("Instructions"))
            .child(div().child(Textarea::new(&self.new_instructions)))
            .children(save_error)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("new-agent-save")
                            .small()
                            .primary()
                            .label("Save agent")
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.save_new(cx))),
                    )
                    .child(Button::new("new-agent-cancel").small().ghost().label("Cancel").on_click(cx.listener(
                        |this, _, window, cx| {
                            this.adding = false;
                            this.picking = None;
                            this.reset_new(window, cx);
                            cx.notify();
                        },
                    ))),
            )
    }
}

impl Render for AgentsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let mut agents: Vec<AgentInfo> = self.state.read(cx).store.agents.clone();
        let has_agents = !agents.is_empty() || !self.demo_added.is_empty();
        if self.demo(cx) {
            for agent in &mut agents {
                if agent.id == "tester" {
                    agent.model = None;
                }
            }
            agents.extend(self.demo_added.iter().cloned());
        }
        agents.retain(|agent| !agent.hidden);
        // A helper that is turned off is gone from the service's list, but can be turned on again.
        for (id, config) in &self.config.agents {
            if config.enabled == Some(false) && !agents.iter().any(|agent| &agent.id == id) {
                agents.push(AgentInfo {
                    id: id.clone(),
                    name: id.clone(),
                    description: config.description.clone(),
                    mode: "subagent".into(),
                    hidden: false,
                    color: None,
                    model: None,
                });
            }
        }
        // The service moves an agent when it is turned on or off. Here everyone keeps their place.
        let off = |id: &String| self.config.agents.get(id).is_some_and(|config| config.enabled == Some(false));
        agents.sort_by_cached_key(|agent| (agent.mode == "subagent" || off(&agent.id), agent.id.to_lowercase()));
        let cards: Vec<AnyElement> =
            agents.into_iter().map(|agent| self.agent_card(agent, p, cx).into_any_element()).collect();
        let note = self.note.clone().map(|note| div().text_sm().text_color(p.leaf).child(note));
        let error = self.error.clone().map(|error| {
            v_flex().gap_1().child(div().text_sm().text_color(p.coral).child(error)).child(
                Button::new("agents-retry")
                    .small()
                    .ghost()
                    .label("Try again")
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
            )
        });
        let status = if self.busy {
            Some("Talking to the service...".to_owned())
        } else if !self.loaded && self.error.is_none() {
            Some("Reading the agents...".to_owned())
        } else {
            None
        };
        v_flex()
            .gap_2()
            .pr_3()
            .pb_4()
            .child(div().pt_2().text_sm().font_weight(FontWeight::MEDIUM).child("Agents"))
            .child(
                div()
                    .text_sm()
                    .text_color(p.muted)
                    .child("Pick the model and thinking level for each agent. Changes apply to every project."),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .items_center()
                    .child(
                        Button::new("agents-refresh")
                            .small()
                            .ghost()
                            .label("Refresh")
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                    )
                    .child(
                        Button::new("agents-add")
                            .small()
                            .label(if self.adding { "Close add agent" } else { "Add agent" })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.adding {
                                    this.adding = false;
                                    this.picking = None;
                                    cx.notify();
                                } else {
                                    this.adding = true;
                                    this.save_error = None;
                                    this.reset_new(window, cx);
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .children(note)
            .children(error)
            .children(status.map(|status| div().text_sm().text_color(p.muted).child(status)))
            .when(self.adding, |page| page.child(self.add_form(p, cx)))
            .child(v_flex().children(cards))
            .when(!self.busy && self.loaded && !has_agents && !self.demo(cx), |page| {
                page.child(
                    div().text_sm().text_color(p.muted).child("The service sent no agents. Refresh to ask again."),
                )
            })
    }
}

fn demo_config() -> ConfigView {
    engine::parse_config(&serde_json::json!({
        "agent": {
            "coder": { "model": "opencode-go/deepseek-v4.1-flash", "thinking": "high" },
            "scout": { "enabled": false },
            "reviewer": { "prompt": "Check for security and data loss risks first." }
        },
        "banyancode_thinking_default": "medium"
    }))
}
