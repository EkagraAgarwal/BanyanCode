//! The open session as a poster or a sharing card, saved as one SVG file.

use std::rc::Rc;

use banyan_client::lab::story::{self, Stand, Story};
use banyan_scene::lab::poster::{Caption, Copy, Format, Poster};
use banyan_scene::lab::sheet::Sheet;
use banyan_scene::math::v2;
use banyan_scene::tree::Role;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Subscription, Window, div, px};

use super::sheets::{
    LEAVES, Options, Press, Studio, actions, bars, choice, figures, file_name, follow, heading, hint, ink, names,
    plant, preview, redo, rgb, settings, side, story, tint,
};
use super::{Kit, LabView, parts};
use crate::settings::Settings;
use crate::theme::Palette;

pub const VIEW: LabView = LabView {
    id: "poster",
    name: "Poster",
    about: "The open session as a picture to print or share: its tree, who did what, and the real numbers. Saved as one SVG file.",
    icon: "icons/image-down.svg",
    open: |kit, window, cx| cx.new(|cx| PosterView::new(kit, window, cx)).into(),
};

struct PosterView {
    kit: Kit,
    options: Options,
    format: Format,
    press: Press,
    made: Option<Made>,
    _subscriptions: Vec<Subscription>,
}

struct Made {
    sheet: Rc<Sheet>,
    svg: String,
    name: String,
}

impl PosterView {
    fn new(kit: Kit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe(&kit.state, |view, _, signal, cx| {
                if view.press.hear(signal) {
                    cx.notify();
                }
            }),
            cx.observe_global_in::<Settings>(window, |view, _, cx| redo(view, cx)),
        ];
        Self {
            kit,
            options: Options::new(cx),
            format: Format::default(),
            press: Press::new(),
            made: None,
            _subscriptions: subscriptions,
        }
    }
}

/// What the poster says about a session, without what the user leaves out.
fn copy(story: &Story, options: &Options, p: Palette) -> Copy {
    let captions = names(story, options).into_iter().zip(&story.hands).map(|(name, hand)| {
        let role = if hand.agent.is_empty() { "agent" } else { hand.agent.as_str() };
        let state = match hand.stand {
            Stand::Working => ", still working",
            Stand::Failed => ", failed",
            Stand::Idle | Stand::Done => "",
        };
        let steps = if hand.steps == 1 { "step" } else { "steps" };
        Caption { name, note: format!("{role}, {} {steps}{state}", story::grouped(hand.steps as u64)) }
    });
    let mut notes =
        vec!["The trunk is the lead agent, every limb another agent, every coloured cube on them one step.".to_owned()];
    let failed = story.steps.iter().filter(|step| step.failed).count();
    if failed > 0 {
        notes.push(format!("{failed} of the steps failed and are red on the tree."));
    }
    if story.steps.len() > LEAVES {
        notes.push(format!("The tree shows the newest {} steps.", story::grouped(LEAVES as u64)));
    }
    if story.partial {
        notes.push(
            "Older messages were not loaded when this was made, so the steps, files and lines are too low.".into(),
        );
    }
    let models = if story.models.is_empty() { String::new() } else { format!("Models: {}", story.models.join(", ")) };
    Copy {
        title: story.title.clone().filter(|_| options.title),
        project: if options.project { story.project.clone() } else { String::new() },
        date: story::date(story.start),
        figures: figures(story, options),
        bars: bars(story, p),
        captions: captions.collect(),
        models,
        notes,
    }
}

fn make(story: &Story, options: &Options, format: Format, p: Palette) -> Sheet {
    let tree = plant(story);
    let color = tint(p);
    let poster = Poster {
        copy: &copy(story, options, p),
        ink: ink(p),
        wood: rgb(p.role(Role::Wood)),
        tree: &tree,
        // Late enough for the last limb to be fully grown.
        time: ((story.end - story.start) / 1000.0) as f32 + 60.0,
        turn: options.turn,
        color: &color,
    };
    poster.sheet(format)
}

impl Studio for PosterView {
    type Made = (Sheet, String, String);

    fn press(&mut self) -> &mut Press {
        &mut self.press
    }

    fn options(&mut self) -> &mut Options {
        &mut self.options
    }

    fn job(&self, cx: &App) -> Option<Box<dyn FnOnce() -> Self::Made + Send>> {
        let story = story(self.kit.state.read(cx))?;
        let (format, p, mut options) = (self.format, self.options.palette(cx), self.options);
        if !Settings::get(cx).effects.three_d {
            options.turn = v2(0.0, 0.0);
        }
        Some(Box::new(move || {
            let sheet = make(&story, &options, format, p);
            let what = if format == Format::Card { "card" } else { "poster" };
            let name = file_name(story.title.as_deref().filter(|_| options.title), what);
            let svg = sheet.svg();
            (sheet, svg, name)
        }))
    }

    fn made(&mut self, made: Option<Self::Made>, _: &mut Context<Self>) {
        self.made = made.map(|(sheet, svg, name)| Made { sheet: Rc::new(sheet), svg, name });
    }

    fn file(&self) -> Option<(String, String)> {
        self.made.as_ref().map(|made| (made.name.clone(), made.svg.clone()))
    }
}

impl Render for PosterView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        follow(self, cx);
        let p = Palette::of(cx);
        if self.kit.state.read(cx).active.is_none() {
            return parts::message(p, "Open a session to turn it into a poster.").into_any_element();
        }
        let stage = match &self.made {
            Some(made) => preview(made.sheet.clone(), 0, p, cx).into_any_element(),
            None => div().flex_1().child(parts::message(p, "Drawing the poster.")).into_any_element(),
        };
        let bytes = self.made.as_ref().map_or(0, |made| made.svg.len());
        let sized = |id, label, format: Format, cx: &mut Context<Self>| {
            choice(id, label, self.format == format).on_click(cx.listener(move |view, _, _, cx| {
                view.format = format;
                redo(view, cx);
            }))
        };
        let sizes = h_flex().gap_1().child(sized("poster-portrait", "A3 upright", Format::Portrait, cx)).child(sized(
            "poster-card",
            "Link card",
            Format::Card,
            cx,
        ));
        let about = match self.format {
            Format::Portrait => "297 by 420 mm, ready to print.",
            Format::Card => "1200 by 630, the size link previews use.",
        };
        let options = settings(self.options, p, cx);
        let actions = actions(self.made.is_some(), bytes, p, self, cx);
        let panel = v_flex()
            .p_4()
            .gap_3()
            .text_sm()
            .child(
                v_flex()
                    .gap_2()
                    .child(heading(p, "Size"))
                    .child(sizes)
                    .child(div().text_xs().text_color(p.muted).child(about)),
            )
            .child(options)
            .child(div().h(px(1.)).bg(p.line))
            .child(actions)
            .children(hint(p, cx));
        h_flex().size_full().items_stretch().child(stage).child(side(p, panel)).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::super::sheets::tests::{options, session};
    use super::*;
    use crate::theme::SCHEMES;

    #[test]
    fn what_the_user_leaves_out_is_nowhere_in_the_file() {
        let story = session();
        let p = SCHEMES[0].palette(true);
        for format in [Format::Portrait, Format::Card] {
            let full = make(&story, &options(true), format, p).svg();
            let bare = make(&story, &options(false), format, p).svg();
            assert!(full.contains("Add passkey sign-in") && full.contains("harbor") && full.contains('$'));
            for gone in ["passkey", "harbor", "$", "Review"] {
                assert!(!bare.contains(gone), "{gone}");
            }
            for (value, _) in story.figures(true) {
                assert!(full.contains(&format!(">{value}<")), "{value}");
            }
        }
    }

    /// Writes the demo session's files where `BANYAN_SHOTS` points, to be looked at in a browser.
    #[test]
    fn samples() {
        let Some(folder) = std::env::var_os("BANYAN_SHOTS").map(std::path::PathBuf::from) else { return };
        let story = session();
        for (name, format, dark) in [
            ("poster-dark", Format::Portrait, true),
            ("poster-light", Format::Portrait, false),
            ("card", Format::Card, true),
        ] {
            let sheet = make(&story, &options(true), format, SCHEMES[0].palette(dark));
            std::fs::write(folder.join(name).with_extension("svg"), sheet.svg()).unwrap();
        }
    }
}
