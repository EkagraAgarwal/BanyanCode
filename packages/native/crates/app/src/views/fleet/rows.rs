//! The Agents page: who is at work, in groups, one row for each agent.

use banyan_client::Id;
use banyan_scene::tree::Growth;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Escape, Input};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IconName, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Hsla, ImageSource, Role, SharedString, Window, div, img, px};

use super::card::{self, Bucket, CardData, Step};
use super::portrait::{self, Look, Whose};
use super::{Fleet, race};
use crate::settings::Settings;
use crate::state::AppState;
use crate::theme::{Palette, SceneColours};
use crate::views::grove::role_of;
use crate::views::pointing;
use crate::views::settings::{self, Page};
use crate::words;

/// Steps listed by name under an open row. The strip above them shows more.
const LISTED: usize = 4;

/// What the page shows of one agent besides its card.
pub struct Row {
    pub card: CardData,
    /// "Coder, DeepSeek V4.1 Flash high".
    pub role: String,
    /// The folder it works in, when that is not the lead's.
    pub folder: Option<String>,
    pub earlier: bool,
}

impl Row {
    pub fn of(state: &AppState, id: &Id, earlier: bool) -> Option<Self> {
        let session = state.store.session(id)?;
        let transcript = state.store.transcript(id);
        let live = state.playhead.is_none();
        let needs = live
            && (state.store.permissions.iter().any(|request| request.session == *id)
                || state.store.forms.iter().any(|form| form.session == *id));
        let context = match live {
            true => state.store.context_used(id),
            false => card::context_at(&state.store, transcript, state.moment()),
        };
        let mut card = card::build(session, transcript, needs, state.moment(), live, context);
        let root = state.active.as_ref().and_then(|root| state.spend(root));
        if live && root.is_some_and(|spend| spend.waiting.contains(id)) {
            card.words = "Paused at the spending limit".to_owned();
            card.bucket = Bucket::NeedsYou;
            // It is meant to be silent.
            card.quiet = None;
        }
        let model = session.info.model.as_ref().map(|model| {
            let name = state.store.model(model).map_or(model.id.as_str(), |known| known.name.as_str());
            (name, model.variant.as_deref())
        });
        let lead = state.family().first().and_then(|id| state.store.session(id));
        let lead = lead.map(|known| known.info.location.directory.as_str()).unwrap_or_default();
        Some(Self {
            role: role(card.is_lead, card.agent.as_deref(), model),
            folder: folder(&session.info.location.directory, lead),
            earlier,
            card,
        })
    }

    fn group(&self) -> Group {
        match self.card.bucket {
            _ if self.card.is_lead => Group::Lead,
            _ if self.earlier => Group::Earlier,
            Bucket::NeedsYou => Group::NeedsYou,
            Bucket::Working => Group::Working,
            Bucket::Stopped => Group::Stopped,
            Bucket::Done => Group::Done,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    Lead,
    NeedsYou,
    Working,
    Stopped,
    Done,
    Earlier,
}

impl Group {
    /// In the order of the page: what wants attention comes first.
    const ALL: [Self; 6] = [Self::Lead, Self::NeedsYou, Self::Working, Self::Stopped, Self::Done, Self::Earlier];

    fn title(self, count: usize) -> String {
        match self {
            Self::Lead => "Lead".to_owned(),
            Self::NeedsYou => format!("Needs you {count}"),
            Self::Working => format!("Working {count}"),
            Self::Stopped => format!("Stopped or failed {count}"),
            Self::Done => format!("Done {count}"),
            Self::Earlier => format!("From earlier turns {count}"),
        }
    }
}

/// "Lead and 4 subagents".
pub fn heading(subagents: usize) -> String {
    match subagents {
        0 => "Lead only".to_owned(),
        1 => "Lead and 1 subagent".to_owned(),
        many => format!("Lead and {many} subagents"),
    }
}

/// Subagents a message sent to all goes to: those working in the Working
/// group. The lead, anyone waiting, done, stopped, from an earlier turn, or
/// paused at the spending limit (which waits in Needs you) never gets it.
pub(crate) fn tell_all_targets(rows: &[Row]) -> Vec<Id> {
    rows.iter().filter(|row| row.group() == Group::Working).map(|row| row.card.id.clone()).collect()
}

/// How many agents may work at once, and what happens when that many do.
fn slots_line(used: usize, slots: u32) -> String {
    let line = format!("{used} of {slots} slots in use");
    if used < slots as usize {
        return line;
    }
    format!("{line}. The next agent starts when one finishes")
}

impl Fleet {
    pub(super) fn heading(&mut self, p: Palette, rows: &[Row], playhead: bool, cx: &mut Context<Self>) -> AnyElement {
        let working = rows.iter().filter(|row| row.card.working).count();
        let helpers = rows.iter().filter(|row| row.card.working && !row.card.is_lead).count();
        let subagents = rows.iter().filter(|row| !row.card.is_lead && !row.earlier).count();
        let actions = h_flex()
            .flex_none()
            .gap_2()
            .when(working > 0, |actions| {
                actions.child(
                    Button::new("fleet-stop-all")
                        .danger()
                        .small()
                        .label("Stop all")
                        .disabled(playhead)
                        .tooltip("Stop every agent that is working in this session")
                        .on_click(cx.listener(|this, _, window, cx| this.confirm_stop_all(window, cx))),
                )
            })
            .child(
                Button::new("fleet-change-models")
                    .ghost()
                    .small()
                    .label("Models")
                    .tooltip("Choose the model of every agent")
                    .on_click(cx.listener(|this, _, window, cx| {
                        settings::open_page(this.state.clone(), Page::Agents, window, cx)
                    })),
            )
            .child(self.race_button(p, playhead, cx));
        let title = h_flex()
            .flex_wrap()
            .justify_between()
            .gap_2()
            .child(div().text_lg().font_semibold().child(heading(subagents)))
            .child(actions);
        v_flex().gap_2().child(title).children(self.slots(p, helpers, playhead, cx)).into_any_element()
    }

    fn slots(&self, p: Palette, used: usize, playhead: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let slots = self.slots?;
        let squares = (0..slots).map(|ix| {
            let on = (ix as usize) < used;
            div().size(px(9.)).flex_none().rounded(px(1.5)).bg(if on { p.lime } else { p.line_strong })
        });
        let step = |id: &'static str, icon: IconName, tip: &'static str, to: u32, off: bool| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(tip)
                .disabled(off || playhead)
                .on_click(cx.listener(move |this, _, _, cx| this.set_slots(to, cx)))
        };
        let least = (used as u32).max(1);
        let row = h_flex()
            .flex_wrap()
            .gap_x_3()
            .gap_y_1()
            .text_sm()
            .text_color(p.muted)
            .child(h_flex().gap(px(2.)).children(squares))
            .child(slots_line(used, slots))
            .child(
                h_flex()
                    .gap_1()
                    .px_1()
                    .rounded(p.corners.normal)
                    .border_1()
                    .border_color(p.line)
                    .child(step(
                        "fleet-slots-less",
                        IconName::Minus,
                        "Fewer slots",
                        slots.saturating_sub(1),
                        slots <= least,
                    ))
                    .child(div().min_w(px(20.)).text_center().text_color(p.text).child(slots.to_string()))
                    .child(step("fleet-slots-more", IconName::Plus, "More slots", slots + 1, slots >= 20)),
            );
        Some(row.into_any_element())
    }

    pub(super) fn groups(
        &mut self,
        p: Palette,
        rows: &[Row],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut groups = Vec::new();
        let playhead = self.state.read(cx).playhead.is_some();
        let tell_count = tell_all_targets(rows).len();
        let working = rows.iter().filter(|row| row.card.working && !row.card.is_lead).count();
        let mut waiting = self.waiting(p, working, cx);
        for group in Group::ALL {
            let own: Vec<&Row> = rows.iter().filter(|row| row.group() == group).collect();
            if own.is_empty() {
                continue;
            }
            let title = group.title(own.len());
            let folds = group == Group::Earlier;
            let open = !folds || self.earlier_open;
            let icon = if open { IconName::ChevronDown } else { IconName::ChevronRight };
            let tell = group == Group::Working && !playhead && tell_count >= 2;
            let title = h_flex()
                .id(SharedString::from(format!("fleet-group-{group:?}")))
                .gap_1()
                .pb_2()
                .text_sm()
                .text_color(p.muted)
                .when(tell, |title| title.items_center())
                .when(folds, |title| {
                    title
                        .role(Role::Button)
                        .aria_expanded(open)
                        .tab_index(0)
                        .cursor_pointer()
                        .hover(|title| title.text_color(p.text))
                        .focus_visible(|title| title.text_color(p.text))
                        .child(Icon::new(icon).size(px(14.)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.earlier_open = !this.earlier_open;
                            cx.notify();
                        }))
                })
                .child(title)
                .when(tell, |title| {
                    title.gap_2().child(
                        Button::new("fleet-tell-all")
                            .ghost()
                            .small()
                            .label("Tell all")
                            .tooltip("Tell every subagent that is working")
                            .track_focus(&self.tell_all_focus)
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.open_tell_all(tell_count, window, cx)),
                            ),
                    )
                });
            let field = (group == Group::Working && !playhead && self.tell_all_open).then(|| {
                h_flex()
                    .id("fleet-tell-all-field")
                    .gap_2()
                    .pb_2()
                    .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                        cx.stop_propagation();
                        this.close_tell_all(window, cx);
                    }))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.tell_all_input).small()))
                    .child(
                        Button::new("fleet-tell-all-send")
                            .small()
                            .label("Send")
                            .on_click(cx.listener(|this, _, window, cx| this.send_tell_all(window, cx))),
                    )
                    .into_any_element()
            });
            let last = own.len() - 1;
            let list = own.into_iter().enumerate().map(|(ix, row)| self.row(p, row, ix == last, window, cx));
            let list: Vec<AnyElement> = if open { list.collect() } else { Vec::new() };
            let edge = if group == Group::NeedsYou { p.amber } else { p.line };
            // Below those that work, above those that are through.
            if matches!(group, Group::Stopped | Group::Done | Group::Earlier) {
                groups.extend(waiting.take());
            }
            groups.push(
                v_flex()
                    .pt_5()
                    .child(title)
                    .children(field)
                    .when(open, |group| {
                        group.child(
                            v_flex()
                                .rounded(p.corners.large)
                                .border_1()
                                .border_color(edge)
                                .overflow_hidden()
                                .children(list),
                        )
                    })
                    .into_any_element(),
            );
        }
        groups.extend(waiting);
        groups
    }

    /// Agents the lead has asked for that have no slot yet.
    fn waiting(&self, p: Palette, working: usize, cx: &Context<Self>) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let queue = state.queue();
        // The demo's waiting agent waits only while the demo's slots are full.
        let full = state.demo.is_none() || self.slots.is_some_and(|slots| working >= slots as usize);
        if queue.is_empty() || state.playhead.is_some() || !full {
            return None;
        }
        let now = state.moment();
        let last = queue.len() - 1;
        let list = queue.iter().enumerate().map(|(ix, waiter)| {
            let agent = words::capital(&waiter.agent);
            let first = if ix == 0 { "Starts when an agent finishes" } else { "Starts after the ones above" };
            h_flex()
                .gap_3()
                .px_3()
                .py_2()
                .when(ix < last, |row| row.border_b_1().border_color(p.line))
                .child(
                    div()
                        .w(px(portrait::SIZE.0))
                        .flex_none()
                        .flex()
                        .justify_center()
                        .child(div().size(px(9.)).rounded(px(1.5)).border_1().border_color(p.muted)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(waiter.task.clone().unwrap_or_else(|| agent.clone())))
                        .child(div().truncate().text_xs().text_color(p.muted).child(format!("{agent}. {first}"))),
                )
                .child(div().flex_none().text_xs().text_color(p.muted).child(words::duration(now - waiter.since)))
        });
        let title = format!("Waiting for a slot {}", queue.len());
        Some(
            v_flex()
                .pt_5()
                .child(div().pb_2().text_sm().text_color(p.muted).child(title))
                .child(v_flex().rounded(p.corners.large).border_1().border_color(p.line).children(list))
                .into_any_element(),
        )
    }

    fn row(&mut self, p: Palette, row: &Row, last: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let card = &row.card;
        let paused = self.state.read(cx).playhead.is_some();
        let open = self.open_rows.contains(&card.id);
        let pointed = self.state.read(cx).pointed.as_ref() == Some(&card.id);
        let toggled = card.id.clone();
        let action_text = card.quiet.clone().unwrap_or_else(|| card.words.clone());
        let action_tip = card.quiet.as_ref().map(|_| format!("Last action: {}", card.words));
        let quiet_id = card.id.clone();
        // An id is what lets a plain line carry a tooltip, and it changes the
        // element type, so the quiet line is built as its own element here.
        let action = match action_tip {
            Some(tip) => div()
                .id(SharedString::from(format!("fleet-quiet-{quiet_id}")))
                .truncate()
                .text_sm()
                .text_color(tone(p, card))
                .child(action_text)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .into_any_element(),
            None => div().truncate().text_sm().text_color(tone(p, card)).child(action_text).into_any_element(),
        };
        let text = v_flex()
            .flex_1()
            .min_w_0()
            .child(div().truncate().font_medium().child(card.title.clone()))
            .child(div().truncate().text_xs().text_color(p.muted).child(row.role.clone()))
            .child(action)
            .when(self.narrow, |text| {
                text.child(div().truncate().text_xs().text_color(p.muted).child(spent(card).join(", ")))
            });
        let line = h_flex()
            .id(SharedString::from(format!("fleet-row-{}", card.id)))
            .role(Role::Button)
            .aria_label(card.title.clone())
            .aria_expanded(open)
            .tab_index(0)
            .cursor_pointer()
            .hover(|line| line.bg(p.lifted))
            .focus_visible(|line| line.bg(p.lifted))
            .when(pointed, |line| line.bg(p.lifted))
            .on_hover(pointing(&self.state, card.id.clone()))
            .gap_3()
            .px_3()
            .py_2()
            .items_center()
            .child(self.portrait(p, card, cx))
            .child(text)
            .when(!self.narrow, |line| {
                line.child(self.place(p, row, paused, cx)).child(
                    v_flex().w(px(92.)).flex_none().items_end().text_xs().text_color(p.muted).children(spent(card)),
                )
            })
            .child(self.actions(card, paused, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.open_rows.remove(&toggled) {
                    this.open_rows.insert(toggled.clone());
                }
                cx.notify();
            }));
        v_flex()
            .when(!last, |row| row.border_b_1().border_color(p.line))
            .child(line)
            .when(open, |view| view.child(self.more(p, card, paused, window, cx)))
            .into_any_element()
    }

    fn portrait(&mut self, p: Palette, card: &CardData, cx: &mut Context<Self>) -> AnyElement {
        let look = look(p, card, cx);
        let picture = self.portraits.update(cx, |portraits, cx| portraits.of(&card.id, look, cx));
        let resting = matches!(card.bucket, Bucket::Done | Bucket::Stopped) && !card.is_lead;
        div()
            .w(px(portrait::SIZE.0))
            .h(px(portrait::SIZE.1))
            .flex_none()
            .when(resting, |frame| frame.opacity(0.6))
            .children(picture.map(|picture| img(ImageSource::Render(picture)).size_full()))
            .into_any_element()
    }

    /// Where it works and what it changed.
    fn place(&self, p: Palette, row: &Row, paused: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = row.card.id.clone();
        let diffs = self.diffs.get(&id).filter(|diffs| !diffs.is_empty());
        v_flex()
            .w(px(168.))
            .flex_none()
            .gap_1()
            .text_xs()
            .children(row.folder.clone().map(|folder| {
                h_flex()
                    .gap_1()
                    .min_w_0()
                    .text_color(p.muted)
                    .child(Icon::empty().path("icons/git-branch.svg").size(px(12.)).flex_none())
                    .child(div().truncate().font_family(cx.theme().mono_font_family.clone()).child(folder))
            }))
            .when(self.gone.contains(&id), |place| place.child(div().text_color(p.amber).child("Its folder is gone")))
            .children(diffs.map(|diffs| {
                let (added, removed) = race::diff_totals(diffs);
                let files = if diffs.len() == 1 { "1 file".to_owned() } else { format!("{} files", diffs.len()) };
                h_flex()
                    .id(SharedString::from(format!("fleet-changes-{id}")))
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("Review {files}")))
                    .tab_index(0)
                    .gap_1()
                    .cursor_pointer()
                    .hover(|files| files.underline())
                    .focus_visible(|files| files.underline())
                    .child(files.clone())
                    .child(div().text_color(p.leaf).child(format!("+{added}")))
                    .child(div().text_color(p.coral).child(format!("-{removed}")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if !paused {
                            this.show_changes(&id, cx);
                        }
                    }))
            }))
            .into_any_element()
    }

    fn actions(&self, card: &CardData, paused: bool, cx: &mut Context<Self>) -> AnyElement {
        let (chat, answer, stop) = (card.id.clone(), card.id.clone(), card.id.clone());
        h_flex()
            .flex_none()
            .gap_1()
            .when(card.bucket == Bucket::NeedsYou, |actions| {
                actions.child(
                    Button::new(SharedString::from(format!("fleet-answer-{answer}")))
                        .primary()
                        .small()
                        .label("Answer")
                        .disabled(paused)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_chat(&answer, cx);
                        })),
                )
            })
            .child(
                Button::new(SharedString::from(format!("fleet-open-{chat}")))
                    .ghost()
                    .small()
                    .icon(Icon::empty().path("icons/message-square.svg"))
                    .tooltip("Open its chat")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_chat(&chat, cx);
                    })),
            )
            .child(
                Button::new(SharedString::from(format!("fleet-stop-{stop}")))
                    .ghost()
                    .small()
                    .icon(Icon::empty().path("icons/circle-stop.svg"))
                    .tooltip("Stop this agent")
                    .disabled(paused || !(card.working || card.bucket == Bucket::Working))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.stop_one(&stop, cx);
                    })),
            )
            .into_any_element()
    }

    /// The steps of an open row, and a field to tell the agent something.
    fn more(
        &mut self,
        p: Palette,
        card: &CardData,
        paused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = match card.step_count {
            0 => "No steps yet".to_owned(),
            1 => "1 step".to_owned(),
            count if count > card.steps.len() => format!("{count} steps, the newest {} shown", card.steps.len()),
            count => format!("{count} steps, oldest first"),
        };
        let square = |step: &Step| {
            div().size(px(9.)).flex_none().rounded(px(1.5)).bg(if step.failed { p.coral } else { p.tool(step.kind) })
        };
        let newest = &card.steps[card.steps.len().saturating_sub(LISTED)..];
        let listed = newest.iter().map(|step| {
            h_flex()
                .gap_2()
                .text_sm()
                .child(square(step))
                .child(div().flex_1().min_w_0().truncate().child(step.words.clone()))
                .child(div().flex_none().text_xs().text_color(p.faint).child(words::clock(step.at)))
        });
        let steer = (!paused && matches!(card.bucket, Bucket::Working | Bucket::NeedsYou)).then(|| {
            let (input, id) = (self.steer_input(&card.id, window, cx), card.id.clone());
            h_flex().gap_2().child(div().flex_1().min_w_0().child(Input::new(&input).small())).child(
                Button::new(SharedString::from(format!("fleet-steer-{id}")))
                    .small()
                    .label("Send")
                    .on_click(cx.listener(move |this, _, window, cx| this.send_input(&id, window, cx))),
            )
        });
        v_flex()
            .gap_2()
            .pl(px(portrait::SIZE.0 + 24.))
            .pr_3()
            .pb_3()
            .when(!card.task.is_empty(), |more| {
                more.child(div().text_sm().text_color(p.muted).child(card.task.clone()))
            })
            .child(div().text_xs().text_color(p.faint).child(count))
            .when(!card.steps.is_empty(), |more| {
                more.child(h_flex().flex_wrap().gap(px(2.)).children(card.steps.iter().map(square)))
            })
            .children(listed)
            .children(steer)
            .into_any_element()
    }
}

/// How an agent's tree looks at this moment.
pub fn look(p: Palette, card: &CardData, cx: &App) -> Look {
    Look {
        tree: if card.is_lead { Whose::Lead(0) } else { Whose::Agent(1) },
        state: match card.bucket {
            Bucket::NeedsYou => Growth::Waiting,
            Bucket::Stopped if card.words.starts_with("Failed") => Growth::Failed,
            _ => Growth::Growing,
        },
        leaves: card.steps.iter().map(|step| (role_of(step.kind), step.failed)).collect(),
        colours: SceneColours::for_choice(Settings::get(cx).effects.tree_colours, &p),
        bloom: false,
    }
}

pub fn tone(p: Palette, card: &CardData) -> Hsla {
    if card.quiet.is_some() {
        return p.amber;
    }
    match card.bucket {
        Bucket::Working => p.lime,
        Bucket::NeedsYou => p.amber,
        Bucket::Stopped if card.words.starts_with("Failed") => p.coral,
        Bucket::Stopped => p.muted,
        Bucket::Done => p.leaf,
    }
}

/// Time, cost and context, leaving out what is not known.
pub fn spent(card: &CardData) -> Vec<String> {
    let cost = (card.cost > 0.0).then(|| card::money(card.cost));
    let context = card.context.map(|share| format!("{:.0}% context", share * 100.0));
    [Some(card::duration(card.elapsed_ms)), cost, context].into_iter().flatten().collect()
}

/// "Coder, DeepSeek V4.1 Flash high" from what is known of an agent.
pub fn role(lead: bool, agent: Option<&str>, model: Option<(&str, Option<&str>)>) -> String {
    let agent = agent.map(|agent| {
        let mut letters = agent.chars();
        letters.next().map(|first| first.to_uppercase().chain(letters).collect::<String>()).unwrap_or_default()
    });
    let name = if lead { Some("Lead".to_owned()) } else { agent };
    let model = model.map(|(name, variant)| match variant {
        Some(variant) => format!("{name} {variant}"),
        None => name.to_owned(),
    });
    [name, model].into_iter().flatten().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ")
}

/// The last part of the folder, when it is not the lead's own.
pub fn folder(own: &str, lead: &str) -> Option<String> {
    if own.is_empty() || own == lead {
        return None;
    }
    own.rsplit(['/', '\\']).find(|part| !part.is_empty()).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_read_well_for_none_one_and_many() {
        assert_eq!(heading(0), "Lead only");
        assert_eq!(heading(1), "Lead and 1 subagent");
        assert_eq!(heading(4), "Lead and 4 subagents");
        assert_eq!(slots_line(1, 5), "1 of 5 slots in use");
        assert!(slots_line(5, 5).ends_with("starts when one finishes"));
        assert_eq!(role(true, Some("build"), Some(("Muse Ember 1.1", Some("high")))), "Lead, Muse Ember 1.1 high");
        assert_eq!(role(false, Some("coder"), None), "Coder");
        assert_eq!(role(false, None, Some(("GPT", None))), "GPT");
    }

    fn row(id: &str, lead: bool, bucket: Bucket, earlier: bool) -> Row {
        Row {
            card: CardData {
                id: Id::from(id),
                is_lead: lead,
                title: id.to_owned(),
                task: String::new(),
                agent: None,
                model_label: String::new(),
                words: String::new(),
                quiet: None,
                bucket,
                working: bucket == Bucket::Working,
                elapsed_ms: 0.0,
                cost: 0.0,
                context: None,
                steps: Vec::new(),
                step_count: 0,
            },
            role: String::new(),
            folder: None,
            earlier,
        }
    }

    #[test]
    fn tell_all_goes_only_to_working_subagents() {
        let mut paused = row("ses_paused", false, Bucket::NeedsYou, false);
        paused.card.words = "Paused at the spending limit".to_owned();
        let rows = vec![
            row("lead", true, Bucket::Working, false),
            row("ses_a", false, Bucket::Working, false),
            row("ses_waiting", false, Bucket::NeedsYou, false),
            row("ses_b", false, Bucket::Working, false),
            paused,
            row("ses_done", false, Bucket::Done, false),
            row("ses_stopped", false, Bucket::Stopped, false),
            row("ses_earlier", false, Bucket::Working, true),
        ];
        assert_eq!(tell_all_targets(&rows), vec![Id::from("ses_a"), Id::from("ses_b")]);
        assert!(tell_all_targets(&[]).is_empty());
    }

    #[test]
    fn only_a_folder_of_its_own_is_named() {
        assert_eq!(folder("D:/work/harbor", "D:/work/harbor"), None);
        assert_eq!(folder("D:\\work\\harbor-passkey\\", "D:/work/harbor").as_deref(), Some("harbor-passkey"));
        assert_eq!(folder("", "D:/work/harbor"), None);
    }
}
