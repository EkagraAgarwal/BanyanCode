//! The story as one HTML file that needs nothing else: no scripts, no network, no other files.

use super::mask::mask;
use super::words::{Line, Mark, capital, many, span};
use super::{Change, Chapter, Quote, Story, Strip, Tone};
use crate::model::{Millis, Outcome};

/// Lines of one diff before the rest is left out.
const DIFF_LINES: usize = 400;

pub struct Page {
    pub html: String,
    /// How many values looked like secrets and were replaced.
    pub hidden: usize,
}

/// A name for the file, made from the title.
pub fn file_name(story: &Story) -> String {
    let words = mask(&story.title).0.to_lowercase();
    let mut name = String::new();
    for c in words.chars() {
        if c.is_ascii_alphanumeric() {
            name.push(c);
        } else if !name.ends_with('-') && !name.is_empty() {
            name.push('-');
        }
        if name.len() >= 60 {
            break;
        }
    }
    let name = name.trim_matches('-');
    if name.is_empty() { "session-story.html".into() } else { format!("{name}-story.html") }
}

/// Writes the page. Without `code` the diffs stay out.
pub fn html(story: &Story, code: bool) -> Page {
    let mut page = Writer { out: String::with_capacity(64 * 1024), hidden: 0, code };
    page.write(story);
    Page { html: page.out, hidden: page.hidden }
}

struct Writer {
    out: String,
    hidden: usize,
    code: bool,
}

impl Writer {
    fn raw(&mut self, html: &str) {
        self.out.push_str(html);
    }

    /// Text from the session. Every string that is not ours goes through here.
    fn text(&mut self, text: &str) {
        let (text, hidden) = mask(text);
        self.hidden += hidden;
        escape(&text, &mut self.out);
    }

    fn write(&mut self, story: &Story) {
        self.raw("<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
        self.raw("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
        self.raw(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\n",
        );
        self.raw("<meta name=\"color-scheme\" content=\"light dark\">\n<title>");
        self.text(&story.title);
        self.raw("</title>\n<style>\n");
        self.raw(STYLE);
        self.raw("</style>\n</head>\n<body>\n<main>\n<header>\n<p class=\"kind\">The story of a session</p>\n<h1>");
        self.text(&story.title);
        self.raw("</h1>\n<p class=\"lead\">");
        self.line(&story.summary);
        self.raw("</p>\n<dl>");
        self.fact("Began", &date(story.from));
        self.fact(if story.running { "Running for" } else { "Took" }, &span(story.to - story.from));
        self.fact("Cost", &money(story.cost));
        self.fact("Agents", &story.cast.len().to_string());
        let state = match story.outcome {
            _ if story.running => "Still running",
            Some(Outcome::Succeeded) => "Finished",
            Some(Outcome::Failed) => "Failed",
            Some(Outcome::Interrupted) => "Stopped",
            None => "No end reported",
        };
        self.fact("State", state);
        self.raw("</dl>\n");
        self.strip(&story.strip);
        self.raw("</header>\n");
        if story.partial {
            self.raw("<p class=\"note\">Older messages were not loaded when this page was made, so the beginning may be missing.</p>\n");
        }
        if story.chapters.len() > 2 {
            self.raw("<nav aria-label=\"Chapters\"><ol>");
            for (ix, chapter) in story.chapters.iter().enumerate() {
                self.raw(&format!("<li class=\"{}\"><a href=\"#c{}\">", class(chapter.tone), ix + 1));
                self.text(&chapter.title);
                self.raw("</a></li>");
            }
            self.raw("</ol></nav>\n");
        }
        for (ix, chapter) in story.chapters.iter().enumerate() {
            self.chapter(story, ix + 1, chapter);
        }
        if !story.ending.is_empty() {
            self.raw("<section class=\"ending\">\n<h2>");
            self.raw(if story.running { "Where it stands" } else { "How it ended" });
            self.raw("</h2>\n<p>");
            for (ix, line) in story.ending.iter().enumerate() {
                self.raw(if ix > 0 { " " } else { "" });
                self.line(line);
            }
            self.raw("</p>\n</section>\n");
        }
        self.raw("<footer>\n<p>Written by BanyanCode from the transcript of the session. No model was asked. Quotes are copied word for word, though long ones are cut short.</p>\n");
        if story.unplaced > 0.0 {
            let rest = money(story.unplaced);
            self.raw(&format!(
                "<p>{rest} of the cost belongs to no step in the transcript, so no chapter shows it.</p>\n"
            ));
        }
        if !self.code && !story.files.is_empty() {
            self.raw("<p>The code changes were left out of this page.</p>\n");
        }
        if self.hidden > 0 {
            let line = format!(
                "<p>{} that looked like a secret {} hidden.</p>\n",
                capital(&many(self.hidden, "value")),
                if self.hidden == 1 { "was" } else { "were" }
            );
            self.raw(&line);
        }
        self.raw("</footer>\n</main>\n</body>\n</html>\n");
    }

    fn fact(&mut self, name: &str, value: &str) {
        self.raw(&format!("<div><dt>{name}</dt><dd>"));
        self.text(value);
        self.raw("</dd></div>");
    }

    fn chapter(&mut self, story: &Story, number: usize, chapter: &Chapter) {
        self.raw(&format!("<section class=\"chapter {}\" id=\"c{number}\">\n", class(chapter.tone)));
        self.raw(&format!("<p class=\"meta\"><span class=\"tone\">{}</span> ", chapter.tone.label()));
        self.raw(&match chapter.from - story.from {
            since if since < 1_000.0 => "at the start".to_owned(),
            since => format!("{} in", span(since)),
        });
        self.raw(&format!(", took {}", span(chapter.to - chapter.from)));
        if let Some(cost) = chapter.cost {
            self.raw(&format!(", {}", money(cost)));
        }
        let names: Vec<&str> =
            chapter.who.iter().filter_map(|ix| story.cast.get(*ix)).map(|actor| actor.name.as_str()).collect();
        self.raw(", ");
        self.text(&names.join(", "));
        self.raw(&format!("</p>\n<h2><a href=\"#c{number}\">"));
        self.text(&chapter.title);
        self.raw("</a></h2>\n");
        if let Some(asked) = &chapter.asked {
            self.quote(asked, "asked");
        }
        if !chapter.prose.text.is_empty() {
            self.raw("<p>");
            self.line(&chapter.prose);
            self.raw("</p>\n");
        }
        for quote in &chapter.quotes {
            self.quote(quote, "said");
        }
        if let Some(turning) = &chapter.turning {
            self.raw("<p class=\"turning\"><strong>Turning point:</strong> ");
            self.line(&turning.text);
            self.raw("</p>\n");
        }
        if !chapter.files.is_empty() {
            self.raw("<div class=\"files\">\n");
            chapter.files.iter().for_each(|file| self.file(file));
            self.raw("</div>\n");
        }
        if chapter.open {
            self.raw("<p class=\"note\">This was still going on when the page was made.</p>\n");
        }
        self.raw("</section>\n");
    }

    fn quote(&mut self, quote: &Quote, class: &str) {
        self.raw(&format!("<figure class=\"{class}\"><figcaption>"));
        self.text(&quote.by);
        self.raw("</figcaption><blockquote>");
        self.prose(&quote.text);
        self.raw("</blockquote></figure>\n");
    }

    /// A quote, with the parts between backticks set as code.
    fn prose(&mut self, text: &str) {
        // Masked as a whole, since a secret may stand across a backtick.
        let (text, hidden) = mask(text);
        self.hidden += hidden;
        for (ix, piece) in text.split('`').enumerate() {
            let code = ix % 2 == 1;
            self.raw(if code { "<code>" } else { "" });
            escape(piece, &mut self.out);
            self.raw(if code { "</code>" } else { "" });
        }
    }

    fn line(&mut self, line: &Line) {
        let mut at = 0;
        for (range, mark) in &line.marks {
            let (Some(before), Some(marked)) = (line.text.get(at..range.start), line.text.get(range.clone())) else {
                continue;
            };
            self.text(before);
            let tag = if *mark == Mark::Code { "code" } else { "q" };
            // The browser draws the quotation marks of a q.
            let marked = if *mark == Mark::Quote { marked.trim_matches(['\u{201c}', '\u{201d}']) } else { marked };
            self.raw(&format!("<{tag}>"));
            self.text(marked);
            self.raw(&format!("</{tag}>"));
            at = range.end;
        }
        self.text(line.text.get(at..).unwrap_or_default());
    }

    fn file(&mut self, file: &Change) {
        let patches: &[String] = if self.code { &file.patches } else { &[] };
        let open = if patches.is_empty() { "<div class=\"file\">" } else { "<details><summary>" };
        self.raw(open);
        self.raw("<code>");
        self.text(&file.path);
        self.raw("</code>");
        for (count, class, sign) in [(file.additions, "add", "+"), (file.deletions, "del", "\u{2212}")] {
            if count > 0 {
                self.raw(&format!(" <span class=\"{class}\">{sign}{count}</span>"));
            }
        }
        if patches.is_empty() {
            self.raw("</div>\n");
            return;
        }
        self.raw("</summary>");
        for patch in patches {
            self.diff(patch);
        }
        self.raw("</details>\n");
    }

    fn diff(&mut self, patch: &str) {
        let (patch, hidden) = mask(patch);
        self.hidden += hidden;
        self.raw("<pre>");
        let header = |line: &&str| {
            !(line.starts_with("Index: ")
                || line.starts_with("====")
                || line.starts_with("--- ")
                || line.starts_with("+++ "))
        };
        let lines: Vec<&str> = patch.lines().filter(header).collect();
        for line in lines.iter().take(DIFF_LINES) {
            let class = match line.chars().next() {
                Some('+') => "add",
                Some('-') => "del",
                Some('@') => "hunk",
                _ => "same",
            };
            self.raw(&format!("<span class=\"{class}\">"));
            escape(line, &mut self.out);
            self.raw("\n</span>");
        }
        if lines.len() > DIFF_LINES {
            self.raw(&format!("<span class=\"hunk\">{} more lines left out</span>", lines.len() - DIFF_LINES));
        }
        self.raw("</pre>");
    }

    fn strip(&mut self, strip: &Strip) {
        const SHOWN: usize = 12;
        if strip.lanes.is_empty() {
            return;
        }
        self.raw("<figure class=\"strip\"><figcaption>Who was at work, from start to end</figcaption>\n");
        for lane in strip.lanes.iter().take(SHOWN) {
            self.raw("<div><span>");
            self.text(&lane.name);
            self.raw("</span><svg viewBox=\"0 0 1000 12\" preserveAspectRatio=\"none\" role=\"img\" aria-label=\"Stretches of work\">");
            for cut in &strip.cuts {
                self.raw(&format!("<rect class=\"cut\" x=\"{:.1}\" y=\"0\" width=\"2\" height=\"12\"/>", cut * 1000.0));
            }
            for (from, to) in &lane.spans {
                let (x, width) = (from * 1000.0, ((to - from) * 1000.0).max(3.0));
                self.raw(&format!("<rect class=\"work\" x=\"{x:.1}\" y=\"2\" width=\"{width:.1}\" height=\"8\"/>"));
            }
            for at in &lane.failures {
                self.raw(&format!("<rect class=\"fail\" x=\"{:.1}\" y=\"0\" width=\"3\" height=\"12\"/>", at * 1000.0));
            }
            self.raw("</svg></div>\n");
        }
        let more = strip.lanes.len().saturating_sub(SHOWN);
        if more > 0 {
            self.raw(&format!("<p>{} not shown.</p>\n", capital(&many(more, "more agent"))));
        }
        if strip.lanes.iter().any(|lane| !lane.failures.is_empty()) {
            self.raw("<p><i class=\"fail\"></i> A call that failed.</p>\n");
        }
        if !strip.cuts.is_empty() {
            self.raw("<p><i class=\"cut\"></i> A long silence, cut short.</p>\n");
        }
        self.raw("</figure>\n");
    }
}

pub fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            // Control characters are not allowed in HTML, and direction marks can make code read as something else.
            c if c.is_control() && !matches!(c, '\n' | '\t') => {}
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {}
            c => out.push(c),
        }
    }
}

fn class(tone: Tone) -> &'static str {
    match tone {
        Tone::Asked => "asked",
        Tone::Looked => "looked",
        Tone::Changed => "changed",
        Tone::Checked => "checked",
        Tone::Recovered => "recovered",
        Tone::Failed => "failed",
        Tone::Handed | Tone::Said => "spoke",
    }
}

pub fn money(dollars: f64) -> String {
    match dollars {
        d if d <= 0.0 => "$0.00".into(),
        d if d < 0.01 => format!("${d:.4}"),
        d => format!("${d:.2}"),
    }
}

/// "28 December 2026, 18:34 UTC". The reader may be in another time zone, so it says which one.
pub fn date(at: Millis) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    if !at.is_finite() || at <= 0.0 {
        return "Unknown".into();
    }
    let minutes = (at / 60_000.0) as i64;
    let (days, minute) = (minutes.div_euclid(1440), minutes.rem_euclid(1440));
    // Days to a calendar date, counted in eras of 400 years that start in March.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * part + 2) / 5 + 1;
    let month = if part < 10 { part + 3 } else { part - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let name = MONTHS.get((month - 1) as usize).copied().unwrap_or_default();
    format!("{day} {name} {year}, {:02}:{:02} UTC", minute / 60, minute % 60)
}

const STYLE: &str = "\
:root{--bg:#fdfdfc;--text:#1d1d1b;--muted:#5f5f5a;--line:#dededa;--soft:#f3f3f0;--add:#1f6b3a;--addbg:#e7f4ea;--del:#a3352c;--delbg:#fbeae8;\
--asked:#1f5fc4;--looked:#2f6b85;--changed:#2c7a45;--checked:#5b6b1c;--recovered:#8a5b10;--failed:#b03a30;--spoke:#6b6b65}
@media (prefers-color-scheme:dark){:root{--bg:#171716;--text:#ebebe7;--muted:#a3a39c;--line:#363633;--soft:#21211f;--add:#8fd49c;--addbg:#1c2c20;--del:#f0998f;--delbg:#331f1d;\
--asked:#86b4ff;--looked:#8fb8cc;--changed:#7cc38a;--checked:#c0cf78;--recovered:#e0b15c;--failed:#ec8075;--spoke:#b5b5ae}}
*{box-sizing:border-box}
html{scroll-behavior:smooth;-webkit-text-size-adjust:100%}
@media (prefers-reduced-motion:reduce){html{scroll-behavior:auto}}
body{margin:0;background:var(--bg);color:var(--text);font:17px/1.6 ui-sans-serif,system-ui,-apple-system,'Segoe UI',Roboto,'Helvetica Neue',Arial,sans-serif}
main{max-width:44rem;margin:0 auto;padding:3.5rem 1.25rem 4rem}
h1{font-size:2rem;line-height:1.2;margin:.2rem 0 .8rem;font-weight:650;letter-spacing:-.01em;overflow-wrap:anywhere}
h2{font-size:1.3rem;line-height:1.3;margin:.1rem 0 .7rem;font-weight:620;overflow-wrap:anywhere}
h2 a{color:inherit;text-decoration:none}
h2 a:hover{text-decoration:underline}
p{margin:.6rem 0;overflow-wrap:anywhere}
a{color:var(--asked)}
code{font:.87em/1.5 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;background:var(--soft);padding:.1em .35em;border-radius:4px;overflow-wrap:anywhere}
.kind,.meta,figcaption,footer,.note,dt{color:var(--muted);font-size:.85rem}
.kind,.meta{margin:0}
.lead{font-size:1.15rem}
dl{display:flex;flex-wrap:wrap;gap:.6rem 2rem;margin:1.2rem 0;padding:.9rem 0;border:solid var(--line);border-width:1px 0}
dt,dd{margin:0}
dd{font-weight:550}
.strip{margin:1.4rem 0 0}
.strip div{display:grid;grid-template-columns:8.5rem 1fr;gap:.8rem;align-items:center;font-size:.85rem}
.strip div span{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.strip svg{width:100%;height:12px;background:var(--soft);display:block}
.strip p{font-size:.8rem;color:var(--muted);margin:.3rem 0 0}
.strip i{display:inline-block;width:3px;height:.8em;margin-right:.4em;vertical-align:-.05em}
.work{fill:var(--looked)}
rect.fail{fill:var(--failed)}
rect.cut{fill:var(--muted)}
i.fail{background:var(--failed)}
i.cut{background:var(--muted)}
nav{margin:2rem 0 0;padding:1rem 1.2rem;background:var(--soft);border-radius:8px}
nav ol{margin:0;padding-left:1.4rem}
nav a{color:var(--text)}
.asked{--c:var(--asked)}.looked{--c:var(--looked)}.changed{--c:var(--changed)}.checked{--c:var(--checked)}.recovered{--c:var(--recovered)}.failed{--c:var(--failed)}.spoke{--c:var(--spoke)}
nav li::marker{color:var(--c);font-weight:600}
section{margin-top:2.4rem}
.chapter{border-left:2px solid var(--line);padding-left:1.3rem;position:relative}
.chapter::before{content:'';position:absolute;left:-6px;top:.45rem;width:10px;height:10px;border-radius:50%;background:var(--c)}
.tone{color:var(--c);font-weight:600;margin-right:.35rem}
figure{margin:.9rem 0}
blockquote{margin:.1rem 0 0;padding-left:.9rem;border-left:3px solid var(--line)}
figure.asked blockquote{border-color:var(--asked)}
.turning{border:1px solid var(--line);border-radius:8px;padding:.6rem .8rem}
.files{margin-top:.9rem;font-size:.92rem}
.file,summary{padding:.25rem 0}
.file{padding-left:1.1rem}
summary{cursor:pointer}
summary:focus-visible,a:focus-visible{outline:2px solid var(--asked);outline-offset:2px;border-radius:4px}
.add{color:var(--add)}.del{color:var(--del)}.hunk{color:var(--muted)}
pre{margin:.3rem 0 .8rem;padding:.7rem 0;border:1px solid var(--line);border-radius:8px;overflow-x:auto;font:.8rem/1.5 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;tab-size:4}
pre span{display:block;padding:0 .8rem;min-width:max-content}
pre .add{background:var(--addbg)}pre .del{background:var(--delbg)}
.ending{border-top:1px solid var(--line);padding-top:1.6rem}
footer{margin-top:2.4rem;padding-top:1rem;border-top:1px solid var(--line)}
@media (max-width:480px){body{font-size:16px}main{padding-top:2rem}.strip div{grid-template-columns:6rem 1fr}}
@media print{:root{--bg:#fff;--text:#000;--muted:#444;--line:#bbb;--soft:#f4f4f2;--add:#1f6b3a;--addbg:#eef7f0;--del:#a3352c;--delbg:#fbf0ef;\
--asked:#1f5fc4;--looked:#2f6b85;--changed:#2c7a45;--checked:#5b6b1c;--recovered:#8a5b10;--failed:#b03a30;--spoke:#6b6b65}
body{font-size:10.5pt}main{max-width:none;padding:0}nav{display:none}h2,.meta,summary{break-after:avoid}figure,.turning{break-inside:avoid}
pre{white-space:pre-wrap;overflow:visible}pre span{min-width:0;overflow-wrap:anywhere}rect,pre span,.chapter::before{print-color-adjust:exact;-webkit-print-color-adjust:exact}}
";
