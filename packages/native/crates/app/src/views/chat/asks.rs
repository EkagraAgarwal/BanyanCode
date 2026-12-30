//! What the agents are waiting on the user for: permissions and questions.

use std::time::{Duration, Instant};

use banyan_client::{Change, FormField, FormInfo, FormWhen, Id, PermissionReply, PermissionRequest};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, FocusHandle, KeyDownEvent, SharedString, Subscription, Window, div, px};
use indexmap::IndexMap;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

use super::MEASURE;
use super::parts::mono;
use crate::state::{AppState, Signal};
use crate::theme::Palette;

/// A form field's place: the form and the field's key.
type Slot = (String, String);

const SETTLE: Duration = Duration::from_millis(400);

/// Where the asks are drawn: pinned over the composer, or in the Needs you tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Place {
    #[default]
    Pinned,
    List,
}

pub struct Asks {
    state: Entity<AppState>,
    reason: Entity<InputState>,
    /// The permission being denied with a reason.
    denying: Option<String>,
    chosen: FxHashMap<Slot, Vec<String>>,
    typed: FxHashMap<Slot, Entity<InputState>>,
    pressed: Option<Instant>,
    place: Place,
    /// When each ask was first drawn and in what order, for its waiting time and oldest first.
    seen: FxHashMap<String, (u64, Instant)>,
    next: u64,
    focuses: FxHashMap<String, FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

impl Asks {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.subscribe(&state, |_, _, signal, cx| {
            if matches!(
                signal,
                Signal::Store(Change::Permissions | Change::Forms | Change::Sessions)
                    | Signal::Active
                    | Signal::Playhead
            ) {
                cx.notify();
            }
        })];
        Self {
            state,
            reason: cx.new(|cx| InputState::new(window, cx).placeholder("Why not? The agent reads this")),
            denying: None,
            chosen: FxHashMap::default(),
            typed: FxHashMap::default(),
            pressed: None,
            place: Place::Pinned,
            seen: FxHashMap::default(),
            next: 0,
            focuses: FxHashMap::default(),
            _subscriptions: subscriptions,
        }
    }

    fn again(&mut self) -> bool {
        let now = Instant::now();
        let again = self.pressed.is_some_and(|last| now.duration_since(last) < SETTLE);
        self.pressed = Some(now);
        again
    }

    pub(super) fn set_place(&mut self, place: Place, cx: &mut Context<Self>) {
        if self.place != place {
            self.place = place;
            cx.notify();
        }
    }

    fn card_focus(&mut self, id: &str, cx: &mut Context<Self>) -> FocusHandle {
        self.focuses.entry(id.to_owned()).or_insert_with(|| cx.focus_handle()).clone()
    }

    /// Whether the card itself has the focus. Keys never answer while a field or a button inside has it.
    fn card_focused(&self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        window.focused(cx).as_ref() == self.focuses.get(id)
    }

    /// Notes an ask the first time it is drawn. Permissions and forms carry no time of their own.
    fn seen(&mut self, id: &str) {
        if !self.seen.contains_key(id) {
            self.seen.insert(id.to_owned(), (self.next, Instant::now()));
            self.next += 1;
        }
    }

    fn order(&self, id: &str) -> u64 {
        self.seen.get(id).map_or(u64::MAX, |(order, _)| *order)
    }

    fn waited(&self, id: &str) -> String {
        self.seen.get(id).map_or_else(|| waited(0), |(_, at)| waited(at.elapsed().as_secs()))
    }

    /// Number keys answer a focused permission card; Enter allows once, Escape leaves it.
    fn permission_key(
        &mut self,
        id: String,
        has_save: bool,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.card_focused(&id, window, cx) {
            return;
        }
        let modifiers = &event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        let reply = match event.keystroke.key.as_str() {
            "escape" => {
                window.blur(cx);
                cx.stop_propagation();
                return;
            }
            "enter" | "return" => Some(PermissionReply::Once),
            key => choice(key).and_then(|ix| match ix {
                0 => Some(PermissionReply::Once),
                1 if has_save => Some(PermissionReply::Always),
                2 => Some(PermissionReply::Reject),
                _ => None,
            }),
        };
        let Some(reply) = reply else { return };
        cx.stop_propagation();
        let request = {
            let state = self.state.read(cx);
            state.store.permissions.iter().find(|ask| ask.id == id).cloned()
        };
        if let Some(request) = request {
            self.answer(&request, reply, cx);
        }
    }

    /// Number keys choose on a focused single-choice question; Enter sends it, Escape leaves it.
    fn form_key(&mut self, form: FormInfo, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.card_focused(&form.id, window, cx) {
            return;
        }
        let modifiers = &event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => {
                window.blur(cx);
                cx.stop_propagation();
            }
            "enter" | "return" => {
                cx.stop_propagation();
                self.submit(&form, cx);
            }
            key => {
                let Some(ix) = choice(key) else { return };
                if self.choose_option(&form, ix, cx) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
        }
    }

    /// Picks an option of the form's only single-choice field. True when the number picked one.
    fn choose_option(&mut self, form: &FormInfo, ix: usize, cx: &Context<Self>) -> bool {
        let mut fields = self.active(form, cx).into_iter().filter(|field| !field.hidden && field.kind != "external");
        let (Some(field), None) = (fields.next(), fields.next()) else { return false };
        if field.kind == "multiselect" {
            return false;
        }
        let values = option_values(field);
        let Some(value) = values.get(ix) else { return false };
        self.chosen.insert((form.id.clone(), field.key.clone()), vec![value.clone()]);
        true
    }

    fn submit(&mut self, form: &FormInfo, cx: &mut Context<Self>) {
        if self.again() {
            return;
        }
        let answers = self.collect(form, cx);
        let form = form.clone();
        self.state.update(cx, |state, cx| match answers {
            Ok(answers) => state.call("send your answer", cx, |api| api.reply_form(&form, answers)),
            Err(missing) => state.notice(missing, cx),
        });
    }

    fn answer(&mut self, request: &PermissionRequest, reply: PermissionReply, cx: &mut Context<Self>) {
        if self.again() {
            return;
        }
        let reason = (reply == PermissionReply::Reject && self.denying.as_ref() == Some(&request.id))
            .then(|| self.reason.read(cx).value().trim().to_owned())
            .filter(|reason| !reason.is_empty());
        let (session, id) = (request.session.clone(), request.id.clone());
        self.denying = None;
        self.state.update(cx, |state, cx| {
            state.call("answer the request", cx, |api| api.reply_permission(&session, &id, reply, reason))
        });
        cx.notify();
    }

    fn permission(
        &mut self,
        request: &PermissionRequest,
        head: AnyElement,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let what = describe(&request.action);
        let command = request.metadata.get("command").and_then(Value::as_str);
        let subject = command.map_or_else(|| request.resources.join("\n"), str::to_owned);
        let denying = self.denying.as_ref() == Some(&request.id);
        let save = request.save.as_ref().is_some_and(|save| !save.is_empty());
        let button = |name: &str| Button::new(SharedString::from(format!("{}:{name}", request.id))).small();
        let numbered = |name: &str, ix: usize, label: &'static str| {
            button(name)
                .child(div().flex_none().text_xs().opacity(0.65).child(ix.to_string()))
                .child(div().child(label))
        };
        let (once, always, deny, explain) = (request.clone(), request.clone(), request.clone(), request.id.clone());
        let key_id = request.id.clone();
        let focus = self.card_focus(&request.id, cx);
        card(p, head)
            .track_focus(&focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                this.permission_key(key_id.clone(), save, event, window, cx);
            }))
            .child(div().text_sm().font_semibold().child(format!("The agent wants to {what}")))
            .when_some(request.message.clone(), |card, message| {
                card.child(div().text_sm().text_color(p.muted).child(message))
            })
            .when(!subject.is_empty(), |card| {
                card.child(
                    mono(div(), cx)
                        .id("ask-subject")
                        .max_h(px(96.))
                        .overflow_y_scroll()
                        .px_2()
                        .py_1()
                        .rounded(p.corners.normal)
                        .bg(p.bg)
                        .border_1()
                        .border_color(p.line)
                        .child(subject),
                )
            })
            .when(denying, |card| card.child(Input::new(&self.reason).small()))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        numbered("once", 1, "Allow once")
                            .primary()
                            .on_click(cx.listener(move |this, _, _, cx| this.answer(&once, PermissionReply::Once, cx))),
                    )
                    .when(save, |row| {
                        row.child(numbered("always", 2, "Always allow").on_click(
                            cx.listener(move |this, _, _, cx| this.answer(&always, PermissionReply::Always, cx)),
                        ))
                    })
                    .child(div().flex_1())
                    .when(!denying, |row| {
                        row.child(button("why").ghost().label("Deny with a reason").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.denying = Some(explain.clone());
                                this.reason.update(cx, |reason, cx| {
                                    reason.set_value("", window, cx);
                                    reason.focus(window, cx);
                                });
                                cx.notify();
                            },
                        )))
                    })
                    .child(
                        numbered("deny", 3, "Deny").danger().on_click(
                            cx.listener(move |this, _, _, cx| this.answer(&deny, PermissionReply::Reject, cx)),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn choices(&self, slot: &Slot, field: &FormField) -> Vec<String> {
        self.chosen.get(slot).cloned().unwrap_or_else(|| match &field.default {
            Some(Value::String(value)) => vec![value.clone()],
            Some(Value::Bool(value)) => vec![value.to_string()],
            Some(Value::Array(values)) => values.iter().filter_map(|value| value.as_str().map(str::to_owned)).collect(),
            _ => Vec::new(),
        })
    }

    /// The answers as the server wants them, or the first thing still missing.
    fn collect(&self, form: &FormInfo, cx: &Context<Self>) -> Result<IndexMap<String, Value>, String> {
        let mut answers = IndexMap::new();
        for field in self.active(form, cx) {
            if field.hidden || field.kind == "external" {
                answers.extend(preset(field).map(|value| (field.key.clone(), value)));
                continue;
            }
            match self.current(form, field, cx)? {
                Some(value) => {
                    answers.insert(field.key.clone(), value);
                }
                None if field.required => return Err(format!("Answer \"{}\" first", label(field))),
                None => {}
            }
        }
        Ok(answers)
    }

    fn current(&self, form: &FormInfo, field: &FormField, cx: &Context<Self>) -> Result<Option<Value>, String> {
        let slot = (form.id.clone(), field.key.clone());
        let typed = match self.typed.get(&slot) {
            Some(input) => input.read(cx).value().trim().to_owned(),
            // No input yet means the default still stands.
            None => field.default.as_ref().filter(|_| field.options.is_empty()).map(plain).unwrap_or_default(),
        };
        answer(field, self.choices(&slot, field), &typed)
    }

    /// The fields to ask, given what has been answered so far.
    fn active<'a>(&self, form: &'a FormInfo, cx: &Context<Self>) -> Vec<&'a FormField> {
        active(&form.fields, |field| self.current(form, field, cx).ok().flatten())
    }

    fn form(
        &mut self,
        form: &FormInfo,
        head: AnyElement,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = v_flex().id("ask-fields").max_h(px(300.)).overflow_y_scroll().gap_3();
        for field in self.active(form, cx).into_iter().filter(|field| !field.hidden) {
            let slot = (form.id.clone(), field.key.clone());
            let chosen = self.choices(&slot, field);
            let multiple = field.kind == "multiselect";
            let options: Vec<(String, String, Option<String>)> = if field.kind == "boolean" {
                vec![("true".into(), "Yes".into(), None), ("false".into(), "No".into(), None)]
            } else {
                field
                    .options
                    .iter()
                    .map(|option| (option.value.clone(), option.label.clone(), option.description.clone()))
                    .collect()
            };
            let writes = field.kind != "external" && field.kind != "boolean" && (options.is_empty() || field.custom);
            let input = writes.then(|| {
                self.typed
                    .entry(slot.clone())
                    .or_insert_with(|| {
                        let placeholder = field.placeholder.clone().unwrap_or_else(|| {
                            if options.is_empty() { "Your answer" } else { "Or write your own" }.to_owned()
                        });
                        let input = cx.new(|cx| {
                            let mut input = InputState::new(window, cx).placeholder(placeholder);
                            if let Some(default) = field.default.as_ref().filter(|_| options.is_empty()) {
                                input.set_value(plain(default), window, cx);
                            }
                            input
                        });
                        // What is typed can reveal later fields.
                        cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify()).detach();
                        input
                    })
                    .clone()
            });
            let mut rows = v_flex().gap_1().child(div().text_sm().child(label(field)));
            if let Some(description) = &field.description {
                rows = rows.child(div().text_xs().text_color(p.muted).child(description.clone()));
            }
            if let Some(url) = &field.url {
                let link = url.clone();
                rows = rows.child(mono(div(), cx).text_xs().child(url.clone())).when(
                    url.starts_with("https://") || url.starts_with("http://"),
                    |rows| {
                        rows.child(
                            h_flex().child(
                                Button::new(SharedString::from(format!("{}:{}:open", form.id, field.key)))
                                    .small()
                                    .outline()
                                    .label("Open link")
                                    .on_click(move |_, _, cx| cx.open_url(&link)),
                            ),
                        )
                    },
                );
            }
            for (at, (value, text, description)) in options.into_iter().enumerate() {
                let on = chosen.contains(&value);
                let slot = slot.clone();
                let current = chosen.clone();
                rows = rows.child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new(SharedString::from(format!("{}:{}:{value}", form.id, field.key)))
                                .small()
                                .outline()
                                .selected(on)
                                .when(at < 9, |button| {
                                    button.child(div().flex_none().text_xs().opacity(0.65).child((at + 1).to_string()))
                                })
                                .child(div().child(text))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let next = if !multiple {
                                        vec![value.clone()]
                                    } else if current.contains(&value) {
                                        current.iter().filter(|known| **known != value).cloned().collect()
                                    } else {
                                        current.iter().cloned().chain([value.clone()]).collect()
                                    };
                                    this.chosen.insert(slot.clone(), next);
                                    cx.notify();
                                })),
                        )
                        .children(
                            description.map(|text| div().flex_1().min_w_0().text_xs().text_color(p.faint).child(text)),
                        ),
                );
            }
            body = body.child(rows.children(input.map(|input| Input::new(&input).small())));
        }
        let id = form.id.clone();
        let (submit, skip) = (form.clone(), form.clone());
        let message = form.metadata.get("message").and_then(Value::as_str).map(str::to_owned);
        let keys = form.clone();
        let focus = self.card_focus(&form.id, cx);
        card(p, head)
            .track_focus(&focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                this.form_key(keys.clone(), event, window, cx);
            }))
            .child(div().text_sm().font_semibold().child(form.title.clone()))
            .children(message.map(|message| div().text_sm().text_color(p.muted).child(message)))
            .child(body)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new(SharedString::from(format!("{id}:submit")))
                            .primary()
                            .small()
                            .label("Submit")
                            .on_click(cx.listener(move |this, _, _, cx| this.submit(&submit, cx))),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{id}:skip"))).ghost().small().label("Skip").on_click(
                            cx.listener(move |this, _, _, cx| {
                                if this.again() {
                                    return;
                                }
                                this.state.update(cx, |state, cx| {
                                    state.call("skip the question", cx, |api| api.cancel_form(&skip))
                                });
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Asks {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let state = self.state.read(cx);
        // Asks are about now, so they stay out of a look at the past.
        if !state.is_live() {
            return div().into_any_element();
        }
        let (permissions, forms) = waiting(state);
        let outside = outside(state);
        self.typed.retain(|(form, _), _| state_has(&forms, form));
        self.chosen.retain(|(form, _), _| state_has(&forms, form));
        self.focuses
            .retain(|id, _| permissions.iter().any(|ask| ask.id == *id) || forms.iter().any(|form| form.id == *id));
        for ask in &permissions {
            self.seen(&ask.id);
        }
        for form in &forms {
            self.seen(&form.id);
        }
        for id in &outside {
            self.seen(id);
        }
        self.seen.retain(|id, _| {
            permissions.iter().any(|ask| ask.id == *id)
                || forms.iter().any(|form| form.id == *id)
                || outside.iter().any(|session| &**session == id)
        });
        let shown = state.shown().cloned();
        if self.place == Place::Pinned {
            // The shown agent's own ask, one at a time, above the composer. The chat draws a
            // line instead when only another agent waits, so this draws nothing then.
            let own = permissions
                .iter()
                .find(|ask| shown.as_ref() == Some(&ask.session))
                .map(|ask| self.permission(ask, eyebrow(p, "Permission needed"), p, cx));
            let own = own.unwrap_or_else(|| {
                forms
                    .iter()
                    .find(|form| shown.as_ref() == Some(&form.session) || form.location.is_some())
                    .map(|form| self.form(form, eyebrow(p, "The agent is waiting for your answer"), p, window, cx))
                    .unwrap_or_else(|| div().into_any_element())
            });
            return div()
                .flex_none()
                .w_full()
                .flex()
                .justify_center()
                .px_3()
                .pb_2()
                .child(v_flex().w_full().max_w(px(MEASURE)).gap_2().child(own))
                .into_any_element();
        }
        if permissions.is_empty() && forms.is_empty() && outside.is_empty() {
            return div()
                .flex()
                .justify_center()
                .w_full()
                .px_3()
                .py_2()
                .child(div().text_sm().text_color(p.muted).child("No agent is waiting for you."))
                .into_any_element();
        }
        // Oldest first, whichever kind came first.
        let mut waiting: Vec<(u64, Ask<'_>)> = permissions
            .iter()
            .map(|ask| (self.order(&ask.id), Ask::Permission(ask)))
            .chain(forms.iter().map(|form| (self.order(&form.id), Ask::Form(form))))
            .collect();
        waiting.sort_by_key(|(order, _)| *order);
        // Names come from the store, so they are taken before the cards borrow the context.
        let names: Vec<String> = waiting
            .iter()
            .map(|(_, ask)| match ask {
                Ask::Permission(request) => agent_name(state, &request.session),
                Ask::Form(form) => {
                    if form.is_global() {
                        state.active.as_ref().map_or_else(|| "Agent".to_owned(), |id| agent_name(state, id))
                    } else {
                        agent_name(state, &form.session)
                    }
                }
            })
            .collect();
        let mut sessions = outside.clone();
        sessions.sort_by_key(|id| self.order(id));
        let session_names: Vec<String> = sessions.iter().map(|id| agent_name(state, id)).collect();
        let mut stack = v_flex().w_full().max_w(px(MEASURE)).gap_2();
        for ((_, ask), who) in waiting.into_iter().zip(names) {
            let card = match ask {
                Ask::Permission(request) => {
                    let head = ask_head(p, who, self.waited(&request.id));
                    self.permission(request, head, p, cx)
                }
                Ask::Form(form) => {
                    let head = ask_head(p, who, self.waited(&form.id));
                    self.form(form, head, p, window, cx)
                }
            };
            stack = stack.child(card);
        }
        if !sessions.is_empty() {
            let mut line = h_flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .child(div().text_sm().text_color(p.muted).child(others_line(sessions.len())));
            for (id, name) in sessions.into_iter().zip(session_names) {
                line = line.child(
                    Button::new(SharedString::from(format!("other-{id}"))).ghost().small().label(name).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let id = id.clone();
                            this.state.update(cx, |state, cx| state.open(id, cx))
                        }),
                    ),
                );
            }
            stack = stack.child(line);
        }
        div().flex_none().w_full().flex().justify_center().px_3().pb_3().child(stack).into_any_element()
    }
}

enum Ask<'a> {
    Permission(&'a PermissionRequest),
    Form(&'a FormInfo),
}

fn plain(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_owned)
}

/// A condition only looks at earlier fields that are themselves asked.
fn active(fields: &[FormField], value_of: impl Fn(&FormField) -> Option<Value>) -> Vec<&FormField> {
    let mut answers: FxHashMap<&str, Value> = FxHashMap::default();
    let mut asked = Vec::new();
    for field in fields {
        // External fields carry no condition in the schema; the TUI always asks them.
        if field.kind != "external" && !field.when.iter().all(|when| holds(when, answers.get(when.key.as_str()))) {
            continue;
        }
        if let Some(value) = value_of(field) {
            answers.insert(&field.key, value);
        }
        asked.push(field);
    }
    asked
}

/// An unanswered field meets no condition. Against several picks, `eq` means "includes".
fn holds(when: &FormWhen, answer: Option<&Value>) -> bool {
    let Some(answer) = answer else { return false };
    let same = |value: &Value| match (value.as_f64(), when.value.as_f64()) {
        (Some(a), Some(b)) => a == b,
        _ => *value == when.value,
    };
    let hit = answer.as_array().map_or_else(|| same(answer), |values| values.iter().any(same));
    if when.op == "neq" { !hit } else { hit }
}

fn state_has(forms: &[FormInfo], id: &str) -> bool {
    forms.iter().any(|form| form.id == id)
}

/// How many asks the shown session's family is waiting on.
pub(super) fn pending(state: &AppState) -> usize {
    let (permissions, forms) = waiting(state);
    permissions.len() + forms.len()
}

/// What belongs above the composer in the Chat tab.
pub(super) enum Pinned {
    /// The shown agent itself waits. Its ask is drawn there.
    Mine,
    /// Only another agent of the family waits. One line names it.
    Other(Id),
    Nobody,
}

/// The shown agent's own ask comes first. A folder-wide question belongs to the shown chat.
pub(super) fn pinned(state: &AppState) -> Pinned {
    let Some(shown) = state.shown().cloned() else { return Pinned::Nobody };
    let (permissions, forms) = waiting(state);
    let mine_form = |form: &FormInfo| form.session == shown || form.location.is_some();
    if permissions.iter().any(|ask| ask.session == shown) || forms.iter().any(mine_form) {
        return Pinned::Mine;
    }
    // Parents first, as the family lists them.
    for id in state.family() {
        if id == shown {
            continue;
        }
        if permissions.iter().any(|ask| ask.session == id) || forms.iter().any(|form| form.session == id) {
            return Pinned::Other(id);
        }
    }
    Pinned::Nobody
}

/// Sessions outside the shown family that have an ask waiting.
pub(super) fn outside(state: &AppState) -> Vec<Id> {
    let family: FxHashSet<_> = state.family().into_iter().collect();
    let mut out: Vec<Id> = Vec::new();
    let mut add = |id: &Id| {
        if !family.contains(id) && !out.contains(id) {
            out.push(id.clone());
        }
    };
    for ask in &state.store.permissions {
        add(&ask.session);
    }
    for form in &state.store.forms {
        if !form.is_global() {
            add(&form.session);
        }
    }
    out
}

/// Whether a session has an ask waiting.
pub(super) fn waiting_on(state: &AppState, id: &Id) -> bool {
    state.store.permissions.iter().any(|ask| &ask.session == id)
        || state.store.forms.iter().any(|form| &form.session == id)
}

/// The name a session is called by: Lead for the lead, else its title.
pub(super) fn agent_name(state: &AppState, id: &Id) -> String {
    if state.active.as_ref() == Some(id) {
        return "Lead".to_owned();
    }
    let Some(session) = state.store.session(id) else { return "Agent".to_owned() };
    match &session.info.title {
        Some(title) if !title.trim().is_empty() => title.clone(),
        _ => session
            .info
            .agent
            .clone()
            .filter(|agent| !agent.is_empty() && agent != "agent")
            .unwrap_or_else(|| "Agent".to_owned()),
    }
}

/// The same name inside a sentence: "The lead needs an answer".
pub(super) fn sentence_name(state: &AppState, id: &Id) -> String {
    if state.active.as_ref() == Some(id) { "The lead".to_owned() } else { agent_name(state, id) }
}

/// How long an ask has waited, in the short form the cards show.
pub(super) fn waited(seconds: u64) -> String {
    if seconds < 60 { format!("{}s", seconds.max(1)) } else { format!("{}m {:02}s", seconds / 60, seconds % 60) }
}

/// The option a number key picks.
pub(super) fn choice(key: &str) -> Option<usize> {
    match key {
        "1" => Some(0),
        "2" => Some(1),
        "3" => Some(2),
        "4" => Some(3),
        "5" => Some(4),
        "6" => Some(5),
        "7" => Some(6),
        "8" => Some(7),
        "9" => Some(8),
        _ => None,
    }
}

pub(super) fn others_line(count: usize) -> String {
    if count == 1 { "1 other session waits for you".to_owned() } else { format!("{count} other sessions wait for you") }
}

fn option_values(field: &FormField) -> Vec<String> {
    if field.kind == "boolean" {
        vec!["true".to_owned(), "false".to_owned()]
    } else {
        field.options.iter().map(|option| option.value.clone()).collect()
    }
}

fn waiting(state: &AppState) -> (Vec<PermissionRequest>, Vec<FormInfo>) {
    let family: FxHashSet<_> = state.family().into_iter().collect();
    let permissions: Vec<_> =
        state.store.permissions.iter().filter(|ask| family.contains(&ask.session)).cloned().collect();
    // A server-wide question belongs to its folder, so it shows in that folder's chats.
    let here = |form: &FormInfo| match &form.location {
        Some(location) => location.directory == state.directory,
        None => family.contains(&form.session),
    };
    let forms: Vec<_> = state.store.forms.iter().filter(|form| here(form)).cloned().collect();
    (permissions, forms)
}

fn eyebrow(p: Palette, text: &'static str) -> AnyElement {
    h_flex()
        .gap_2()
        .items_center()
        .child(div().size(px(8.)).flex_none().rounded_full().bg(p.amber))
        .child(div().text_xs().font_semibold().text_color(p.muted).child(text))
        .into_any_element()
}

fn ask_head(p: Palette, name: String, waited: String) -> AnyElement {
    h_flex()
        .gap_2()
        .items_center()
        .child(div().size(px(8.)).flex_none().rounded_full().bg(p.amber))
        .child(div().flex_1().min_w_0().truncate().text_xs().font_semibold().text_color(p.text).child(name))
        .child(div().flex_none().text_xs().text_color(p.faint).child(format!("waiting {waited}")))
        .into_any_element()
}

fn card(p: Palette, head: AnyElement) -> gpui_kit::Div {
    v_flex()
        .w_full()
        .p_3()
        .gap_2()
        .rounded(p.corners.large)
        .border_1()
        .border_color(p.line_strong)
        .bg(p.raised)
        .child(head)
}

fn label(field: &FormField) -> String {
    field.title.clone().unwrap_or_else(|| field.key.clone())
}

/// What a permission's action means in plain words.
fn describe(action: &str) -> String {
    match action.split('.').next().unwrap_or_default() {
        "shell" | "bash" => "run a command".to_owned(),
        "edit" | "write" | "patch" => "change a file".to_owned(),
        "read" => "read a file".to_owned(),
        "webfetch" | "websearch" | "web" => "go online".to_owned(),
        "external_directory" => "work outside the project folder".to_owned(),
        "" => "continue".to_owned(),
        other => format!("use {}", other.replace('_', " ")),
    }
}

fn preset(field: &FormField) -> Option<Value> {
    if field.kind == "external" { Some(Value::Bool(true)) } else { field.default.clone() }
}

/// One field's answer in the type the server expects, or `None` when left empty.
fn answer(field: &FormField, chosen: Vec<String>, typed: &str) -> Result<Option<Value>, String> {
    let own = (!typed.is_empty()).then(|| typed.to_owned());
    match field.kind.as_str() {
        "multiselect" => {
            let all: Vec<String> = chosen.into_iter().chain(own).collect();
            Ok((!all.is_empty()).then(|| all.into()))
        }
        "boolean" => Ok(chosen.first().map(|value| Value::Bool(value == "true"))),
        "number" | "integer" => {
            let Some(text) = own else { return Ok(None) };
            let number = if field.kind == "integer" {
                text.parse::<i64>().ok().map(Value::from)
            } else {
                text.parse::<f64>().ok().filter(|number| number.is_finite()).map(Value::from)
            };
            number.map(Some).ok_or_else(|| format!("\"{}\" needs a number", label(field)))
        }
        // Writing your own answer overrides the picked one.
        _ => Ok(own.or_else(|| chosen.into_iter().next()).map(Value::String)),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn field(kind: &str) -> FormField {
        FormField { key: "a".into(), kind: kind.into(), ..Default::default() }
    }

    #[test]
    fn a_field_is_asked_only_when_its_condition_holds() {
        let fields: Vec<FormField> = serde_json::from_value(json!([
            { "key": "kind", "type": "string" },
            { "key": "count", "type": "number", "when": [{ "key": "kind", "op": "eq", "value": "many" }] },
            { "key": "why", "type": "string", "when": [{ "key": "count", "op": "neq", "value": 1 }] },
        ]))
        .unwrap();
        let keys = |kind: Option<&str>, count: f64| {
            active(&fields, |field| match field.key.as_str() {
                "kind" => kind.map(Value::from),
                "count" => Some(json!(count)),
                _ => None,
            })
            .iter()
            .map(|field| field.key.as_str())
            .collect::<Vec<_>>()
        };
        assert_eq!(keys(None, 2.0), ["kind"]);
        assert_eq!(keys(Some("one"), 2.0), ["kind"]);
        assert_eq!(keys(Some("many"), 1.0), ["kind", "count"]);
        assert_eq!(keys(Some("many"), 2.0), ["kind", "count", "why"]);
    }

    #[test]
    fn answers_take_the_type_of_their_field() {
        assert_eq!(answer(&field("boolean"), vec!["false".into()], ""), Ok(Some(json!(false))));
        assert_eq!(answer(&field("integer"), Vec::new(), "4"), Ok(Some(json!(4))));
        assert!(answer(&field("number"), Vec::new(), "four").is_err());
        assert_eq!(answer(&field("string"), vec!["x".into()], "mine"), Ok(Some(json!("mine"))));
        assert_eq!(answer(&field("multiselect"), vec!["x".into()], "y"), Ok(Some(json!(["x", "y"]))));
        assert_eq!(answer(&field("string"), Vec::new(), ""), Ok(None));
    }

    #[test]
    fn fields_nobody_fills_in_are_still_answered() {
        assert_eq!(preset(&field("external")), Some(json!(true)));
        let hidden = FormField { hidden: true, default: Some(json!("us")), ..field("string") };
        assert_eq!(preset(&hidden), Some(json!("us")));
        assert_eq!(preset(&field("string")), None);
    }

    #[test]
    fn waiting_time_is_short() {
        assert_eq!(waited(0), "1s");
        assert_eq!(waited(45), "45s");
        assert_eq!(waited(60), "1m 00s");
        assert_eq!(waited(125), "2m 05s");
    }

    #[test]
    fn number_keys_pick_options_in_order() {
        assert_eq!(choice("1"), Some(0));
        assert_eq!(choice("9"), Some(8));
        assert_eq!(choice("0"), None);
        assert_eq!(choice("enter"), None);
    }

    #[test]
    fn other_sessions_agree_in_number() {
        assert_eq!(others_line(1), "1 other session waits for you");
        assert_eq!(others_line(2), "2 other sessions wait for you");
    }
}
