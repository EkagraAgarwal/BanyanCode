//! One file's time-lapse as a single HTML page that needs nothing else.

use banyan_client::insight::lapse::Lapse;
use banyan_client::insight::story::mask::{HIDDEN, mask};
use banyan_client::insight::story::page;
use gpui_kit::{FontStyle, Hsla};

use crate::theme::{Palette, to_hex};
use crate::views::look;
use crate::views::map::agent_color;
use crate::words;

/// The default name for a saved page: the file name, then " time-lapse.html".
pub fn file_name(path: &str) -> String {
    let name = words::file_name(path);
    if name.is_empty() { "time-lapse.html".to_owned() } else { format!("{name} time-lapse.html") }
}

/// The page, and how many values it hides because they look like secrets.
pub fn page(lapse: &Lapse, path: &str, lines: &[look::Line], palette: Palette) -> (String, usize) {
    let (lapse, hidden) = without_secrets(lapse);
    (write(&lapse, path, lines, palette), hidden)
}

/// A page is made to be passed on, so it must not carry the keys a file held for a while.
fn without_secrets(lapse: &Lapse) -> (Lapse, usize) {
    let mut safe = lapse.clone();
    let mut hidden = 0;
    // A private key goes over many lines, so its lines are found where they stand together.
    let mut secret = vec![false; lapse.lines.len()];
    for version in &lapse.versions {
        let mut inside = false;
        for &line in version {
            let text = &lapse.lines[line as usize].text;
            let starts = text.contains("-----BEGIN ") && text.contains("PRIVATE KEY");
            hidden += usize::from(starts && !secret[line as usize]);
            inside |= starts;
            secret[line as usize] |= inside;
            inside &= !text.contains("-----END ");
        }
    }
    for (line, secret) in safe.lines.iter_mut().zip(secret) {
        if secret {
            line.text = HIDDEN.to_owned();
            continue;
        }
        let (text, found) = mask(&line.text);
        if found > 0 {
            line.text = text;
            hidden += found;
        }
    }
    (safe, hidden)
}

/// The whole page. Each line that ever was is written once, with its colours, and each version is
/// a list of runs of line indexes, so a long file with many edits stays small and quick to write.
/// Text that came from the file, the path or an agent only ever travels inside the JSON data, and
/// the script in the page puts it on screen with textContent alone.
fn write(lapse: &Lapse, path: &str, lines: &[look::Line], palette: Palette) -> String {
    let texts: usize = lapse.lines.iter().map(|line| line.text.len()).sum();
    let placed: usize = lapse.versions.iter().map(Vec::len).sum();
    let mut out = String::with_capacity((64 * 1024 + texts + placed * 4).min(32 * 1024 * 1024));
    out.push_str("<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    out.push_str(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'\">\n",
    );
    out.push_str("<meta name=\"color-scheme\" content=\"");
    out.push_str(if palette.dark { "dark" } else { "light" });
    out.push_str("\">\n<title>Time-lapse</title>\n<style>\n");
    write_style(&mut out, palette);
    out.push_str("</style>\n</head>\n<body>\n<main id=\"app\">\n<header>\n<h1 id=\"title\"></h1>\n");
    out.push_str("<div id=\"path\"></div>\n<p id=\"meta-row\"><span id=\"meta\"></span> <span id=\"unknown\" hidden></span></p>\n</header>\n");
    out.push_str("<div id=\"view\" aria-label=\"Code\"><div id=\"spacer\"></div></div>\n");
    out.push_str("<div id=\"controls\">\n");
    out.push_str("<button id=\"play\" type=\"button\">Play</button>\n");
    out.push_str(
        "<div id=\"scrub\" tabindex=\"0\" role=\"slider\" aria-label=\"Edit\" aria-valuemin=\"0\" aria-valuemax=\"0\" aria-valuenow=\"0\"></div>\n",
    );
    out.push_str("<div class=\"speeds\" role=\"group\" aria-label=\"Speed\">\n");
    out.push_str("<button type=\"button\" class=\"speed\" data-speed=\"1\" aria-pressed=\"true\">1x</button>\n");
    out.push_str("<button type=\"button\" class=\"speed\" data-speed=\"2\" aria-pressed=\"false\">2x</button>\n");
    out.push_str("<button type=\"button\" class=\"speed\" data-speed=\"4\" aria-pressed=\"false\">4x</button>\n");
    out.push_str("</div>\n</div>\n</main>\n");
    write_noscript(&mut out, lapse, path);
    out.push_str("<script type=\"application/json\" id=\"lapse-data\">");
    write_data(&mut out, lapse, path, lines, palette);
    out.push_str("</script>\n<script>\n");
    out.push_str(SCRIPT);
    out.push_str("\n</script>\n</body>\n</html>\n");
    out
}

/// Without scripts there is no film, so the last version stands as plain text.
fn write_noscript(out: &mut String, lapse: &Lapse, path: &str) {
    out.push_str("<noscript><style>#app{display:none}</style><main><h1>");
    page::escape(&words::file_name(path), out);
    out.push_str("</h1><p>Last version</p><pre>");
    let last = lapse.versions.len().saturating_sub(1);
    page::escape(&lapse.text(last), out);
    out.push_str("</pre></main></noscript>\n");
}

fn write_style(out: &mut String, p: Palette) {
    let colour_scheme = if p.dark { "dark" } else { "light" };
    out.push_str(&format!(
        ":root{{color-scheme:{colour_scheme};--bg:{};--raised:{};--lifted:{};--line:{};--line-strong:{};--text:{};\
         --muted:{};--faint:{};--accent:{};--added:{};--removed:{};--row:20px}}\n",
        css(p.bg),
        css(p.raised),
        css(p.lifted),
        css(p.line),
        css(p.line_strong),
        css(p.text),
        css(p.muted),
        css(p.faint),
        css(p.accent),
        css(p.added),
        css(p.removed),
    ));
    out.push_str(STYLE);
}

/// A colour as CSS understands it, keeping any transparency.
fn css(colour: Hsla) -> String {
    if colour.a >= 0.999 {
        return to_hex(colour);
    }
    let rgb = colour.to_rgb();
    let byte = |part: f32| (part.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("rgba({},{},{},{})", byte(rgb.r), byte(rgb.g), byte(rgb.b), colour.a.clamp(0.0, 1.0))
}

fn json_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            // These would let the data break out of its script tag or end the JSON string early.
            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn json_opt(out: &mut String, text: Option<String>) {
    match text {
        Some(text) => json_string(out, &text),
        None => out.push_str("null"),
    }
}

/// How many characters stand before byte `at`, so a byte range from the highlighter can be
/// cut by the script in the page, whose indexes count characters, not bytes.
fn characters_before(text: &str, at: usize) -> usize {
    text[..at].chars().count()
}

fn write_data(out: &mut String, lapse: &Lapse, path: &str, lines: &[look::Line], palette: Palette) {
    out.push_str("{\"file\":");
    json_string(out, &words::file_name(path));
    out.push_str(",\"path\":");
    json_string(out, path);
    out.push_str(",\"unknown\":");
    out.push_str(&lapse.unknown.to_string());
    out.push_str(",\"lines\":[");
    for (ix, known) in lapse.lines.iter().enumerate() {
        if ix > 0 {
            out.push(',');
        }
        // The colours of a line with something hidden in it no longer fit.
        let coloured = lines.get(ix).filter(|line| line.text.as_ref() == known.text.as_str());
        let text = known.text.as_str();
        out.push('[');
        json_string(out, text);
        out.push_str(",[");
        if let Some(coloured) = coloured {
            write_spans(out, text, coloured);
        }
        out.push_str("],");
        json_opt(out, lapse.author(ix as u32).map(|agent| css(agent_color(palette, agent))));
        out.push(']');
    }
    out.push_str("],\"versions\":[");
    if lapse.versions.is_empty() {
        out.push_str("[]");
    }
    for (ix, version) in lapse.versions.iter().enumerate() {
        if ix > 0 {
            out.push(',');
        }
        out.push('[');
        let mut runs = version.iter().peekable();
        while let Some(&start) = runs.next() {
            let mut count = 1u32;
            let mut last = start;
            while let Some(&next) = runs.peek() {
                if *next == last + 1 {
                    count += 1;
                    last = *next;
                    runs.next();
                } else {
                    break;
                }
            }
            out.push_str(&format!("[{start},{count}],"));
        }
        if !version.is_empty() {
            out.pop();
        }
        out.push(']');
    }
    out.push_str("],\"steps\":[");
    for (ix, step) in lapse.steps.iter().enumerate() {
        if ix > 0 {
            out.push(',');
        }
        let agent = lapse.agents.get(step.agent);
        let by = agent.map_or_else(String::new, |agent| words::capital(&agent.name));
        out.push_str("{\"by\":");
        json_string(out, &by);
        out.push_str(",\"title\":");
        json_string(out, agent.map_or("", |agent| agent.title.as_str()));
        out.push_str(&format!(
            ",\"at\":{},\"add\":{},\"del\":{},\"spot\":[{},{}],\"c\":",
            quoted(&words::clock(step.at)),
            step.added,
            step.removed,
            step.spot.0,
            step.spot.1
        ));
        json_string(out, &css(agent_color(palette, step.agent)));
        out.push('}');
    }
    out.push_str("]}");
}

fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    json_string(&mut out, text);
    out
}

/// One span as character indexes, a colour, a background, a weight and an italic mark.
fn write_spans(out: &mut String, text: &str, line: &look::Line) {
    let mut first = true;
    for (range, style) in &line.colours {
        if text.get(range.clone()).is_none() || range.is_empty() {
            continue;
        }
        let weight = style.font_weight.map_or(0, |weight| weight.0.round() as i32);
        let colour = style.color.map(css);
        let back = style.background_color.map(css);
        let italic = matches!(style.font_style, Some(FontStyle::Italic));
        if colour.is_none() && back.is_none() && weight == 0 && !italic {
            continue;
        }
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str(&format!("[{},{},", characters_before(text, range.start), characters_before(text, range.end)));
        json_opt(out, colour);
        out.push(',');
        json_opt(out, back);
        out.push_str(&format!(",{weight},{}]", i32::from(italic)));
    }
}

const STYLE: &str = "\
*{box-sizing:border-box}\
html,body{height:100%}\
body{margin:0;background:var(--bg);color:var(--text);\
font:14px/1.5 ui-sans-serif,system-ui,-apple-system,'Segoe UI',Roboto,'Helvetica Neue',Arial,sans-serif}\
#app{display:flex;flex-direction:column;height:100vh;height:100dvh}\
header{padding:14px 20px 10px;flex:none}\
h1{font-size:20px;line-height:1.25;margin:0;font-weight:650;overflow-wrap:anywhere}\
#path{color:var(--muted);font-size:12px;overflow-wrap:anywhere}\
#meta-row{margin:6px 0 0;color:var(--muted);font-size:13px;min-height:20px}\
#unknown{color:var(--faint);font-size:12px}\
#view{flex:1;min-height:0;overflow:auto;position:relative;border:solid var(--line);border-width:1px 0;\
font:13px/20px ui-monospace,SFMono-Regular,Menlo,Consolas,'Liberation Mono',monospace;background:var(--bg)}\
#spacer{position:relative}\
.row{position:absolute;left:0;top:0;height:var(--row);display:flex;white-space:pre;min-width:100%;\
will-change:transform,opacity}\
.row.add{background:var(--added)}\
.row.del{background:var(--removed)}\
.bar{width:3px;flex:none;background:transparent}\
.num{flex:none;text-align:right;padding-right:12px;color:var(--faint);user-select:none}\
.txt{white-space:pre}\
#controls{flex:none;display:flex;align-items:center;gap:12px;padding:10px 14px;background:var(--raised);\
border-top:1px solid var(--line)}\
button{font:inherit;font-size:13px;color:var(--text);background:var(--lifted);border:1px solid var(--line);\
border-radius:6px;padding:6px 12px;cursor:pointer}\
button:hover{border-color:var(--line-strong)}\
button:focus-visible,#scrub:focus-visible{outline:2px solid var(--accent);outline-offset:2px}\
#play{min-width:92px}\
.speeds{display:flex;gap:6px;flex:none}\
.speed[aria-pressed='true']{border-color:var(--accent);font-weight:650}\
#scrub{flex:1;min-width:80px;height:36px;display:flex;align-items:flex-end;gap:1px;cursor:pointer;touch-action:none}\
.tick{flex:1 1 0;min-width:1px;border-radius:2px 2px 0 0}\
.tick.future{opacity:.35}\
.tick.now{outline:1px solid var(--text);outline-offset:-1px}\
@media (max-width:640px){header{padding:10px 14px 8px}h1{font-size:17px}#controls{gap:8px;padding:8px 10px}\
#play{min-width:76px;padding:6px 8px}.speed{padding:6px 8px}}\
@media (prefers-reduced-motion:reduce){*{scroll-behavior:auto}}\
";

const SCRIPT: &str = r##"
(function () {
"use strict";
var data = JSON.parse(document.getElementById("lapse-data").textContent);
var reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
var ROW = 20, SPARE = 8, CHANGE = 900, HOLD = 700;
var view = document.getElementById("view");
var spacer = document.getElementById("spacer");
var titleEl = document.getElementById("title");
var pathEl = document.getElementById("path");
var metaEl = document.getElementById("meta");
var unknownEl = document.getElementById("unknown");
var playBtn = document.getElementById("play");
var scrub = document.getElementById("scrub");
var steps = data.steps || [];
var versionsData = data.versions || [];
var lines = data.lines || [];
var lastVer = Math.max(0, versionsData.length - 1);
var cache = {};
var version = reduced ? lastVer : 0;
var speed = 1, playing = false, timer = null, raf = null, anim = null, settled = null, dragging = false;
var gutter = 44;
function clamp(x, a, b) { return Math.max(a, Math.min(b, x)); }
function expand(v) {
  var c = cache[v];
  if (c) return c;
  var out = [], runs = versionsData[v] || [], i, j;
  for (i = 0; i < runs.length; i++) {
    for (j = 0; j < runs[i][1]; j++) out.push(runs[i][0] + j);
  }
  cache[v] = out;
  return out;
}
function metaText() {
  if (!steps.length) return "No edits";
  if (version === 0) return "Before the first edit";
  var s = steps[version - 1];
  if (!s) return "Before the first edit";
  var parts = ["Edit " + version + " of " + steps.length];
  if (s.by) parts.push(s.by + (s.title ? ": " + s.title : ""));
  if (s.at) parts.push(s.at);
  parts.push("+" + s.add + " \u2212" + s.del);
  return parts.join(" \u00b7 ");
}
function updateChrome() {
  document.title = data.file || "Time-lapse";
  titleEl.textContent = data.file || "";
  pathEl.textContent = data.path || "";
  metaEl.textContent = metaText();
  if (data.unknown > 0) {
    unknownEl.textContent = data.unknown === 1 ? "1 earlier edit no longer fits the file" : data.unknown + " earlier edits no longer fit the file";
    unknownEl.hidden = false;
  } else {
    unknownEl.hidden = true;
  }
  playBtn.textContent = playing ? "Pause" : "Play";
  scrub.setAttribute("aria-valuemax", String(lastVer));
  scrub.setAttribute("aria-valuenow", String(version));
  scrub.setAttribute("aria-valuetext", metaText());
  var ticks = scrub.children, i;
  for (i = 0; i < ticks.length; i++) {
    ticks[i].classList.toggle("now", i === version);
    ticks[i].classList.toggle("future", i > version);
  }
}
function calcGutter(count) {
  gutter = 22 + String(Math.max(1, count)).length * 8;
}
function plainSpan(seg) {
  var s = document.createElement("span");
  s.textContent = seg.length ? seg : " ";
  return s;
}
function buildText(entry, holder) {
  var text = entry[0] || "", spans = entry[1] || [], i;
  if (!spans.length) {
    holder.textContent = text.length ? text : " ";
    return;
  }
  var chars = Array.from(text), cur = 0;
  for (i = 0; i < spans.length; i++) {
    var sp = spans[i], a = sp[0], b = sp[1];
    if (a > cur) holder.appendChild(plainSpan(chars.slice(cur, Math.min(a, chars.length)).join("")));
    if (b > a) {
      var seg = document.createElement("span");
      seg.textContent = chars.slice(a, b).join("");
      if (sp[2]) seg.style.color = sp[2];
      if (sp[3]) seg.style.backgroundColor = sp[3];
      if (sp[4]) seg.style.fontWeight = String(sp[4]);
      if (sp[5]) seg.style.fontStyle = "italic";
      holder.appendChild(seg);
    }
    cur = Math.max(cur, b);
  }
  if (cur < chars.length) holder.appendChild(plainSpan(chars.slice(cur).join("")));
  if (!holder.firstChild) holder.textContent = " ";
}
function makeRow(lineIx, y, opacity, kind, numText) {
  var entry = lines[lineIx] || ["", [], null];
  var row = document.createElement("div");
  row.className = "row" + kind;
  row.style.transform = "translate3d(0," + (y * ROW) + "px,0)";
  if (opacity < 1) row.style.opacity = String(opacity);
  var bar = document.createElement("span");
  bar.className = "bar";
  if (entry[2]) bar.style.backgroundColor = entry[2];
  var num = document.createElement("span");
  num.className = "num";
  num.style.width = gutter + "px";
  num.textContent = numText;
  var txt = document.createElement("span");
  txt.className = "txt";
  buildText(entry, txt);
  row.appendChild(bar);
  row.appendChild(num);
  row.appendChild(txt);
  return row;
}
function makeMoves(fromV, toV) {
  var oldA = expand(fromV), newA = expand(toV), i;
  var posOld = new Int32Array(lines.length).fill(-1);
  var posNew = new Int32Array(lines.length).fill(-1);
  var mv = [], addOrder = 0;
  for (i = 0; i < oldA.length; i++) posOld[oldA[i]] = i;
  for (i = 0; i < newA.length; i++) posNew[newA[i]] = i;
  for (i = 0; i < newA.length; i++) {
    var f = posOld[newA[i]];
    mv.push({ line: newA[i], from: f, to: i, ord: f < 0 ? addOrder++ : 0 });
  }
  for (i = 0; i < oldA.length; i++) {
    if (posNew[oldA[i]] < 0) mv.push({ line: oldA[i], from: i, to: -1, ord: 0 });
  }
  return { list: mv, fromCount: oldA.length, toCount: newA.length, added: addOrder };
}
function renderMoves(p, mv) {
  var total = p >= 1 ? mv.toCount : Math.max(mv.fromCount, mv.toCount);
  spacer.style.height = (total * ROW) + "px";
  calcGutter(Math.max(1, mv.toCount));
  var top = view.scrollTop / ROW - SPARE;
  var bottom = view.scrollTop / ROW + view.clientHeight / ROW + SPARE;
  var frag = document.createDocumentFragment();
  var glideT = clamp((p - 0.1) / 0.42, 0, 1);
  var ease = glideT < 0.5 ? 4 * glideT * glideT * glideT : 1 - Math.pow(-2 * glideT + 2, 3) / 2;
  for (var i = 0; i < mv.list.length; i++) {
    var m = mv.list[i], y, op = 1, kind = "";
    if (p >= 1) {
      if (m.to < 0) continue;
      y = m.to;
      if (m.from < 0) kind = " add";
    } else if (m.from >= 0 && m.to >= 0) {
      y = m.from + (m.to - m.from) * ease;
    } else if (m.to < 0) {
      y = m.from;
      op = 1 - clamp(p / 0.35, 0, 1);
      kind = " del";
    } else {
      y = m.to;
      var st = 0.5 + 0.3 * (mv.added > 0 ? m.ord / mv.added : 0);
      op = clamp((p - st) / 0.2, 0, 1);
      kind = " add";
      if (op <= 0) continue;
    }
    if (y + 1 < top || y > bottom) continue;
    frag.appendChild(makeRow(m.line, y, op, kind, m.to >= 0 ? String(m.to + 1) : ""));
  }
  spacer.replaceChildren(frag);
}
function renderStatic() {
  var arr = expand(version);
  spacer.style.height = (arr.length * ROW) + "px";
  calcGutter(arr.length);
  var top = view.scrollTop / ROW - SPARE;
  var bottom = view.scrollTop / ROW + view.clientHeight / ROW + SPARE;
  var frag = document.createDocumentFragment();
  for (var i = 0; i < arr.length; i++) {
    if (i + 1 < top || i > bottom) continue;
    frag.appendChild(makeRow(arr[i], i, 1, "", String(i + 1)));
  }
  spacer.replaceChildren(frag);
}
function renderCurrent() {
  if (anim) return;
  if (settled) renderMoves(1, settled);
  else renderStatic();
}
function scrollToSpot(stepIx) {
  if (stepIx < 0 || stepIx >= steps.length) return;
  var spot = steps[stepIx].spot || [0, 1];
  var at = spot[0], count = Math.max(1, spot[1]);
  var total = expand(version).length;
  var visible = view.clientHeight / ROW;
  var top = view.scrollTop / ROW;
  var margin = Math.min(2, visible / 4);
  if (at >= top + margin && at + count <= top + visible - margin) return;
  var most = Math.max(0, total - visible + 1);
  var fits = count + margin * 2 <= visible;
  var target = fits ? at + count / 2 - visible / 2 : at - margin;
  view.scrollTop = clamp(target, 0, most) * ROW;
}
function clearTimer() {
  if (timer !== null) { clearTimeout(timer); timer = null; }
}
function snapAnim() {
  if (raf !== null) { cancelAnimationFrame(raf); raf = null; }
  if (anim) { settled = anim.moves; anim = null; }
}
function showVersion(to, useAnim, done) {
  to = clamp(to, 0, lastVer);
  clearTimer();
  snapAnim();
  var from = version;
  if (to === from) {
    updateChrome();
    renderCurrent();
    if (done) done();
    return;
  }
  var stepIx = to > from ? to - 1 : to;
  version = to;
  if (useAnim && !reduced && Math.abs(to - from) === 1) {
    var mv = makeMoves(from, to);
    settled = mv;
    anim = { moves: mv, start: performance.now(), dur: CHANGE / speed, done: done || null };
    renderMoves(0, mv);
    scrollToSpot(stepIx);
    updateChrome();
    var frame = function (now) {
      if (!anim) return;
      var p = (now - anim.start) / anim.dur;
      if (p >= 1) {
        var m = anim.moves, d = anim.done;
        anim = null; raf = null; settled = m;
        renderMoves(1, m);
        updateChrome();
        if (d) d();
        return;
      }
      renderMoves(p, anim.moves);
      raf = requestAnimationFrame(frame);
    };
    raf = requestAnimationFrame(frame);
  } else {
    settled = null;
    renderStatic();
    scrollToSpot(stepIx);
    updateChrome();
    if (done) done();
  }
}
function afterStep() {
  if (!playing) return;
  if (version >= lastVer) { playing = false; updateChrome(); return; }
  timer = setTimeout(function () { advance(); }, HOLD / speed);
}
function advance() {
  if (version >= lastVer) { playing = false; updateChrome(); return; }
  showVersion(version + 1, true, afterStep);
}
function play() {
  if (playing) return;
  if (version >= lastVer) showVersion(0, false, null);
  playing = true;
  updateChrome();
  advance();
}
function pause() {
  playing = false;
  clearTimer();
  snapAnim();
  updateChrome();
  renderCurrent();
}
function togglePlay() {
  if (playing) pause();
  else play();
}
function stepBy(d) {
  playing = false;
  showVersion(version + d, true, null);
}
function seek(to) {
  playing = false;
  showVersion(to, false, null);
}
(function buildTicks() {
  var largest = 1, i;
  for (i = 0; i < steps.length; i++) largest = Math.max(largest, (steps[i].add || 0) + (steps[i].del || 0));
  for (i = 0; i <= lastVer; i++) {
    var t = document.createElement("div");
    t.className = "tick";
    if (i === 0) {
      t.style.height = "4px";
      t.style.backgroundColor = "var(--line-strong)";
      t.title = "Before the first edit";
    } else {
      var s = steps[i - 1];
      var share = Math.sqrt(((s.add || 0) + (s.del || 0)) / largest);
      t.style.height = (4 + 22 * share) + "px";
      if (s.c) t.style.backgroundColor = s.c;
      t.title = (s.by || "") + ", " + (s.at || "") + ", +" + s.add + " \u2212" + s.del;
    }
    scrub.appendChild(t);
  }
})();
function seekEvent(e) {
  var r = scrub.getBoundingClientRect();
  if (r.width <= 0) return;
  var ratio = clamp((e.clientX - r.left) / r.width, 0, 1);
  seek(Math.round(ratio * lastVer));
}
scrub.addEventListener("pointerdown", function (e) {
  dragging = true;
  try { scrub.setPointerCapture(e.pointerId); } catch (err) { }
  seekEvent(e);
});
scrub.addEventListener("pointermove", function (e) { if (dragging) seekEvent(e); });
scrub.addEventListener("pointerup", function () { dragging = false; });
scrub.addEventListener("pointercancel", function () { dragging = false; });
playBtn.addEventListener("click", togglePlay);
var speedBtns = document.querySelectorAll(".speed");
for (var sb = 0; sb < speedBtns.length; sb++) {
  speedBtns[sb].addEventListener("click", function (e) {
    speed = parseInt(e.currentTarget.getAttribute("data-speed"), 10) || 1;
    for (var j = 0; j < speedBtns.length; j++) {
      speedBtns[j].setAttribute("aria-pressed", speedBtns[j] === e.currentTarget ? "true" : "false");
    }
  });
}
document.addEventListener("keydown", function (e) {
  var t = e.target;
  if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.tagName === "SELECT" || t.isContentEditable)) return;
  if (e.key === " ") {
    if (t && t.closest && t.closest("button")) return;
    e.preventDefault();
    togglePlay();
  } else if (e.key === "ArrowLeft") {
    e.preventDefault();
    stepBy(-1);
  } else if (e.key === "ArrowRight") {
    e.preventDefault();
    stepBy(1);
  } else if (e.key === "Home") {
    e.preventDefault();
    seek(0);
  } else if (e.key === "End") {
    e.preventDefault();
    seek(lastVer);
  }
});
function sizeSpacer() {
  var widest = 0, i;
  for (i = 0; i < lines.length; i++) widest = Math.max(widest, (lines[i][0] || "").length);
  var need = gutter + 3 + widest * 8.5 + 24;
  spacer.style.width = Math.max(view.clientWidth, need) + "px";
}
view.addEventListener("scroll", function () { if (!anim) renderCurrent(); }, { passive: true });
window.addEventListener("resize", function () { sizeSpacer(); renderCurrent(); });
sizeSpacer();
renderStatic();
updateChrome();
if (!reduced && steps.length) {
  playing = true;
  updateChrome();
  timer = setTimeout(function () { advance(); }, HOLD / speed);
}
})();
"##;

#[cfg(test)]
mod tests {
    use gpui_kit::{FontWeight, HighlightStyle};

    use super::*;
    use banyan_client::Id;
    use banyan_client::insight::lapse::Step;

    const EVIL: &str = "</script><script>alert(1)</script> & \"quoted\" \u{2028}\u{2029} caf\u{e9} \u{1f600}";

    fn palette() -> Palette {
        crate::theme::SCHEMES[0].palette(true)
    }

    fn known(text: &str, step: Option<u32>) -> banyan_client::insight::lapse::Line {
        banyan_client::insight::lapse::Line { text: text.to_owned(), step }
    }

    fn actor(name: &str, title: &str) -> banyan_client::insight::why::Agent {
        banyan_client::insight::why::Agent {
            session: Id::from("session".to_owned()),
            name: name.to_owned(),
            title: title.to_owned(),
        }
    }

    fn plain(lapse: &Lapse) -> Vec<look::Line> {
        lapse.lines.iter().map(|line| look::plain(&line.text)).collect()
    }

    fn sample() -> Lapse {
        Lapse {
            agents: vec![actor("coder</script>", "Fix & polish\u{2028}now"), actor("reviewer", "Check it")],
            steps: vec![
                Step { agent: 0, at: 0.0, added: 1, removed: 1, spot: (1, 1) },
                Step { agent: 1, at: 60_000.0, added: 1, removed: 0, spot: (3, 1) },
            ],
            lines: vec![
                known("first", None),
                known(EVIL, Some(0)),
                known("third", None),
                known("added later http://example.com/page", Some(1)),
                known("removed later", Some(0)),
            ],
            versions: vec![vec![0, 4, 2], vec![0, 1, 2], vec![0, 1, 2, 3]],
            unknown: 0,
        }
    }

    fn data_of(html: &str) -> &str {
        let start = "<script type=\"application/json\" id=\"lapse-data\">";
        let from = html.find(start).unwrap() + start.len();
        let to = html[from..].find("</script>").unwrap() + from;
        &html[from..to]
    }

    fn data(html: &str) -> serde_json::Value {
        serde_json::from_str(data_of(html)).unwrap()
    }

    #[test]
    fn file_text_cannot_break_out_of_the_data_and_round_trips() {
        let lapse = sample();
        let (html, _) = page(&lapse, "src/evil & <name>.rs", &plain(&lapse), palette());
        // Only the data tag and the player tag close. Nothing the file held added another.
        assert_eq!(html.matches("</script>").count(), 2);
        assert!(!html.contains("<script>alert"));
        assert!(!html.contains("innerHTML"));
        assert!(html.contains("\\u003c/script\\u003e"), "the closing tag is escaped in the data");
        let data = data(&html);
        assert_eq!(data["file"], "evil & <name>.rs");
        assert_eq!(data["path"], "src/evil & <name>.rs");
        assert_eq!(data["lines"][1][0], EVIL);
        assert_eq!(data["steps"][0]["by"], "Coder</script>");
        assert_eq!(data["steps"][0]["title"], "Fix & polish\u{2028}now");
    }

    #[test]
    fn every_version_comes_back_from_its_runs() {
        for lapse in [
            sample(),
            Lapse {
                agents: Vec::new(),
                steps: vec![Step { agent: 0, at: 0.0, added: 1, removed: 0, spot: (0, 1) }],
                lines: vec![known("only line", Some(0))],
                versions: vec![Vec::new(), vec![0]],
                unknown: 0,
            },
        ] {
            let (html, _) = page(&lapse, "a.txt", &plain(&lapse), palette());
            let data = data(&html);
            let texts: Vec<&str> =
                data["lines"].as_array().unwrap().iter().map(|line| line[0].as_str().unwrap()).collect();
            for (version, runs) in data["versions"].as_array().unwrap().iter().enumerate() {
                let mut rebuilt = String::new();
                for run in runs.as_array().unwrap() {
                    let pair = run.as_array().unwrap();
                    let (start, count) = (pair[0].as_u64().unwrap(), pair[1].as_u64().unwrap());
                    for at in start..start + count {
                        rebuilt += texts[at as usize];
                        rebuilt.push('\n');
                    }
                }
                assert_eq!(rebuilt, lapse.text(version), "version {version}");
            }
        }
    }

    #[test]
    fn a_line_in_fifty_versions_is_written_once() {
        let mut lines = vec![known("shared-line-xyz", None)];
        let mut versions = Vec::new();
        for version in 0..50u32 {
            lines.push(known(&format!("line of version {version}"), Some(version)));
            versions.push(vec![0, version + 1]);
        }
        let lapse = Lapse {
            agents: vec![actor("coder", "Work")],
            steps: (0..49)
                .map(|ix| Step { agent: 0, at: f64::from(ix) * 1000.0, added: 1, removed: 1, spot: (1, 1) })
                .collect(),
            lines,
            versions,
            unknown: 0,
        };
        let (html, _) = page(&lapse, "shared.txt", &plain(&lapse), palette());
        assert_eq!(data_of(&html).matches("shared-line-xyz").count(), 1);
    }

    #[test]
    fn the_page_asks_for_nothing_from_elsewhere() {
        let lapse = sample();
        let (html, _) = page(&lapse, "a.txt", &plain(&lapse), palette());
        // The one address the file itself holds, once in the data and once in the plain text fallback.
        assert_eq!(html.matches("http://example.com/page").count(), 2);
        assert_eq!(html.matches("http://").count(), 2);
        assert_eq!(html.matches("https://").count(), 0);
        assert!(html.contains(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'\">"
        ));
    }

    #[test]
    fn keys_a_file_held_for_a_while_stay_out() {
        let key = ["-----BEGIN PRIVATE KEY-----", "MIIEvQIBADANBgkqhkiG9w0", "-----END PRIVATE KEY-----"];
        let token = format!("const token = \"ghp_{}\"", "a1B2".repeat(9));
        let texts = ["import fs", key[0], key[1], key[2], token.as_str(), "done()"];
        let lapse = Lapse {
            agents: Vec::new(),
            steps: Vec::new(),
            lines: texts.iter().map(|text| known(text, None)).collect(),
            versions: vec![vec![0, 1, 2, 3, 4, 5], vec![0, 5]],
            unknown: 0,
        };
        let (html, hidden) = page(&lapse, "a.ts", &plain(&lapse), palette());
        assert_eq!(hidden, 2);
        assert!(!html.contains("MIIEvQ") && !html.contains("a1B2"));
        assert!(html.contains("import fs") && html.contains("done()"));
    }

    #[test]
    fn a_colour_range_stays_on_its_characters() {
        let text = "caf\u{e9} \u{1f600} end";
        let lapse = Lapse {
            agents: Vec::new(),
            steps: Vec::new(),
            lines: vec![known(text, None)],
            versions: vec![vec![0]],
            unknown: 0,
        };
        let mut line = look::plain(text);
        let at = text.find('\u{1f600}').unwrap();
        line.colours = vec![(
            at..at + '\u{1f600}'.len_utf8(),
            HighlightStyle { color: Some(palette().coral), font_weight: Some(FontWeight::BOLD), ..Default::default() },
        )];
        let (html, _) = page(&lapse, "a.txt", &[line], palette());
        let data = data(&html);
        let span = &data["lines"][0][1][0];
        assert_eq!(span[2], css(palette().coral));
        assert_eq!(span[4], 700);
        let chars: Vec<char> = text.chars().collect();
        let marked: String =
            chars[span[0].as_u64().unwrap() as usize..span[1].as_u64().unwrap() as usize].iter().collect();
        assert_eq!(marked, "\u{1f600}");
    }

    #[test]
    fn the_demo_file_has_all_its_lines_and_versions() {
        let path = "src/auth/passkey-routes.ts";
        let story = banyan_client::insight::lapse::demo(path, 1_700_000_000_000.0, &[]).unwrap();
        assert!(!story.steps.is_empty());
        let theme = gpui_kit::component::highlighter::HighlightTheme::default_dark();
        let lines = crate::views::lapse::colour(&story, path, &theme);
        let (html, _) = page(&story, path, &lines, palette());
        assert!(html.contains("passkey-routes.ts"));
        let data = data(&html);
        assert_eq!(data["versions"].as_array().unwrap().len(), story.versions.len());
        assert_eq!(data["lines"].as_array().unwrap().len(), story.lines.len());
    }
}
