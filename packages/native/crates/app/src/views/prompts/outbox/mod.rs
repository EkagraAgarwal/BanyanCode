//! Up next: prompts that wait here until the user sends them, and those that already wait on the server.

mod draw;

use std::collections::HashSet;
use std::time::Duration;

use banyan_client::api::{Delivery, Prompt};
use banyan_client::prompts as files;
use banyan_client::prompts::outbox::{self as logic, Item, Outbox};
use banyan_client::{Api, Change, Id, InboxItem, RunState};
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, SharedString, Subscription, Task, Window};

use super::{Desk, DeskEvent};
use crate::state::{AppState, Signal};

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "outbox",
    name: "Up next",
    about: "Lines up prompts for when the agent is done. You send each one, or queue them all on the server.",
    group: super::Group::Send,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

/// Changes pause this long before the list is written to disk.
const SAVE_AFTER: Duration = Duration::from_millis(300);

#[derive(Clone, PartialEq)]
enum Loaded {
    Reading,
    Yes,
    /// The file is there but could not be read, so it must not be written over.
    Failed(SharedString),
}

/// The prompt that left the list last, to put back.
struct Gone {
    at: usize,
    item: Item,
    what: &'static str,
}

struct Editing {
    id: u64,
    input: Entity<TextareaState>,
    _changes: Subscription,
}

struct View {
    desk: Entity<Desk>,
    state: Entity<AppState>,
    /// Which list this is: a session's, or the next new session's in this folder.
    key: String,
    list: Outbox,
    loaded: Loaded,
    editing: Option<Editing>,
    gone: Option<Gone>,
    /// What the last press did, and whether it went wrong.
    note: Option<(SharedString, bool)>,
    /// The agent of the shown session was working when last looked at.
    live: bool,
    /// The agent stopped while prompts waited here, and how.
    done: Option<RunState>,
    /// Prompts being handed to the server: how many of how many.
    sending: Option<(usize, usize)>,
    /// What the server says waits there. The store only knows what was queued while this app ran.
    waiting: Option<(Id, Vec<InboxItem>)>,
    asking: Option<Task<()>>,
    /// The sessions known when a prompt was sent without one. The new one takes the list over.
    starting: Option<HashSet<Id>>,
    saving: Option<Task<()>>,
    unsaved: bool,
    _subscriptions: Vec<Subscription>,
}

fn key_of(state: &AppState) -> String {
    state.shown().map_or_else(|| format!("new in {}", state.directory), ToString::to_string)
}

impl View {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let subscriptions = vec![
            cx.subscribe_in(&desk, window, |this, _, event, _, cx| match event {
                DeskEvent::Session => this.follow(cx),
                DeskEvent::Draft => cx.notify(),
                DeskEvent::Handed(_) => {}
            }),
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Store(Change::Session(id)) if Some(id) == this.state.read(cx).shown() => this.watch(cx),
                Signal::Store(Change::Sessions) => this.watch(cx),
                Signal::Store(Change::Inbox(id)) if Some(id) == this.state.read(cx).shown() => {
                    this.ask(cx);
                    cx.notify();
                }
                Signal::Connection => {
                    this.ask(cx);
                    cx.notify();
                }
                _ => {}
            }),
            cx.on_app_quit(|this, cx| {
                this.flush(cx);
                async {}
            }),
        ];
        let mut view = Self {
            desk,
            state,
            key: String::new(),
            list: Outbox::default(),
            loaded: Loaded::Reading,
            editing: None,
            gone: None,
            note: None,
            live: false,
            done: None,
            sending: None,
            waiting: None,
            asking: None,
            starting: None,
            saving: None,
            unsaved: false,
            _subscriptions: subscriptions,
        };
        view.follow(cx);
        view
    }

    fn run(&self, cx: &App) -> RunState {
        let state = self.state.read(cx);
        state.shown().and_then(|id| state.store.session(id)).map(|session| session.run).unwrap_or_default()
    }

    fn path(&self, key: &str, cx: &App) -> std::path::PathBuf {
        logic::path(&self.desk.read(cx).folders(cx), key)
    }

    /// Changes to the list of whatever session is open now.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let key = key_of(state);
        if key == self.key {
            return;
        }
        let begun = state.shown().zip(self.starting.as_ref()).is_some_and(|(id, known)| !known.contains(id));
        self.starting = None;
        // The rest of a list whose first prompt started this session belongs to it.
        let carried = if begun {
            self.unsaved = true;
            std::mem::take(&mut self.list)
        } else {
            Outbox::default()
        };
        self.flush(cx);
        self.key = key.clone();
        self.list = Outbox::default();
        self.loaded = Loaded::Reading;
        self.editing = None;
        self.gone = None;
        self.note = None;
        self.done = None;
        self.waiting = None;
        self.live = self.run(cx).is_live();
        self.ask(cx);
        let path = self.path(&key, cx);
        let read = cx.background_executor().spawn(async move { files::load(&path) });
        cx.spawn(async move |this, cx| {
            let text = read.await;
            this.update(cx, |this, cx| {
                if this.key != key {
                    return;
                }
                match text {
                    Ok(text) => {
                        this.list = Outbox::parse(&text.unwrap_or_default());
                        this.loaded = Loaded::Yes;
                    }
                    Err(error) => this.loaded = Loaded::Failed(error.to_string().into()),
                }
                if !carried.items().is_empty() {
                    this.list.adopt(carried);
                    this.save(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Notices the moment the agent stops.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let run = self.run(cx);
        let live = run.is_live();
        if live == self.live {
            return;
        }
        self.live = live;
        self.done = (!live).then_some(run);
        cx.notify();
    }

    /// Asks the server what waits there.
    fn ask(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (Some(api), Some(id)) = (&state.api, state.shown().cloned()) else { return };
        let request = api.inbox(&id);
        self.asking = Some(cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |this, cx| {
                this.waiting = answer.ok().map(|items| (id, items));
                cx.notify();
            })
            .ok();
        }));
    }

    fn waits<'a>(&'a self, state: &'a AppState) -> Vec<&'a InboxItem> {
        let Some(id) = state.shown() else { return Vec::new() };
        let known = match &self.waiting {
            Some((of, items)) if of == id => items.as_slice(),
            _ => state.store.inbox.get(id).map(Vec::as_slice).unwrap_or_default(),
        };
        known.iter().filter(|item| item.kind == "user").collect()
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.unsaved = true;
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let Ok(written) = this.update(cx, |this, cx| {
                let (path, text) = (this.path(&this.key, cx), this.list.file());
                cx.background_executor().spawn(async move { files::keep(&path, &text) })
            }) else {
                return;
            };
            let result = written.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.unsaved = false,
                    Err(error) => this.note = Some((format!("The list was not saved: {error}").into(), true)),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Writes a waiting change at once: another list is about to take this one's place.
    fn flush(&mut self, cx: &App) {
        self.saving = None;
        if std::mem::take(&mut self.unsaved)
            && let Err(error) = files::keep(&self.path(&self.key, cx), &self.list.file())
        {
            tracing::warn!(%error, "the list of prompts was not saved");
        }
    }

    /// Changes a list that may no longer be the one on screen: its answer came late.
    fn change(&mut self, key: &str, cx: &mut Context<Self>, change: impl FnOnce(&mut Outbox) + Send + 'static) {
        if self.key == key && self.loaded == Loaded::Yes {
            change(&mut self.list);
            return self.save(cx);
        }
        let path = self.path(key, cx);
        cx.background_executor()
            .spawn(async move {
                let result = files::load(&path).and_then(|text| {
                    let mut list = Outbox::parse(&text.unwrap_or_default());
                    change(&mut list);
                    files::keep(&path, &list.file())
                });
                if let Err(error) = result {
                    tracing::warn!(%error, "the list of prompts was not saved");
                }
            })
            .detach();
    }

    fn say(&mut self, text: impl Into<SharedString>, failed: bool) {
        self.note = Some((text.into(), failed));
    }

    fn add_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.desk.read(cx).text(cx);
        if self.list.push(&text).is_none() {
            return;
        }
        self.gone = None;
        self.note = None;
        self.desk.update(cx, |desk, cx| {
            desk.set_text("", window, cx);
            desk.say("It waits in the list now. Nothing was sent.", cx);
        });
        self.save(cx);
    }

    fn remove(&mut self, id: u64, cx: &mut Context<Self>) {
        self.close_editor();
        if let Some((at, item)) = self.list.remove(id) {
            self.gone = Some(Gone { at, item, what: "Removed" });
            self.note = None;
            self.save(cx);
        }
    }

    fn put_back(&mut self, cx: &mut Context<Self>) {
        if let Some(gone) = self.gone.take() {
            self.list.put(gone.at, &gone.item.text, gone.item.held);
            self.note = None;
            self.save(cx);
        }
    }

    fn edit(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.close_editor();
        let Some(item) = self.list.get(id) else { return };
        let text = item.text.clone();
        let input = cx.new(|cx| TextareaState::new(window, cx).placeholder("An empty prompt is taken off the list."));
        input.update(cx, |input, cx| {
            input.insert(text, window, cx);
            input.focus(window, cx);
        });
        let changes = cx.subscribe(&input, move |this, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.list.edit(id, &input.read(cx).value());
                this.save(cx);
            }
        });
        self.editing = Some(Editing { id, input, _changes: changes });
        cx.notify();
    }

    fn close_editor(&mut self) {
        let Some(editing) = self.editing.take() else { return };
        if self.list.get(editing.id).is_some_and(|item| item.text.trim().is_empty()) {
            self.list.remove(editing.id);
        }
    }

    /// Sends the first waiting prompt, as if it were typed in the chat.
    fn send_first(&mut self, cx: &mut Context<Self>) {
        self.close_editor();
        let Some(item) = self.list.ready().next().cloned() else { return };
        self.done = None;
        self.note = None;
        let state = self.state.read(cx);
        let session = state.shown().cloned();
        if state.demo.is_some() && session.is_none() {
            self.say("The demo cannot start a session. Open one from the list on the left first.", true);
            return cx.notify();
        }
        let command = logic::command(&item.text, &state.store.commands);
        let prompt = Prompt { text: item.text.clone(), ..Default::default() };
        // The server's answer says whether a plain prompt arrived, so it leaves the list only then.
        if let (Some(api), Some(id), None) = (state.api.clone(), &session, command) {
            let id = id.clone();
            self.state.update(cx, |state, cx| state.seek(None, cx));
            return self.hand(api, id, vec![prompt.text], None, cx);
        }
        if state.api.is_none() && state.demo.is_none() {
            self.say("The service is not connected, so nothing was sent. It is still here.", true);
            return cx.notify();
        }
        self.starting = session.is_none().then(|| state.store.sessions.keys().cloned().collect());
        self.state.update(cx, |state, cx| state.send(prompt, cx));
        if let Some((at, item)) = self.list.sent(&item.text) {
            self.gone = Some(Gone { at, item, what: "Sent" });
        }
        self.save(cx);
    }

    fn queue_all(&mut self, cx: &mut Context<Self>) {
        self.close_editor();
        let state = self.state.read(cx);
        let (Some(api), Some(id)) = (state.api.clone(), state.shown().cloned()) else { return };
        let batch = self.list.batch(&state.store.commands);
        self.done = None;
        self.hand(api, id, batch.texts, Some(Delivery::Queue), cx);
    }

    /// Hands prompts over one after another. The first that fails ends it, and the rest stay here.
    fn hand(&mut self, api: Api, id: Id, texts: Vec<String>, delivery: Option<Delivery>, cx: &mut Context<Self>) {
        if self.sending.is_some() || texts.is_empty() {
            return;
        }
        let (key, total) = (self.key.clone(), texts.len());
        self.sending = Some((0, total));
        self.note = None;
        self.gone = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            for (ix, text) in texts.into_iter().enumerate() {
                let answer = api.prompt(&id, Prompt { text: text.clone(), delivery, ..Default::default() }).await;
                let failed = answer.err();
                let stop = failed.is_some();
                let alive = this.update(cx, |this, cx| {
                    if let Some(error) = failed {
                        this.sending = None;
                        this.say(refusal(ix, total, &error.to_string()), true);
                        return cx.notify();
                    }
                    this.sending = Some((ix + 1, total));
                    this.change(&key, cx, move |list| {
                        list.sent(&text);
                    });
                });
                if stop || alive.is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                this.sending = None;
                let text = match (delivery, total) {
                    (None, _) => "Sent. The answer comes in the chat.".to_owned(),
                    (Some(_), 1) => "Queued on the server.".to_owned(),
                    _ => format!("All {total} are queued on the server."),
                };
                this.say(text, false);
                this.ask(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Runs one change to a prompt that waits on the server, then looks at the server's list again.
    fn on_server(
        &mut self,
        what: &'static str,
        cx: &mut Context<Self>,
        request: impl Future<Output = Result<(), banyan_client::ApiError>> + 'static,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        self.note = None;
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |this, cx| {
                match answer {
                    Ok(()) => then(this, cx),
                    Err(error) => this.say(
                        format!("Could not {what}: {error}. The agent may have it already: look in the chat."),
                        true,
                    ),
                }
                this.ask(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// What to say when the server did not take a prompt.
fn refusal(taken: usize, total: usize, error: &str) -> String {
    let error = error.trim_end_matches('.');
    if total == 1 {
        return format!("It was not sent: {error}. It is still here.");
    }
    format!("Queued {taken} of {total}, then it stopped: {error}. The rest are still here.")
}
