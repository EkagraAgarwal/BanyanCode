//! Watch: pulse warns when an agent looks stuck; fuel forecasts whether the usage lasts until it resets.

pub mod fuel;
pub mod pulse;

use gpui_kit::{App, AppContext, Entity, Global, Window};

use super::{Command, Feature};
use crate::state::AppState;

pub const PULSE: Feature = Feature {
    key: "pulse",
    name: "Pulse",
    line: "Warns when an agent looks stuck, and suggests what to say to it. Nothing is sent unless you press Send.",
    commands: &[Command { id: "pulse.open", label: "Open pulse", run: open_pulse }],
    start: Some(start_pulse),
    titlebar: Some(pulse::title),
    ..Feature::EMPTY
};

pub const FUEL: Feature = Feature {
    key: "fuel",
    name: "Fuel",
    line: "Forecasts whether your usage will last until it resets, and which agent spends the most.",
    commands: &[Command { id: "fuel.open", label: "Open fuel", run: open_fuel }],
    start: Some(start_fuel),
    titlebar: Some(fuel::title),
    ..Feature::EMPTY
};

#[derive(Clone, Default)]
struct Panels {
    pulse: Option<pulse::View>,
    fuel: Option<fuel::View>,
}

impl Global for Panels {}

fn start_pulse(state: &Entity<AppState>, _: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| pulse::Pulse::new(state.clone(), cx));
    cx.default_global::<Panels>().pulse = Some(view);
}

fn start_fuel(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| fuel::Fuel::new(state.clone(), window, cx));
    cx.default_global::<Panels>().fuel = Some(view);
}

fn open_pulse(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if let Some(view) = cx.try_global::<Panels>().and_then(|panels| panels.pulse.clone()) {
        view.update(cx, |pulse, cx| pulse.open_panel(window, cx));
    }
}

pub fn panels_pulse(cx: &App) -> Option<pulse::View> {
    cx.try_global::<Panels>().and_then(|panels| panels.pulse.clone())
}

pub fn panels_fuel(cx: &App) -> Option<fuel::View> {
    cx.try_global::<Panels>().and_then(|panels| panels.fuel.clone())
}

fn open_fuel(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if let Some(view) = cx.try_global::<Panels>().and_then(|panels| panels.fuel.clone()) {
        view.update(cx, |fuel, cx| fuel.open_panel(window, cx));
    }
}
