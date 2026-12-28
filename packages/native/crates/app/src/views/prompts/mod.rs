//! The prompt desk: a draft for the open session, and tools that help write it.
//!
//! The desk never sends by itself. It hands finished text to the chat, where the user presses Send.

mod brief;
mod check;
mod compare;
mod context;
mod files;
mod followups;
mod handoff;
mod history;
mod library;
mod lines;
mod outbox;
mod picture;
mod playbook;
mod reply;
mod rules;
mod scratch;
mod sketch;
mod split;
mod terms;
mod tidy;
mod trace;
mod versions;

pub mod kit;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use banyan_client::prompts::{self as store, Folders, Size};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Context, Entity, EventEmitter, Role, SharedString, Subscription, Task, Window, canvas,
    div, px,
};

use crate::settings::Settings;
use crate::state::{AppState, Signal};
use crate::theme::Palette;

/// Below this width the list of tools moves above them.
const STACK_BELOW: f32 = 560.;
/// Typing pauses this long before the draft is written to disk.
const SAVE_AFTER: Duration = Duration::from_millis(500);

/// What a tool is for, in the order work happens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Write,
    Add,
    Check,
    Send,
    Next,
}

impl Group {
    const ALL: [(Self, &'static str); 5] = [
        (Self::Write, "Write"),
        (Self::Add, "Add context"),
        (Self::Check, "Check"),
        (Self::Send, "Send"),
        (Self::Next, "Carry on"),
    ];
}

/// One tool of the desk. Its view is built the first time it is opened.
#[derive(Clone, Copy)]
pub struct Tool {
    /// Kept in the settings file, so it must not change.
    pub id: &'static str,
    pub name: &'static str,
    /// One short sentence for the settings.
    pub about: &'static str,
    pub group: Group,
    pub open: fn(&Entity<Desk>, &mut Window, &mut App) -> AnyView,
}

/// Every tool that is built in. Each is off until the user switches it on.
const SLOTS: &[Option<Tool>] = &[
    library::TOOL,
    playbook::TOOL,
    brief::TOOL,
    lines::TOOL,
    check::TOOL,
    files::TOOL,
    history::TOOL,
    compare::TOOL,
    outbox::TOOL,
    followups::TOOL,
    split::TOOL,
    handoff::TOOL,
    context::TOOL,
    trace::TOOL,
    reply::TOOL,
    scratch::TOOL,
    picture::TOOL,
    sketch::TOOL,
    tidy::TOOL,
    versions::TOOL,
    rules::TOOL,
    terms::TOOL,
];

pub fn tools() -> impl Iterator<Item = Tool> {
    SLOTS.iter().flatten().copied()
}

/// What a tool may want to follow.
#[derive(Clone, Debug, PartialEq)]
pub enum DeskEvent {
    /// The draft's text changed.
    Draft,
    /// Another session, or none, is open now, with a draft of its own.
    Session,
    /// The user put this text in the chat.
    Handed(SharedString),
}

pub struct Desk {
    pub state: Entity<AppState>,
    draft: Entity<TextareaState>,
    /// Which draft this is: a session's, or the next new session's in this folder.
    key: String,
    open: bool,
    tool: Option<&'static str>,
    views: HashMap<&'static str, AnyView>,
    /// The list of switches shows in place of a tool.
    choosing: bool,
    narrow: bool,
    saving: Option<Task<()>>,
    /// The draft on disk is older than the one on screen.
    unsaved: bool,
    note: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DeskEvent> for Desk {}

impl Desk {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Write the prompt here. It is kept until you put it in the chat.")
        });
        let subscriptions = vec![
            cx.subscribe(&draft, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.changed(cx);
                }
            }),
            cx.subscribe_in(&state, window, |this, _, signal, window, cx| match signal {
                Signal::Active | Signal::Focus => this.follow(window, cx),
                Signal::Stage if this.open => {
                    this.open = false;
                    cx.notify();
                }
                _ => {}
            }),
            cx.on_app_quit(|this, cx| {
                this.flush(cx);
                async {}
            }),
        ];
        Self {
            state,
            draft,
            key: String::new(),
            open: false,
            tool: None,
            views: HashMap::new(),
            choosing: false,
            narrow: false,
            saving: None,
            unsaved: false,
            note: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn is_open(&self, cx: &App) -> bool {
        self.open && Settings::get(cx).prompt_desk
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !Settings::get(cx).prompt_desk {
            let text = "The prompt desk is off. Switch it on in Settings, under Behaviour.";
            return self.state.update(cx, |state, cx| state.notice(text, cx));
        }
        self.open = !self.open;
        if self.open {
            self.follow(window, cx);
            self.draft.update(cx, |draft, cx| draft.focus(window, cx));
        }
        cx.notify();
    }

    /// The draft as it stands.
    pub fn text(&self, cx: &App) -> SharedString {
        self.draft.read(cx).value()
    }

    /// Replaces the whole draft.
    pub fn set_text(&mut self, text: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        self.draft.update(cx, |draft, cx| {
            draft.set_value("", window, cx);
            draft.insert(text, window, cx);
        });
        self.changed(cx);
    }

    /// Adds a passage at the end, as a paragraph of its own.
    #[allow(dead_code)]
    pub fn add(&mut self, passage: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = store::joined(&self.text(cx), passage);
        self.set_text(text, window, cx);
    }

    /// Says something short under the draft, such as where a file went.
    #[allow(dead_code)]
    pub fn say(&mut self, note: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(note.into());
        cx.notify();
    }

    /// Where the tools keep files. The demo's project does not exist, so its files stay with the user's own.
    pub fn folders(&self, cx: &App) -> Folders {
        let shared = crate::settings::path()
            .and_then(|path| Some(path.parent()?.join("prompts")))
            .unwrap_or_else(|| std::env::temp_dir().join("banyancode-prompts"));
        let state = self.state.read(cx);
        let project = if state.demo.is_some() {
            shared.join("demo-project")
        } else {
            PathBuf::from(&state.directory).join(".banyancode").join("prompts")
        };
        Folders { shared, project }
    }

    fn key(&self, cx: &App) -> String {
        let state = self.state.read(cx);
        state.shown().map_or_else(|| format!("new in {}", state.directory), ToString::to_string)
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.unsaved = true;
        // An emptied draft keeps saying where its text went.
        if !self.text(cx).is_empty() {
            self.note = None;
        }
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let Ok(written) = this.update(cx, |this, cx| this.write(cx)) else { return };
            let result = written.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.unsaved = false,
                    Err(error) => this.note = Some(format!("The draft was not saved: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.emit(DeskEvent::Draft);
        cx.notify();
    }

    fn write(&self, cx: &App) -> Task<std::io::Result<()>> {
        let (path, text) = (self.folders(cx).draft(&self.key), self.text(cx));
        cx.background_executor().spawn(async move { store::keep(&path, &text) })
    }

    /// Writes a waiting change at once: the draft is about to go away.
    fn flush(&mut self, cx: &App) {
        self.saving = None;
        if std::mem::take(&mut self.unsaved)
            && let Err(error) = store::keep(&self.folders(cx).draft(&self.key), &self.text(cx))
        {
            tracing::warn!(%error, "the prompt draft was not saved");
        }
    }

    /// Changes to the draft of whatever session is open now.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.key(cx);
        if !self.is_open(cx) || self.key == key {
            return;
        }
        self.flush(cx);
        self.key = key.clone();
        let path = self.folders(cx).draft(&key);
        self.draft.update(cx, |draft, cx| draft.set_value("", window, cx));
        cx.emit(DeskEvent::Session);
        let read = cx.background_executor().spawn(async move { store::load(&path) });
        cx.spawn_in(window, async move |this, cx| {
            let text = read.await;
            this.update_in(cx, |this, window, cx| {
                if this.key != key {
                    return;
                }
                match text {
                    Ok(Some(text)) if this.text(cx).is_empty() => {
                        this.draft.update(cx, |draft, cx| draft.insert(text, window, cx));
                        cx.emit(DeskEvent::Draft);
                    }
                    Ok(_) => {}
                    Err(error) => this.note = Some(format!("The draft could not be read: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Hands the draft to the chat input. The user reads it there and presses Send.
    fn hand_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text(cx).trim().to_owned();
        if text.is_empty() {
            return;
        }
        if !Settings::get(cx).show_chat {
            Settings::change(cx, |s| s.show_chat = true);
        }
        let text = SharedString::from(text);
        self.state.update(cx, |_, cx| cx.emit(Signal::Ask(text.clone())));
        cx.emit(DeskEvent::Handed(text));
        self.set_text("", window, cx);
        self.note = Some("It is in the chat now. Press Send there when it is right.".into());
    }

    fn pick(&mut self, tool: Option<Tool>, window: &mut Window, cx: &mut Context<Self>) {
        self.choosing = false;
        self.tool = tool.map(|tool| tool.id);
        cx.notify();
        let Some(tool) = tool.filter(|tool| !self.views.contains_key(tool.id)) else { return };
        // A new tool reads the desk, which is still borrowed here.
        let desk = cx.entity();
        window.defer(cx, move |window, cx| {
            let view = (tool.open)(&desk, window, cx);
            desk.update(cx, |desk, cx| {
                desk.views.insert(tool.id, view);
                cx.notify();
            });
        });
    }

    fn entry(&self, tool: Tool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let active = !self.choosing && self.tool == Some(tool.id);
        div()
            .id(tool.id)
            .role(Role::Tab)
            .aria_label(tool.name)
            .aria_selected(active)
            .tab_index(0)
            .px_2()
            .py(px(3.))
            .rounded(px(6.))
            .text_sm()
            .cursor_pointer()
            .text_color(if active { p.text } else { p.muted })
            .when(active, |entry| entry.bg(p.lifted))
            .hover(|entry| entry.bg(p.lifted).text_color(p.text))
            .child(tool.name)
            .on_click(cx.listener(move |this, _, window, cx| {
                let next = (this.tool != Some(tool.id) || this.choosing).then_some(tool);
                this.pick(next, window, cx);
            }))
            .into_any_element()
    }

    /// The switched on tools, by what they are for.
    fn rail(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let on: Vec<Tool> = tools().filter(|tool| Settings::get(cx).prompt_tools.contains(tool.id)).collect();
        let choose = Button::new("choose-tools")
            .ghost()
            .xsmall()
            .label("Choose tools")
            .selected(self.choosing)
            .tooltip("Switch the desk's tools on and off")
            .on_click(cx.listener(|this, _, _, cx| {
                this.choosing = !this.choosing;
                cx.notify();
            }));
        if self.narrow {
            let entries: Vec<_> = on.into_iter().map(|tool| self.entry(tool, p, cx)).collect();
            return h_flex()
                .flex_none()
                .flex_wrap()
                .gap(px(2.))
                .px_2()
                .pb_1()
                .border_b_1()
                .border_color(p.line)
                .children(entries)
                .child(choose)
                .into_any_element();
        }
        let mut rail = v_flex()
            .id("prompt-tools")
            .w(px(136.))
            .flex_none()
            .h_full()
            .px_2()
            .pb_2()
            .gap(px(1.))
            .overflow_y_scroll()
            .border_r_1()
            .border_color(p.line);
        for (group, name) in Group::ALL {
            let entries: Vec<_> =
                on.iter().filter(|tool| tool.group == group).map(|tool| self.entry(*tool, p, cx)).collect();
            if !entries.is_empty() {
                rail = rail
                    .child(div().px_2().pt_2().pb(px(2.)).text_xs().text_color(p.faint).child(name))
                    .children(entries);
            }
        }
        rail.child(div().pt_2().child(choose)).into_any_element()
    }

    fn footer(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let text = self.text(cx);
        let empty = text.trim().is_empty();
        let status = match &self.note {
            Some(note) => note.clone(),
            None if empty => "Nothing written yet".into(),
            None => Size::of(&text).label().into(),
        };
        h_flex()
            .flex_none()
            .gap_2()
            .px_3()
            .pb_2()
            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(p.muted).child(status))
            .when(!empty, |row| {
                row.child(
                    Button::new("clear-draft")
                        .ghost()
                        .small()
                        .label("Clear")
                        .on_click(cx.listener(|this, _, window, cx| this.set_text("", window, cx))),
                )
                .child(
                    Button::new("hand-over")
                        .primary()
                        .small()
                        .label("Put in chat")
                        .tooltip("Move the text to the chat input. Nothing is sent until you press Send there.")
                        .on_click(cx.listener(|this, _, window, cx| this.hand_over(window, cx))),
                )
            })
    }
}

impl Render for Desk {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        // A tool switched off in the settings must not stay on screen.
        if self.tool.is_some_and(|id| !Settings::get(cx).prompt_tools.contains(id)) {
            self.tool = None;
        }
        let none_on = tools().all(|tool| !Settings::get(cx).prompt_tools.contains(tool.id));
        let above: Option<AnyElement> = if self.choosing || (none_on && tools().next().is_some()) {
            Some(
                div()
                    .id("tool-choices")
                    .size_full()
                    .overflow_y_scroll()
                    .px_3()
                    .pb_3()
                    .child(choices(p, cx))
                    .into_any_element(),
            )
        } else {
            self.tool
                .and_then(|id| self.views.get(id))
                .map(|view| div().size_full().child(view.clone()).into_any_element())
        };
        let split = above.is_some();
        let (measure, narrow) = (cx.entity().downgrade(), self.narrow);
        let work =
            v_flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .children(above.map(|above| div().flex_1().min_h_0().overflow_hidden().child(above)))
                .child(
                    v_flex()
                        .flex_none()
                        .when(split, |draft| draft.h(px(176.)).border_t_1().border_color(p.line_strong))
                        .when(!split, |draft| draft.flex_1().min_h_0())
                        .child(
                            div().flex_1().min_h_0().px_2().pt_1().child(
                                Textarea::new(&self.draft).appearance(false).h_full().aria_label("Prompt draft"),
                            ),
                        )
                        .child(self.footer(p, cx)),
                );
        let rail = self.rail(p, cx);
        div()
            .id("prompt-desk")
            .relative()
            .size_full()
            .flex()
            .when(self.narrow, |desk| desk.flex_col())
            .child(rail)
            .child(work)
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let next = f32::from(bounds.size.width) < STACK_BELOW;
                        if next != narrow {
                            let measure = measure.clone();
                            cx.defer(move |cx| {
                                measure
                                    .update(cx, |this, cx| {
                                        this.narrow = next;
                                        cx.notify();
                                    })
                                    .ok();
                            });
                        }
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .size_full(),
            )
    }
}

/// The desk's tab beside the stage's own, while the desk is switched on.
pub fn tab(desk: &Entity<Desk>, active: bool, p: Palette, cx: &App) -> Option<impl IntoElement + use<>> {
    if !Settings::get(cx).prompt_desk {
        return None;
    }
    let desk = desk.clone();
    Some(
        div()
            .id("Prompts")
            .role(Role::Tab)
            .aria_label("Prompts")
            .aria_selected(active)
            .px_3()
            .h(px(30.))
            .flex()
            .items_center()
            .rounded(px(7.))
            .text_sm()
            .cursor_pointer()
            .text_color(if active { p.text } else { p.muted })
            .when(active, |tab| tab.bg(p.bg))
            .hover(|tab| tab.text_color(p.text))
            .child("Prompts")
            .on_click(move |_, window, cx| {
                desk.update(cx, |desk, cx| {
                    if !desk.is_open(cx) {
                        desk.toggle(window, cx);
                    }
                });
            }),
    )
}

/// The desk's switch in the settings, and one for each tool once the desk is on.
pub fn switches(p: Palette, cx: &App) -> impl IntoElement + use<> {
    let on = Settings::get(cx).prompt_desk;
    v_flex()
        .gap_2()
        .child(switch(
            "prompt-desk",
            "Prompt desk",
            "A tab for writing prompts, with a draft kept for every session.",
            on,
            p,
            |on, cx| Settings::change(cx, |s| s.prompt_desk = on),
        ))
        .when(on, |page| page.child(div().pl_4().child(choices(p, cx))))
}

fn choices(p: Palette, cx: &App) -> impl IntoElement + use<> {
    let on = Settings::get(cx).prompt_tools.clone();
    v_flex().gap_1().children(Group::ALL.into_iter().flat_map(|(group, name)| {
        let tools: Vec<_> = tools().filter(|tool| tool.group == group).collect();
        let heading =
            (!tools.is_empty()).then(|| div().pt_3().text_xs().text_color(p.faint).child(name).into_any_element());
        let on = on.clone();
        heading.into_iter().chain(tools.into_iter().map(move |tool| {
            let id = SharedString::from(format!("prompt-tool-{}", tool.id));
            switch(id, tool.name, tool.about, on.contains(tool.id), p, move |on, cx| {
                Settings::change(cx, |s| {
                    if on {
                        s.prompt_tools.insert(tool.id.to_owned())
                    } else {
                        s.prompt_tools.remove(tool.id)
                    };
                });
            })
            .into_any_element()
        }))
    }))
}

fn switch(
    id: impl Into<SharedString>,
    label: &'static str,
    about: &'static str,
    on: bool,
    p: Palette,
    set: impl Fn(bool, &mut App) + 'static,
) -> gpui_kit::Div {
    h_flex()
        .gap_3()
        .py_1()
        .child(Switch::new(id.into()).checked(on).accessibility_label(label).on_click(move |&on, _, cx| set(on, cx)))
        .child(
            v_flex()
                .min_w_0()
                .child(div().text_sm().child(label))
                .child(div().text_sm().text_color(p.muted).child(about)),
        )
}
