//! The built-in terminal: tabs over the service PTY, or a local demo.

mod colors;
mod keys;
mod screen;

use std::time::Duration;

use banyan_client::pty::{Pty, PtyEvent};
use gpui_kit::component::Theme;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable, Font,
    FontFeatures, FontStyle, FontWeight, Hsla, KeyBinding, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, NoAction, Pixels, Point, Render, ScrollDelta, ScrollEvent, ShapedLine, SharedString,
    StrikethroughStyle, Subscription, Task, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, canvas, div,
    fill, point, px, size,
};

use crate::settings::Settings;
use crate::state::{AppState, Connection, Signal, Stage};
use crate::theme::Palette;

use colors::TermColors;
use keys::{KeyModes, Mods};
use screen::{CursorKind, FeedOutcome, FindMatch, PendingReply, Screen};

/// The service's name for the provider that runs the user's Claude Code, and its only way to connect.
pub const CLAUDE: &str = "claude-agent";
const CLAUDE_METHOD: &str = "claude-login";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Connecting,
    Running,
    Exited(Option<i32>),
    Lost,
    Failed,
}

enum Backend {
    None,
    Pty(Pty),
    Demo(Demo),
}

struct Tab {
    id: usize,
    title: String,
    screen: Screen,
    backend: Backend,
    phase: Phase,
    failure: Option<String>,
    resize_gen: usize,
    /// Runs `claude auth login` instead of a shell.
    claude_login: bool,
}

/// A canned local session for when there is no service.
struct Demo {
    line: String,
    progress: Option<u8>,
    exited: bool,
    directory: String,
}

impl Demo {
    fn new(directory: String) -> Self {
        Self { line: String::new(), progress: None, exited: false, directory }
    }

    fn start_output(&self) -> Vec<u8> {
        let mut out = String::new();
        out.push_str("Demo terminal: this is a local demo, no service is connected.\r\n");
        out.push_str(
            "\x1b[31mred \x1b[32mgreen \x1b[33myellow \x1b[34mblue \x1b[35mmagenta \x1b[36mcyan \x1b[1mbold\x1b[0m\r\n",
        );
        out.push_str("\x1b[38;5;196m256 \x1b[38;2;80;200;120mtrue colour\x1b[0m\r\n");
        out.push_str(&format!("\x1b[36mProgress\x1b[0m [{}] 20%\r\n", "#".repeat(4) + &"-".repeat(16)));
        out.push_str("Type \x1b[1mhelp\x1b[0m to see what this demo understands.\r\n");
        out.push_str(&self.prompt());
        out.into_bytes()
    }

    fn prompt(&self) -> String {
        "\x1b[36mbanyan-demo\x1b[0m:\x1b[1mproject\x1b[0m$ ".to_owned()
    }

    fn progress_frame(&self, pct: u8) -> String {
        let filled = (pct as usize) * 20 / 100;
        let bar = "#".repeat(filled) + &"-".repeat(20 - filled);
        format!("\r\x1b[K\x1b[36mProgress\x1b[0m [{bar}] {pct}%")
    }

    /// Bytes to show after input, and whether the session has ended.
    fn write(&mut self, bytes: &[u8]) -> Vec<u8> {
        if self.exited {
            return Vec::new();
        }
        let mut out: Vec<u8> = Vec::new();
        let mut rest = bytes;
        while !rest.is_empty() {
            match rest[0] {
                b'\r' | b'\n' => {
                    rest = &rest[1..];
                    out.extend_from_slice(b"\r\n");
                    let line = std::mem::take(&mut self.line);
                    out.extend_from_slice(&self.run(line));
                    if self.exited {
                        break;
                    }
                }
                0x7f | 0x08 => {
                    rest = &rest[1..];
                    if self.line.pop().is_some() {
                        out.extend_from_slice(b"\x08 \x08");
                    }
                }
                0x1b => {
                    // Drop an escape sequence whole.
                    let mut i = 1;
                    if rest.len() > 1 && rest[1] == b'[' {
                        i = 2;
                        while i < rest.len() && !(0x40..=0x7e).contains(&rest[i]) {
                            i += 1;
                        }
                    }
                    rest = &rest[i.min(rest.len())..];
                }
                byte if byte < 0x20 => {
                    rest = &rest[1..];
                }
                _ => {
                    let text = String::from_utf8_lossy(rest);
                    let take = text.chars().next().map(char::len_utf8).unwrap_or(1);
                    let ch = text[..take].chars().next().unwrap_or(' ');
                    rest = &rest[take..];
                    self.line.push(ch);
                    out.extend_from_slice(text[..take].as_bytes());
                }
            }
        }
        out
    }

    fn run(&mut self, line: String) -> Vec<u8> {
        let trimmed = line.trim();
        let mut out = String::new();
        let (cmd, arg) = match trimmed.split_once(' ') {
            Some((head, tail)) => (head, tail),
            None => (trimmed, ""),
        };
        match cmd {
            "" => {}
            "help" => {
                out.push_str("Commands: help, colors, progress, echo, pwd, whoami, clear, exit.\r\n");
            }
            "colors" => {
                out.push_str(
                    "\x1b[31mred \x1b[32mgreen \x1b[33myellow \x1b[34mblue \x1b[35mmagenta \x1b[36mcyan\x1b[0m\r\n",
                );
                out.push_str("\x1b[91mbright \x1b[92mred \x1b[93mand \x1b[94mgreen\x1b[0m \x1b[4munderlined\x1b[0m \x1b[9mstuck out\x1b[0m\r\n");
            }
            "progress" => {
                self.progress = Some(20);
                out.push_str(&self.progress_frame(20));
                return out.into_bytes();
            }
            "echo" => {
                out.push_str(arg);
                out.push_str("\r\n");
            }
            "pwd" => {
                out.push_str(&self.directory);
                out.push_str("\r\n");
            }
            "whoami" => out.push_str("demo\r\n"),
            "clear" => return format!("\x1b[2J\x1b[H{}", self.prompt()).into_bytes(),
            "exit" | "quit" => {
                self.exited = true;
                return b"\r\nDemo session ended.\r\n".to_vec();
            }
            _ => {
                out.push_str(&format!("demo: command not found: {cmd}\r\n"));
            }
        }
        out.push_str(&self.prompt());
        out.into_bytes()
    }

    /// One step of the progress animation, when it is running.
    fn tick(&mut self) -> Vec<u8> {
        let Some(pct) = self.progress else { return Vec::new() };
        let pct = pct.saturating_add(20).min(100);
        if pct >= 100 {
            self.progress = None;
            return format!("{}\r\n{}", self.progress_frame(100), self.prompt()).into_bytes();
        }
        self.progress = Some(pct);
        self.progress_frame(pct).into_bytes()
    }
}

pub struct Terminal {
    state: Entity<AppState>,
    focus_handle: FocusHandle,
    focused: bool,
    find_state: Entity<InputState>,
    find_open: bool,
    find_matches: Vec<FindMatch>,
    find_current: Option<usize>,
    tabs: Vec<Tab>,
    active: usize,
    next_id: usize,
    started: bool,
    pending_focus: bool,
    bounds: Option<Bounds<Pixels>>,
    cell_w: f32,
    cell_h: f32,
    dragging: Option<alacritty_terminal::index::Point>,
    reporting_button: Option<u8>,
    marked: Option<String>,
    marked_range: std::ops::Range<usize>,
    cursor_on: bool,
    scroll_accum: f32,
    clipboard_pending: Option<String>,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Terminal {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Tab and the copy and paste chords have window-level bindings (focus
        // traversal, Copy) that GPUI dispatches before key-down handlers when
        // the platform does not prefer character input. Claiming them in the
        // Terminal context as NoAction suppresses those bindings while still
        // letting the key reach the handler below.
        cx.bind_keys([
            KeyBinding::new("tab", NoAction, Some("Terminal")),
            KeyBinding::new("shift-tab", NoAction, Some("Terminal")),
            KeyBinding::new("ctrl-c", NoAction, Some("Terminal")),
            KeyBinding::new("cmd-c", NoAction, Some("Terminal")),
            KeyBinding::new("ctrl-v", NoAction, Some("Terminal")),
            KeyBinding::new("cmd-v", NoAction, Some("Terminal")),
            KeyBinding::new("ctrl-shift-c", NoAction, Some("Terminal")),
            KeyBinding::new("cmd-shift-c", NoAction, Some("Terminal")),
        ]);
        let focus_handle = cx.focus_handle();
        let find_state = cx.new(|cx| InputState::new(window, cx).placeholder("Find in scrollback"));
        let mut subscriptions = vec![
            cx.subscribe_in(&state, window, |this, _, signal, _, cx| match signal {
                Signal::Connection => this.retry_failed(cx),
                Signal::ClaudeSignIn => this.sign_in_to_claude(cx),
                // Returning to this stage remounts the view without focus.
                Signal::Stage if this.state.read(cx).stage == Stage::Terminal && !this.find_open => {
                    this.pending_focus = true;
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe(&find_state, |this, _, event, cx| match event {
                InputEvent::Change => this.refresh_find(cx),
                InputEvent::PressEnter { shift, .. } => {
                    if *shift {
                        this.find_step(false, cx);
                    } else {
                        this.find_step(true, cx);
                    }
                }
                _ => {}
            }),
        ];
        let on_focus = cx.on_focus(&focus_handle.clone(), window, |this, _, cx| {
            this.focused = true;
            this.cursor_on = true;
            this.send_focus_sequence(true, cx);
            cx.notify();
        });
        let on_blur = cx.on_blur(&focus_handle.clone(), window, |this, _, cx| {
            this.focused = false;
            this.send_focus_sequence(false, cx);
            cx.notify();
        });
        subscriptions.push(on_focus);
        subscriptions.push(on_blur);

        let mut view = Self {
            state,
            focus_handle,
            focused: false,
            find_state,
            find_open: false,
            find_matches: Vec::new(),
            find_current: None,
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            started: false,
            pending_focus: false,
            bounds: None,
            cell_w: 0.0,
            cell_h: 0.0,
            dragging: None,
            reporting_button: None,
            marked: None,
            marked_range: 0..0,
            cursor_on: true,
            scroll_accum: 0.0,
            clipboard_pending: None,
            _tasks: Vec::new(),
            _subscriptions: subscriptions,
        };
        view.start_tickers(cx);
        view
    }

    fn start_tickers(&mut self, cx: &mut Context<Self>) {
        // Cursor blink: only while motion is on and the terminal has focus.
        let blink = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(530)).await;
                let alive = this.update(cx, |view, cx| {
                    let motion = Settings::get(cx).effects.motion;
                    if motion && view.focused {
                        view.cursor_on = !view.cursor_on;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        self._tasks.push(blink);
        // Demo progress animation.
        let demo = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(350)).await;
                let alive = this.update(cx, |view, cx| {
                    let mut produced = false;
                    let ids: Vec<usize> = view.tabs.iter().map(|tab| tab.id).collect();
                    for id in ids {
                        produced |= view.demo_tick(id, cx);
                    }
                    if produced {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        self._tasks.push(demo);
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    fn tab_mut(&mut self, id: usize) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    fn size(&self) -> (usize, usize) {
        if self.cell_w > 0.0
            && self.cell_h > 0.0
            && let Some(bounds) = self.bounds
        {
            let cols = (bounds.size.width / px(self.cell_w)).floor().max(1.0);
            let rows = (bounds.size.height / px(self.cell_h)).floor().max(1.0);
            return (cols as usize, rows as usize);
        }
        (80, 24)
    }

    fn ensure_started(&mut self, cx: &mut Context<Self>) {
        if !self.started {
            self.started = true;
            self.open_tab(false, cx);
        }
    }

    fn sign_in_to_claude(&mut self, cx: &mut Context<Self>) {
        self.started = true;
        match self.tabs.iter().position(|tab| tab.claude_login) {
            Some(at) => {
                self.active = at;
                if matches!(self.tabs[at].phase, Phase::Exited(_) | Phase::Failed) {
                    self.restart_tab(cx);
                }
            }
            None => self.open_tab(true, cx),
        }
        self.state.update(cx, |state, cx| state.show(Stage::Terminal, cx));
    }

    fn open_tab(&mut self, claude_login: bool, cx: &mut Context<Self>) {
        let (cols, rows) = self.size();
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab {
            id,
            title: if claude_login { "Claude sign in".into() } else { format!("Terminal {id}") },
            screen: Screen::new(cols, rows),
            backend: Backend::None,
            phase: Phase::Connecting,
            failure: None,
            resize_gen: 0,
            claude_login,
        });
        self.active = self.tabs.len() - 1;
        self.pending_focus = true;
        self.start_backend(id, false, cx);
    }

    fn retry_failed(&mut self, cx: &mut Context<Self>) {
        let api_ready = self.state.read(cx).api.is_some();
        if !api_ready {
            return;
        }
        let ids: Vec<usize> = self.tabs.iter().filter(|tab| tab.phase == Phase::Failed).map(|tab| tab.id).collect();
        for &id in &ids {
            self.start_backend(id, false, cx);
        }
        if !ids.is_empty() {
            cx.notify();
        }
    }

    fn start_backend(&mut self, id: usize, reconnect: bool, cx: &mut Context<Self>) {
        let (is_demo, api, directory, failure) = {
            let state = self.state.read(cx);
            let failure = match &state.connection {
                Connection::Failed(reason) => format!("The service is not connected. {reason}"),
                Connection::Lost(reason) => format!("The service is not connected. {reason}"),
                _ => "The service is not connected.".to_owned(),
            };
            (state.demo.is_some(), state.api.clone(), state.directory.clone(), failure)
        };
        if is_demo {
            if let Some(tab) = self.tab_mut(id) {
                let demo = Demo::new(directory);
                tab.screen = Screen::new(tab.screen.cols(), tab.screen.rows());
                tab.backend = Backend::Demo(demo);
                tab.phase = Phase::Running;
                tab.failure = None;
            }
            if let Some(tab) = self.tab_mut(id)
                && let Backend::Demo(demo) = &tab.backend
            {
                let bytes = demo.start_output();
                tab.screen.feed(&bytes);
            }
            return;
        }
        let Some(api) = api else {
            if reconnect {
                self.schedule_reconnect(id, cx);
                return;
            }
            if let Some(tab) = self.tab_mut(id) {
                tab.phase = Phase::Failed;
                tab.failure = Some(failure);
            }
            return;
        };
        let (cols, rows) = self.tab_mut(id).map_or((80, 24), |tab| (tab.screen.cols(), tab.screen.rows()));
        let claude_login = self.tab_mut(id).is_some_and(|tab| tab.claude_login);
        if let Some(tab) = self.tab_mut(id) {
            if !reconnect {
                tab.phase = Phase::Connecting;
            }
            tab.failure = None;
            tab.backend = Backend::None;
        }
        let open = cx.spawn(async move |this, cx| {
            let (cols, rows) = (cols.min(u16::MAX as usize) as u16, rows.min(u16::MAX as usize) as u16);
            let result = if claude_login {
                let (command, args) = claude_login_command();
                Pty::open_command(&api, directory, command, args, cols, rows).await
            } else {
                Pty::open(&api, directory, cols, rows).await
            };
            let _ = this.update(cx, |view, cx| view.installed(id, result, cx));
        });
        self._tasks.push(open);
    }

    // A dropped socket keeps retrying in the same tab until the service
    // answers again or the tab goes away. The client has no reattach by id,
    // so a successful retry starts a fresh shell and keeps the scrollback.
    fn schedule_reconnect(&mut self, id: usize, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1200)).await;
            let _ = this.update(cx, |view, cx| {
                if view.tab_mut(id).is_some_and(|tab| tab.phase == Phase::Lost) {
                    view.start_backend(id, true, cx);
                }
            });
        });
        self._tasks.push(task);
    }

    fn installed(&mut self, id: usize, result: Result<Pty, banyan_client::ApiError>, cx: &mut Context<Self>) {
        match result {
            Ok(pty) => {
                // A retry or restart that lost the race lands here after the
                // tab is already running. Dropping it removes its process.
                let install = self.tab_mut(id).is_some_and(|tab| matches!(tab.phase, Phase::Connecting | Phase::Lost));
                if !install {
                    drop(pty);
                    cx.notify();
                    return;
                }
                let output = pty.output.clone();
                if let Some(tab) = self.tab_mut(id) {
                    tab.backend = Backend::Pty(pty);
                    tab.phase = Phase::Running;
                }
                let reader = cx.spawn(async move |this, cx| {
                    while let Ok(first) = output.recv().await {
                        let mut batch: Vec<u8> = Vec::new();
                        match &first {
                            PtyEvent::Data(bytes) => batch.extend_from_slice(bytes),
                            PtyEvent::Exited(_) | PtyEvent::Lost(_) => {
                                let alive = this.update(cx, |view, cx| view.pty_ended(id, first.clone(), cx));
                                if alive.is_err() {
                                    return;
                                }
                                return;
                            }
                        }
                        while let Ok(event) = output.try_recv() {
                            match event {
                                PtyEvent::Data(bytes) => batch.extend_from_slice(&bytes),
                                other => {
                                    let alive = this.update(cx, |view, cx| {
                                        if !batch.is_empty() {
                                            view.feed_tab(id, std::mem::take(&mut batch), cx);
                                        }
                                        view.pty_ended(id, other, cx)
                                    });
                                    if alive.is_err() {
                                        return;
                                    }
                                    return;
                                }
                            }
                        }
                        if !batch.is_empty() && this.update(cx, |view, cx| view.feed_tab(id, batch, cx)).is_err() {
                            return;
                        }
                    }
                });
                self._tasks.push(reader);
            }
            Err(error) => {
                let retry = self.tab_mut(id).is_some_and(|tab| tab.phase == Phase::Lost);
                if retry {
                    self.schedule_reconnect(id, cx);
                } else if let Some(tab) = self.tab_mut(id)
                    && tab.phase == Phase::Connecting
                {
                    tab.phase = Phase::Failed;
                    tab.failure = Some(error.to_string());
                }
            }
        }
        cx.notify();
    }

    fn pty_ended(&mut self, id: usize, event: PtyEvent, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab_mut(id).filter(|tab| tab.claude_login) {
            // A lost login is not started again by itself: that would open another page in the browser.
            let code = if let PtyEvent::Exited(code) = event { code } else { None };
            tab.phase = Phase::Exited(code);
            tab.backend = Backend::None;
            self.claude_login_ended(code == Some(0), cx);
            cx.notify();
            return;
        }
        if let Some(tab) = self.tab_mut(id) {
            match event {
                PtyEvent::Exited(code) => {
                    tab.phase = Phase::Exited(code);
                    tab.backend = Backend::None;
                }
                PtyEvent::Lost(_) => {
                    tab.phase = Phase::Lost;
                    tab.backend = Backend::None;
                }
                PtyEvent::Data(_) => {}
            }
        }
        let lost = self.tab_mut(id).is_some_and(|tab| tab.phase == Phase::Lost);
        if lost {
            self.schedule_reconnect(id, cx);
        }
        cx.notify();
    }

    /// Has the service check the new login, which also brings its models back.
    fn claude_login_ended(&mut self, signed_in: bool, cx: &mut Context<Self>) {
        let state = self.state.clone();
        let api = state.read(cx).api.clone().filter(|_| signed_in);
        let Some(api) = api else {
            state.update(cx, |state, cx| state.notice("The Claude sign in did not finish.", cx));
            return;
        };
        let directory = state.read(cx).directory.clone();
        cx.spawn(async move |_, cx| {
            let result = api.connect_external(&directory, CLAUDE, CLAUDE_METHOD, None, None).await;
            state.update(cx, |state, cx| match result {
                Ok(()) => {
                    state.refresh_models(cx);
                    state.done("Signed in to Claude. You can send your message again.", cx);
                }
                Err(error) => state.notice(format!("Claude is signed in, but could not connect: {error}"), cx),
            });
        })
        .detach();
    }

    fn demo_tick(&mut self, id: usize, cx: &mut Context<Self>) -> bool {
        let bytes = {
            let Some(tab) = self.tab_mut(id) else { return false };
            let Backend::Demo(demo) = &mut tab.backend else { return false };
            demo.tick()
        };
        if bytes.is_empty() {
            return false;
        }
        self.feed_tab(id, bytes, cx);
        true
    }

    /// Feed bytes into a tab's screen and answer anything it asked.
    fn feed_tab(&mut self, id: usize, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let outcome = {
            let Some(tab) = self.tab_mut(id) else { return };
            let outcome = tab.screen.feed(&bytes);
            if let Some(title) = outcome.title.as_ref().filter(|_| !tab.claude_login) {
                tab.title = title.clone();
            }
            outcome
        };
        self.handle_outcome(id, outcome, cx);
        cx.notify();
    }

    fn handle_outcome(&mut self, id: usize, outcome: FeedOutcome, cx: &mut Context<Self>) {
        if let Some(text) = outcome.clipboard {
            self.clipboard_pending = Some(text);
        }
        for reply in outcome.replies {
            let bytes = match reply {
                PendingReply::Bytes(bytes) => bytes,
                PendingReply::Colour(index, format) => {
                    let colors = self.term_colors(cx);
                    let value = if index < 16 {
                        colors.named(index)
                    } else if index == 256 {
                        colors.fg
                    } else if index == 257 {
                        colors.bg
                    } else if index == 258 {
                        colors.cursor
                    } else {
                        colors.indexed(index.min(255) as u8, &alacritty_terminal::term::color::Colors::default())
                    };
                    let (r, g, b) = TermColors::rgb_bytes(value);
                    format(alacritty_terminal::vte::ansi::Rgb { r, g, b }).into_bytes()
                }
                PendingReply::Size(format) => {
                    let (cols, rows) = self.size();
                    format(alacritty_terminal::event::WindowSize {
                        num_lines: rows.min(u16::MAX as usize) as u16,
                        num_cols: cols.min(u16::MAX as usize) as u16,
                        cell_width: self.cell_w.round().max(1.0) as u16,
                        cell_height: self.cell_h.round().max(1.0) as u16,
                    })
                    .into_bytes()
                }
            };
            self.write_reply(id, bytes);
        }
    }

    fn term_colors(&self, cx: &App) -> TermColors {
        let p = Palette::of(cx);
        TermColors::new(&p, Palette::sheer(p.bg, cx))
    }

    fn write_reply(&mut self, id: usize, bytes: Vec<u8>) {
        if let Some(tab) = self.tab_mut(id)
            && let Backend::Pty(pty) = &tab.backend
        {
            pty.write(bytes);
        }
    }

    /// Send input to the active tab. Demo input is answered locally.
    fn send_input(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let Some(id) = self.active_tab().map(|tab| tab.id) else { return };
        self.send_to(id, bytes, cx);
    }

    fn send_to(&mut self, id: usize, bytes: Vec<u8>, cx: &mut Context<Self>) {
        enum Action {
            Write(Vec<u8>),
            Local(Vec<u8>, bool),
            Nothing,
        }
        let action = {
            let Some(tab) = self.tab_mut(id) else { return };
            if matches!(tab.phase, Phase::Exited(_) | Phase::Lost) {
                Action::Nothing
            } else {
                match &mut tab.backend {
                    Backend::Pty(_) => Action::Write(bytes.clone()),
                    Backend::Demo(demo) => {
                        let out = demo.write(&bytes);
                        let ended = demo.exited;
                        Action::Local(out, ended)
                    }
                    Backend::None => Action::Nothing,
                }
            }
        };
        match action {
            Action::Write(bytes) => self.write_reply(id, bytes),
            Action::Local(out, ended) => {
                if !out.is_empty() {
                    self.feed_tab(id, out, cx);
                }
                if ended {
                    if let Some(tab) = self.tab_mut(id) {
                        tab.phase = Phase::Exited(None);
                        tab.backend = Backend::None;
                    }
                    cx.notify();
                }
            }
            Action::Nothing => {}
        }
    }

    fn send_focus_sequence(&mut self, gained: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else { return };
        if !tab.screen.mode().contains(alacritty_terminal::term::TermMode::FOCUS_IN_OUT) {
            return;
        }
        let bytes = if gained { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() };
        self.send_input(bytes, cx);
    }

    fn term_modes(&self) -> KeyModes {
        let Some(tab) = self.active_tab() else { return KeyModes::default() };
        let mode = tab.screen.mode();
        KeyModes {
            app_cursor: mode.contains(alacritty_terminal::term::TermMode::APP_CURSOR),
            app_keypad: mode.contains(alacritty_terminal::term::TermMode::APP_KEYPAD),
        }
    }

    fn snap_to_bottom(&mut self) {
        if let Some(tab) = self.active_tab_mut() {
            tab.screen.scroll_to_bottom();
        }
    }

    fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    fn close_tab(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(pos) = self.tabs.iter().position(|tab| tab.id == id) else { return };
        let tab = self.tabs.remove(pos);
        if let Backend::Pty(pty) = tab.backend {
            drop(pty.close());
        }
        if pos < self.active {
            self.active -= 1;
        }
        if self.active >= self.tabs.len() && !self.tabs.is_empty() {
            self.active = self.tabs.len() - 1;
        }
        self.refresh_find(cx);
        cx.notify();
    }

    fn restart_tab(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab_mut() else { return };
        let (cols, rows) = (tab.screen.cols(), tab.screen.rows());
        tab.screen = Screen::new(cols, rows);
        tab.backend = Backend::None;
        tab.phase = Phase::Connecting;
        let id = tab.id;
        self.start_backend(id, false, cx);
        cx.notify();
    }

    fn note_bounds(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.bounds = Some(bounds);
        let (w, h) = cell_size(window, cx);
        self.cell_w = w;
        self.cell_h = h;
        let (cols, rows) = self.size();
        let ids: Vec<usize> = self.tabs.iter().map(|tab| tab.id).collect();
        for &id in &ids {
            let changed = {
                let Some(tab) = self.tab_mut(id) else { continue };
                if tab.screen.cols() == cols && tab.screen.rows() == rows {
                    false
                } else {
                    tab.screen.resize(cols, rows);
                    true
                }
            };
            if changed {
                self.schedule_resize(id, cols, rows, cx);
            }
        }
        if ids
            .iter()
            .any(|id| self.tab_mut(*id).is_some_and(|tab| tab.screen.cols() != cols || tab.screen.rows() != rows))
        {
            cx.notify();
        }
    }

    fn schedule_resize(&mut self, id: usize, cols: usize, rows: usize, cx: &mut Context<Self>) {
        let generation = {
            let Some(tab) = self.tab_mut(id) else { return };
            tab.resize_gen += 1;
            tab.resize_gen
        };
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(90)).await;
            let _ = this.update(cx, |view, cx| {
                let Some(tab) = view.tab_mut(id) else { return };
                if tab.resize_gen != generation {
                    return;
                }
                if let Backend::Pty(pty) = &tab.backend {
                    pty.resize(cols.min(u16::MAX as usize) as u16, rows.min(u16::MAX as usize) as u16);
                }
                let _ = cx;
            });
        });
        self._tasks.push(task);
    }
}

/// An npm install of Claude Code is a script on Windows, which only the command prompt can start.
fn claude_login_command() -> (String, Vec<String>) {
    let words = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
    if cfg!(windows) {
        return ("cmd.exe".into(), words(&["/d", "/c", "claude", "auth", "login"]));
    }
    ("claude".into(), words(&["auth", "login"]))
}

fn cell_size(window: &mut Window, cx: &App) -> (f32, f32) {
    let theme = Theme::global(cx);
    let font_size = theme.mono_font_size;
    let font = Font {
        family: theme.mono_font_family.clone(),
        features: FontFeatures::default(),
        fallbacks: None,
        weight: FontWeight::NORMAL,
        style: FontStyle::Normal,
    };
    let shaped = window.text_system().shape_line(
        "M".into(),
        font_size,
        &[TextRun {
            len: 1,
            font,
            color: Palette::of(cx).text,
            background_color: None,
            underline: None,
            strikethrough: None,
        }],
        None,
    );
    let width: f32 = shaped.width().into();
    let height: f32 = font_size.into();
    (width.max(1.0), height * 1.36)
}

fn mods_of(modifiers: Modifiers) -> Mods {
    Mods { shift: modifiers.shift, alt: modifiers.alt, ctrl: modifiers.control, meta: modifiers.platform }
}

impl Terminal {
    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_open = true;
        let handle = self.find_state.read(cx).focus_handle(cx).clone();
        window.focus(&handle, cx);
        self.refresh_find(cx);
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_open = false;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn refresh_find(&mut self, cx: &mut Context<Self>) {
        let query = self.find_state.read(cx).value().to_string();
        let Some(tab) = self.active_tab() else {
            self.find_matches = Vec::new();
            self.find_current = None;
            return;
        };
        self.find_matches = tab.screen.find_all(&query);
        self.find_current = if self.find_matches.is_empty() { None } else { Some(0) };
        if let (Some(found), Some(tab)) = (self.find_matches.first().copied(), self.active_tab_mut()) {
            tab.screen.reveal(&found);
        }
        cx.notify();
    }

    fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.find_matches.is_empty() {
            return;
        }
        let len = self.find_matches.len();
        let current = self.find_current.unwrap_or(0);
        let next = if forward { (current + 1) % len } else { (current + len - 1) % len };
        self.find_current = Some(next);
        if let (Some(found), Some(tab)) = (self.find_matches[next].into(), self.active_tab_mut()) {
            tab.screen.reveal(&found);
        }
        cx.notify();
    }

    fn find_label(&self, query_empty: bool) -> String {
        if query_empty {
            String::new()
        } else if self.find_matches.is_empty() {
            "No matches".to_owned()
        } else {
            format!("{} of {}", self.find_current.map_or(0, |i| i + 1), self.find_matches.len())
        }
    }

    fn copy_selection(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let text = self.active_tab().and_then(|tab| tab.screen.selection_text());
        if let Some(text) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste_from_clipboard(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        if let Some(text) = text {
            self.paste_text(&text, cx);
        }
    }

    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let bracketed = self
            .active_tab()
            .is_some_and(|tab| tab.screen.mode().contains(alacritty_terminal::term::TermMode::BRACKETED_PASTE));
        let bytes = keys::paste_bytes(text, bracketed);
        self.snap_to_bottom();
        self.send_input(bytes, cx);
        cx.notify();
    }

    /// The screen cell under a window position.
    fn cell_at(&self, position: Point<Pixels>) -> Option<(usize, usize)> {
        let bounds = self.bounds?;
        if self.cell_w <= 0.0 || self.cell_h <= 0.0 {
            return None;
        }
        let dx: f32 = (position.x - bounds.origin.x).into();
        let dy: f32 = (position.y - bounds.origin.y).into();
        let (cols, rows) = self.size();
        let col = (dx / self.cell_w).floor().clamp(0.0, (cols - 1) as f32) as usize;
        let row = (dy / self.cell_h).floor().clamp(0.0, (rows - 1) as f32) as usize;
        Some((col, row))
    }

    fn mouse_reporting(&self) -> Option<(bool, bool, bool)> {
        let tab = self.active_tab()?;
        let mode = tab.screen.mode();
        if mode.contains(alacritty_terminal::term::TermMode::MOUSE_REPORT_CLICK)
            || mode.contains(alacritty_terminal::term::TermMode::MOUSE_DRAG)
            || mode.contains(alacritty_terminal::term::TermMode::MOUSE_MOTION)
        {
            let sgr = mode.contains(alacritty_terminal::term::TermMode::SGR_MOUSE);
            let utf8 = mode.contains(alacritty_terminal::term::TermMode::UTF8_MOUSE);
            let drag = mode.contains(alacritty_terminal::term::TermMode::MOUSE_DRAG)
                || mode.contains(alacritty_terminal::term::TermMode::MOUSE_MOTION);
            Some((sgr, utf8, drag))
        } else {
            None
        }
    }

    fn report_mouse(&mut self, code: u8, col: usize, row: usize, pressed: bool, cx: &mut Context<Self>) {
        if let Some((sgr, utf8, _)) = self.mouse_reporting() {
            let bytes = keys::mouse_escape(code, col, row, pressed, sgr, utf8);
            self.send_input(bytes, cx);
        }
    }

    fn link_at(&self, col: usize, row: usize) -> Option<String> {
        let tab = self.active_tab()?;
        let text = tab.screen.line_text(row);
        let chars: Vec<char> = text.chars().collect();
        if col >= chars.len() {
            return None;
        }
        let is_url = |ch: char| !ch.is_whitespace() && ch != '"' && ch != '\'' && ch != '<' && ch != '>';
        let mut start = col;
        while start > 0 && is_url(chars[start - 1]) {
            start -= 1;
        }
        let mut end = col;
        while end < chars.len() && is_url(chars[end]) {
            end += 1;
        }
        let word: String = chars[start..end].iter().collect();
        let word = word.trim_end_matches([')', ']', ',', '.', ';', ':']);
        if let Some(rest) = word.strip_prefix("http://").or_else(|| word.strip_prefix("https://")) {
            if !rest.is_empty() {
                return Some(word.to_owned());
            }
            return None;
        }
        if let Some(host) = word.strip_prefix("www.")
            && host.contains('.')
        {
            return Some(format!("https://{word}"));
        }
        None
    }
}

impl Terminal {
    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let key = keystroke.key.as_str();
        let mods = mods_of(keystroke.modifiers);
        let lower = key.to_ascii_lowercase();

        let chord = mods.ctrl || mods.meta;
        if chord && mods.shift && lower == "f" {
            if self.find_open {
                self.close_find(window, cx);
            } else {
                self.open_find(window, cx);
            }
            cx.stop_propagation();
            return;
        }
        if chord && mods.shift && lower == "c" {
            self.copy_selection(window, cx);
            cx.stop_propagation();
            return;
        }
        if chord && lower == "v" {
            self.paste_from_clipboard(window, cx);
            cx.stop_propagation();
            return;
        }
        if chord && lower == "c" {
            let has_selection = self.active_tab().is_some_and(|tab| tab.screen.selection_text().is_some());
            if has_selection {
                self.copy_selection(window, cx);
                cx.stop_propagation();
                return;
            }
        }

        if keys::is_plain_char(key, keystroke.key_char.as_deref(), mods) {
            return;
        }
        let Some(bytes) = keys::escape_for(key, keystroke.key_char.as_deref(), mods, self.term_modes()) else {
            return;
        };
        // A plain character reaching here (no input method) still goes out
        // once; the input method path above returns early for those.
        if keys::is_plain_char(key, keystroke.key_char.as_deref(), Mods::default()) && !mods.any() {
            return;
        }
        self.snap_to_bottom();
        self.send_input(bytes, cx);
        cx.stop_propagation();
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        let Some((col, row)) = self.cell_at(event.position) else { return };
        let mods = mods_of(event.modifiers);
        let base = match event.button {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            _ => return,
        };

        if event.button == MouseButton::Left
            && mods.ctrl
            && let Some(url) = self.link_at(col, row)
        {
            cx.open_url(&url);
            cx.stop_propagation();
            return;
        }

        if event.button == MouseButton::Left && self.mouse_reporting().is_some() {
            let code = base + keys::mouse_modifiers(mods);
            self.reporting_button = Some(code);
            self.report_mouse(code, col, row, true, cx);
            cx.stop_propagation();
            return;
        }

        if event.button != MouseButton::Left {
            return;
        }
        let point = {
            let Some(tab) = self.active_tab_mut() else { return };
            tab.screen.point_at(col, row)
        };
        self.dragging = Some(point);
        let Some(tab) = self.active_tab_mut() else { return };
        match event.click_count {
            1 => tab.screen.select_range(point, point),
            2 => tab.screen.select_word(point, false),
            _ => tab.screen.select_word(point, true),
        }
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some((col, row)) = self.cell_at(event.position) else { return };
        if let Some(code) = self.reporting_button {
            let drag = self.mouse_reporting().is_some_and(|(_, _, drag)| drag);
            if drag {
                let mods = mods_of(event.modifiers);
                let motion_code = code % 32 + 32 + keys::mouse_modifiers(mods);
                self.report_mouse(motion_code, col, row, true, cx);
            }
            return;
        }
        let Some(anchor) = self.dragging else { return };
        if !event.dragging() {
            self.dragging = None;
            return;
        }
        if let Some(tab) = self.active_tab_mut() {
            let point = tab.screen.point_at(col, row);
            tab.screen.select_range(anchor, point);
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if let Some(code) = self.reporting_button.take() {
            if let Some((col, row)) = self.cell_at(event.position) {
                self.report_mouse(code, col, row, false, cx);
            }
            return;
        }
        self.dragging = None;
        let _ = event;
    }

    fn on_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = match event.delta {
            ScrollDelta::Lines(delta) => delta.y,
            ScrollDelta::Pixels(delta) => {
                let h = if self.cell_h > 0.0 { self.cell_h } else { 18.0 };
                let dy: f32 = delta.y.into();
                dy / h
            }
        };
        if delta == 0.0 {
            return;
        }
        let mode = self.active_tab().map(|tab| tab.screen.mode());
        let Some(mode) = mode else { return };
        let alt = mode.contains(alacritty_terminal::term::TermMode::ALT_SCREEN);
        self.scroll_accum += delta;
        let steps = self.scroll_accum.trunc() as i32;
        if steps == 0 {
            return;
        }
        self.scroll_accum -= steps as f32;

        if alt {
            // Programs in the alternate screen read arrows for the wheel. At
            // a shell prompt the alternate scroll mode alone must not turn
            // the wheel into history recall.
            let name = if steps > 0 { "down" } else { "up" };
            for _ in 0..steps.abs() {
                if let Some(bytes) = keys::escape_for(name, None, Mods::default(), self.term_modes()) {
                    self.send_input(bytes, cx);
                }
            }
            return;
        }
        if self.mouse_reporting().is_some() {
            let code = if steps > 0 { 65 } else { 64 } + keys::mouse_modifiers(mods_of(event.modifiers));
            let Some((col, row)) = self.cell_at(event.position) else { return };
            for _ in 0..steps.abs() {
                self.report_mouse(code, col, row, true, cx);
            }
            return;
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.screen.scroll_by(steps);
        }
        cx.notify();
    }
}

impl EntityInputHandler for Terminal {
    fn text_for_range(
        &mut self,
        range_utf16: std::ops::Range<usize>,
        _adjusted: &mut Option<std::ops::Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let marked = self.marked.as_ref()?;
        if range_utf16.start <= marked.len() && range_utf16.end <= marked.len() { Some(marked.clone()) } else { None }
    }

    fn selected_text_range(
        &mut self,
        _ignore: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.marked_range.clone(), reversed: false })
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        self.marked.as_ref().map(|text| 0..text.len())
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<std::ops::Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        self.marked_range = 0..0;
        if !text.is_empty() {
            self.snap_to_bottom();
            self.send_input(text.as_bytes().to_vec(), cx);
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range_utf16: Option<std::ops::Range<usize>>,
        new_text: &str,
        new_selected_range: Option<std::ops::Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = Some(new_text.to_owned());
        self.marked_range = new_selected_range.unwrap_or(0..new_text.len());
        cx.notify();
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.marked.take() {
            self.marked_range = 0..0;
            if !text.is_empty() {
                self.snap_to_bottom();
                self.send_input(text.into_bytes(), cx);
            }
        }
    }

    fn paste(&mut self, item: ClipboardItem, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.paste_text(&text, cx);
        }
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let marked = self.marked.as_ref()?;
        let (col, _row) = self.cell_at(point)?;
        let cursor_col = self.active_tab().and_then(|tab| tab.screen.cursor_screen()).map(|(col, _)| col).unwrap_or(0);
        Some(col.saturating_sub(cursor_col).min(marked.len()))
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: std::ops::Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let bounds = self.bounds?;
        let (col, row) = self.active_tab().and_then(|tab| tab.screen.cursor_screen()).unwrap_or((0, 0));
        let width = self.cell_w.max(1.0);
        let height = self.cell_h.max(1.0);
        let origin = point(bounds.origin.x + px(width * col as f32), bounds.origin.y + px(height * row as f32));
        Some(Bounds { origin, size: size(px(width), px(height)) })
    }
}

struct PaintRow {
    line: ShapedLine,
    origin: Point<Pixels>,
}

struct CursorPaint {
    rect: Bounds<Pixels>,
    kind: CursorKind,
    color: Hsla,
    glyph: Option<ShapedLine>,
}

struct PaintData {
    bg: Hsla,
    rects: Vec<(Bounds<Pixels>, Hsla)>,
    rows: Vec<PaintRow>,
    cursor: Option<CursorPaint>,
    marked: Option<(ShapedLine, Point<Pixels>)>,
    focused: bool,
    handle: FocusHandle,
    entity: Entity<Terminal>,
    cell_h: Pixels,
}

fn font_for(family: &SharedString, bold: bool, italic: bool) -> Font {
    Font {
        family: family.clone(),
        features: FontFeatures::default(),
        fallbacks: None,
        weight: if bold { FontWeight::BOLD } else { FontWeight::NORMAL },
        style: if italic { FontStyle::Italic } else { FontStyle::Normal },
    }
}

impl Render for Terminal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_started(cx);
        if let Some(text) = self.clipboard_pending.take() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        if self.pending_focus {
            let handle = self.focus_handle.clone();
            window.defer(cx, move |window, cx| window.focus(&handle, cx));
            self.pending_focus = false;
        }
        let p = Palette::of(cx);
        let entity = cx.entity();
        let query_empty = self.find_state.read(cx).value().is_empty();
        let find_label = self.find_label(query_empty);
        let active_phase = self.active_tab().map(|tab| tab.phase);
        let failure = self.active_tab().and_then(|tab| tab.failure.clone());
        let tab_titles: Vec<(usize, String)> = self.tabs.iter().map(|tab| (tab.id, tab.title.clone())).collect();
        let active_id = self.active_tab().map(|tab| tab.id);

        let mut bar = h_flex()
            .h(px(38.))
            .items_center()
            .gap_1()
            .px_2()
            .bg(Palette::sheer(p.raised, cx))
            .border_b_1()
            .border_color(p.line);
        for (id, title) in &tab_titles {
            let id = *id;
            let active = Some(id) == active_id;
            bar = bar.child(
                div()
                    .id(("term-tab", id))
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl_3()
                    .pr_1()
                    .rounded(p.corners.normal)
                    .bg(if active { Palette::sheer(p.bg, cx) } else { Palette::sheer(p.raised, cx) })
                    .text_sm()
                    .text_color(if active { p.text } else { p.muted })
                    .hover(|tab| tab.text_color(p.text))
                    .child(div().max_w(px(180.)).truncate().child(title.clone()))
                    .child(
                        Button::new(("term-close", id))
                            .ghost()
                            .small()
                            .label("\u{d7}")
                            .tooltip("Close terminal")
                            .on_click(cx.listener(move |this, _, _, cx| this.close_tab(id, cx))),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(pos) = this.tabs.iter().position(|tab| tab.id == id) {
                            this.active = pos;
                        }
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    })),
            );
        }
        bar = bar
            .child(Button::new("term-new").ghost().small().label("+").tooltip("New terminal").on_click(cx.listener(
                |this, _, _, cx| {
                    this.open_tab(false, cx);
                    cx.notify();
                },
            )))
            .child(div().flex_1());

        let surface_bg = Palette::sheer(p.bg, cx);
        let mut surface = div().relative().flex_1().min_h_0();
        if self.tabs.is_empty() {
            surface = surface.child(div().size_full().flex().items_center().justify_center().child(
                Button::new("term-new-empty").label("New terminal").on_click(cx.listener(|this, _, _, cx| {
                    this.open_tab(false, cx);
                    cx.notify();
                })),
            ));
        } else if active_phase == Some(Phase::Failed) {
            let message = failure.unwrap_or_else(|| "The service is not connected.".to_owned());
            surface = surface.child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .px_4()
                    .child(div().text_color(p.muted).child(message))
                    .child(Button::new("term-retry").label("Retry").on_click(cx.listener(|this, _, _, cx| {
                        if let Some(tab) = this.active_tab() {
                            let id = tab.id;
                            this.start_backend(id, false, cx);
                        }
                        cx.notify();
                    }))),
            );
        } else {
            let view_entity = entity.clone();
            let canvas_el = canvas(
                move |bounds, window, cx| paint_prepaint(bounds, window, cx, view_entity.clone()),
                move |bounds, data: PaintData, window, cx| {
                    paint(bounds, data, window, cx);
                },
            )
            .size_full();
            let surface_div = div()
                .id("term-surface")
                .track_focus(&self.focus_handle)
                .key_context("Terminal")
                .size_full()
                .pl_2()
                .pt_1()
                .bg(surface_bg)
                .on_key_down(cx.listener(|this, event, window, cx| this.on_key_down(event, window, cx)))
                .on_any_mouse_down(cx.listener(|this, event, window, cx| this.on_mouse_down(event, window, cx)))
                .on_scroll(cx.listener(|this, event, _, cx| this.on_scroll(event, cx)))
                .child(canvas_el);
            surface = surface.child(surface_div);
            if active_phase == Some(Phase::Connecting) {
                surface = surface.child(
                    div()
                        .absolute()
                        .top(px(8.))
                        .left(px(12.))
                        .text_sm()
                        .text_color(p.faint)
                        .child("Starting terminal..."),
                );
            }
            if matches!(active_phase, Some(Phase::Exited(_)) | Some(Phase::Lost)) {
                let text = match active_phase {
                    Some(Phase::Exited(Some(code))) => format!("This terminal exited with code {code}."),
                    Some(Phase::Lost) => "The connection to this terminal was lost. Reconnecting...".to_owned(),
                    _ => "This terminal has exited.".to_owned(),
                };
                surface = surface.child(
                    h_flex()
                        .absolute()
                        .left(px(0.))
                        .right(px(0.))
                        .bottom_0()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .bg(Palette::sheer(p.raised, cx))
                        .border_t_1()
                        .border_color(p.line)
                        .child(div().text_sm().text_color(p.muted).child(text))
                        .child(Button::new("term-run-again").small().label("Run again").on_click(cx.listener(
                            |this, _, window, cx| {
                                this.restart_tab(cx);
                                window.focus(&this.focus_handle, cx);
                            },
                        ))),
                );
            }
        }

        if self.find_open && !self.tabs.is_empty() && active_phase != Some(Phase::Failed) {
            surface = surface.child(
                h_flex()
                    .absolute()
                    .top(px(8.))
                    .right(px(8.))
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(p.corners.large)
                    .bg(Palette::sheer(p.raised, cx))
                    .border_1()
                    .border_color(p.line_strong)
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        let key = event.keystroke.key.as_str();
                        let mods = mods_of(event.keystroke.modifiers);
                        if key.eq_ignore_ascii_case("escape")
                            || (mods.ctrl && mods.shift && key.eq_ignore_ascii_case("f"))
                        {
                            this.close_find(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(div().w(px(200.)).child(Input::new(&self.find_state)))
                    .child(div().text_sm().text_color(p.muted).child(find_label))
                    .child(
                        Button::new("term-find-prev")
                            .ghost()
                            .small()
                            .label("Previous")
                            .tooltip("Previous match")
                            .on_click(cx.listener(|this, _, _, cx| this.find_step(false, cx))),
                    )
                    .child(
                        Button::new("term-find-next")
                            .ghost()
                            .small()
                            .label("Next")
                            .tooltip("Next match")
                            .on_click(cx.listener(|this, _, _, cx| this.find_step(true, cx))),
                    )
                    .child(
                        Button::new("term-find-close")
                            .ghost()
                            .small()
                            .label("\u{d7}")
                            .tooltip("Close find")
                            .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))),
                    ),
            );
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(Palette::sheer(p.raised, cx))
            .on_mouse_move(cx.listener(|this, event, _, cx| this.on_mouse_move(event, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, event, _, cx| this.on_mouse_up(event, cx)))
            .on_mouse_up(MouseButton::Middle, cx.listener(|this, event, _, cx| this.on_mouse_up(event, cx)))
            .on_mouse_up(MouseButton::Right, cx.listener(|this, event, _, cx| this.on_mouse_up(event, cx)))
            .child(bar)
            .child(surface)
    }
}

fn paint_prepaint(bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App, entity: Entity<Terminal>) -> PaintData {
    let p = Palette::of(cx);
    let colors = TermColors::new(&p, Palette::sheer(p.bg, cx));
    let theme = Theme::global(cx);
    let family = theme.mono_font_family.clone();
    let font_size = theme.mono_font_size;
    let text_system = window.text_system().clone();

    let (frame, focused, blink_visible, marked, needs_bounds) = {
        let view = entity.read(cx);
        let frame = view.active_tab().map(|tab| tab.screen.frame(&colors));
        let motion = Settings::get(cx).effects.motion;
        let focused = view.focus_handle.is_focused(window);
        let blink_visible = if motion { view.cursor_on } else { true };
        let needs_bounds = view.bounds != Some(bounds);
        (frame, focused, blink_visible, view.marked.clone(), needs_bounds)
    };
    if needs_bounds {
        let target = entity.clone();
        window.defer(cx, move |window, cx| {
            target.update(cx, |view, cx| view.note_bounds(bounds, window, cx));
        });
    }

    let (cell_w, cell_h) = {
        let view = entity.read(cx);
        if view.cell_w > 0.0 && view.cell_h > 0.0 {
            (px(view.cell_w), px(view.cell_h))
        } else {
            let (w, h) = cell_size(window, cx);
            (px(w), px(h))
        }
    };

    let mut data = PaintData {
        bg: colors.bg,
        rects: Vec::new(),
        rows: Vec::new(),
        cursor: None,
        marked: None,
        focused,
        handle: entity.read(cx).focus_handle.clone(),
        entity: entity.clone(),
        cell_h,
    };

    let Some(frame) = frame else { return data };
    for (row_index, runs) in frame.rows.iter().enumerate() {
        let y = bounds.origin.y + cell_h * row_index as f32;
        let mut text = String::new();
        let mut text_runs: Vec<TextRun> = Vec::new();
        for run in runs {
            if let Some(bg) = run.bg {
                let rect = Bounds {
                    origin: point(bounds.origin.x + cell_w * run.col as f32, y),
                    size: size(cell_w * run.cells as f32, cell_h),
                };
                data.rects.push((rect, bg));
            }
            text_runs.push(TextRun {
                len: run.text.len(),
                font: font_for(&family, run.bold, run.italic),
                color: run.fg,
                background_color: None,
                underline: run.underline.then_some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(run.fg),
                    wavy: false,
                }),
                strikethrough: run.strike.then_some(StrikethroughStyle { thickness: px(1.), color: Some(run.fg) }),
            });
            text.push_str(&run.text);
        }
        if text.is_empty() {
            continue;
        }
        let line = text_system.shape_line(text.into(), font_size, &text_runs, None);
        data.rows.push(PaintRow { line, origin: point(bounds.origin.x, y) });
    }

    if blink_visible && let Some(cursor) = &frame.cursor {
        let rect = Bounds {
            origin: point(bounds.origin.x + cell_w * cursor.col as f32, bounds.origin.y + cell_h * cursor.row as f32),
            size: size(cell_w * cursor.cells.max(1) as f32, cell_h),
        };
        let glyph = if cursor.kind == CursorKind::Block && focused {
            let shaped = text_system.shape_line(
                cursor.ch.clone().into(),
                font_size,
                &[TextRun {
                    len: cursor.ch.len(),
                    font: font_for(&family, false, false),
                    color: cursor.bg,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }],
                None,
            );
            Some(shaped)
        } else {
            None
        };
        let color = if cursor.kind == CursorKind::Hidden { colors.cursor } else { cursor.fg };
        data.cursor = Some(CursorPaint { rect, kind: cursor.kind, color, glyph });
        if let Some(mark) = &marked
            && !mark.is_empty()
        {
            let shaped = text_system.shape_line(
                mark.clone().into(),
                font_size,
                &[TextRun {
                    len: mark.len(),
                    font: font_for(&family, false, false),
                    color: colors.fg,
                    background_color: None,
                    underline: Some(UnderlineStyle { thickness: px(1.), color: Some(colors.fg), wavy: false }),
                    strikethrough: None,
                }],
                None,
            );
            data.marked = Some((shaped, rect.origin));
        }
    }
    data
}

fn paint(bounds: Bounds<Pixels>, data: PaintData, window: &mut Window, cx: &mut App) {
    window.paint_quad(fill(bounds, data.bg));
    for (rect, color) in &data.rects {
        window.paint_quad(fill(*rect, *color));
    }
    for row in &data.rows {
        let _ = row.line.paint(row.origin, data.cell_h, TextAlign::Left, None, window, cx);
    }
    if let Some(cursor) = &data.cursor {
        let rect = cursor.rect;
        let hollow = cursor.kind == CursorKind::Hollow || cursor.kind == CursorKind::Block && !data.focused;
        match cursor.kind {
            CursorKind::Block if data.focused => {
                window.paint_quad(fill(rect, cursor.color));
                if let Some(glyph) = &cursor.glyph {
                    let _ = glyph.paint(rect.origin, data.cell_h, TextAlign::Left, None, window, cx);
                }
            }
            CursorKind::Beam => {
                let beam = Bounds { origin: rect.origin, size: size(px(2.), rect.size.height) };
                window.paint_quad(fill(beam, cursor.color));
            }
            CursorKind::Underline => {
                let under = Bounds {
                    origin: point(rect.origin.x, rect.origin.y + rect.size.height - px(2.)),
                    size: size(rect.size.width, px(2.)),
                };
                window.paint_quad(fill(under, cursor.color));
            }
            _ => {
                if hollow {
                    let t = px(1.);
                    window
                        .paint_quad(fill(Bounds { origin: rect.origin, size: size(rect.size.width, t) }, cursor.color));
                    window.paint_quad(fill(
                        Bounds {
                            origin: point(rect.origin.x, rect.origin.y + rect.size.height - t),
                            size: size(rect.size.width, t),
                        },
                        cursor.color,
                    ));
                    window.paint_quad(fill(
                        Bounds { origin: rect.origin, size: size(t, rect.size.height) },
                        cursor.color,
                    ));
                    window.paint_quad(fill(
                        Bounds {
                            origin: point(rect.origin.x + rect.size.width - t, rect.origin.y),
                            size: size(t, rect.size.height),
                        },
                        cursor.color,
                    ));
                }
            }
        }
    }
    if let Some((line, origin)) = &data.marked {
        let _ = line.paint(*origin, data.cell_h, TextAlign::Left, None, window, cx);
    }
    if data.focused {
        window.handle_input(&data.handle.clone(), ElementInputHandler::new(bounds, data.entity.clone()), cx);
    }
}
