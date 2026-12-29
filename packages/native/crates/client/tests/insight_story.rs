use banyan_client::insight::case::{Case, Record};
use banyan_client::insight::sample;
use banyan_client::insight::story::mask::{HIDDEN, mask};
use banyan_client::insight::story::words::{clip, opening, sentences, span};
use banyan_client::insight::story::{Story, Tone, page, tell};
use banyan_client::*;
use serde_json::{Value, json};

const NOW: f64 = 1_790_000_000_000.0;
const MINUTE: f64 = 60_000.0;

fn titles(story: &Story) -> Vec<&str> {
    story.chapters.iter().map(|chapter| chapter.title.as_str()).collect()
}

fn ending(story: &Story) -> String {
    story.ending.iter().map(|line| line.text.as_str()).collect::<Vec<_>>().join(" ")
}

/// A lead with one step per list of calls, a minute apart.
struct Script {
    record: Record,
    at: f64,
}

impl Script {
    fn new(request: &str) -> Self {
        let mut record = sample::history(NOW).remove(4).records.remove(0);
        record.info.outcome = Some(Outcome::Succeeded);
        record.info.cost = 0.0;
        record.messages.clear();
        let mut script = Self { record, at: NOW };
        script.user(request);
        script
    }

    fn push(&mut self, body: MessageBody, took: f64) {
        let id = format!("msg_{}", self.record.messages.len());
        let time = MessageTime { created: self.at, streamed: None, completed: Some(self.at + took) };
        self.record.messages.push(Message { id: id.as_str().into(), time, body });
        self.at += took + 1_000.0;
        self.record.info.time.idle = Some(self.at);
        self.record.info.time.updated = self.at;
    }

    fn user(&mut self, text: &str) {
        self.push(MessageBody::User { text: text.into(), files: Vec::new() }, 0.0);
    }

    fn step(&mut self, calls: &[(&str, Value, Value, &str)], say: &str) {
        let mut content: Vec<Part> = calls
            .iter()
            .enumerate()
            .map(|(ix, (name, input, metadata, output))| {
                let at = self.at + ix as f64 * 1_000.0;
                let output = vec![ToolContent::Text { text: (*output).into() }];
                let state = ToolState::Completed { input: input.clone(), content: output, metadata: metadata.clone() };
                let time = PartTime { created: at, ran: None, completed: Some(at + 900.0) };
                Part::Tool(Box::new(ToolPart { id: format!("call_{at}"), name: (*name).into(), state, time }))
            })
            .collect();
        if !say.is_empty() {
            content.push(Part::Text { text: say.into() });
        }
        self.record.info.cost += 0.01;
        self.push(MessageBody::Assistant(Assistant { content, cost: Some(0.01), ..Default::default() }), 20_000.0);
    }

    fn edit(&mut self, path: &str) {
        self.step(&[("edit", json!({"path": path, "oldString": "a", "newString": "b"}), json!({}), "")], "");
    }

    fn run(&mut self, command: &str, code: i64, output: &str) {
        self.step(&[("shell", json!({"command": command}), json!({"exit": code}), output)], "");
    }

    fn story(self) -> Story {
        let moment = self.at + 1.0;
        tell(&Case { records: vec![self.record] }, moment)
    }
}

#[test]
fn chapters_follow_what_happened() {
    let stories: Vec<Story> = sample::history(NOW).iter().map(|case| tell(case, NOW)).collect();
    assert_eq!(
        titles(&stories[0]),
        [
            "The request, split between a scout and a coder",
            "A scout set out to trace how a hold turns into a booking",
            "The first fix did not hold",
            "It took three tries",
            "Checked, and handed back",
        ]
    );
    let fix = &stories[0].chapters[2];
    assert_eq!(fix.tone, Tone::Recovered);
    assert_eq!(
        fix.prose.text,
        "Meanwhile, the coder read holds.ts and changed it. bun run typecheck failed with \u{201c}Expected 2 arguments, \
         but got 3\u{201d}. It then changed availability.ts, and the same check passed a minute later."
    );
    assert!(fix.turning.as_ref().is_some_and(|turning| turning.text.text.contains("availability.ts")));
    assert_eq!(
        titles(&stories[1])[1..],
        ["Changes to schema.prisma and holds.ts", "A new holds.spec.ts, and the tests passed"]
    );
    assert_eq!(titles(&stories[4]), ["The request, and the first changes"]);
}

#[test]
fn a_report_that_disagrees_with_the_last_check_stands_next_to_it() {
    let story = tell(&sample::history(NOW)[2], NOW);
    assert_eq!(titles(&story)[1], "Four tries, and it still failed");
    let last = story.chapters.last().unwrap();
    assert!(last.quotes[0].text.contains("All tests pass"));
    assert!(last.prose.text.contains("webhooks.spec.ts, had failed a minute earlier."), "{}", last.prose.text);
    assert!(ending(&story).contains("ended in failure"));
    assert!(ending(&story).ends_with("webhooks.spec.ts, failed."));
}

#[test]
fn unchecked_work_is_called_that() {
    let story = tell(&sample::history(NOW)[4], NOW);
    assert!(ending(&story).contains("was stopped after a minute"));
    assert!(ending(&story).contains("No test, build or other check ran"));

    let mut script = Script::new("Fix the crash");
    script.edit("src/a.rs");
    script.run("cargo test", 0, "ok");
    script.edit("src/b.rs");
    assert!(ending(&script.story()).ends_with("cargo test, passed. One edit came after it."));

    let mut case = sample::history(NOW).remove(3);
    case.records[1].messages.clear();
    assert!(ending(&tell(&case, NOW)).ends_with("The steps of one agent are not loaded, so no chapter tells of them."));
}

#[test]
fn every_story_holds_together() {
    let mut cases = sample::cases(NOW);
    cases.extend(sample::cases(NOW).into_iter().take(6).map(|case| {
        let (from, to) = case.span().unwrap_or_default();
        case.at(from + (to - from) * 0.5)
    }));
    for case in &cases {
        let story = tell(case, NOW + 1e9);
        assert!(!story.chapters.is_empty(), "{}", story.title);
        assert!(story.chapters.windows(2).all(|pair| pair[0].from <= pair[1].from));
        let placed: f64 = story.chapters.iter().filter_map(|chapter| chapter.cost).sum();
        let spent: f64 = case.records.iter().flat_map(Record::assistants).filter_map(|(_, step)| step.cost).sum();
        assert!((placed - spent).abs() < 1e-9, "every step belongs to one chapter: {placed} {spent}");
        for chapter in &story.chapters {
            assert!(chapter.from <= chapter.to && !chapter.who.is_empty() && !chapter.title.is_empty());
            let lines = [&chapter.prose].into_iter().chain(chapter.turning.as_ref().map(|turning| &turning.text));
            for line in lines.chain(&story.ending).chain([&story.summary]) {
                let text = &line.text;
                assert!(!text.contains("  ") && !text.contains("..") && !text.contains(" ."), "{text}");
                assert!(!text.contains('\u{2014}') && !text.contains(" ,") && !text.contains("``"), "{text}");
                assert!(line.marks.iter().all(|(range, _)| text.get(range.clone()).is_some()), "{text}");
            }
            assert!(chapter.prose.text.is_empty() || chapter.prose.text.ends_with('.'), "{}", chapter.prose.text);
            for quote in chapter.quotes.iter().chain(&chapter.asked) {
                assert!(!quote.text.is_empty() && !quote.text.contains("```"));
            }
        }
    }
}

#[test]
fn quotes_are_the_words_that_were_written() {
    for case in sample::cases(NOW) {
        let said: String = case
            .records
            .iter()
            .flat_map(|record| &record.messages)
            .map(|message| match &message.body {
                MessageBody::User { text, .. } => text.clone(),
                MessageBody::Assistant(step) => step
                    .content
                    .iter()
                    .map(|part| match part {
                        Part::Text { text } | Part::Reasoning { text, .. } => text.as_str(),
                        _ => "",
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            })
            .collect();
        for chapter in tell(&case, NOW + 1e9).chapters {
            for quote in chapter.quotes.iter().chain(&chapter.asked) {
                assert!(said.contains(quote.text.trim_end_matches('\u{2026}')), "{}", quote.text);
            }
        }
    }
}

#[test]
fn a_long_session_stays_readable() {
    let mut script = Script::new("Rework the parser");
    for ix in 0..120 {
        script.step(&[("read", json!({"path": format!("src/f{ix}.rs")}), json!({}), "")], "");
        script.edit(&format!("src/f{ix}.rs"));
        script.run("cargo test", i64::from(ix % 5 == 0), "error: it broke");
        if ix % 5 == 0 {
            script.edit(&format!("src/f{ix}.rs"));
            script.run("cargo test", 0, "ok");
        }
    }
    let story = script.story();
    assert!(story.chapters.len() <= 28, "{}", story.chapters.len());
    let unique: std::collections::HashSet<&str> = titles(&story).into_iter().collect();
    assert!(unique.len() * 10 >= story.chapters.len() * 7, "{:#?}", titles(&story));
}

#[test]
fn the_user_and_long_silences_open_chapters() {
    let mut script = Script::new("Rename the flag");
    script.edit("src/flag.rs");
    script.user("Also update the docs");
    script.edit("docs/flag.md");
    script.at += 3.0 * 60.0 * MINUTE;
    script.run("cargo test", 0, "ok");
    let story = script.story();
    assert_eq!(
        titles(&story),
        ["The request, and the first changes", "A second request, and more changes", "Checked, and handed back"]
    );
    assert!(
        story.chapters[2].prose.text.starts_with("After three hours of quiet, "),
        "{}",
        story.chapters[2].prose.text
    );
}

#[test]
fn a_running_session_says_so() {
    let case = sample::demo_store(NOW);
    let case = Case::from_store(&case, "ses_demo_lead").unwrap();
    let story = tell(&case, NOW);
    assert!(story.running && story.outcome.is_none());
    assert!(
        story.chapters.iter().any(|chapter| chapter.open && chapter.prose.text.contains("Right now it is changing"))
    );
    assert!(ending(&story).starts_with("This session is still running"));

    let mut between = case.clone();
    for record in &mut between.records {
        record.messages.iter_mut().for_each(|message| {
            message.time.completed.get_or_insert(NOW);
        });
    }
    assert!(tell(&between, NOW + 1_000.0).running);
    assert!(!tell(&between, NOW + 24.0 * 60.0 * MINUTE).running);
    assert!(tell(&Case::default(), NOW).chapters.is_empty());
}

#[test]
fn text_is_cut_at_sentences() {
    assert_eq!(sentences("Read `a. b`. Use e.g. this one. Done?"), ["Read `a. b`.", "Use e.g. this one.", "Done?"]);
    let text = "## Plan\n\n- a list item\n\nThe **first** paragraph says it. It has more.\n\n```\ncode here now\n```";
    assert_eq!(opening(text, 30).as_deref(), Some("The first paragraph says it."));
    assert_eq!(opening("- only\n- lists", 100), None);
    assert_eq!(clip("한국어 텍스트는 길 수 있다", 6).chars().count(), 4);
    assert_eq!(span(28_000.0), "28 seconds");
    assert_eq!(span(3_600_000.0 * 3.0), "three hours");
}

#[test]
fn secrets_are_hidden_and_code_is_not() {
    let secrets = [
        "OPENAI_API_KEY=sk-proj-a1b2c3d4e5f6g7h8i9",
        "curl -H 'Authorization: Bearer abc123def456ghi'",
        "const password = \"hunter2\";",
        "  \"client_secret\": \"9f8e7d6c5b\",",
        "DB_PASSWORD=correct-horse",
        "deploy --token 91ab22cd33ef --force",
        "postgres://harbor:s3cr3t@db.local/harbor",
        "token ghp_16C7e42F292c6912E7710c838347Ae178B4a",
        "AKIAIOSFODNN7EXAMPLE12",
        "+  secret: 'whsec_12ab34cd56ef78'",
        "aws_secret_access_key = wJalrXUtnFEMIK7MDENGbPxRfiCY",
    ];
    let values = [
        "a1b2c3d4",
        "abc123def456",
        "hunter2",
        "9f8e7d6c5b",
        "correct-horse",
        "91ab22cd33ef",
        "s3cr3t",
        "16C7e42F",
        "IOSFODNN7",
        "12ab34cd56ef78",
        "wJalrXUtnFEMI",
    ];
    for (line, value) in secrets.iter().zip(values) {
        let (masked, hidden) = mask(line);
        assert!(!masked.contains(value) && masked.contains(HIDDEN) && hidden == 1, "{line} -> {masked} ({hidden})");
    }
    let key = "before\n+-----BEGIN RSA PRIVATE KEY-----\n+MIIEow\n+abc\n+-----END RSA PRIVATE KEY-----\nafter";
    assert_eq!(mask(key), (format!("before\n+{HIDDEN}\nafter"), 1));
    assert_eq!(mask("-----BEGIN PRIVATE KEY-----\nMIIE").0, HIDDEN);

    for line in [
        "export async function login(email: string, password: string) {",
        "const token = parse(signature);",
        "if (token == null) return tokens;",
        "max_tokens=4096",
        "hmac(env.STRIPE_SECRET, body) === signature",
        "secret: process.env.STRIPE_SECRET_V2,",
        "install sk-learn-extensions first",
        "https://example.com/a?b=c@d",
        "The old secret test still fails.",
    ] {
        assert_eq!(mask(line), (line.to_owned(), 0));
    }
}

#[test]
fn the_page_stands_alone_and_escapes_everything() {
    let mut script = Script::new("Fix <script>alert(1)</script> & \"quotes\" in the header of the page");
    script.record.info.title = Some("<img src=x onerror=alert(1)>".into());
    let input = json!({"path": "src/<b>.ts", "oldString": "a", "newString": "const apiKey = \"sk-live-a1b2c3d4e5f6\";\n</pre><script>"});
    script.step(&[("edit", input, json!({}), "")], "I set `a<b` and password=hunter22 today.");
    let story = script.story();
    let full = page::html(&story, true);
    assert!(!full.html.contains("<script") && !full.html.contains("<img") && !full.html.contains("<b>"));
    assert!(!full.html.contains("a1b2c3d4e5f6") && !full.html.contains("hunter22"));
    assert_eq!(full.hidden, 2);
    assert!(full.html.contains("Two values that looked like a secret were hidden."));
    assert!(full.html.contains("prefers-color-scheme:dark") && full.html.contains("@media print"));
    assert!(!full.html.contains("http://") && !full.html.contains("https://") && !full.html.contains("url("));
    assert!(full.html.contains("<details>"));

    let bare = page::html(&story, false);
    assert!(!bare.html.contains("<details>") && !bare.html.contains("apiKey"));
    assert!(bare.html.contains("The code changes were left out"));
    assert_eq!(page::file_name(&story), "img-src-x-onerror-alert-1-story.html");
    assert_eq!(page::date(1_798_482_840_000.0), "28 December 2026, 18:34 UTC");
}

#[test]
fn the_saved_page_file_stands_alone() {
    let mut script = Script::new("Fix the header of the page");
    let input = json!({"path": "src/a.ts", "oldString": "a", "newString": "const apiKey = \"sk-live-a1b2c3d4e5f6\";"});
    script.step(&[("edit", input, json!({}), "")], "I set password=hunter22 today.");
    let story = script.story();
    let path = std::env::temp_dir().join(format!("insight-story-page-{}.html", std::process::id()));
    std::fs::write(&path, &page::html(&story, true).html).unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    assert!(saved.starts_with("<!doctype html>"), "{}", &saved[..saved.len().min(80)]);
    assert!(saved.contains("</html>"));
    assert!(!saved.contains("a1b2c3d4e5f6") && !saved.contains("hunter22"));
    assert!(!saved.contains("<script"));
}

#[test]
fn page_tags_are_balanced() {
    for case in sample::cases(NOW) {
        let page = page::html(&tell(&case, NOW + 1e9), true).html;
        for tag in ["section", "p", "div", "pre", "span", "code", "q", "figure", "details", "blockquote", "h2", "svg"] {
            let opened = page.matches(&format!("<{tag}>")).count() + page.matches(&format!("<{tag} ")).count();
            assert_eq!(opened, page.matches(&format!("</{tag}>")).count(), "{tag}");
        }
    }
}
