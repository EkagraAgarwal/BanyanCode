//! Pieces several reading tools draw: syntax colours, file rows, messages.
#![allow(dead_code, reason = "a build may carry any set of tools")]

use std::ops::Range;

use banyan_client::change::{FileChange, FileStatus};
use gpui_kit::component::highlighter::SyntaxHighlighter;
use gpui_kit::component::{Rope, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, HighlightStyle, Hsla, SharedString, Stateful, StyledText, Window, div, px};

use crate::settings::Settings;
use crate::theme::Palette;

/// Height of one line of code, following the code text size.
pub fn line_height(cx: &App) -> f32 {
    (Settings::get(cx).code_font_size * 1.6).round()
}

/// Files longer than this are shown without colours, so opening one stays quick.
const COLOUR_LIMIT: usize = 400_000;

/// Coloured byte ranges of each line, in order. Text not covered keeps the plain colour.
pub type Colours = Vec<Vec<(Range<usize>, Hsla)>>;

struct Resolver(Palette);

impl gpui_kit::base::input::HighlightStyleResolver for Resolver {
    fn style(&self, name: &str) -> Option<HighlightStyle> {
        let p = &self.0;
        let color = match name.split('.').next().unwrap_or(name) {
            "comment" | "hint" => p.faint,
            "string" | "link_uri" | "text" => p.leaf,
            "keyword" | "preproc" | "tag" => p.violet,
            "number" | "boolean" | "constant" | "variant" => p.amber,
            "type" | "constructor" | "enum" | "attribute" => p.sky,
            "function" | "title" | "label" => p.lime,
            "operator" | "punctuation" => p.muted,
            _ => return None,
        };
        Some(HighlightStyle { color: Some(color), ..Default::default() })
    }
}

pub fn language(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next().unwrap_or(path);
    Some(match name.rsplit_once('.')?.1 {
        "ts" | "mts" | "cts" => "typescript",
        "tsx" | "jsx" => "tsx",
        "js" | "mjs" | "cjs" => "javascript",
        "rs" => "rust",
        "py" => "python",
        "go" => "go",
        "json" | "jsonc" => "json",
        "toml" => "toml",
        "yml" | "yaml" => "yaml",
        "md" | "mdx" => "markdown",
        "css" | "scss" => "css",
        "html" | "htm" => "html",
        "sh" | "bash" => "bash",
        "sql" => "sql",
        _ => return None,
    })
}

/// Colours for a whole file. Parses, so call it on the background executor.
pub fn colours(text: &str, path: &str, p: Palette) -> Colours {
    let starts: Vec<usize> =
        std::iter::once(0).chain(text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(ix, _)| ix + 1)).collect();
    let mut lines: Colours = vec![Vec::new(); starts.len()];
    let Some(language) = language(path).filter(|_| text.len() <= COLOUR_LIMIT) else { return lines };
    let mut highlighter = SyntaxHighlighter::new(language);
    highlighter.update(None, &Rope::from_str(text), None);
    for (range, style) in highlighter.styles(&(0..text.len()), &Resolver(p)) {
        let Some(color) = style.color else { continue };
        let mut line = starts.partition_point(|&start| start <= range.start).saturating_sub(1);
        while line < starts.len() && starts[line] < range.end {
            let start = starts[line];
            let next = starts.get(line + 1).copied().unwrap_or(text.len() + 1);
            // The line's own end, without `\n` and `\r`.
            let mut end = next - 1;
            if end > start && text.as_bytes().get(end - 1) == Some(&b'\r') {
                end -= 1;
            }
            let (from, to) = (range.start.max(start), range.end.min(end));
            if from < to {
                lines[line].push((from - start..to - start, color));
            }
            line += 1;
        }
    }
    lines
}

/// One line of code. `marks` get a background on top of the colours, for changed words.
pub fn code(text: &str, colours: &[(Range<usize>, Hsla)], marks: &[Range<usize>], mark: Hsla) -> StyledText {
    let mut cuts: Vec<usize> = colours
        .iter()
        .flat_map(|(range, _)| [range.start, range.end])
        .chain(marks.iter().flat_map(|range| [range.start, range.end]))
        .filter(|&at| text.is_char_boundary(at))
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    let styles: Vec<(Range<usize>, HighlightStyle)> = cuts
        .windows(2)
        .filter_map(|pair| {
            let (from, to) = (pair[0], pair[1]);
            let inside = |range: &Range<usize>| range.start <= from && to <= range.end;
            let color = colours.iter().find(|(range, _)| inside(range)).map(|(_, color)| *color);
            let background = marks.iter().any(inside).then_some(mark);
            (color.is_some() || background.is_some())
                .then(|| (from..to, HighlightStyle { color, background_color: background, ..Default::default() }))
        })
        .collect();
    StyledText::new(SharedString::from(text.to_owned())).with_highlights(styles)
}

/// A container whose text is code: the mono font at the user's code size, one line per row.
pub fn code_font(cx: &App) -> Div {
    let theme = gpui_kit::component::Theme::global(cx);
    div().font_family(theme.mono_font_family.clone()).text_size(theme.mono_font_size).whitespace_nowrap()
}

pub fn status_color(status: FileStatus, p: Palette) -> Hsla {
    match status {
        FileStatus::Added => p.leaf,
        FileStatus::Deleted => p.coral,
        FileStatus::Renamed => p.sky,
        FileStatus::Modified => p.amber,
    }
}

/// A file in a list: status letter, path, counts. The caller adds the click.
pub fn file_row(id: impl Into<gpui_kit::ElementId>, file: &FileChange, active: bool, p: Palette) -> Stateful<Div> {
    let (folder, name) = file.path.rsplit_once('/').map_or(("", file.path.as_str()), |(a, b)| (a, b));
    h_flex()
        .id(id)
        .role(gpui_kit::Role::Button)
        .aria_label(SharedString::from(file.path.clone()))
        .h(px(26.))
        .w_full()
        .flex_none()
        .gap_2()
        .px_2()
        .text_sm()
        .cursor_pointer()
        .when(active, |row| row.bg(p.lifted))
        .hover(|row| row.bg(p.raised))
        .child(
            div().w(px(12.)).flex_none().text_xs().text_color(status_color(file.status, p)).child(file.status.letter()),
        )
        .child(div().flex_none().max_w(px(220.)).truncate().child(SharedString::from(name.to_owned())))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(p.faint)
                .child(SharedString::from(folder.to_owned())),
        )
        .child(div().flex_none().text_xs().text_color(p.leaf).child(format!("+{}", file.added())))
        .child(div().flex_none().text_xs().text_color(p.coral).child(format!("−{}", file.removed())))
}

/// Shown in place of a tool's content: what is wrong or missing, and what to do.
pub fn message(title: impl Into<SharedString>, detail: impl Into<SharedString>, p: Palette) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_1()
        .p_4()
        .child(div().text_color(p.text).child(title.into()))
        .child(div().text_sm().text_center().text_color(p.muted).child(detail.into()))
        .into_any_element()
}

/// A small flat label with a coloured edge, for counts and kinds.
pub fn chip(text: impl Into<SharedString>, tone: Hsla, p: Palette) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .rounded(px(4.))
        .border_1()
        .border_color(p.line_strong)
        .text_xs()
        .text_color(tone)
        .child(text.into())
}

/// "3 files", "1 file".
pub fn plural(count: usize, one: &str) -> String {
    if count == 1 { format!("1 {one}") } else { format!("{count} {one}s") }
}

/// Runs an update on a view from an element's handler.
pub fn on<V: 'static, E>(
    view: &gpui_kit::Entity<V>,
    act: impl Fn(&mut V, &mut Window, &mut gpui_kit::Context<V>) + 'static,
) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    let view = view.clone();
    move |_, window, cx| view.update(cx, |view, cx| act(view, window, cx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::SCHEMES;

    #[test]
    fn colours_stay_inside_their_lines() {
        let p = SCHEMES[0].palette(true);
        let text = "const a = `one\r\ntwo`; // é\nreturn 1;\n";
        let lines = colours(text, "a.ts", p);
        assert_eq!(lines.len(), 4);
        for (line, spans) in text.split('\n').zip(&lines) {
            let line = line.strip_suffix('\r').unwrap_or(line);
            assert!(spans.iter().all(|(range, _)| line.get(range.clone()).is_some()), "{line:?} {spans:?}");
        }
        assert_eq!(lines[0].first().map(|span| span.1), Some(p.violet));
        assert!(lines[1].iter().any(|span| span.1 == p.faint));
    }

    #[test]
    fn unknown_files_stay_plain() {
        let p = SCHEMES[0].palette(true);
        assert!(colours("a\nb", "Makefile", p).iter().all(Vec::is_empty));
    }
}
