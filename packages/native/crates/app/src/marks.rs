//! Which controls are on screen, and where.
//!
//! The toolkit keeps the boxes of its controls to itself. The views import it through this crate (see
//! `main.rs`), so the few functions that put one element inside another are replaced here with ones that can
//! note a control on its way in. While nobody is looking they pass it on untouched.
//! That is one thread-local check per element put into a parent, the same in a build with or
//! without the driver feature: the toolkit's own element tree only exists in driver builds, so
//! jump keys would otherwise need a second observation system switched on in shipped builds.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use library::base::VirtualList;
use library::component::button::Button;
use library::component::color_picker::ColorPicker;
use library::component::input::{Input, Textarea};
use library::component::menu::{ContextMenu, DropdownMenu};
use library::component::searchable_list::SearchableVec;
use library::component::select::Select;
use library::component::switch::Switch;
use library::{
    AnyElement, App, Bounds, Context, CursorStyle, Div, Element, ElementId, Entity, GlobalElementId, Hitbox,
    HitboxBehavior, InspectorElementId, InteractiveElement, IntoElement, LayoutId, Pixels, Render, SharedString, Size,
    Stateful, UniformList, Window,
};

thread_local! {
    static LOOKING: Cell<bool> = const { Cell::new(false) };
    static SEEN: RefCell<Vec<Mark>> = const { RefCell::new(Vec::new()) };
    /// The named controls around the one being drawn.
    static AROUND: RefCell<Vec<ElementId>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Click,
    Field,
}

/// A control as it was last drawn. The hitbox tells whether a point of it can be reached by the mouse.
pub struct Mark {
    pub kind: Kind,
    /// Its own id and those of the controls around it, as far as they can be read. Tells rows apart.
    pub path: Vec<ElementId>,
    /// It is part of another control, like a button in a row.
    pub inner: bool,
    pub hitbox: Hitbox,
}

/// Draws the window once more and hands over every control that was drawn.
pub fn look(window: &mut Window, then: impl FnOnce(Vec<Mark>, &mut Window, &mut App) + 'static) {
    LOOKING.set(true);
    // Also redraws the panels that would otherwise keep their last picture.
    window.refresh();
    // The first callback runs just before that drawing, the second one after it.
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |window, cx| {
            LOOKING.set(false);
            AROUND.take();
            then(SEEN.take(), window, cx);
        });
    });
}

pub mod prelude {
    pub use super::ParentElement;
    pub use library::prelude::*;
}

pub mod component {
    pub use super::v_virtual_list;
    pub use library::component::*;
}

/// Stands in for the toolkit's trait of the same name.
pub trait ParentElement: library::ParentElement + Sized {
    fn child(mut self, child: impl IntoElement) -> Self {
        self.extend(std::iter::once(note(child.into_any_element())));
        self
    }

    fn children(mut self, children: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.extend(children.into_iter().map(|child| note(child.into_any_element())));
        self
    }
}

impl<E: library::ParentElement> ParentElement for E {}

pub fn uniform_list<R: IntoElement>(
    id: impl Into<ElementId>,
    count: usize,
    rows: impl Fn(Range<usize>, &mut Window, &mut App) -> Vec<R> + 'static,
) -> UniformList {
    library::uniform_list(id, count, move |range, window, cx| noted(rows(range, window, cx)))
}

pub fn v_virtual_list<R: IntoElement, V: Render>(
    view: Entity<V>,
    id: impl Into<ElementId>,
    sizes: Rc<Vec<Size<Pixels>>>,
    rows: impl Fn(&mut V, Range<usize>, &mut Window, &mut Context<V>) -> Vec<R> + 'static,
) -> VirtualList {
    library::component::v_virtual_list(view, id, sizes, move |view, range, window, cx| {
        noted(rows(view, range, window, cx))
    })
}

fn noted<R: IntoElement>(rows: Vec<R>) -> Vec<AnyElement> {
    rows.into_iter().map(|row| note(row.into_any_element())).collect()
}

fn note(mut element: AnyElement) -> AnyElement {
    if !LOOKING.get() {
        return element;
    }
    let Some(kind) = kind(&mut element) else { return element };
    let id = name(&mut element);
    Noted { element, kind, id }.into_any_element()
}

fn is<T: IntoElement>(element: &mut AnyElement) -> bool {
    element.downcast_mut::<T::Element>().is_some()
}

fn name(element: &mut AnyElement) -> Option<ElementId> {
    if let Some(area) = element.downcast_mut::<Stateful<Div>>() {
        return Element::id(area);
    }
    Element::id(element.downcast_mut::<ContextMenu<Stateful<Div>>>()?)
}

/// For a type the toolkit does not name in public.
fn is_made_by<F, T: IntoElement>(element: &mut AnyElement, _: impl FnOnce(F) -> T) -> bool {
    is::<T>(element)
}

fn kind(element: &mut AnyElement) -> Option<Kind> {
    if is::<Input>(element) || is::<Textarea>(element) {
        return Some(Kind::Field);
    }
    // Everything the views make clickable by hand asks for the pointing hand.
    let hand = element
        .downcast_mut::<Stateful<Div>>()
        .is_some_and(|area| area.interactivity().base_style.mouse_cursor == Some(CursorStyle::PointingHand));
    let click = hand
        || is::<Button>(element)
        || is_made_by(element, |button: Button| button.dropdown_menu(|menu, _, _| menu))
        || is::<Select<SearchableVec<SharedString>>>(element)
        || is::<ContextMenu<Stateful<Div>>>(element)
        || is::<Switch>(element)
        || is::<ColorPicker>(element);
    click.then_some(Kind::Click)
}

/// Takes no part in layout: it hands on the element's own box and remembers it.
struct Noted {
    element: AnyElement,
    kind: Kind,
    id: Option<ElementId>,
}

impl Element for Noted {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.element.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let depth = AROUND.with_borrow_mut(|around| {
            let depth = around.len();
            around.extend(self.id.take());
            depth
        });
        self.element.prepaint(window, cx);
        // After the element's own, so that a point of it counts as covered only by what is drawn over it.
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let path = AROUND.with_borrow_mut(|around| {
            let path = around.clone();
            around.truncate(depth);
            path
        });
        SEEN.with_borrow_mut(|seen| seen.push(Mark { kind: self.kind, path, inner: depth > 0, hitbox }));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.element.paint(window, cx);
    }
}

// Needs the toolkit's headless windows, which come with the driver feature.
#[cfg(all(test, feature = "driver"))]
mod tests {
    use super::*;
    use gpui_kit::prelude::*;
    use gpui_kit::{TestAppContext, div, px};

    struct Page {
        covered: bool,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(
                    div()
                        .id("row")
                        .w(px(200.))
                        .h(px(40.))
                        .cursor_pointer()
                        .child("A row")
                        .child(Button::new("more").label("More")),
                )
                .child(div().id("words").size(px(50.)).child("Only words"))
                .child(div().child(Switch::new("switch")))
                .when(self.covered, |page| page.child(div().absolute().top_0().left_0().size_full().occlude()))
        }
    }

    fn seen(covered: bool, cx: &mut TestAppContext) -> Vec<(Mark, bool)> {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|_, _| Page { covered });
        let out = Rc::new(RefCell::new(Vec::new()));
        let marks = out.clone();
        cx.update(|window, _| look(window, move |found, _, _| marks.replace(found).clear()));
        for _ in 0..3 {
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.run_until_parked();
        }
        let marks = out.take();
        cx.update(|window, _| {
            marks
                .into_iter()
                .map(|mark| {
                    let free = mark.hitbox.is_hovered_at(mark.hitbox.bounds.center(), window);
                    (mark, free)
                })
                .collect()
        })
    }

    #[gpui_kit::test]
    fn finds_what_can_be_clicked(cx: &mut TestAppContext) {
        let seen = seen(false, cx);
        assert_eq!(seen.len(), 3);
        assert!(seen.iter().all(|(mark, free)| *free && mark.kind == Kind::Click));
        let row = seen.iter().find(|(mark, _)| !mark.inner && !mark.path.is_empty()).map(|(mark, _)| mark);
        assert_eq!(
            row.map(|row| (row.hitbox.bounds.size.width, row.path.clone())),
            Some((px(200.), vec!["row".into()]))
        );
        assert_eq!(seen.iter().filter(|(mark, _)| mark.inner).count(), 1);
        assert!(!LOOKING.get());
    }

    #[gpui_kit::test]
    fn knows_when_something_is_in_front(cx: &mut TestAppContext) {
        let seen = seen(true, cx);
        assert_eq!(seen.len(), 3);
        assert!(seen.iter().all(|(_, free)| !free));
    }
}
