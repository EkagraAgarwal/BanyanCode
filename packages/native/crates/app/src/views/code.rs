//! Code blocks in running text: their colours, and a head with the language and a copy button, above the code and
//! never over it.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::base::TextViewDefaults;
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::highlighter::{HighlightTheme, SyntaxHighlighter};
use gpui_kit::component::text::TextViewStyle;
use gpui_kit::component::{ActiveTheme, Rope, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Global, HighlightStyle, SharedString, StyleRefinement, div, px};

use crate::theme::Palette;

/// Text with room for the head in its code blocks.
pub fn style(p: Palette) -> TextViewStyle {
    TextViewStyle::default()
        // The kit draws header cells in the hint colour, which reads as disabled.
        .table_head(StyleRefinement::default().text_color(p.text))
        .code_block(StyleRefinement::default().pt(px(34.)))
}

/// `at` is where the block starts in the text, which tells it from the others.
pub fn head(at: usize, lang: Option<SharedString>, code: SharedString, p: Palette) -> impl IntoElement + use<> {
    h_flex()
        .gap_1()
        .children(lang.filter(|lang| !lang.is_empty()).map(|lang| div().text_xs().text_color(p.faint).child(lang)))
        .child(Clipboard::new(("copy-code", at)).value(code))
}

/// The colouring rules of every language seen so far.
///
/// The kit works a language's rules out while it draws the first block of it, which holds the window for a tenth of a
/// second, at startup and again for each new language in a chat. Here that happens in the background: until then the
/// block is plain text, and nothing waits.
#[derive(Clone)]
struct Languages {
    /// None while the rules are being worked out.
    known: Arc<Mutex<HashMap<SharedString, Option<SyntaxHighlighter>>>>,
    /// Asks for a language, with the first text in it.
    wanted: UnboundedSender<(SharedString, SharedString)>,
}

impl Global for Languages {}

impl Languages {
    fn colours(&self, lang: SharedString, code: SharedString, theme: &HighlightTheme) -> Colours {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        match known.get_mut(&lang) {
            Some(Some(rules)) => paint(rules, &code, theme),
            Some(None) => Vec::new(),
            None => {
                known.insert(lang.clone(), None);
                // Without a receiver the app is closing.
                let _ = self.wanted.unbounded_send((lang, code));
                Vec::new()
            }
        }
    }
}

type Colours = Vec<(Range<usize>, HighlightStyle)>;

fn paint(rules: &mut SyntaxHighlighter, code: &str, theme: &HighlightTheme) -> Colours {
    rules.update(None, &Rope::from_str(code), None);
    rules.styles(&(0..code.len()), theme)
}

/// Has code blocks coloured by [`Languages`]. The kit puts its own way back whenever the theme changes.
pub fn install(cx: &mut App) {
    if !cx.has_global::<Languages>() {
        let (wanted, mut asked) = unbounded::<(SharedString, SharedString)>();
        cx.set_global(Languages { known: Arc::default(), wanted });
        cx.spawn(async move |cx| {
            while let Some((lang, code)) = asked.next().await {
                let theme = cx.update(|cx| cx.theme().highlight_theme.clone());
                let name = lang.clone();
                let rules = cx.background_spawn(async move {
                    let mut rules = SyntaxHighlighter::new(&name);
                    // Also works out the rules of languages inside this one.
                    paint(&mut rules, &code, &theme);
                    rules
                });
                let rules = rules.await;
                cx.update(|cx| {
                    let languages = cx.global::<Languages>();
                    languages.known.lock().unwrap_or_else(PoisonError::into_inner).insert(lang, Some(rules));
                    // A block asks for its colours again only when the way to get them is a new one.
                    install(cx);
                    cx.refresh_windows();
                });
            }
        })
        .detach();
    }
    let languages = cx.global::<Languages>().clone();
    let theme = cx.theme().highlight_theme.clone();
    TextViewDefaults::global(cx)
        .with_code_block_highlighter(move |block| {
            block.lang().map(|lang| languages.colours(lang, block.code(), &theme)).unwrap_or_default()
        })
        .install(cx);
}

#[cfg(all(test, feature = "driver"))]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;

    #[gpui_kit::test]
    fn a_new_language_is_plain_at_first_and_coloured_soon_after(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(cx);
        });
        let colours = |lang: &'static str, cx: &mut TestAppContext| {
            cx.update(|cx| {
                let theme = cx.theme().highlight_theme.clone();
                cx.global::<Languages>().colours(lang.into(), "let answer = \"yes\";".into(), &theme)
            })
        };
        assert!(colours("rust", cx).is_empty());
        cx.run_until_parked();
        assert!(colours("rust", cx).iter().any(|(_, style)| style.color.is_some()));
        // A word that names no language stays plain, and is asked for only once.
        colours("no-such-language", cx);
        cx.run_until_parked();
        assert!(colours("no-such-language", cx).iter().all(|(_, style)| style.color.is_none()));
    }
}
