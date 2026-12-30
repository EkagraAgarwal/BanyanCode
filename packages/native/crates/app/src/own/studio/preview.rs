//! A still of the app in the colours being edited. The app itself keeps its own.

use std::rc::Rc;

use banyan_scene::Camera;
use banyan_scene::math::{V2, v2, v3};
use banyan_scene::tree::{Facet, Growth, LeafInput, LimbInput, Role as Mark, Tree, Voxels};
use gpui_kit::component::{StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Bounds, Div, Hsla, Pixels, Role, SharedString, Stateful, Window, canvas, div, px};

use crate::own::studio::colour::{self, Vision};
use crate::own::studio::draft::{Side, label};
use crate::paint::Shapes;
use crate::settings::TreeColours;
use crate::theme::{Palette, ROLES, SceneColours};

/// The app's own tree of cubes at one moment, cut to its edges. Painting only scales it.
pub struct Still {
    facets: Vec<Facet>,
    size: V2,
}

/// Heavy enough to belong on a background thread.
pub fn still() -> Still {
    let limb =
        |id: &str, parent| LimbInput { id: id.to_owned(), parent, born: -1000.0, ended: None, state: Growth::Resting };
    let limbs = [limb("lead", None), limb("tests", Some(0)), limb("docs", Some(0)), limb("look", Some(0))];
    let roles = [Mark::Read, Mark::Edit, Mark::Search, Mark::Shell, Mark::Web, Mark::Verify, Mark::Edit, Mark::Agent];
    let leaves: Vec<LeafInput> = (0..56)
        .map(|ix| LeafInput {
            key: format!("leaf-{ix}"),
            limb: ix % limbs.len(),
            role: if ix % 19 == 7 { Mark::Attention } else { roles[(ix * 5 + ix / 4) % roles.len()] },
            born: -900.0,
            failed: ix % 23 == 11,
            live: false,
        })
        .collect();
    let mut tree = Tree::new(-1000.0);
    tree.sync(&limbs, &leaves);
    let mut voxels = Voxels::default();
    voxels.sync(&tree, banyan_scene::tree::Shape::Banyan);
    let (_, low, high) = voxels.extent();
    let mut camera = Camera::new(v3(0.0, (low + high) * 0.5, 0.0), 80.0);
    camera.viewport = v2(400.0, 400.0);
    let mut facets = voxels.facets(&tree, banyan_scene::tree::Shape::Banyan, 0.0, &camera, false, 1.0).facets.to_vec();
    let corners = facets.iter().flat_map(|facet| facet.corners);
    let (least, most) = corners.fold((v2(f32::MAX, f32::MAX), v2(f32::MIN, f32::MIN)), |(least, most), at| {
        (v2(least.x.min(at.x), least.y.min(at.y)), v2(most.x.max(at.x), most.y.max(at.y)))
    });
    if least.x > most.x {
        return Still { facets: Vec::new(), size: v2(1.0, 1.0) };
    }
    for facet in &mut facets {
        facet.corners = facet.corners.map(|corner| corner - least);
    }
    Still { facets, size: most - least }
}

fn seen(side: &Side, vision: Vision) -> Palette {
    let mut palette = side.palette();
    if vision == Vision::Normal {
        return palette;
    }
    for (role, _) in ROLES {
        if let Some(color) = palette.get(role) {
            palette.set(role, colour::hsla(vision.see(colour::hex(color))));
        }
    }
    palette
}

type Find = Rc<dyn Fn(&'static str, &mut Window, &mut App)>;

struct Mini {
    c: Palette,
    find: Find,
    found: Option<&'static str>,
    count: usize,
    mono: SharedString,
    radius: Pixels,
}

impl Mini {
    /// A part that shows one colour. Clicking it says which one.
    fn part(&mut self, role: &'static str, part: Div) -> Stateful<Div> {
        self.count += 1;
        let find = self.find.clone();
        let mark = self.c.text;
        part.id(("mini", self.count))
            .role(Role::Button)
            .aria_label(SharedString::from(format!("Find {}", label(role))))
            .tab_index(0)
            .focus_visible(|part| part.opacity(0.75))
            .cursor_pointer()
            .rounded(self.radius * 0.5)
            .when(self.found == Some(role), |part| {
                // Lies over the part, so marking it moves nothing.
                let edge = px(-2.);
                part.relative().child(
                    div()
                        .absolute()
                        .top(edge)
                        .bottom(edge)
                        .left(edge)
                        .right(edge)
                        .rounded(self.radius * 0.5)
                        .border_1()
                        .border_color(mark),
                )
            })
            .hover(|part| part.opacity(0.75))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                find(role, window, cx);
            })
    }

    fn words(&mut self, role: &'static str, text: &'static str) -> Stateful<Div> {
        let color = self.color(role);
        self.part(role, div().min_w_0().text_color(color).child(text))
    }

    fn color(&self, role: &str) -> Hsla {
        self.c.get(role).unwrap_or(self.c.text)
    }

    fn dot(&mut self, role: &'static str) -> Stateful<Div> {
        let color = self.color(role);
        self.part(role, div().size(px(7.)).flex_none().rounded_full().bg(color)).rounded_full()
    }

    fn tool(&mut self, role: &'static str, verb: &'static str, what: &'static str) -> Div {
        h_flex()
            .gap_1p5()
            .child(self.dot(role))
            .child(self.words("text", verb).flex_none())
            .child(self.words("muted", what).truncate())
    }

    fn session(&mut self, role: &'static str, title: &'static str, note: &'static str, chosen: bool) -> AnyElement {
        let c = self.c;
        let row = v_flex()
            .px_2()
            .py_1()
            .child(h_flex().gap_1p5().child(self.dot(role)).child(self.words("text", title).truncate()))
            .child(h_flex().pl(px(13.)).child(self.words("faint", note)));
        if !chosen {
            return row.into_any_element();
        }
        self.part("lifted", row.bg(c.lifted)).rounded(self.radius).into_any_element()
    }

    fn diff(&mut self) -> Div {
        let c = self.c;
        let line = |mini: &mut Self, sign: &'static str, tone: &'static str, back: Option<&'static str>, code| {
            let color = mini.color(tone);
            let row = h_flex()
                .w_full()
                .px_2()
                .gap_2()
                .child(div().w(px(8.)).flex_none().text_color(color).child(sign))
                .child(div().min_w_0().truncate().text_color(c.text).child(code));
            let Some(back) = back else { return row.into_any_element() };
            let row = row.bg(mini.color(back));
            mini.part(back, row).rounded_none().into_any_element()
        };
        let rows = [
            line(self, " ", "faint", None, "fn retry(limit: u32) {"),
            line(self, "-", "coral", Some("removed"), "    sleep(1000);"),
            line(self, "+", "leaf", Some("added"), "    sleep(backoff(tries));"),
            line(self, "+", "leaf", Some("added"), "    tries += 1;"),
            line(self, " ", "faint", None, "}"),
        ];
        v_flex()
            .flex_none()
            .rounded(self.radius)
            .border_1()
            .border_color(c.line_strong)
            .bg(c.raised)
            .overflow_hidden()
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .border_b_1()
                    .border_color(c.line)
                    .child(self.words("text", "retry.rs").flex_1())
                    .child(self.words("leaf", "+2"))
                    .child(self.words("coral", "-1")),
            )
            .child(v_flex().py_1().text_size(px(10.5)).font_family(self.mono.clone()).children(rows))
    }

    fn chip(&mut self, role: &'static str, text: &'static str) -> Stateful<Div> {
        let c = self.c;
        let chip = h_flex()
            .flex_none()
            .gap_1()
            .px_2()
            .py(px(2.))
            .border_1()
            .border_color(c.line_strong)
            .bg(c.raised)
            .child(div().size(px(6.)).rounded_full().bg(self.color(role)))
            .child(div().text_color(c.text).child(text));
        self.part(role, chip).rounded(self.radius)
    }

    fn title_bar(&mut self) -> Div {
        let c = self.c;
        h_flex()
            .h(px(32.))
            .flex_none()
            .rounded_t(INNER)
            .px_3()
            .gap_2()
            .bg(c.raised)
            .border_b_1()
            .border_color(c.line)
            .child(self.dot("lime"))
            .child(self.words("text", "Retry failed uploads").flex_1().truncate().font_medium())
            .child(self.words("lime", "2 working").flex_none())
            .child(self.words("muted", "34% of context").flex_none())
    }

    fn sidebar(&mut self) -> Stateful<Div> {
        let c = self.c;
        let list = v_flex()
            .w(px(148.))
            .h_full()
            .flex_none()
            .p_1()
            .gap(px(2.))
            .bg(c.raised)
            .border_r_1()
            .border_color(c.line)
            .child(h_flex().px_2().pt_1().child(self.words("faint", "Today")))
            .child(self.session("lime", "Retry failed uploads", "Editing", true))
            .child(self.session("amber", "Faster search", "Needs you", false))
            .child(self.session("coral", "Update the docs", "Failed", false))
            .child(self.session("moss", "Tidy settings", "Done", false));
        self.part("raised", list).rounded_none().rounded_bl(INNER)
    }

    fn stage(&mut self, tree: Option<Rc<Still>>, corner: bool) -> Stateful<Div> {
        let c = self.c;
        let chips = [self.chip("sky", "Read"), self.chip("leaf", "Edit"), self.chip("bark", "Command")];
        let more = [self.chip("violet", "Web"), self.chip("amber", "Question"), self.chip("coral", "Error")];
        let stage = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c.bg)
            .child(
                div().flex_1().min_h(px(90.)).child(
                    canvas(|_, _, _| (), move |bounds, (), window, _| paint(tree.as_deref(), bounds, c, window))
                        .size_full(),
                ),
            )
            .child(
                v_flex()
                    .p_2()
                    .gap_1()
                    .items_center()
                    .child(h_flex().gap_1().children(chips))
                    .child(h_flex().gap_1().children(more)),
            );
        self.part("bg", stage).rounded_none().when(corner, |stage| stage.rounded_bl(INNER))
    }

    fn chat(&mut self) -> Div {
        let c = self.c;
        let bubble = div().p_2().bg(c.lifted).child(div().text_color(c.text).child("Uploads give up too early."));
        let button = div().px_2p5().py_1().flex_none().bg(c.accent).text_color(c.bg).font_medium().child("Allow once");
        v_flex()
            .w(px(228.))
            .h_full()
            .flex_none()
            .p_2p5()
            .gap_2()
            .rounded_br(INNER)
            .bg(c.bg)
            .border_l_1()
            .border_color(c.line)
            .overflow_hidden()
            .child(self.part("lifted", bubble).rounded(self.radius))
            .child(self.words("text", "The wait never grows, so a busy server refuses every try."))
            .child(h_flex().child(self.words("muted", "Thought for 6 seconds")))
            .child(self.tool("sky", "Read", "upload.rs"))
            .child(self.tool("bark", "Ran", "cargo test"))
            .child(self.diff())
            .child(
                v_flex()
                    .p_2()
                    .gap_1p5()
                    .rounded(self.radius)
                    .border_1()
                    .border_color(c.line_strong)
                    .child(h_flex().child(self.words("amber", "Needs your answer")))
                    .child(h_flex().gap_1p5().child(self.part("accent", button).rounded(self.radius)).child(
                        div().px_2p5().py_1().rounded(self.radius).bg(c.lifted).text_color(c.text).child("Deny"),
                    )),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .px_2()
                    .py_1p5()
                    .rounded(self.radius)
                    .border_1()
                    .border_color(c.line_strong)
                    .child(self.words("faint", "Ask for a change")),
            )
    }
}

fn paint(tree: Option<&Still>, bounds: Bounds<Pixels>, colors: Palette, window: &mut Window) {
    let Some(tree) = tree else { return };
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let scale = ((width - MARGIN * 2.0) / tree.size.x).min((height - MARGIN * 2.0) / tree.size.y);
    if scale <= 0.0 {
        return;
    }
    let shift = (v2(width, height) - tree.size * scale) * 0.5;
    let mut shapes = Shapes::tree(bounds, &SceneColours::for_choice(TreeColours::Scheme, &colors));
    for facet in &tree.facets {
        shapes.facet(&Facet { corners: facet.corners.map(|corner| corner * scale + shift), ..*facet });
    }
    shapes.paint(window);
}

/// The frame rounds at 10 and clips square, so what touches its corners rounds itself.
const INNER: Pixels = px(9.);
/// Room around the tree.
const MARGIN: f32 = 14.0;

/// `find` hears which palette role the user clicked. A compact picture leaves the session list out.
#[allow(clippy::too_many_arguments)]
pub fn app(
    side: &Side,
    vision: Vision,
    tree: Option<Rc<Still>>,
    found: Option<&'static str>,
    mono: SharedString,
    compact: bool,
    radius: Pixels,
    find: impl Fn(&'static str, &mut Window, &mut App) + 'static,
) -> Div {
    let c = seen(side, vision);
    let mut mini = Mini { c, find: Rc::new(find), found, count: 0, mono, radius };
    v_flex()
        .size_full()
        .rounded(radius)
        .border_1()
        .border_color(c.line_strong)
        .bg(c.bg)
        .overflow_hidden()
        .text_size(px(11.5))
        .line_height(px(16.))
        .text_color(c.text)
        .child(mini.title_bar())
        .child(
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .when(!compact, |row| row.child(mini.sidebar()))
                .child(mini.stage(tree, compact))
                .child(mini.chat()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::SCHEMES;

    #[test]
    fn the_still_shows_the_tree_and_its_marks_inside_its_frame() {
        let Still { facets, size } = still();
        assert!(facets.len() > 500, "{}", facets.len());
        let corners = || facets.iter().flat_map(|facet| facet.corners);
        assert!(corners().all(|at| at.x >= -0.01 && at.x <= size.x + 0.01 && at.y >= -0.01 && at.y <= size.y + 0.01));
        for role in [Mark::Edit, Mark::Read, Mark::Error, Mark::Wood] {
            assert!(facets.iter().any(|facet| facet.tone.role == role), "{role:?}");
        }
    }

    #[test]
    fn only_the_picture_changes_with_the_way_of_seeing() {
        let side = Side::from_palette(&SCHEMES[1].palette(true));
        assert_eq!(seen(&side, Vision::Normal), side.palette());
        assert_ne!(seen(&side, Vision::Protanopia).coral, side.palette().coral);
    }
}
