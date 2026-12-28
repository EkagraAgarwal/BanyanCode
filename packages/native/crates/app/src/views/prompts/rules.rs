//! Shows the rules an agent is given before the prompt, and what the draft repeats or breaks.

use std::collections::HashSet;
use std::ops::Range;
use std::time::Duration;

use banyan_client::prompts::grouped;
use banyan_client::prompts::rules::{self, Match, Reading, Roots, Rule, Section, Source, Why};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClipboardItem, Context, Entity, SharedString, Subscription, Task, Window, div, px};

use super::{Desk, DeskEvent, kit};
use crate::state::Signal;
use crate::theme::Palette;

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "rules",
    name: "Project rules",
    about: "Shows what the agent is told before your prompt, and what the draft repeats or goes against.",
    group: super::Group::Check,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

const PAUSE: Duration = Duration::from_millis(300);
/// Rules listed for one search. More are no help.
const FOUND: usize = 60;

#[derive(Default)]
struct Told {
    sources: Vec<Source>,
    /// For each source, its headings.
    outlines: Vec<Vec<Section>>,
    reading: Reading,
    /// The project's folder is not on this computer.
    away: bool,
}

struct View {
    desk: Entity<Desk>,
    /// The text the reading is about.
    text: SharedString,
    told: Told,
    loaded: bool,
    open: HashSet<(usize, usize)>,
    query: Entity<InputState>,
    reading: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl View {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search the rules"));
        let subscriptions = vec![
            cx.subscribe_in(&desk, window, |this, _, event, _, cx| match event {
                DeskEvent::Draft => this.read(PAUSE, cx),
                DeskEvent::Session => this.read(Duration::ZERO, cx),
                DeskEvent::Handed(_) => {}
            }),
            cx.subscribe(&state, |this, _, signal, cx| {
                if matches!(signal, Signal::Active) {
                    this.read(Duration::ZERO, cx);
                }
            }),
            cx.subscribe(&query, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        let mut view = Self {
            desk,
            text: SharedString::default(),
            told: Told::default(),
            loaded: false,
            open: HashSet::new(),
            query,
            reading: None,
            _subscriptions: subscriptions,
        };
        view.read(Duration::ZERO, cx);
        view
    }

    /// Reads the files and lays the draft next to them. A newer call replaces the waiting one.
    fn read(&mut self, after: Duration, cx: &mut Context<Self>) {
        self.reading = Some(cx.spawn(async move |this, cx| {
            if !after.is_zero() {
                cx.background_executor().timer(after).await;
            }
            let Ok((text, directory)) = this.update(cx, |this, cx| {
                let desk = this.desk.read(cx);
                let state = desk.state.read(cx);
                (desk.text(cx), state.demo.is_none().then(|| state.directory.clone()))
            }) else {
                return;
            };
            let draft = text.clone();
            let told = cx.background_executor().spawn(async move { tell(&draft, directory.as_deref()) }).await;
            this.update(cx, |this, cx| {
                // Another project's headings open and close on their own.
                let names = |told: &Told| told.sources.iter().map(|source| source.name.clone()).collect::<Vec<_>>();
                if names(&this.told) != names(&told) {
                    this.open.clear();
                }
                this.text = text;
                this.told = told;
                this.loaded = true;
                cx.notify();
            })
            .ok();
        }));
    }

    fn add(&mut self, passage: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.desk.update(cx, |desk, cx| desk.add(passage, window, cx));
    }

    fn cut(&mut self, range: &Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.desk.read(cx).text(cx);
        // Typing in the last moment may have moved the line.
        let cut = if text == self.text { rules::without(&text, range) } else { None };
        let Some(cut) = cut else { return self.read(Duration::ZERO, cx) };
        self.desk.update(cx, |desk, cx| desk.set_text(cut, window, cx));
        self.read(Duration::ZERO, cx);
    }

    fn source(&self, ix: usize, source: &Source, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let (label, color) = match source.why {
            Why::Everywhere => ("All projects", p.muted),
            Why::Folder => ("Project", p.muted),
            Why::Settings => ("From settings", p.muted),
            Why::Nearby | Why::Other => ("Not sent", p.amber),
        };
        let note = match (&source.problem, source.why) {
            (Some(problem), _) => Some(problem.clone()),
            (None, Why::Nearby) => {
                Some("It lies below the project's folder, so an agent sees it only if it opens it.".to_owned())
            }
            (None, Why::Other) => Some("BanyanCode does not load this file. It loads AGENTS.md.".to_owned()),
            _ => None,
        };
        let size = source.size();
        let path = source.name.clone();
        v_flex()
            .w_full()
            .min_w_0()
            .child(
                kit::bar()
                    .child(
                        div()
                            .min_w_0()
                            .max_w_full()
                            .truncate()
                            .text_sm()
                            .font_family(cx.theme().mono_font_family.clone())
                            .child(source.name.clone()),
                    )
                    .child(kit::tag(label, color, p))
                    .when(size.characters > 0, |row| {
                        row.child(kit::small(format!("about {} tokens", grouped(size.tokens)), p))
                    })
                    .when(!source.why.is_sent() && source.problem.is_none(), |row| {
                        row.child(
                            Button::new(SharedString::from(format!("rules-point-{ix}")))
                                .outline()
                                .xsmall()
                                .label("Point to it")
                                .tooltip("Add a line to the draft that has the agent read this file first")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.add(&format!("Read {path} first, and keep to it."), window, cx);
                                })),
                        )
                    }),
            )
            .children(note.map(|note| kit::small(note, p)))
            .into_any_element()
    }

    /// A line of the draft and the rule it meets, both in full.
    fn pair(&self, id: &str, found: &Match, clash: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let side = |label: SharedString, text: &str| {
            v_flex().w_full().min_w_0().child(kit::small(label, p)).child(div().text_sm().child(text.to_owned()))
        };
        let (range, rule) = (found.range.clone(), found.rule.clone());
        kit::card(p)
            .child(side("Your draft".into(), &found.draft))
            .child(side(found.source.clone().into(), &found.rule))
            .child(
                kit::bar()
                    .pt_1()
                    .child(
                        Button::new(SharedString::from(format!("{id}-cut")))
                            .outline()
                            .xsmall()
                            .label("Take it out of the draft")
                            .on_click(cx.listener(move |this, _, window, cx| this.cut(&range, window, cx))),
                    )
                    .when(clash, |bar| {
                        bar.child(
                            Button::new(SharedString::from(format!("{id}-aside")))
                                .outline()
                                .xsmall()
                                .label("I mean it")
                                .tooltip("Add a line that sets this rule aside for this prompt")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.add(&format!("{}{rule}", rules::ASIDE), window, cx);
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    fn rule(&self, id: String, rule: &str, code: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let passage = format!("{}{rule}", rules::KEEP);
        if code {
            return kit::quote(rule.to_owned(), p, cx).into_any_element();
        }
        h_flex()
            .w_full()
            .min_w_0()
            .items_start()
            .gap_2()
            .child(div().flex_1().min_w_0().text_sm().child(rule.to_owned()))
            .child(
                Button::new(SharedString::from(id))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Plus)
                    .tooltip("Add this rule to the prompt")
                    .on_click(cx.listener(move |this, _, window, cx| this.add(&passage, window, cx))),
            )
            .into_any_element()
    }

    /// Every rule, folded by heading, or the ones the search finds.
    fn all(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let query = self.query.read(cx).value().trim().to_lowercase();
        let several = self.told.sources.iter().filter(|source| !source.text.is_empty()).count() > 1;
        let mut list = v_flex().w_full().min_w_0().gap_1();
        let mut found = 0;
        for (n, (source, outline)) in self.told.sources.iter().zip(&self.told.outlines).enumerate() {
            let mut rows: Vec<AnyElement> = Vec::new();
            for (ix, section) in outline.iter().enumerate() {
                let title = if section.title.is_empty() { "Before the first heading" } else { &section.title };
                let inside = !query.is_empty() && title.to_lowercase().contains(&query);
                let hits: Vec<(usize, &Rule)> = section
                    .rules
                    .iter()
                    .enumerate()
                    .filter(|(_, rule)| inside || query.is_empty() || rule.text.to_lowercase().contains(&query))
                    .collect();
                if hits.is_empty() {
                    continue;
                }
                let open = !query.is_empty() || self.open.contains(&(n, ix));
                rows.push(
                    kit::row(SharedString::from(format!("rules-section-{n}-{ix}")), false, p)
                        .pl(px(8. + 10. * section.depth.saturating_sub(1).min(4) as f32))
                        .child(
                            gpui_kit::component::Icon::new(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .xsmall()
                            .text_color(p.faint),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(title.to_owned()))
                        .child(kit::small(hits.len().to_string(), p).flex_none())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.open.remove(&(n, ix)) {
                                this.open.insert((n, ix));
                            }
                            cx.notify();
                        }))
                        .into_any_element(),
                );
                if !open {
                    continue;
                }
                let mut rules = v_flex().w_full().min_w_0().pl(px(30.)).pr_1().pb_1().gap_1();
                for (at, rule) in hits {
                    found += 1;
                    if !query.is_empty() && found > FOUND {
                        continue;
                    }
                    rules = rules.child(self.rule(format!("rules-add-{n}-{ix}-{at}"), &rule.text, rule.code, p, cx));
                }
                rows.push(rules.into_any_element());
            }
            if several && !rows.is_empty() {
                list = list.child(kit::small(source.name.clone(), p).px_2().pt_1());
            }
            list = list.children(rows);
        }
        if !query.is_empty() && found == 0 {
            return kit::hint("No rule has these words.", p).into_any_element();
        }
        if !query.is_empty() && found > FOUND {
            list = list.child(kit::hint(format!("{} more. Search for something narrower.", grouped(found - FOUND)), p));
        }
        list.into_any_element()
    }
}

/// Runs off the UI thread. Without a directory it is the demo, whose project is not on disk.
fn tell(draft: &str, directory: Option<&str>) -> Told {
    let paths = rules::mentioned(draft);
    let (sources, away) = match directory {
        None => (rules::demo(&paths), false),
        Some(directory) => {
            let roots = Roots::here(directory);
            let away = !roots.directory.is_dir();
            (rules::gather(&roots, &paths), away)
        }
    };
    let outlines = sources.iter().map(|source| rules::outline(&source.text)).collect();
    let reading = rules::compare(draft, &sources);
    Told { sources, outlines, reading, away }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let page = kit::page("rules-page");
        if !self.loaded {
            return page.child(kit::hint("Reading the rule files", p).pt_1());
        }
        let sent: Vec<&Source> = self.told.sources.iter().filter(|source| source.why.is_sent()).collect();
        let size: usize = sent.iter().map(|source| source.size().tokens).sum();
        let title = match sent.len() {
            0 => "No rules are sent before your prompt".to_owned(),
            1 => "One file is sent before your prompt".to_owned(),
            many => format!("{many} files are sent before your prompt"),
        };
        let reading = &self.told.reading;
        let clashes: Vec<_> = reading.clashes.iter().take(8).enumerate().collect();
        let clashes: Vec<_> = clashes
            .into_iter()
            .map(|(ix, found)| self.pair(&format!("rules-clash-{ix}"), found, true, p, cx))
            .collect();
        let repeats: Vec<_> = reading.repeats.iter().take(8).enumerate().collect();
        let repeats: Vec<_> = repeats
            .into_iter()
            .map(|(ix, found)| self.pair(&format!("rules-repeat-{ix}"), found, false, p, cx))
            .collect();
        let standing: Vec<_> = reading
            .standing
            .iter()
            .take(4)
            .enumerate()
            .map(|(ix, standing)| {
                let (rule, range) = (standing.rule.clone(), standing.range.clone());
                kit::card(p)
                    .child(div().text_sm().child(standing.rule.trim_start_matches("- ").to_owned()))
                    .child(
                        kit::bar()
                            .child(
                                Button::new(SharedString::from(format!("rules-copy-{ix}")))
                                    .outline()
                                    .xsmall()
                                    .label("Copy for AGENTS.md")
                                    .tooltip("Copy it as a list item. Paste it into the file yourself.")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(rule.clone()));
                                        this.desk.update(cx, |desk, cx| {
                                            desk.say("The rule is copied. Paste it into AGENTS.md.", cx);
                                        });
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("rules-standing-{ix}")))
                                    .ghost()
                                    .xsmall()
                                    .label("Take it out of the draft")
                                    .on_click(cx.listener(move |this, _, window, cx| this.cut(&range, window, cx))),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        let near: Vec<_> = reading.near.iter().enumerate().collect();
        let near: Vec<_> = near
            .into_iter()
            .map(|(ix, near)| self.rule(format!("rules-near-{ix}"), &near.rule, false, p, cx))
            .collect();
        let sources: Vec<_> = self.told.sources.iter().enumerate().collect();
        let sources: Vec<_> = sources.into_iter().map(|(ix, source)| self.source(ix, source, p, cx)).collect();
        let any = self.told.outlines.iter().any(|outline| !outline.is_empty());
        let part = |title: &'static str, about: &'static str, items: Vec<AnyElement>| {
            (!items.is_empty()).then(|| {
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .child(v_flex().child(kit::heading(title)).child(kit::small(about, p)))
                    .children(items)
            })
        };
        page.child(
            kit::bar()
                .pt_1()
                .child(kit::name(title))
                .when(size > 0, |bar| bar.child(kit::small(format!("about {} tokens", grouped(size)), p))),
        )
        .when(self.told.away, |page| {
            page.child(kit::hint("The project's folder is not on this computer, so its rules cannot be read here.", p))
        })
        .when(!self.told.away && sent.is_empty(), |page| {
            page.child(kit::hint(
                "Put rules that hold for every prompt in a file named AGENTS.md in the project's folder.",
                p,
            ))
        })
        .child(v_flex().w_full().min_w_0().gap_1().children(sources))
        .children(part("Goes against a rule", "An agent would have to choose between the two.", clashes))
        .children(part("Said twice", "The agent has this rule already, so the draft can be shorter.", repeats))
        .children(part("Sounds like a rule for every prompt", "In AGENTS.md you would write it once.", standing))
        .children(part("Close to this draft", "Rules about the same things. Add one if it matters most now.", near))
        .when(any, |page| {
            page.child(
                h_flex().pt_1().gap_3().child(kit::heading("All rules").flex_none()).child(
                    div().flex_1().min_w_0().max_w(px(260.)).child(Input::new(&self.query).small().cleanable(true)),
                ),
            )
            .child(self.all(p, cx))
        })
    }
}
