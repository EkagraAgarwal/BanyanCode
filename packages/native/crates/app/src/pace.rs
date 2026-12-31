//! Following the store calmly. Streamed text changes it many times a second, and a view that goes through
//! a whole session each time would keep the processor busy with that alone.

use std::time::{Duration, Instant};

use gpui_kit::{Context, Task};

/// A view looks at the store again at most this often.
const LEAST: Duration = Duration::from_millis(100);
const MOST: Duration = Duration::from_secs(1);

/// Waits before the store is looked at again. True when something changed meanwhile.
#[derive(Default)]
pub struct Pace(Option<(Task<()>, bool)>);

/// Takes in what changed, at once when it has been quiet and otherwise when the pause is over.
pub fn follow<V: 'static>(
    view: &mut V,
    pace: fn(&mut V) -> &mut Pace,
    take_in: fn(&mut V, &mut Context<V>),
    cx: &mut Context<V>,
) {
    if let Some((_, changed)) = &mut pace(view).0 {
        *changed = true;
        return;
    }
    let began = Instant::now();
    take_in(view, cx);
    // A very long session takes longer to look at, and is looked at less often for it.
    let pause = LEAST.max(began.elapsed() * 20).min(MOST);
    let task = cx.spawn(async move |this, cx| {
        cx.background_executor().timer(pause).await;
        let _ = this.update(cx, |view, cx| {
            if pace(view).0.take().is_some_and(|(_, changed)| changed) {
                follow(view, pace, take_in, cx);
            }
        });
    });
    pace(view).0 = Some((task, false));
}
