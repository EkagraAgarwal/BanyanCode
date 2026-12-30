//! Keeps the app up to date: installs new versions while it runs, then asks for a restart, and says when the app
//! and the background service are different versions.

use std::time::{Duration, Instant};

use banyan_client::update::{self, Report, Status};
use banyan_client::{Id, discovery};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Sizable, WindowExt, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, SharedString, Subscription, Window, div, px};

use crate::settings::Settings;
use crate::state::{AppState, Connection, Signal};
use crate::theme::Palette;

const APP: &str = env!("CARGO_PKG_VERSION");
/// How often the version on disk is read, so an update made by npm shows soon.
const LOOK: Duration = Duration::from_secs(15);
const CHECK: Duration = Duration::from_secs(60 * 60);
/// A version that is out before its setup program, or a check that failed, is tried again sooner.
const RETRY: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug, Default, PartialEq)]
enum Step {
    #[default]
    Idle,
    Installing,
    Available(String),
    /// Out, but not uploaded for this app yet.
    Waiting(String),
    /// On disk. A restart opens it.
    Ready(String),
    Failed(String),
}

pub struct Updates {
    state: Entity<AppState>,
    step: Step,
    /// The newest version, once a check has said so.
    newest: Option<String>,
    service: Option<String>,
    /// The version of the service the user closed the notice for.
    dismissed: Option<String>,
    service_restarted: bool,
    next_check: Instant,
    /// The session to open again after a restart.
    reopen: Option<Id>,
    _subscription: Subscription,
}

/// The one keeper of the window, for the settings page.
pub struct UpdatesGlobal(pub Entity<Updates>);

impl gpui_kit::Global for UpdatesGlobal {}

impl Updates {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&state, |this, state, signal, cx| match signal {
            Signal::Connection => this.ask_service(cx),
            Signal::Store(_) => {
                if let Some(id) = this.reopen.take_if(|id| state.read(cx).store.session(id).is_some()) {
                    state.update(cx, |state, cx| state.open(id, cx));
                }
            }
            _ => {}
        });
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(checks) = this.update(cx, |this, cx| this.look(cx)) else { return };
                if let Some(check_only) = checks {
                    let report = update::run(check_only).await;
                    if this.update(cx, |this, cx| this.learn(report, cx)).is_err() {
                        return;
                    }
                }
                cx.background_executor().timer(LOOK).await;
            }
        })
        .detach();
        Self {
            state,
            step: Step::Idle,
            newest: None,
            service: None,
            dismissed: None,
            service_restarted: false,
            next_check: Instant::now(),
            reopen: std::env::args().find_map(|argument| argument.strip_prefix("--session=").map(Id::from)),
            _subscription: subscription,
        }
    }

    /// Reads the version on disk. Answers whether to run a check now, and whether it may only look.
    fn look(&mut self, cx: &mut Context<Self>) -> Option<bool> {
        let installed = update::installed()?;
        if installed != APP {
            self.go(Step::Ready(installed), cx);
        }
        if matches!(self.step, Step::Ready(_)) || Instant::now() < self.next_check {
            return None;
        }
        let automatic = Settings::get(cx).auto_update;
        if automatic && self.newest.as_deref().is_some_and(|newest| newest != APP) {
            self.go(Step::Installing, cx);
        }
        Some(!automatic)
    }

    fn learn(&mut self, report: anyhow::Result<Report>, cx: &mut Context<Self>) {
        let (step, again) = match report {
            Ok(report) => {
                self.newest = Some(report.target.clone());
                match report.status {
                    Status::Updated => (Step::Ready(report.target), CHECK),
                    Status::Available => (Step::Available(report.target), CHECK),
                    Status::Waiting => (Step::Waiting(report.target), RETRY),
                    Status::Current | Status::None => (Step::Idle, CHECK),
                }
            }
            Err(error) => (Step::Failed(error.to_string()), RETRY),
        };
        self.next_check = Instant::now() + again;
        self.go(step, cx);
    }

    fn go(&mut self, step: Step, cx: &mut Context<Self>) {
        if self.step != step {
            self.step = step;
            cx.notify();
        }
    }

    /// The user asked: install now, whatever the setting says.
    fn install(&mut self, cx: &mut Context<Self>) {
        if self.step == Step::Installing {
            return;
        }
        self.next_check = Instant::now() + CHECK;
        self.go(Step::Installing, cx);
        cx.spawn(async move |this, cx| {
            let report = update::run(false).await;
            this.update(cx, |this, cx| this.learn(report, cx)).ok();
        })
        .detach();
    }

    fn ask_service(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if state.connection != Connection::Live {
            return;
        }
        let Some(request) = state.api.as_ref().map(|api| api.info()) else { return };
        cx.spawn(async move |this, cx| {
            let Ok(info) = request.await else { return };
            this.update(cx, |this, cx| {
                this.service = Some(info.version).filter(|version| !version.is_empty());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Opens the new version where this one was, and closes this one.
    fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let session = state.active.as_ref().map(|id| format!("--session={id}"));
        let started = std::env::current_exe().and_then(|program| {
            std::process::Command::new(program)
                .args(session)
                .args((!state.directory.is_empty()).then_some(&state.directory))
                .spawn()
        });
        match started {
            Ok(_) => cx.quit(),
            Err(error) => {
                let text = format!("The new version did not open: {error}. Close the app and open it again.");
                window.push_notification(gpui_kit::component::notification::Notification::warning(text), cx);
            }
        }
    }

    /// One line for the About page.
    pub fn summary(&self) -> SharedString {
        match &self.step {
            Step::Idle if self.newest.as_deref() == Some(APP) => "This is the newest version.".into(),
            Step::Idle if update::installed().is_none() => {
                "This copy came with the command line. Update it with banyancode upgrade.".into()
            }
            Step::Idle => "Looking for a newer version.".into(),
            Step::Installing => "Installing a new version. You can keep working.".into(),
            Step::Available(version) => format!("Version {version} is available.").into(),
            Step::Waiting(version) => format!("Version {version} is on its way and installs by itself.").into(),
            Step::Ready(version) => format!("Version {version} is installed. Restart the app to use it.").into(),
            Step::Failed(reason) => format!("The last update did not work: {reason}").into(),
        }
    }

    /// The button that belongs to where the update is, for the title bar and the About page.
    pub fn button(&self, id: &'static str, cx: &mut Context<Self>) -> Option<Button> {
        let button = Button::new(id).small();
        match &self.step {
            Step::Ready(version) => Some(
                button
                    .primary()
                    .label("Restart to update")
                    .tooltip(format!(
                        "Version {version} is installed. Agents keep working. Text you have not sent is not kept."
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.restart(window, cx))),
            ),
            Step::Available(version) => Some(
                button
                    .label("Update")
                    .tooltip(format!("Install version {version} while you keep working"))
                    .on_click(cx.listener(|this, _, _, cx| this.install(cx))),
            ),
            _ => None,
        }
    }

    pub fn try_again(&self) -> bool {
        matches!(self.step, Step::Failed(_))
    }

    pub fn retry(&mut self, cx: &mut Context<Self>) {
        self.install(cx);
    }

    /// Says when the app and the service are different versions, and what to do about it.
    pub fn mismatch(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let service = self.service.as_ref().filter(|service| self.dismissed.as_ref() != Some(service))?;
        if discovery::uses_named_server() || self.state.read(cx).connection != Connection::Live {
            return None;
        }
        let (text, restart) = advice(APP, service, self.newest.as_deref(), &self.step, self.service_restarted)?;
        Some(
            h_flex()
                .id("version-notice")
                .flex_none()
                .min_h(px(36.))
                .px_4()
                .py_1()
                .gap_3()
                .border_b_1()
                .border_color(p.line)
                .bg(p.lifted)
                .text_sm()
                .child(div().size(px(7.)).flex_none().rounded_full().bg(p.amber))
                .child(div().flex_1().min_w_0().child(text))
                .when(restart, |bar| {
                    bar.child(
                        Button::new("restart-old-service")
                            .small()
                            .label("Restart service")
                            .tooltip("Agents that are working pause and go on afterwards")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.service_restarted = true;
                                this.state.update(cx, |state, cx| state.restart_service(cx));
                            })),
                    )
                })
                .child(Button::new("dismiss-version-notice").ghost().small().label("Dismiss").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.dismissed = this.service.clone();
                        cx.notify();
                    },
                )))
                .into_any_element(),
        )
    }
}

/// What to say about an app and a service of different versions, and whether restarting the service can help.
fn advice(
    app: &str,
    service: &str,
    newest: Option<&str>,
    step: &Step,
    restarted: bool,
) -> Option<(SharedString, bool)> {
    // Builds from source have versions of their own.
    let local = |version: &str| version == "local" || version.ends_with("-dev");
    if app == service || local(app) || local(service) || matches!(step, Step::Installing | Step::Ready(_)) {
        return None;
    }
    if newest == Some(app) || (newest.is_none() && update::installed().is_none()) {
        let rest = if restarted {
            "Run banyancode upgrade in a terminal to update the service."
        } else {
            "Restart the service to update it."
        };
        return Some((
            format!("The background service is version {service} and this app is {app}. {rest}").into(),
            !restarted,
        ));
    }
    let rest = match step {
        Step::Waiting(_) => "The update for this app is on its way and installs by itself.",
        Step::Available(_) => "Choose Update at the top to get the new version.",
        Step::Failed(_) => "The last update did not work. Settings, About says why.",
        // The first check has not answered yet.
        _ => return None,
    };
    Some((format!("This app is version {app}, older than the background service ({service}). {rest}").into(), false))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "26.12.9-dev.aaaaaaa";
    const NEW: &str = "26.12.9-dev.bbbbbbb";

    fn said(app: &str, service: &str, newest: Option<&str>, step: Step, restarted: bool) -> Option<(String, bool)> {
        advice(app, service, newest, &step, restarted).map(|(text, restart)| (text.to_string(), restart))
    }

    #[test]
    fn the_same_version_and_source_builds_say_nothing() {
        assert_eq!(said(NEW, NEW, Some(NEW), Step::Idle, false), None);
        assert_eq!(said("0.1.0-dev", NEW, None, Step::Idle, false), None);
        assert_eq!(said(NEW, "local", Some(NEW), Step::Idle, false), None);
    }

    #[test]
    fn an_old_app_is_told_where_its_update_is() {
        let (text, restart) = said(OLD, NEW, Some(NEW), Step::Waiting(NEW.into()), false).unwrap();
        assert!(text.contains("installs by itself") && !restart);
        assert_eq!(said(OLD, NEW, Some(NEW), Step::Ready(NEW.into()), false), None);
    }

    #[test]
    fn an_old_service_is_restarted_first_and_upgraded_after() {
        assert!(said(NEW, OLD, Some(NEW), Step::Idle, false).unwrap().1);
        let (text, restart) = said(NEW, OLD, Some(NEW), Step::Idle, true).unwrap();
        assert!(text.contains("banyancode upgrade") && !restart);
    }
}
