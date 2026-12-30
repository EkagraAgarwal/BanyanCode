//! A session's plan and to-do list from the plan plugin, with the plan's HTML read into blocks the app draws.
//!
//! The HTML comes from a model, so nothing passes through unless it is on a list here. What the plugin's own page
//! styles through a class (`flow`, `cards`, `note`) becomes a block of its own; ordinary text stays HTML for the
//! text view.

use html5ever::tendril::TendrilSink;
use html5ever::{ParseOpts, parse_document};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use serde_json::Value;

use crate::todo::{Todo, TodoStatus, parse_todos};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanState {
    pub plan: Option<Plan>,
    pub todos: Vec<Todo>,
    /// The plan as a page on the service's disk, for a browser.
    pub page: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub title: String,
    pub summary: Vec<Block>,
    pub sections: Vec<Section>,
    pub version: u64,
    pub updated: f64,
    /// What the last edit changed, in the agent's words.
    pub note: Option<String>,
    /// The version the user approved.
    pub approved: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub id: String,
    pub title: String,
    /// Work to do, so it has a number and shows progress.
    pub step: bool,
    pub version: u64,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Note,
    Risk,
    Good,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    /// Ordinary text, lists, tables and code, as cleaned HTML.
    Prose(String),
    /// Steps or data joined by arrows.
    Flow(Vec<Stop>),
    /// Options or parts side by side.
    Cards(Vec<Card>),
    Callout(Tone, Vec<Block>),
    /// A table with amounts in it.
    Meters {
        head: Vec<String>,
        rows: Vec<Vec<Cell>>,
    },
    Details(String, Vec<Block>),
    Picture(Picture),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub title: String,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// The option the plan chose.
    pub pick: bool,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Text(String),
    /// From 0 to 1.
    Meter(f32),
}

/// A drawing whose colours are still names. See [`Picture::coloured`].
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    svg: String,
    pub width: f32,
    pub height: f32,
    pub label: String,
}

impl PlanState {
    /// A field of the wrong type is left out instead of losing the whole plan.
    pub fn parse(value: &Value) -> Self {
        Self {
            plan: value.get("plan").and_then(parse_plan),
            todos: parse_todos(value),
            page: value.get("page").and_then(Value::as_str).map(str::to_owned),
        }
    }

    /// A step is done when all its to-do items are, and under way once one has started.
    pub fn progress(&self, section: &str) -> TodoStatus {
        let mine = || {
            self.todos
                .iter()
                .filter(|todo| todo.section.as_deref() == Some(section) && todo.status != TodoStatus::Cancelled)
        };
        if mine().next().is_none() {
            return TodoStatus::Pending;
        }
        if mine().all(|todo| todo.status == TodoStatus::Completed) {
            return TodoStatus::Completed;
        }
        if mine().any(|todo| todo.status != TodoStatus::Pending) {
            return TodoStatus::InProgress;
        }
        TodoStatus::Pending
    }
}

impl Plan {
    pub fn changed_since_approval(&self, section: &Section) -> bool {
        self.approved.is_some_and(|approved| section.version > approved)
    }

    pub fn is_approved(&self) -> bool {
        self.approved.is_some_and(|approved| approved >= self.version)
    }
}

fn parse_plan(value: &Value) -> Option<Plan> {
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let count = |value: &Value, key: &str| value.get(key).and_then(Value::as_u64);
    let sections = value.get("sections")?.as_array()?;
    Some(Plan {
        title: text(value, "title"),
        summary: read(&text(value, "summary")),
        sections: sections
            .iter()
            .map(|section| Section {
                id: text(section, "id"),
                title: text(section, "title"),
                step: section.get("step").and_then(Value::as_bool).unwrap_or_default(),
                version: count(section, "version").unwrap_or_default(),
                blocks: read(&text(section, "html")),
            })
            .collect(),
        version: count(value, "version").unwrap_or_default(),
        updated: value.get("updatedAt").and_then(Value::as_f64).unwrap_or_default(),
        note: Some(text(value, "note")).filter(|note| !note.is_empty()),
        approved: count(value, "approved"),
    })
}

/// Deeper than any plan nests, and far from the end of the stack.
const DEEPEST: usize = 32;
/// Larger drawings are drawn smaller. The limit is on the picture held in memory.
const LARGEST: f32 = 1400.0;

/// Reads a section's HTML into blocks.
pub fn read(html: &str) -> Vec<Block> {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(html);
    let mut blocks = Blocks::default();
    blocks.children(&dom.document, 0);
    blocks.done()
}

#[derive(Default)]
struct Blocks {
    ready: Vec<Block>,
    prose: String,
}

impl Blocks {
    fn done(mut self) -> Vec<Block> {
        self.flush();
        self.ready
    }

    fn flush(&mut self) {
        let prose = std::mem::take(&mut self.prose);
        if !prose.trim().is_empty() {
            self.ready.push(Block::Prose(prose.trim().to_owned()));
        }
    }

    fn push(&mut self, block: Block) {
        self.flush();
        self.ready.push(block);
    }

    fn children(&mut self, node: &Handle, depth: usize) {
        for child in node.children.borrow().iter() {
            self.node(child, depth + 1);
        }
    }

    fn node(&mut self, node: &Handle, depth: usize) {
        if depth > DEEPEST {
            return;
        }
        let Some(name) = tag(node) else { return serialize(node, depth, &mut self.prose) };
        let class = attribute(node, "class").unwrap_or_default();
        let has = |wanted: &str| class.split_whitespace().any(|class| class == wanted);
        if has("flow") {
            let stops: Vec<Stop> = elements(node).iter().map(stop).filter(|stop| !stop.title.is_empty()).collect();
            if !stops.is_empty() {
                self.push(Block::Flow(stops));
            }
            return;
        }
        if has("cards") {
            let cards: Vec<Card> = elements(node)
                .iter()
                .map(|card| Card {
                    pick: attribute(card, "class")
                        .is_some_and(|class| class.split_whitespace().any(|class| class == "pick")),
                    blocks: inside(card, depth),
                })
                .filter(|card| !card.blocks.is_empty())
                .collect();
            if !cards.is_empty() {
                self.push(Block::Cards(cards));
            }
            return;
        }
        let tone = match () {
            _ if has("risk") => Some(Tone::Risk),
            _ if has("good") => Some(Tone::Good),
            _ if has("note") || name == "aside" => Some(Tone::Note),
            _ => None,
        };
        if let Some(tone) = tone {
            let blocks = inside(node, depth);
            if !blocks.is_empty() {
                self.push(Block::Callout(tone, blocks));
            }
            return;
        }
        match name.as_str() {
            "svg" => {
                if let Some(picture) = picture(node) {
                    self.push(Block::Picture(picture));
                }
            }
            "details" => {
                let summary = elements(node).iter().find(|child| tag(child).as_deref() == Some("summary")).map(words);
                let mut body = Self::default();
                for child in node.children.borrow().iter().filter(|child| tag(child).as_deref() != Some("summary")) {
                    body.node(child, depth + 1);
                }
                self.push(Block::Details(
                    summary.filter(|text| !text.is_empty()).unwrap_or_else(|| "Details".into()),
                    body.done(),
                ));
            }
            "table" if contains(node, "meter", depth) => self.push(meters(node)),
            _ if DROPPED.contains(&name.as_str()) => {}
            "html" | "body" | "div" | "section" | "article" | "main" | "header" | "footer" | "figure" => {
                // Loose text in two boxes must not run together.
                self.prose.push('\n');
                self.children(node, depth);
                self.prose.push('\n');
            }
            // A drawing inside a paragraph is still a drawing.
            "p" | "center" if contains(node, "svg", depth) => self.children(node, depth),
            _ => serialize(node, depth, &mut self.prose),
        }
    }
}

const DROPPED: &[&str] = &[
    "head", "script", "style", "template", "iframe", "object", "embed", "form", "input", "button", "select",
    "textarea", "img", "picture", "video", "audio", "canvas", "link", "meta", "base", "title",
];

/// Tags the text view knows. Any other tag is dropped and its text kept.
const KEPT: &[&str] = &[
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "li",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "th",
    "td",
    "pre",
    "code",
    "blockquote",
    "strong",
    "b",
    "em",
    "i",
    "del",
    "s",
    "u",
    "sup",
    "sub",
    "kbd",
    "mark",
    "a",
    "br",
    "hr",
    "dl",
    "dt",
    "dd",
];

fn serialize(node: &Handle, depth: usize, out: &mut String) {
    if depth > DEEPEST {
        return;
    }
    if let NodeData::Text { contents } = &node.data {
        return escape(&contents.borrow(), out);
    }
    let name = tag(node).unwrap_or_default();
    if DROPPED.contains(&name.as_str()) || name == "svg" {
        return;
    }
    let kept = KEPT.contains(&name.as_str());
    if kept {
        out.push('<');
        out.push_str(&name);
        let attribute = match name.as_str() {
            "a" => attribute(node, "href")
                .filter(|url| ["https://", "http://", "mailto:"].iter().any(|scheme| url.starts_with(scheme)))
                .map(|url| ("href", url)),
            "code" => attribute(node, "class").filter(|class| class.starts_with("language-")).map(|it| ("class", it)),
            "ol" => attribute(node, "start").map(|start| ("start", start)),
            "td" | "th" => attribute(node, "align").map(|align| ("align", align)),
            _ => None,
        };
        if let Some((key, value)) = attribute {
            out.push_str(&format!(" {key}=\""));
            escape(&value, out);
            out.push('"');
        }
        out.push('>');
    }
    for child in node.children.borrow().iter() {
        serialize(child, depth + 1, out);
    }
    if kept && name != "br" && name != "hr" {
        out.push_str(&format!("</{name}>"));
    }
}

fn escape(text: &str, out: &mut String) {
    for char in text.chars() {
        match char {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(char),
        }
    }
}

fn inside(node: &Handle, depth: usize) -> Vec<Block> {
    let mut blocks = Blocks::default();
    blocks.children(node, depth);
    blocks.done()
}

fn stop(node: &Handle) -> Stop {
    let mut parts = [String::new(), String::new()];
    collect(node, 0, &mut |text, small| parts[usize::from(small)].push_str(text));
    let [title, note] = parts.map(|part| tidy(&part));
    Stop { title, note }
}

/// Calls `take` with every text below `node`, and whether it is inside a `<small>`.
fn collect(node: &Handle, depth: usize, take: &mut impl FnMut(&str, bool)) {
    fn walk(node: &Handle, depth: usize, small: bool, take: &mut impl FnMut(&str, bool)) {
        if depth > DEEPEST {
            return;
        }
        if let NodeData::Text { contents } = &node.data {
            return take(&contents.borrow(), small);
        }
        let name = tag(node).unwrap_or_default();
        if DROPPED.contains(&name.as_str()) {
            return;
        }
        for child in node.children.borrow().iter() {
            walk(child, depth + 1, small || name == "small", take);
        }
        // Two lines or two boxes are two words, not one.
        take(" ", small || name == "small");
    }
    walk(node, depth, false, take);
}

fn words(node: &Handle) -> String {
    let mut text = String::new();
    collect(node, 0, &mut |part, _| text.push_str(part));
    tidy(&text)
}

fn tidy(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn meters(table: &Handle) -> Block {
    let mut found = Vec::new();
    rows(table, 0, &mut found);
    let mut head = Vec::new();
    let mut body = Vec::new();
    for row in found {
        let cells = elements(&row);
        if body.is_empty() && head.is_empty() && cells.iter().all(|cell| tag(cell).as_deref() == Some("th")) {
            head = cells.iter().map(words).collect();
            continue;
        }
        body.push(
            cells.iter().map(|cell| amount(cell, 0).map_or_else(|| Cell::Text(words(cell)), Cell::Meter)).collect(),
        );
    }
    Block::Meters { head, rows: body }
}

fn rows(node: &Handle, depth: usize, found: &mut Vec<Handle>) {
    for child in elements(node) {
        match tag(&child).as_deref() {
            Some("tr") => found.push(child),
            Some("thead" | "tbody" | "tfoot") if depth == 0 => rows(&child, depth + 1, found),
            _ => {}
        }
    }
}

fn amount(node: &Handle, depth: usize) -> Option<f32> {
    if depth > DEEPEST {
        return None;
    }
    if tag(node).as_deref() == Some("meter") {
        let number = |key: &str| attribute(node, key)?.trim().parse::<f32>().ok().filter(|number| number.is_finite());
        let (low, high) = (number("min").unwrap_or(0.0), number("max").unwrap_or(1.0));
        let share = (number("value").unwrap_or(low) - low) / (high - low);
        return Some(if share.is_finite() { share.clamp(0.0, 1.0) } else { 0.0 });
    }
    node.children.borrow().iter().find_map(|child| amount(child, depth + 1))
}

fn tag(node: &Handle) -> Option<String> {
    match &node.data {
        NodeData::Element { name, .. } => Some(name.local.to_string()),
        _ => None,
    }
}

fn attribute(node: &Handle, wanted: &str) -> Option<String> {
    let NodeData::Element { attrs, .. } = &node.data else { return None };
    attrs.borrow().iter().find(|attr| &*attr.name.local == wanted).map(|attr| attr.value.to_string())
}

fn elements(node: &Handle) -> Vec<Handle> {
    node.children.borrow().iter().filter(|child| tag(child).is_some()).cloned().collect()
}

fn contains(node: &Handle, wanted: &str, depth: usize) -> bool {
    depth <= DEEPEST
        && node
            .children
            .borrow()
            .iter()
            .any(|child| tag(child).as_deref() == Some(wanted) || contains(child, wanted, depth + 1))
}

/// Shapes and text only: nothing that loads a file, repeats a drawing without end or runs.
const SHAPES: &[&str] = &[
    "g",
    "path",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "text",
    "tspan",
    "defs",
    "marker",
    "linearGradient",
    "stop",
];

fn picture(node: &Handle) -> Option<Picture> {
    let number = |key: &str| attribute(node, key)?.trim_end_matches("px").trim().parse::<f32>().ok();
    let frame = attribute(node, "viewBox").and_then(|frame| {
        let numbers: Vec<f32> =
            frame.split([' ', ',']).filter(|part| !part.is_empty()).filter_map(|part| part.parse().ok()).collect();
        <[f32; 4]>::try_from(numbers).ok()
    });
    let [x, y, width, height] = match frame {
        Some(frame) => frame,
        None => [0.0, 0.0, number("width")?, number("height")?],
    };
    let usable = |size: f32| size.is_finite() && (1.0..=20_000.0).contains(&size);
    if !usable(width)
        || !usable(height)
        || !x.is_finite()
        || !y.is_finite()
        || !(0.05..=20.0).contains(&(width / height))
    {
        return None;
    }
    let scale = (LARGEST / width.max(height)).min(1.0);
    let (wide, high) = (width * scale, height * scale);
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{x} {y} {width} {height}\" width=\"{wide}\" height=\"{high}\""
    );
    let own = drawn_attributes(node, &["viewBox", "width", "height", "xmlns"], &mut svg);
    for (key, value) in [("fill", "currentColor"), ("font-family", "Segoe UI, Helvetica, Arial, sans-serif")] {
        if !own.iter().any(|own| own == key) {
            svg.push_str(&format!(" {key}=\"{value}\""));
        }
    }
    svg.push('>');
    let mut label = attribute(node, "aria-label").unwrap_or_default();
    for child in node.children.borrow().iter() {
        if tag(child).as_deref() == Some("title") && label.is_empty() {
            label = words_of_title(child);
        }
        shape(child, 0, &mut svg);
    }
    svg.push_str("</svg>");
    Some(Picture { svg, width: wide, height: high, label })
}

fn words_of_title(node: &Handle) -> String {
    let text: String = node
        .children
        .borrow()
        .iter()
        .filter_map(|child| match &child.data {
            NodeData::Text { contents } => Some(contents.borrow().to_string()),
            _ => None,
        })
        .collect();
    tidy(&text)
}

fn shape(node: &Handle, depth: usize, out: &mut String) {
    if depth > DEEPEST {
        return;
    }
    if let NodeData::Text { contents } = &node.data {
        return escape(&contents.borrow(), out);
    }
    let Some(name) = tag(node).filter(|name| SHAPES.contains(&name.as_str())) else { return };
    out.push('<');
    out.push_str(&name);
    drawn_attributes(node, &[], out);
    out.push('>');
    for child in node.children.borrow().iter() {
        shape(child, depth + 1, out);
    }
    out.push_str(&format!("</{name}>"));
}

/// Writes the attributes that only describe how something looks, and says which there were.
fn drawn_attributes(node: &Handle, skip: &[&str], out: &mut String) -> Vec<String> {
    let NodeData::Element { attrs, .. } = &node.data else { return Vec::new() };
    let mut written: Vec<String> = Vec::new();
    for attr in attrs.borrow().iter() {
        let (name, value) = (attr.name.local.to_string(), attr.value.to_string());
        let plain = !name.is_empty() && name.chars().all(|char| char.is_ascii_alphanumeric() || char == '-');
        let handler = name.to_ascii_lowercase().starts_with("on");
        let reaches_out = name == "href" || value.replace("url(#", "").to_ascii_lowercase().contains("url(");
        if !plain || handler || reaches_out || skip.contains(&name.as_str()) || written.contains(&name) {
            continue;
        }
        out.push_str(&format!(" {name}=\""));
        escape(&value, out);
        out.push('"');
        written.push(name);
    }
    written
}

impl Picture {
    /// The drawing with `var(--name)` and `currentColor` replaced. `colour` gets a name such as `accent` and returns
    /// one such as `#1f66d0`. A name it does not know should fall back to the text colour.
    pub fn coloured(&self, colour: impl Fn(&str) -> String) -> String {
        let mut out = String::with_capacity(self.svg.len());
        let mut rest = self.svg.as_str();
        while let Some(at) = rest.find("var(") {
            out.push_str(&rest[..at]);
            let inner = &rest[at + 4..];
            let Some(end) = inner.find(')') else {
                rest = inner;
                break;
            };
            let name = inner[..end].split(',').next().unwrap_or_default().trim().trim_start_matches('-');
            out.push_str(&colour(name));
            rest = &inner[end + 1..];
        }
        out.push_str(rest);
        out.replace("currentColor", &colour("text")).replace("currentcolor", &colour("text"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn prose(html: &str) -> Block {
        Block::Prose(html.into())
    }

    #[test]
    fn plain_html_stays_together_and_boxes_become_blocks() {
        let blocks = read(
            r#"<p>One <strong>two</strong></p><ul><li>a</li></ul>
            <div class="flow"><div>Browser<small>asks</small></div><div>Server</div></div>
            <div class="cards"><div class="pick"><h4>A</h4><p>Why</p></div><div>B</div></div>
            <div class="risk"><p>Careful</p></div><aside>Also</aside>
            <details><summary>More</summary><p>Rest</p></details>"#,
        );
        let stop = |title: &str, note: &str| Stop { title: title.into(), note: note.into() };
        assert_eq!(
            blocks,
            [
                prose("<p>One <strong>two</strong></p><ul><li>a</li></ul>"),
                Block::Flow(vec![stop("Browser", "asks"), stop("Server", "")]),
                Block::Cards(vec![
                    Card { pick: true, blocks: vec![prose("<h4>A</h4><p>Why</p>")] },
                    Card { pick: false, blocks: vec![prose("B")] },
                ]),
                Block::Callout(Tone::Risk, vec![prose("<p>Careful</p>")]),
                Block::Callout(Tone::Note, vec![prose("Also")]),
                Block::Details("More".into(), vec![prose("<p>Rest</p>")]),
            ]
        );
    }

    #[test]
    fn nothing_that_loads_or_runs_gets_through() {
        let blocks = read(
            r#"<p onclick="x()">Hi <img src="https://x/y.png"><a href="javascript:x()">bad</a> <a href="https://a.b/?q=1&amp;r">ok</a></p>
            <script>alert(1)</script><style>p{}</style><iframe src="x">y</iframe><custom>kept text</custom>"#,
        );
        let [Block::Prose(html)] = blocks.as_slice() else { panic!("{blocks:?}") };
        assert!(html.contains("<a>bad</a>") && html.contains(r#"<a href="https://a.b/?q=1&amp;r">ok</a>"#), "{html}");
        assert!(html.contains("kept text"));
        for word in ["onclick", "img", "alert", "iframe", "p{}", "custom"] {
            assert!(!html.contains(word), "{word} in {html}");
        }
    }

    #[test]
    fn code_keeps_its_language_and_its_angle_brackets() {
        assert_eq!(
            read(r#"<pre><code class="language-ts">a &lt; b</code></pre>"#),
            [prose(r#"<pre><code class="language-ts">a &lt; b</code></pre>"#)]
        );
    }

    #[test]
    fn a_table_with_meters_reads_its_amounts() {
        let blocks = read(
            r#"<table><tr><th>Part</th><th>Cost</th></tr>
            <tr><td>Server</td><td><meter value="3" max="4"></meter></td></tr>
            <tr><td>Client</td><td><meter value="9" max="0"></meter></td></tr></table>"#,
        );
        let text = |text: &str| Cell::Text(text.into());
        assert_eq!(
            blocks,
            [Block::Meters {
                head: vec!["Part".into(), "Cost".into()],
                rows: vec![vec![text("Server"), Cell::Meter(0.75)], vec![text("Client"), Cell::Meter(0.0)]],
            }]
        );
    }

    #[test]
    fn a_drawing_keeps_shapes_and_gets_its_colours_later() {
        let blocks = read(
            r##"<p><svg viewBox="0 0 2800 1400"><title>Two boxes</title><defs><marker id="m"><path d="M0 0"/></marker></defs>
            <rect fill="var(--fill)" stroke="var(--accent, red)" onload="x()" style="filter:url(http://x)"/><path marker-end="url(#m)"/>
            <image href="file:///etc/passwd"/><use href="#m"/><foreignObject><p>x</p></foreignObject><text>A &lt; B</text></svg></p>"##,
        );
        let [Block::Picture(picture)] = blocks.as_slice() else { panic!("{blocks:?}") };
        assert_eq!((picture.width, picture.height, picture.label.as_str()), (1400.0, 700.0, "Two boxes"));
        let svg = picture.coloured(|name| format!("#{name}"));
        assert!(svg.contains(r##"<rect fill="#fill" stroke="#accent">"##), "{svg}");
        assert!(svg.contains(r##"fill="#text""##) && svg.contains("url(#m)") && svg.contains("A &lt; B"), "{svg}");
        for word in ["onload", "http://x", "image", "use", "foreignObject", "passwd", "var(", "currentColor"] {
            assert!(!svg.contains(word), "{word} in {svg}");
        }
    }

    #[test]
    fn a_drawing_without_a_usable_size_is_left_out() {
        for frame in ["", "viewBox='0 0 0 10'", "viewBox='0 0 NaN 10'", "viewBox='0 0 9000 1'", "width='100%'"] {
            assert_eq!(read(&format!("<svg {frame}><rect/></svg>")), [], "{frame}");
        }
        assert_eq!(read("<svg width='20px' height='10'></svg>").len(), 1);
    }

    #[test]
    fn deep_nesting_ends_instead_of_overflowing() {
        let html = "<div>".repeat(20_000) + "x";
        assert!(read(&html).is_empty());
        assert_eq!(read(&("<b>".repeat(5_000) + "x")).len(), 1);
    }

    #[test]
    fn reads_the_state_and_its_progress() {
        let state = PlanState::parse(&json!({
            "plan": {
                "title": "T", "summary": "<p>S</p>", "version": 3, "updatedAt": 5.0, "approved": 2, "note": "n",
                "sections": [
                    { "id": "a", "title": "A", "html": "x", "step": true, "version": 3 },
                    { "id": "b", "title": "B", "html": 4, "version": 1 },
                ],
            },
            "todos": [
                { "content": "1", "status": "completed", "section": "a" },
                { "content": "2", "status": "pending", "section": "a" },
                { "content": "3", "status": "cancelled", "section": "b" },
            ],
            "page": "/x.html",
        }));
        let plan = state.plan.as_ref().unwrap();
        assert!(!plan.is_approved());
        assert_eq!(plan.sections.iter().map(|it| plan.changed_since_approval(it)).collect::<Vec<_>>(), [true, false]);
        assert_eq!(state.progress("a"), TodoStatus::InProgress);
        assert_eq!(state.progress("b"), TodoStatus::Pending);
        assert_eq!(PlanState::parse(&Value::Null), PlanState::default());
        assert_eq!(PlanState::parse(&json!({ "plan": { "title": "x" } })), PlanState::default());
    }
}
