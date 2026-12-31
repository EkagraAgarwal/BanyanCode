//! BanyanCode as a native desktop app: a client of the background service.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// The toolkit under its usual name, by way of `marks`, which can note the controls the views put on screen.
extern crate gpui_kit as library;
extern crate self as gpui_kit;

mod alerts;
mod held;
mod marks;
mod own;
mod pace;
mod paint;
mod settings;
mod shell;
mod state;
mod strip;
mod theme;
mod views;
mod words;

#[allow(unused_imports)]
pub(crate) use library::*;
#[allow(unused_imports)]
pub(crate) use marks::{ParentElement, component, prelude, uniform_list};

use gpui_kit::component::TitleBar;
use gpui_kit::{Bounds, WindowBounds, WindowOptions, px, size};

use crate::settings::Settings;
use crate::shell::Shell;
use crate::state::{AppState, Source};

/// The path the way the server writes it: absolute, with no slash at the end.
fn folder(argument: &str) -> String {
    let path = std::path::absolute(argument).unwrap_or_else(|_| argument.into());
    path.components().collect::<std::path::PathBuf>().display().to_string()
}

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()))
        .with_writer(std::io::stderr)
        .init();
    let arguments = views::find::links::take(std::env::args().skip(1).collect());
    let demo = arguments.iter().find_map(|argument| match argument.strip_prefix("--demo")? {
        "" => Some(None),
        size => Some(banyan_client::stress::Size::named(size.strip_prefix('=')?)),
    });
    let directory = arguments.iter().find(|argument| !argument.starts_with("--")).map(|argument| folder(argument));

    let app = gpui_kit::application().with_assets(gpui_kit::assets::AllAssets);
    app.on_open_urls(views::find::links::receive);
    app.run(move |cx| {
        gpui_kit::init(cx);
        // Windows shows no notification from an app without an identity.
        cx.set_app_identity("BanyanCode.Native", "BanyanCode Native");
        Settings::load(cx);
        shell::bind_keys(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1440.), px(900.)), cx))),
            window_min_size: Some(size(px(860.), px(520.))),
            app_id: Some("banyancode-desktop".into()),
            ..TitleBar::window_options()
        };
        let source = demo.map_or(Source::Service { directory }, Source::Demo);
        gpui_kit::open_window(options, cx, |window, cx| {
            window.set_window_title("BanyanCode");
            theme::install(window, cx);
            window.observe_window_appearance(theme::install).detach();
            let state = cx.new(|cx| AppState::new(source, cx));
            cx.new(|cx| Shell::new(state, window, cx))
        })
        .detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| {
            // The mini window alone does not keep the app running.
            if own::main_window(cx).is_none() {
                cx.quit();
            }
        })
        .detach();
    });
}
