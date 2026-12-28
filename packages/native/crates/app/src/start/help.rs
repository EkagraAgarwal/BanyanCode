//! What everything is: a page for every view, every shortcut and the words the app uses.
//!
//! A view that is still a placeholder has `ready: false` on its page. Flip it when the view lands.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{Selectable, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Action, AnyElement, App, Context, Entity, Subscription, Window, div, px};

use super::{Command, OpenStart, Piece};
use crate::settings::Settings;
use crate::shell::{
    OpenPalette, OpenSettings, ShowFleet, ShowGrove, ShowMap, ShowReview, ShowTerminal, ToggleChat, ToggleSessions,
    ToggleTimeline,
};
use crate::state::{AppState, Stage};
use crate::theme::Palette;
use crate::views::palette::{self, ACTIONS};
use crate::views::settings;

const NOT_YET: &str = "Not in this version yet";

pub const PIECE: Option<Piece> = Some(Piece {
    commands: &[Command {
        label: "What everything is",
        about: "What each view is for, every shortcut, and the words this app uses.",
        run: open,
    }],
    ..Piece::new("help", "Help", "A page for every view, all shortcuts, and the words in plain English.")
});

/// Where a page's button leads.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Stage(Stage),
    Chat,
    Sessions,
    TimeBar,
    Palette,
    Settings,
}

impl Place {
    fn action(self) -> Box<dyn Action> {
        match self {
            Self::Stage(Stage::Grove) => Box::new(ShowGrove),
            Self::Stage(Stage::Map) => Box::new(ShowMap),
            Self::Stage(Stage::Fleet) => Box::new(ShowFleet),
            Self::Stage(Stage::Review) => Box::new(ShowReview),
            Self::Stage(Stage::Terminal) => Box::new(ShowTerminal),
            Self::Chat => Box::new(ToggleChat),
            Self::Sessions => Box::new(ToggleSessions),
            Self::TimeBar => Box::new(ToggleTimeline),
            Self::Palette => Box::new(OpenPalette),
            Self::Settings => Box::new(OpenSettings),
        }
    }

    fn go(self, state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
        window.close_all_dialogs(cx);
        match self {
            Self::Stage(stage) => state.update(cx, |state, cx| state.show(stage, cx)),
            Self::Chat => Settings::change(cx, |s| s.show_chat = true),
            Self::Sessions => Settings::change(cx, |s| s.show_sessions = true),
            Self::TimeBar => Settings::change(cx, |s| s.show_timeline = true),
            // Opened once the old dialog has given the focus back.
            Self::Palette => {
                let state = state.clone();
                window.defer(cx, move |window, cx| palette::open(state, window, cx));
            }
            Self::Settings => {
                let state = state.clone();
                window.defer(cx, move |window, cx| settings::open(state, window, cx));
            }
        }
    }
}

struct View {
    title: &'static str,
    place: Place,
    /// False while the view is a placeholder that draws only its name.
    ready: bool,
    what: &'static str,
    can: &'static [&'static str],
    mouse: &'static [&'static str],
}

const VIEWS: &[View] = &[
    View {
        title: "Grove",
        place: Place::Stage(Stage::Grove),
        ready: true,
        what: "The open session drawn as a tree. The trunk is the lead agent, each limb is a subagent, and each coloured cube in the leaves is one step an agent took.",
        can: &[
            "See who is working, who is done and who waits for you.",
            "Open any agent's chat.",
            "Open another session from the small trees on either side.",
        ],
        mouse: &[
            "Click a limb or its name to read that agent in the chat. Click the ground or the empty space to go back to the lead.",
            "Point at a coloured cube to see what the step was.",
            "Drag to turn the tree. Hold Shift and drag to move it. Scroll to zoom. Double click to fit it again.",
        ],
    },
    View {
        title: "Code map",
        place: Place::Stage(Stage::Map),
        ready: true,
        what: "Every file of the project as a block, standing on the plate of its folder. Blocks light up for a few seconds when an agent reads or edits the file.",
        can: &[
            "See which part of the code the agents are in.",
            "Press What can break to mark the changed files and everything within three steps that uses them.",
            "Find a file with Search, Ctrl F or the / key.",
            "Mention a file in the chat with Ask about this file, on the card that opens when you click a block.",
        ],
        mouse: &[
            "Click a block to see which files use it. Then hold Shift and click a second block to see how the two are connected.",
            "Drag to move the map. Drag with the right button to turn it. Scroll to zoom. Double click the ground to fit it all.",
        ],
    },
    View {
        title: "Agents",
        place: Place::Stage(Stage::Fleet),
        ready: false,
        what: "A list of every agent in the session, with a way to stop each one or tell it something.",
        can: &[],
        mouse: &[],
    },
    View {
        title: "Review",
        place: Place::Stage(Stage::Review),
        ready: true,
        what: "Everything the session changed, file by file and piece by piece, so you can check it before it is committed.",
        can: &[
            "Keep a piece, undo it, or ask for a change on a line and send your comments to the agent.",
            "Run the type check, the tests and the linter.",
            "Commit the files you marked as seen or kept, push, and open a pull request. Each asks you first.",
            "Switch between this session, what is not committed and the whole branch.",
        ],
        mouse: &[
            "Click a file on the left to jump to it. The buttons for a piece sit above it.",
            "With the keyboard: J and K move between pieces, Y keeps, U undoes, C comments, N and P change file, V marks the file as seen.",
        ],
    },
    View {
        title: "Terminal",
        place: Place::Stage(Stage::Terminal),
        ready: false,
        what: "Shells in the project folder.",
        can: &[],
        mouse: &[],
    },
    View {
        title: "Chat",
        place: Place::Chat,
        ready: true,
        what: "The conversation with the lead agent, or with the subagent you picked in the tree. The Lead button at the top takes you back.",
        can: &[
            "Write while an agent works. It gets your message before its next step. Queue for after holds it until the agent is done.",
            "Type @ to name a file and / for a command. Drop files or paste pictures to attach them.",
            "Answer an agent that asks for permission or has a question. The card appears above the message field.",
            "Pick the model and the agent under the message field.",
        ],
        mouse: &[
            "Click a step to open its details. Click a subagent's card to read that agent.",
            "Point at one of your messages to copy it, fork the session from there, or go back to that moment.",
            "Press Esc in an empty message field to stop the agent.",
        ],
    },
    View {
        title: "Session list",
        place: Place::Sessions,
        ready: true,
        what: "Every conversation you started, the last used first. The coloured dot says what it is doing now.",
        can: &[
            "Switch project or open a folder from the menu at the top.",
            "Start a new session, or search the old ones.",
            "Rename, fork, archive or delete a session.",
        ],
        mouse: &[
            "Click a session to open it. Click it with the right button, or press the three dots, for its actions.",
            "The icon beside the project groups the list by day or by project.",
        ],
    },
    View {
        title: "Time bar",
        place: Place::TimeBar,
        ready: false,
        what: "A bar under the views to drag back to any earlier moment of the session.",
        can: &[],
        mouse: &[],
    },
    View {
        title: "Command palette",
        place: Place::Palette,
        ready: true,
        what: "One search field for everything: actions, sessions, projects, files, models, agents and colour schemes.",
        can: &[
            "Do anything that has a shortcut without knowing the shortcut.",
            "Try a colour scheme by moving onto it. It is kept only when you choose it.",
        ],
        mouse: &["Click a line, or use the arrow keys and Enter. Esc closes it."],
    },
    View {
        title: "Settings",
        place: Place::Settings,
        ready: true,
        what: "How the app looks and behaves. Changes apply at once and are saved in a file on this computer.",
        can: &[
            "Pick light or dark, a colour scheme, or your own colour for any part.",
            "Change fonts, text size, corners and how tight the lists are.",
            "Turn off motion or the 3D camera.",
            "Turn pieces such as this help on and off, under Behaviour.",
        ],
        mouse: &["The last page, About, shows where the settings file is."],
    },
];

struct Word {
    word: &'static str,
    means: &'static str,
    /// The page of the view this needs. Without that view the word is explained, but marked.
    needs: Option<Place>,
}

const fn word(word: &'static str, means: &'static str) -> Word {
    Word { word, means, needs: None }
}

const WORDS: &[Word] = &[
    word("Agent", "A model that can use tools. It reads and edits files, runs commands and tells you what it did."),
    word("Command", "Something the chat can do when you type / and its name."),
    word(
        "Context",
        "What the model can keep in mind at once. The title bar shows how much is used. When it fills up, the conversation is summarised.",
    ),
    word("Fork", "A copy of a session that goes its own way from one point on."),
    word("Lead", "The agent you talk to. It plans the work and can hand parts of it to subagents."),
    word("Model", "The AI behind an agent. You can switch it in the middle of a session."),
    word(
        "Permission",
        "An agent asks before it does something you have not allowed. You allow it once, always, or not.",
    ),
    word("Project", "A folder with your code. New sessions work in the folder you picked."),
    word("Question", "An agent stops because the choice is yours. It goes on when you answer or skip."),
    word("Queue", "To hold a message until the agent has finished what it is doing."),
    Word {
        word: "Race",
        means: "One task given to several models at the same time. You keep the result you like best.",
        needs: Some(Place::Stage(Stage::Fleet)),
    },
    word(
        "Restore",
        "To put files back as they were earlier. In the chat, point at one of your messages and press Go back to here. Then choose Keep or Undo.",
    ),
    word("Service", "The BanyanCode program that runs the agents in the background. This app shows what it is doing."),
    word("Session", "One conversation with a lead agent, with everything it and its subagents did."),
    word("Steer", "To tell an agent something while it works. It reads the message before its next step."),
    word("Step", "One use of a tool: reading a file, searching, editing, running a command."),
    word("Subagent", "A helper that another agent started for one part of the work. It has a chat of its own."),
    word(
        "Worktree",
        "A second folder with the project's files, on a git branch of its own. An agent can work there without touching yours.",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Page {
    View(usize),
    Shortcuts,
    Words,
}

impl Page {
    fn all() -> impl Iterator<Item = Page> {
        (0..VIEWS.len()).map(Self::View).chain([Self::Shortcuts, Self::Words])
    }

    fn title(self) -> &'static str {
        match self {
            Self::View(ix) => VIEWS[ix].title,
            Self::Shortcuts => "Shortcuts",
            Self::Words => "Words",
        }
    }

    /// Whether the page says anything about the search.
    fn holds(self, query: &str) -> bool {
        let has = |text: &str| text.to_lowercase().contains(query);
        if has(self.title()) {
            return true;
        }
        match self {
            Self::View(ix) => {
                let view = &VIEWS[ix];
                has(view.what) || view.can.iter().chain(view.mouse).any(|line| has(line))
            }
            Self::Shortcuts => ACTIONS.iter().any(|entry| has(entry.label)),
            Self::Words => WORDS.iter().any(|word| has(word.word) || has(word.means)),
        }
    }
}

/// The pages to list, those named after the search first.
fn found(query: &str) -> Vec<Page> {
    let query = query.trim().to_lowercase();
    let mut pages: Vec<Page> = Page::all().filter(|page| page.holds(&query)).collect();
    pages.sort_by_key(|page| !page.title().to_lowercase().contains(&query));
    pages
}

fn ready(place: Place) -> bool {
    VIEWS.iter().all(|view| view.place != place || view.ready)
}

fn page_of(stage: Stage) -> Page {
    VIEWS.iter().position(|view| view.place == Place::Stage(stage)).map_or(Page::View(0), Page::View)
}

struct Help {
    state: Entity<AppState>,
    search: Entity<InputState>,
    page: Page,
    _subscription: Subscription,
}

fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    let view = cx.new(|cx| Help::new(state.clone(), window, cx));
    let search = view.read(cx).search.clone();
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        let height = (size.height - px(150.)).clamp(px(300.), px(600.));
        dialog
            .title("What everything is")
            .w((size.width - px(48.)).min(px(820.)))
            .margin_top(((size.height - height - px(90.)) / 2.).max(px(12.)))
            .child(div().h(height).child(view.clone()))
    });
    // The dialog takes focus as it opens, so the field asks for it afterwards.
    window.defer(cx, move |window, cx| search.update(cx, |search, cx| search.focus(window, cx)));
}

impl Help {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search help"));
        let subscription = cx.subscribe(&search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                let pages = this.pages(cx);
                if !pages.contains(&this.page)
                    && let Some(first) = pages.first()
                {
                    this.page = *first;
                }
                cx.notify();
            }
        });
        let page = page_of(state.read(cx).stage);
        Self { state, search, page, _subscription: subscription }
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().trim().to_lowercase()
    }

    fn pages(&self, cx: &App) -> Vec<Page> {
        found(&self.query(cx))
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let pages = self.pages(cx);
        let Some(last) = pages.len().checked_sub(1) else { return };
        let at = pages.iter().position(|page| *page == self.page).unwrap_or(0);
        self.page = pages[at.saturating_add_signed(by).min(last)];
        cx.notify();
    }

    fn view(&self, view: &'static View, p: Palette, window: &Window) -> AnyElement {
        let shortcut = Kbd::global_binding_for_action(view.place.action().as_ref(), window);
        let (state, place) = (self.state.clone(), view.place);
        let go = match place {
            Place::Stage(_) => "Go there",
            Place::Palette | Place::Settings => "Open it",
            Place::Chat | Place::Sessions | Place::TimeBar => "Show it",
        };
        v_flex()
            .gap_4()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_lg().font_semibold().child(view.title))
                    .children(shortcut)
                    .child(div().flex_1())
                    .when(view.ready, |row| {
                        row.child(
                            Button::new("help-go")
                                .primary()
                                .small()
                                .label(go)
                                .on_click(move |_, window, cx| place.go(&state, window, cx)),
                        )
                    }),
            )
            .when(!view.ready, |page| {
                page.child(
                    v_flex()
                        .px_3()
                        .py_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.line_strong)
                        .bg(p.lifted)
                        .child(div().text_sm().font_medium().child(NOT_YET))
                        .child(div().text_sm().text_color(p.muted).child("Its place in the window shows only a name.")),
                )
            })
            .child(section(if view.ready { "What it is for" } else { "What it will be for" }, &[view.what], p))
            .when(!view.can.is_empty(), |page| page.child(section("What you can do", view.can, p)))
            .when(!view.mouse.is_empty(), |page| page.child(section("Mouse and keyboard", view.mouse, p)))
            .into_any_element()
    }

    fn shortcuts(&self, query: &str, p: Palette, window: &Window) -> AnyElement {
        let line = |label: &'static str, action: &dyn Action| {
            h_flex()
                .justify_between()
                .min_h(px(32.))
                .border_b_1()
                .border_color(p.line)
                .child(div().text_sm().child(label))
                .children(Kbd::global_binding_for_action(action, window))
        };
        let named = ACTIONS.iter().any(|entry| entry.label.to_lowercase().contains(query));
        let actions = ACTIONS.iter().filter(|entry| !named || entry.label.to_lowercase().contains(query));
        v_flex()
            .child(div().pb_2().text_lg().font_semibold().child("Shortcuts"))
            .children(actions.map(|entry| line(entry.label, (entry.action)().as_ref())))
            .when(!named || query.is_empty(), |page| page.child(line("Start menu", &OpenStart)))
            .child(
                div()
                    .pt_3()
                    .text_sm()
                    .text_color(p.muted)
                    .child("These work in every view. Review and the code map have keys of their own, on their pages."),
            )
            .into_any_element()
    }

    fn words(&self, query: &str, p: Palette) -> AnyElement {
        let holds =
            |word: &&Word| word.word.to_lowercase().contains(query) || word.means.to_lowercase().contains(query);
        let named = WORDS.iter().any(|word| holds(&word));
        v_flex()
            .child(div().pb_1().text_lg().font_semibold().child("Words"))
            .children(WORDS.iter().filter(|word| !named || holds(word)).map(|word| {
                h_flex()
                    .items_start()
                    .gap_3()
                    .py_2()
                    .border_b_1()
                    .border_color(p.line)
                    .text_sm()
                    .child(div().w(px(92.)).flex_none().font_medium().child(word.word))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .text_color(p.muted)
                            .child(word.means)
                            .when(word.needs.is_some_and(|place| !ready(place)), |text| {
                                text.child(div().text_color(p.text).child(format!("{NOT_YET}.")))
                            }),
                    )
            }))
            .into_any_element()
    }
}

fn section(title: &'static str, lines: &[&'static str], p: Palette) -> impl IntoElement + use<> {
    let bullets = lines.len() > 1;
    v_flex().gap_1().child(div().text_sm().font_medium().child(title)).children(lines.iter().map(|line| {
        h_flex()
            .items_start()
            .gap_2()
            .text_sm()
            .text_color(p.muted)
            .when(bullets, |row| row.child(div().mt(px(8.)).size(px(4.)).flex_none().rounded(px(1.)).bg(p.line_strong)))
            .child(div().flex_1().min_w_0().child(*line))
    }))
}

impl Render for Help {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let query = self.query(cx);
        let pages = found(&query);
        let nav = pages.iter().map(|&page| {
            let title = page.title();
            let quiet = matches!(page, Page::View(ix) if !VIEWS[ix].ready);
            let button = Button::new(title)
                .small()
                .w_full()
                .accessibility_label(title)
                .selected(self.page == page)
                .child(div().w_full().when(quiet, |label| label.text_color(p.faint)).child(title))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.page = page;
                    cx.notify();
                }));
            if self.page == page { button } else { button.ghost() }
        });
        let body = match self.page {
            _ if pages.is_empty() => {
                div().text_sm().text_color(p.muted).child("Nothing here is about that.").into_any_element()
            }
            Page::View(ix) => self.view(&VIEWS[ix], p, window),
            Page::Shortcuts => self.shortcuts(&query, p, window),
            Page::Words => self.words(&query, p),
        };
        let number = Page::all().position(|page| page == self.page).unwrap_or_default();
        h_flex()
            .size_full()
            .items_stretch()
            .gap_4()
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(-1, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(1, cx)))
            .capture_action(cx.listener(|_, _: &Escape, window, cx| window.close_dialog(cx)))
            .child(
                v_flex()
                    .w(px(180.))
                    .flex_none()
                    .min_h_0()
                    .gap_2()
                    .pr_3()
                    .border_r_1()
                    .border_color(p.line)
                    .child(Input::new(&self.search).small())
                    .child(v_flex().id("help-pages").flex_1().min_h_0().overflow_y_scroll().gap_1().children(nav)),
            )
            .child(div().id(("help-page", number)).flex_1().min_w_0().min_h_0().pr_2().overflow_y_scroll().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_stage_has_its_own_page() {
        for (stage, label) in Stage::ALL {
            let pages: Vec<_> = VIEWS.iter().filter(|view| view.place == Place::Stage(stage)).collect();
            assert_eq!(pages.len(), 1, "{label} needs one help page");
            assert_eq!(pages[0].title, label);
            assert_eq!(page_of(stage).title(), label);
        }
    }

    #[test]
    fn a_view_that_works_says_what_to_do_there() {
        for view in VIEWS {
            assert!(!view.what.is_empty());
            assert!(!view.ready || (!view.can.is_empty() && !view.mouse.is_empty()), "{}", view.title);
        }
    }

    #[test]
    fn a_word_that_needs_a_missing_view_is_marked() {
        for word in WORDS {
            if let Some(place) = word.needs {
                let view = VIEWS.iter().find(|view| view.place == place);
                assert_eq!(view.map(|view| view.ready), Some(ready(place)), "{}", word.word);
            }
        }
        assert!(WORDS.windows(2).all(|pair| pair[0].word < pair[1].word), "words are in order");
    }

    #[test]
    fn search_finds_pages_by_name_first() {
        assert_eq!(found("").len(), VIEWS.len() + 2);
        assert_eq!(found("review")[0].title(), "Review");
        assert!(found("worktree").contains(&Page::Words));
        assert!(found("Stop the agent").contains(&Page::Shortcuts));
        assert!(found("zzzz").is_empty());
    }

    #[test]
    fn the_copy_is_plain() {
        let lines =
            VIEWS.iter().flat_map(|view| [view.what].into_iter().chain(view.can.iter().chain(view.mouse).copied()));
        for line in lines.chain(WORDS.iter().map(|word| word.means)) {
            assert!(!line.contains(['!', '\u{2014}']) && line.ends_with('.'), "{line}");
        }
    }
}
