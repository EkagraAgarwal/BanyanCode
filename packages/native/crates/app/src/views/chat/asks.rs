//! What the agents are waiting on the user for: permissions and questions.

use std::time::{Duration, Instant};

use banyan_client::{Change, FormField, FormInfo, FormWhen, PermissionReply, PermissionRequest};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, SharedString, Subscription, Window, div, px};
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

pub struct Asks {
    state: Entity<AppState>,
    reason: Entity<InputState>,
    /// The permission being denied with a reason.
    denying: Option<String>,
    chosen: FxHashMap<Slot, Vec<String>>,
    typed: FxHashMap<Slot, Entity<InputState>>,
    pressed: Option<Instant>,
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
            _subscriptions: subscriptions,
        }
    }

    fn again(&mut self) -> bool {
        let now = Instant::now();
        let again = self.pressed.is_some_and(|last| now.duration_since(last) < SETTLE);
        self.pressed = Some(now);
        again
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

    fn permission(&self, request: &PermissionRequest, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let what = describe(&request.action);
        let command = request.metadata.get("command").and_then(Value::as_str);
        let subject = command.map_or_else(|| request.resources.join("\n"), str::to_owned);
        let denying = self.denying.as_ref() == Some(&request.id);
        let button = |name: &str| Button::new(SharedString::from(format!("{}:{name}", request.id))).small();
        let (once, always, deny, explain) = (request.clone(), request.clone(), request.clone(), request.id.clone());
        card(p)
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
                        button("once")
                            .primary()
                            .label("Allow once")
                            .on_click(cx.listener(move |this, _, _, cx| this.answer(&once, PermissionReply::Once, cx))),
                    )
                    .when(request.save.as_ref().is_some_and(|save| !save.is_empty()), |row| {
                        row.child(button("always").label("Always allow").on_click(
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
                        button("deny").danger().label("Deny").on_click(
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

    fn form(&mut self, form: &FormInfo, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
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
            for (value, text, description) in options {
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
                                .label(text)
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
        card(p)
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
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.again() {
                                    return;
                                }
                                let answers = this.collect(&submit, cx);
                                this.state.update(cx, |state, cx| match answers {
                                    Ok(answers) => {
                                        state.call("send your answer", cx, |api| api.reply_form(&submit, answers))
                                    }
                                    Err(missing) => state.notice(missing, cx),
                                });
                            })),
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
        let family: FxHashSet<_> = state.family().into_iter().collect();
        let permissions: Vec<_> =
            state.store.permissions.iter().filter(|ask| family.contains(&ask.session)).cloned().collect();
        // A server-wide question belongs to its folder, so it shows in that folder's chats.
        let here = |form: &FormInfo| match &form.location {
            Some(location) => location.directory == state.directory,
            None => family.contains(&form.session),
        };
        let forms: Vec<_> = state.store.forms.iter().filter(|form| here(form)).cloned().collect();
        self.typed.retain(|(form, _), _| state_has(&forms, form));
        self.chosen.retain(|(form, _), _| state_has(&forms, form));
        let waiting = permissions.len() + forms.len();
        if waiting == 0 {
            return div().into_any_element();
        }
        // One at a time keeps the transcript readable.
        let shown = match permissions.first() {
            Some(request) => self.permission(request, p, cx),
            None => self.form(&forms[0], p, window, cx),
        };
        div()
            .flex_none()
            .w_full()
            .flex()
            .justify_center()
            .px_3()
            .pb_2()
            .child(v_flex().w_full().max_w(px(MEASURE)).gap_1().child(shown).when(waiting > 1, |stack| {
                stack.child(div().px_2().text_xs().text_color(p.faint).child(format!("{} more waiting", waiting - 1)))
            }))
            .into_any_element()
    }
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

fn card(p: Palette) -> gpui_kit::Div {
    v_flex().w_full().p_3().gap_2().rounded(p.corners.large).border_1().border_color(p.amber).bg(p.raised)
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
}
