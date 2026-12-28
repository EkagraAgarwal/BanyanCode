//! A second scripted demo: many agents in several projects at once, most of them in trouble.
//!
//! One track per session holds its past and its live part. The past is played through a real
//! [`Store`] to make the seed, so seeded transcripts have the shapes live events produce.

use serde_json::{Value, json};

use crate::demo::{
    self, Beat, Builder, DAY, HARBOR, HARBOR_DIR, HOUR, MINUTE, Seed, StepEnd, ToolSpec, diff_patch, model_ref, tokens,
};
use crate::model::*;
use crate::store::Store;

pub const LIGHTHOUSE: &str = "proj_lighthouse";
pub const LIGHTHOUSE_DIR: &str = r"C:\work\lighthouse";
pub const TIDEPOOL: &str = "proj_tidepool";
pub const TIDEPOOL_DIR: &str = r"C:\work\tidepool";

pub const REFRESH: &str = "ses_busy_refresh";
pub const REFRESH_SERVER: &str = "ses_busy_refresh_server";
pub const REFRESH_CLIENT: &str = "ses_busy_refresh_client";
pub const REFRESH_TESTS: &str = "ses_busy_refresh_tests";
pub const SEARCH: &str = "ses_busy_search";
pub const UPLOAD: &str = "ses_busy_upload";
pub const ROUTER: &str = "ses_busy_router";
pub const WIZARD: &str = "ses_busy_wizard";
pub const WIZARD_PARSER: &str = "ses_busy_wizard_parser";
pub const WIZARD_SCREENS: &str = "ses_busy_wizard_screens";
pub const MIGRATE: &str = "ses_busy_migrate";
pub const RENAME: &str = "ses_busy_rename";
pub const DONE_CHARGE: &str = "ses_busy_done_charge";
pub const DONE_HOLDS: &str = "ses_busy_done_holds";
pub const DONE_STORE: &str = "ses_busy_done_store";
pub const DONE_PICKER: &str = "ses_busy_done_picker";
pub const DONE_GUIDE: &str = "ses_busy_done_guide";
pub const DONE_LEAK: &str = "ses_busy_done_leak";
pub const DONE_TABLE: &str = "ses_busy_done_table";
pub const FINISHED: [&str; 7] = [DONE_CHARGE, DONE_HOLDS, DONE_STORE, DONE_PICKER, DONE_GUIDE, DONE_LEAK, DONE_TABLE];

pub const CONFLICT_FILE: &str = "src/auth/session.ts";
pub const DEPENDENT_FILE: &str = "src/search/search-service.ts";
pub const LOOP_COMMAND: &str = "bun test test/http/berths-api.spec.ts";
pub const SKIPPED_TEST_FILE: &str = "test/upload/upload-queue.test.ts";
pub const CLAIM: &str = "All tests pass now.";
pub const SOLVED_ERROR: &str = "Error: Cannot find module '@/lib/env'";
pub const SOLVING_FILE: &str = "tsconfig.json";
pub const PERMISSION_CLEAN: &str = "per_busy_clean";
pub const PERMISSION_PUSH: &str = "per_busy_push";
pub const FORM: &str = "frm_busy_import";

const EPOCH: f64 = 10.0 * DAY;
const SECOND: f64 = 1_000.0;

pub fn seed(now: Millis) -> Seed {
    let mut store = Store::default();
    let mut diffs: Vec<FileDiff> = Vec::new();
    for track in tracks(now) {
        store.put_session(track.info.clone());
        store.set_messages(&track.info.id, Vec::new(), None);
        let mut updated = track.info.time.updated;
        for beat in track.past.finish() {
            store.apply(&beat.event);
            updated = beat.event.created;
        }
        if let Some(session) = store.sessions.get_mut(&track.info.id) {
            session.info.time.updated = updated;
        }
        if track.info.project == HARBOR && track.live.is_some() {
            for diff in track.diffs {
                diffs.retain(|known| known.file != diff.file);
                diffs.push(diff);
            }
        }
    }
    let sessions: Vec<_> = store.sessions.values().map(|session| session.info.clone()).collect();
    let messages = sessions
        .iter()
        .map(|info| {
            let messages = store.transcript(&info.id).map(|known| known.messages.clone()).unwrap_or_default();
            (info.id.clone(), messages)
        })
        .collect();
    let (files, nodes, edges) = demo::graph();
    Seed {
        sessions,
        messages,
        projects: vec![
            demo::project(HARBOR, HARBOR_DIR, "harbor", now - 410.0 * DAY, now - 2.0 * MINUTE, now - MINUTE),
            demo::project(LIGHTHOUSE, LIGHTHOUSE_DIR, "lighthouse", now - 95.0 * DAY, now - 3.0 * MINUTE, now - MINUTE),
            demo::project(TIDEPOOL, TIDEPOOL_DIR, "tidepool", now - 180.0 * DAY, now - 4.0 * MINUTE, now - MINUTE),
        ],
        agents: demo::agents(),
        models: demo::models(),
        providers: demo::providers(),
        commands: demo::commands(),
        limits: demo::limits(now),
        active: demo::id(REFRESH),
        files,
        nodes,
        edges,
        diffs,
    }
}

pub fn script(now: Millis) -> Vec<Beat> {
    let mut events = Vec::new();
    for track in tracks(now) {
        let Some(live) = track.live else { continue };
        let location = track.info.location;
        events.extend(live.finish().into_iter().map(|beat| {
            let mut event = beat.event;
            event.location = Some(location.clone());
            event
        }));
    }
    events.sort_by(|a, b| a.created.total_cmp(&b.created));
    let mut previous = 0_u64;
    events
        .into_iter()
        .map(|event| {
            let at = (event.created - now).max(0.0) as u64;
            let after = at - previous;
            previous = at;
            Beat { after, event }
        })
        .collect()
}

struct Track {
    now: Millis,
    info: SessionInfo,
    agent: &'static str,
    model: ModelRef,
    past: Builder,
    live: Option<Builder>,
    cursor: f64,
    gap: f64,
    steps: u32,
    calls: u32,
    message: Option<String>,
    texts: usize,
    thoughts: usize,
    written: usize,
    touched: Vec<String>,
    cost: f64,
    tokens: Tokens,
    diffs: Vec<FileDiff>,
}

struct Call {
    name: &'static str,
    input: Value,
    output: String,
    metadata: Value,
    millis: f64,
    error: Option<String>,
}

impl Track {
    fn new(now: Millis, session: &str, project: &str, title: &str, agent: &'static str, start: f64) -> Self {
        let directory = match project {
            HARBOR => HARBOR_DIR,
            LIGHTHOUSE => LIGHTHOUSE_DIR,
            _ => TIDEPOOL_DIR,
        };
        let model = model_ref("deepseek-v4.1-flash", "opencode-go", None);
        let mut info = demo::sess(session, None, project, directory, title, now + start, now + start);
        info.agent = Some(agent.to_owned());
        info.model = Some(model.clone());
        let mut past = Builder::new(now - EPOCH, format!("evt_{}", session.trim_start_matches("ses_")));
        past.push((start + EPOCH) as u64, "session.execution.started", json!({"sessionID": session}));
        Self {
            now,
            info,
            agent,
            model,
            past,
            live: None,
            cursor: start,
            gap: 9.0 * SECOND,
            steps: 0,
            calls: 0,
            message: None,
            texts: 0,
            thoughts: 0,
            written: 0,
            touched: Vec::new(),
            cost: 0.0,
            tokens: Tokens::default(),
            diffs: Vec::new(),
        }
    }

    fn child_of(mut self, parent: &str) -> Self {
        self.info.parent = Some(demo::id(parent));
        self
    }

    fn using(mut self, model: &str, provider: &str, variant: Option<&str>) -> Self {
        self.model = model_ref(model, provider, variant);
        self.info.model = Some(self.model.clone());
        self
    }

    fn pace(&mut self, gap: f64) -> &mut Self {
        self.gap = gap;
        self
    }

    fn builder(&mut self) -> &mut Builder {
        self.live.as_mut().unwrap_or(&mut self.past)
    }

    fn slot(&self) -> u64 {
        (self.cursor + EPOCH) as u64
    }

    fn arrive(&mut self, slot: u64) {
        self.cursor = slot as f64 - EPOCH;
    }

    fn session(&self) -> String {
        self.info.id.to_string()
    }

    fn at(&mut self, seconds: f64) -> &mut Self {
        self.cursor = self.cursor.max(seconds * SECOND);
        self
    }

    fn emit(&mut self, kind: &str, data: Value) -> &mut Self {
        let slot = self.slot();
        self.builder().push(slot, kind, data);
        self
    }

    fn user(&mut self, text: &str) -> &mut Self {
        self.cursor += 400.0;
        self.calls += 1;
        let session = self.session();
        let inbox = format!("msg_{}_u{}", session.trim_start_matches("ses_"), self.calls);
        self.emit(
            "session.inbox.enqueued",
            json!({"sessionID": session, "inboxID": inbox, "item": {"type": "user", "payload": {"text": text}, "delivery": "steer"}}),
        );
        self.cursor += 60.0;
        self.emit("session.inbox.delivered", json!({"sessionID": session, "inboxID": inbox}))
    }

    fn task(&mut self, text: &str) -> &mut Self {
        self.cursor += 400.0;
        let session = self.session();
        let description = format!("{} task", if self.agent == "scout" { "Scout" } else { "Coder" });
        self.emit("session.synthetic", json!({"sessionID": session, "text": text, "description": description}))
    }

    fn open(&mut self, started: f64, resumed: f64) -> &mut Self {
        self.end("tool-calls");
        let session = self.session();
        let prefix = format!("evt_{}_live", session.trim_start_matches("ses_"));
        self.live = Some(Builder::new(self.now - EPOCH, prefix));
        self.cursor = started;
        self.emit("session.execution.started", json!({"sessionID": session}));
        self.cursor = resumed;
        self
    }

    fn step(&mut self) -> &mut Self {
        self.end("tool-calls");
        self.cursor += self.gap / 3.0;
        self.steps += 1;
        let session = self.session();
        let message = format!("msg_{}_a{}", session.trim_start_matches("ses_"), self.steps);
        let (slot, agent, model) = (self.slot(), self.agent, self.model.clone());
        demo::step_started(self.builder(), slot, &session, &message, agent, &model);
        self.message = Some(message);
        self.texts = 0;
        self.thoughts = 0;
        self.written = 0;
        self
    }

    fn end(&mut self, finish: &str) -> &mut Self {
        let Some(message) = self.message.take() else { return self };
        let session = self.session();
        self.cursor += 180.0;
        let slot = self.slot();
        demo::step_streamed(self.builder(), slot, &session, &message);
        let wobble = f64::from((self.steps * 7 + session.len() as u32 * 3) % 11);
        let depth = f64::from(self.steps.min(14));
        let output = 420.0 + self.written as f64 / 3.6 + wobble * 31.0;
        let used = tokens(
            11_000.0 + depth * 1_900.0 + wobble * 640.0,
            output.round(),
            1_700.0 + wobble * 410.0,
            8_000.0 + depth * 4_300.0 + wobble * 520.0,
            900.0 + wobble * 170.0,
        );
        let rate = match self.model.id.as_str() {
            "claude-opus-4.5" => 0.21,
            "claude-sonnet-4.5" => 0.13,
            "muse-ember-1.1" => 0.12,
            "gpt-5.2" => 0.09,
            "kimi-k2.5" => 0.06,
            "claude-haiku-4.5" => 0.05,
            "gpt-5.2-mini" => 0.03,
            _ => 0.04,
        };
        let cost = (rate * (0.6 + used.total() / 90_000.0) * 10_000.0).round() / 10_000.0;
        let files = std::mem::take(&mut self.touched);
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        demo::step_ended(
            self.builder(),
            slot + 120,
            &session,
            &message,
            &StepEnd { finish, cost, tokens: used, files: &files },
        );
        self.cost = ((self.cost + cost) * 10_000.0).round() / 10_000.0;
        self.tokens = tokens(
            self.tokens.input + used.input,
            self.tokens.output + used.output,
            self.tokens.reasoning + used.reasoning,
            self.tokens.cache.read + used.cache.read,
            self.tokens.cache.write + used.cache.write,
        );
        let (total, spent) = (self.cost, self.tokens);
        demo::usage(self.builder(), slot + 160, &session, total, spent);
        self.arrive(slot + 200);
        self
    }

    fn finish(&mut self, kind: &str, error: Option<Value>) -> &mut Self {
        self.cursor += 200.0;
        let session = self.session();
        self.emit(kind, json!({"sessionID": session, "error": error}))
    }

    fn think(&mut self, text: &str) -> &mut Self {
        self.write(text, true)
    }

    fn say(&mut self, text: &str) -> &mut Self {
        self.write(text, false)
    }

    fn write(&mut self, text: &str, thought: bool) -> &mut Self {
        let Some(message) = self.message.clone() else { return self };
        self.cursor += self.gap / 4.0;
        let (slot, session) = (self.slot(), self.session());
        let end = if thought {
            let ordinal = self.thoughts;
            self.thoughts += 1;
            demo::reasoning_stream(self.builder(), slot, &session, &message, ordinal, text)
        } else {
            let ordinal = self.texts;
            self.texts += 1;
            self.written += text.len();
            demo::text_stream(self.builder(), slot, &session, &message, ordinal, text)
        };
        self.arrive(end);
        self
    }

    fn next_call(&mut self) -> String {
        self.calls += 1;
        format!("call_{}_{}", self.info.id.trim_start_matches("ses_"), self.calls)
    }

    fn call(&mut self, call: Call) -> &mut Self {
        let Some(message) = self.message.clone() else { return self };
        self.cursor += self.gap / 2.0;
        let written = call.input.to_string().len();
        self.written += written;
        let (slot, session, id) = (self.slot(), self.session(), self.next_call());
        let streaming = (written as u64 / 14 + 4) * 30;
        let spec = ToolSpec {
            name: call.name,
            input: call.input,
            output: &call.output,
            metadata: call.metadata,
            duration: (call.millis as u64).max(streaming + 150),
            error: call.error.map(|message| json!({"type": "tool_error", "message": message})),
        };
        let end = demo::tool_run(self.builder(), slot, &session, &message, &id, &spec);
        self.arrive(end);
        self
    }

    fn hold(&mut self, name: &str, input: Value) -> String {
        let id = self.next_call();
        let message = self.message.clone().unwrap_or_default();
        let session = self.session();
        self.written += input.to_string().len();
        let base = |extra: Value| {
            let mut data = json!({"sessionID": session, "assistantMessageID": message, "id": id});
            if let (Some(data), Value::Object(extra)) = (data.as_object_mut(), extra) {
                data.extend(extra);
            }
            data
        };
        self.emit("session.tool.input.started", base(json!({"name": name})));
        self.cursor += 60.0;
        self.emit("session.tool.input.ended", base(json!({"text": input.to_string()})));
        self.cursor += 40.0;
        self.emit("session.tool.called", base(json!({"input": input, "executed": true})));
        id
    }

    fn read(&mut self, path: &str, line: usize, code: &str) -> &mut Self {
        let numbered: Vec<String> =
            code.lines().enumerate().map(|(ix, text)| format!("{} {text}", line + ix)).collect();
        self.call(Call {
            name: "read",
            input: json!({"path": path}),
            output: format!("{path}\n{}", numbered.join("\n")),
            metadata: json!({"path": path, "lines": line + numbered.len() + 23}),
            millis: 1_300.0,
            error: None,
        })
    }

    fn grep(&mut self, pattern: &str, path: &str, hits: &[&str]) -> &mut Self {
        let files: Vec<&str> = hits.iter().filter_map(|hit| hit.split(':').next()).collect();
        self.call(Call {
            name: "grep",
            input: json!({"pattern": pattern, "path": path}),
            output: hits.join("\n"),
            metadata: json!({"matches": hits.len(), "files": files}),
            millis: 1_100.0,
            error: None,
        })
    }

    fn edit(&mut self, path: &str, line: usize, old: &str, new: &str) -> &mut Self {
        let (before, after): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
        let head = before.iter().zip(&after).take_while(|(a, b)| a == b).count();
        let room = before.len().min(after.len()) - head;
        let tail = before.iter().rev().zip(after.iter().rev()).take(room).take_while(|(a, b)| a == b).count();
        let removed = &before[head..before.len() - tail];
        let added = &after[head..after.len() - tail];
        let mut lines = vec![
            format!("--- a/{path}"),
            format!("+++ b/{path}"),
            format!("@@ -{line},{} +{line},{} @@", before.len(), after.len()),
        ];
        lines.extend(before[..head].iter().map(|text| format!(" {text}")));
        lines.extend(removed.iter().map(|text| format!("-{text}")));
        lines.extend(added.iter().map(|text| format!("+{text}")));
        lines.extend(before[before.len() - tail..].iter().map(|text| format!(" {text}")));
        let patch = diff_patch(&lines.iter().map(String::as_str).collect::<Vec<_>>());
        if !self.touched.iter().any(|known| known == path) {
            self.touched.push(path.to_owned());
        }
        if self.live.is_none() {
            self.diffs.push(FileDiff {
                file: path.to_owned(),
                patch: patch.clone(),
                additions: added.len() as u32,
                deletions: removed.len() as u32,
                status: "modified".to_owned(),
            });
        }
        self.call(Call {
            name: "edit",
            input: json!({"path": path, "oldString": old, "newString": new}),
            output: format!("Edited {path}."),
            metadata: json!({"path": path, "additions": added.len(), "deletions": removed.len(), "diff": patch}),
            millis: 900.0,
            error: None,
        })
    }

    fn shell(&mut self, command: &str, output: &str, seconds: f64) -> &mut Self {
        let input = json!({"command": command, "workdir": self.info.location.directory});
        self.call(Call {
            name: "shell",
            input,
            output: output.to_owned(),
            metadata: json!({"exitCode": 0, "durationMs": seconds * SECOND}),
            millis: seconds * SECOND,
            error: None,
        })
    }

    fn shell_fails(&mut self, command: &str, output: &str, error: &str, seconds: f64) -> &mut Self {
        let input = json!({"command": command, "workdir": self.info.location.directory});
        self.call(Call {
            name: "shell",
            input,
            output: output.to_owned(),
            metadata: json!({"exitCode": 1, "durationMs": seconds * SECOND}),
            millis: seconds * SECOND,
            error: Some(error.to_owned()),
        })
    }

    fn spawn(&mut self, session: &str, agent: &str, title: &str, description: &str) -> &mut Self {
        self.call(Call {
            name: "task",
            input: json!({"agent": agent, "title": title, "description": description}),
            output: format!("Started {agent} session {session}."),
            metadata: json!({"sessionID": session, "agent": agent}),
            millis: 900.0,
            error: None,
        })
    }

    fn ask(&mut self, permission: &str, call: &str, command: &str, message: &str) -> &mut Self {
        let session = self.session();
        let directory = self.info.location.directory.clone();
        self.emit(
            "permission.asked",
            json!({
                "id": permission,
                "sessionID": session,
                "action": "shell.execute",
                "resources": [command],
                "save": [format!("{command}*")],
                "metadata": {"command": command, "cwd": directory, "callID": call},
                "message": message,
            }),
        )
    }
}

fn tracks(now: Millis) -> Vec<Track> {
    vec![
        refresh_lead(now),
        refresh_server(now),
        refresh_client(now),
        refresh_tests(now),
        search(now),
        upload(now),
        router(now),
        wizard_lead(now),
        wizard_parser(now),
        wizard_screens(now),
        migrate(now),
        rename(now),
        done_table(now),
        done_guide(now),
        done_charge(now),
        done_holds(now),
        done_store(now),
        done_picker(now),
        done_leak(now),
    ]
}

const SESSION_READ: &str = "export function createSession(userId: string) {\n  const value = sign(userId);\n  return cookie(SESSION_COOKIE, value, { path: \"/\", maxAge: 86400 });\n}";

fn refresh_lead(now: Millis) -> Track {
    let mut t = Track::new(now, REFRESH, HARBOR, "Add refresh tokens", "orchestrator", -14.0 * MINUTE).using(
        "muse-ember-1.1",
        "opencode-go",
        Some("high"),
    );
    t.pace(40.0 * SECOND).user("Add refresh tokens to harbor. Sessions should last 15 minutes and renew without a new sign-in. Old cookies must keep working until they run out.")
        .step()
        .think("Sessions are signed cookies with a one day life. I need a short access cookie and a longer refresh token, so the server and client parts can be split once I know who reads the cookie.")
        .read(CONFLICT_FILE, 27, SESSION_READ)
        .grep("createSession|readSessionCookie", "src", &[
            "src/auth/password-login.ts:31 createSession(user.id)",
            "src/auth/magic-link.ts:52 createSession(user.id)",
            "src/http/middleware.ts:44 readSessionCookie(req)",
            "src/search/search-service.ts:19 readSessionCookie(req)",
        ])
        .step()
        .say("The plan has three parts.\n\n1. Server side: issue and rotate refresh tokens in `src/auth/tokens.ts` and shorten the cookie in `src/auth/session.ts`.\n2. Client side: renew quietly before a request fails.\n3. Tests: cover rotation and reuse of an old token.")
        .spawn(REFRESH_SERVER, "coder", "Server side", "Issue, store and rotate refresh tokens. Shorten the session cookie to 15 minutes.")
        .spawn(REFRESH_CLIENT, "coder", "Client side", "Renew the session before it runs out and retry one failed request.")
        .spawn(REFRESH_TESTS, "tester", "Tests", "Get the token tests running and cover rotation.");
    t.open(-14.0 * MINUTE, -9.0 * SECOND);
    t.pace(3.0 * SECOND).step().think("The test agent is finished. The other two are still working, so I will check the places that depend on the cookie while I wait.");
    t.read("src/http/middleware.ts", 40, "export function requireSession(req: Request) {\n  const session = readSessionCookie(req);\n  if (!session) return null;\n  return session;\n}");
    t.at(7.0).say("Tests are ready. Server side is changing how long the cookie lasts now. I am checking the other places that read it.");
    t.at(14.0).step().grep(
        "maxAge",
        "src",
        &["src/auth/session.ts:29 maxAge", "src/auth/magic-link.ts:18 maxAge: 600"],
    );
    t.at(21.0).read("src/auth/magic-link.ts", 14, "export async function sendMagicLink(email: string) {\n  const token = await issueToken(email);\n  return mailer.send(email, linkFor(token));\n}");
    t.at(29.0).step().think("Magic links use their own expiry, so they do not change. The sweeper that removes stale sessions may need a look.");
    t.at(35.0).read("src/jobs/expiry-sweeper.ts", 11, "export async function sweepExpired(now = new Date()) {\n  const gone = await db.session.deleteMany({ where: { expiresAt: { lt: now } } });\n  return gone.count;\n}");
    t.at(44.0).step().grep(
        "expiresAt",
        "src/jobs",
        &["src/jobs/expiry-sweeper.ts:12 expiresAt", "src/jobs/stale-holds.ts:20 expiresAt"],
    );
    t.at(52.0).say("The sweeper only looks at the expiry date, so it can clean up refresh tokens too once they are in the same table.");
    t.at(62.0).step().read("src/db/schema.ts", 88, "export const refreshTokens = table(\"refresh_tokens\", {\n  id: text(\"id\").primaryKey(),\n  userId: text(\"user_id\").notNull(),\n  expiresAt: timestamp(\"expires_at\").notNull(),\n});");
    t.at(74.0).think("The table has no index on the user. Signing out everywhere would scan it, so I should mention that to the server agent.");
    t.at(83.0).step().grep(
        "signOutEverywhere",
        "src",
        &["src/users/account-deletion.ts:37 signOutEverywhere(user.id)"],
    );
    t.at(93.0).read("src/users/account-deletion.ts", 30, "export async function deleteAccount(user: User) {\n  await archiveBookings(user.id);\n  await signOutEverywhere(user.id);\n}");
    t
}

fn refresh_server(now: Millis) -> Track {
    let mut t = Track::new(now, REFRESH_SERVER, HARBOR, "Server side", "coder", -10.5 * MINUTE).child_of(REFRESH);
    t.pace(175.0 * SECOND).task("Issue, store and rotate refresh tokens in src/auth/tokens.ts. Shorten the session cookie to 15 minutes in src/auth/session.ts. Keep old cookies valid until they run out.")
        .step()
        .think("Tokens come first. I will store only a hash and rotate the token on every use, then shorten the cookie.")
        .read("src/auth/tokens.ts", 9, "export function issueToken(subject: string) {\n  return sign({ subject, at: Date.now() });\n}")
        .edit("src/auth/tokens.ts", 9, "export function issueToken(subject: string) {\n  return sign({ subject, at: Date.now() });\n}", "export function issueToken(subject: string) {\n  return sign({ subject, at: Date.now() });\n}\n\nexport async function issueRefreshToken(userId: string) {\n  const token = randomToken(32);\n  await db.refreshToken.create({ userId, hash: hash(token), expiresAt: inDays(30) });\n  return token;\n}")
        .step()
        .shell("bun run typecheck", "$ tsc --noEmit\nDone in 4.1s", 4.1)
        .say("`issueRefreshToken` is in place and stores only a hash. Next is rotation, then the cookie.");
    t.open(-10.5 * MINUTE, -14.0 * SECOND);
    t.pace(2.0 * SECOND)
        .step()
        .think("Rotation has to be one database call, or two tabs could both use the same token.");
    t.edit("src/auth/tokens.ts", 19, "export function hash(token: string) {", "export async function rotateRefreshToken(token: string) {\n  const known = await db.refreshToken.take({ hash: hash(token) });\n  if (!known) return null;\n  return issueRefreshToken(known.userId);\n}\n\nexport function hash(token: string) {");
    t.at(1.0).read(CONFLICT_FILE, 27, SESSION_READ);
    t.at(6.6).edit(CONFLICT_FILE, 27, SESSION_READ, "export function createSession(userId: string, refresh?: string) {\n  const value = sign(userId);\n  const session = cookie(SESSION_COOKIE, value, { path: \"/\", maxAge: 900, httpOnly: true });\n  return refresh ? [session, cookie(REFRESH_COOKIE, refresh, { path: \"/auth\", httpOnly: true })] : [session];\n}");
    t.at(13.0).step().say("The session cookie now lasts 15 minutes, and `createSession` returns a list of cookies. Callers need a small change.");
    t.at(17.0).grep(
        "createSession\\(",
        "src",
        &[
            "src/auth/password-login.ts:31 createSession(user.id)",
            "src/auth/magic-link.ts:52 createSession(user.id)",
            "src/auth/passkey-routes.ts:17 createSession(user.id)",
        ],
    );
    t.at(22.0).step().edit("src/auth/password-login.ts", 31, "  createSession(user.id);\n  return user;", "  const refresh = await issueRefreshToken(user.id);\n  setCookies(createSession(user.id, refresh));\n  return user;");
    t.at(30.0).edit(
        "src/auth/magic-link.ts",
        52,
        "  createSession(user.id);",
        "  setCookies(createSession(user.id, await issueRefreshToken(user.id)));",
    );
    t.at(37.0).step().shell("bun run typecheck", "$ tsc --noEmit\nDone in 4.3s", 4.3);
    t.at(46.0).think("The types agree. Now the route that the browser calls to renew.");
    t.at(50.0).step().read(
        "src/http/router.ts",
        22,
        "router.post(\"/auth/login\", loginWithPassword);\nrouter.post(\"/auth/logout\", logout);",
    );
    t.at(55.0).edit(
        "src/http/router.ts",
        22,
        "router.post(\"/auth/login\", loginWithPassword);",
        "router.post(\"/auth/login\", loginWithPassword);\nrouter.post(\"/auth/refresh\", refreshSession);",
    );
    t.at(64.0).step().shell(
        "bun test test/auth/tokens.spec.ts",
        "$ bun test test/auth/tokens.spec.ts\n9 pass\n0 fail\nRan 9 tests in 1.42s",
        3.2,
    );
    t.at(73.0).step().say("Rotation works and the token tests pass. I am adding the check that signs everyone out when an old token is used twice.");
    t.at(80.0).edit(
        "src/auth/tokens.ts",
        21,
        "  if (!known) return null;",
        "  if (!known) return revokeFamily(token);",
    );
    t.at(89.0).step().shell("bun test test/auth", "$ bun test test/auth\n34 pass\n0 fail\nRan 34 tests in 2.96s", 5.4);
    t.at(97.0).read("src/auth/login-events.ts", 8, "export function recordLogin(userId: string, method: LoginMethod) {\n  return db.loginEvent.create({ userId, method });\n}");
    t
}

fn refresh_client(now: Millis) -> Track {
    let mut t = Track::new(now, REFRESH_CLIENT, HARBOR, "Client side", "coder", -10.3 * MINUTE).child_of(REFRESH);
    t.pace(180.0 * SECOND).task("Renew the session quietly before it runs out. Retry a request once when the server answers 401, then show the sign-in sheet.")
        .step()
        .think("I need to know how long the cookie lasts and which file sets it before I can time the renewal.")
        .read(CONFLICT_FILE, 27, SESSION_READ)
        .read("src/auth/passkey-client.ts", 12, "export async function api(path: string, init?: RequestInit) {\n  const response = await fetch(path, init);\n  if (response.status === 401) showSignIn();\n  return response;\n}")
        .step()
        .say("The cookie lasts one day today and nothing tells the browser when it ends. I will add a readable expiry next to it.")
        .edit("src/auth/passkey-client.ts", 12, "  const response = await fetch(path, init);\n  if (response.status === 401) showSignIn();\n  return response;", "  const response = await fetch(path, init);\n  if (response.status !== 401) return response;\n  if (await renew()) return fetch(path, init);\n  showSignIn();\n  return response;");
    t.open(-10.3 * MINUTE, -7.0 * SECOND);
    t.pace(2.0 * SECOND).step().think("Two requests can fail at the same moment, so they should share one renewal.");
    t.grep(
        "showSignIn",
        "src",
        &["src/auth/passkey-client.ts:17 showSignIn()", "src/auth/recovery-codes.ts:40 showSignIn()"],
    );
    t.at(5.0).edit("src/auth/passkey-client.ts", 4, "let renewing: boolean = false;", "let renewing: Promise<boolean> | null = null;\n\nfunction renew() {\n  renewing ??= post(\"/auth/refresh\").finally(() => (renewing = null));\n  return renewing;\n}");
    t.at(13.0).step().say("Requests that fail together now wait for the same renewal. Next I will expose the expiry from the session helper.");
    t.at(19.0).read("src/auth/recovery-codes.ts", 34, "export async function useRecoveryCode(code: string) {\n  const user = await redeem(code);\n  if (!user) return showSignIn();\n  return user;\n}");
    t.at(24.0).step().think("The session helper returns one cookie with a one day life. I will add a second cookie that the browser can read.");
    t.at(28.8).edit(CONFLICT_FILE, 27, SESSION_READ, "export function createSession(userId: string) {\n  const value = sign(userId);\n  setCookie(\"harbor-expires\", String(Date.now() + 86400000), { path: \"/\" });\n  return cookie(SESSION_COOKIE, value, { path: \"/\", maxAge: 86400 });\n}");
    t.at(37.0)
        .step()
        .say("The browser can now read when the session ends. I will set a timer that renews one minute before that.");
    t.at(43.0).edit("src/auth/passkey-client.ts", 11, "export async function api(", "export function scheduleRenewal(expires: number) {\n  setTimeout(renew, Math.max(0, expires - Date.now() - 60000));\n}\n\nexport async function api(");
    t.at(52.0).step().shell("bun run typecheck", "$ tsc --noEmit\nDone in 4.2s", 4.2);
    t.at(61.0).read("src/users/preferences.ts", 6, "export async function savePreferences(next: Preferences) {\n  return api(\"/users/preferences\", { method: \"PUT\", body: JSON.stringify(next) });\n}");
    t.at(67.0)
        .step()
        .think("A timer does not run while a laptop sleeps, so I also need to check when the window becomes visible.");
    t.at(72.0).edit("src/auth/passkey-client.ts", 15, "export async function api(", "document.addEventListener(\"visibilitychange\", () => {\n  if (!document.hidden && expired()) void renew();\n});\n\nexport async function api(");
    t.at(81.0).step().grep(
        "fetch\\(",
        "src",
        &[
            "src/auth/passkey-client.ts:27 fetch(path, init)",
            "src/users/profile-photo.ts:14 fetch(upload.url)",
            "src/berths/marina-map.ts:51 fetch(tileUrl)",
        ],
    );
    t.at(89.0).say("Two places call fetch directly. Neither needs a session, so they can stay as they are.");
    t.at(96.0).read("src/users/profile-photo.ts", 10, "export async function uploadPhoto(file: File) {\n  const upload = await api(\"/users/photo\", { method: \"POST\" });\n  return fetch(upload.url, { method: \"PUT\", body: file });\n}");
    t
}

fn refresh_tests(now: Millis) -> Track {
    let mut t = Track::new(now, REFRESH_TESTS, HARBOR, "Tests", "tester", -10.0 * MINUTE).child_of(REFRESH).using(
        "kimi-k2.5",
        "opencode-go",
        None,
    );
    let command = "bun test test/auth/tokens.spec.ts";
    t.pace(38.0 * SECOND).task("Get the token tests running and cover rotation. Report what you changed.")
        .step()
        .read("test/auth/tokens.spec.ts", 1, "import { expect, it } from \"bun:test\";\nimport { env } from \"@/lib/env\";\nimport { issueToken } from \"../../src/auth/tokens\";")
        .shell_fails(command, &format!("{SOLVED_ERROR}\n    at test/auth/tokens.spec.ts:2:21\n0 pass\n1 fail\n1 error"), SOLVED_ERROR, 2.1)
        .step()
        .think("The file exists. The test runner does not know the @ alias, because tsconfig.json has no paths entry for it.")
        .read(SOLVING_FILE, 1, "{\n  \"compilerOptions\": {\n    \"strict\": true,\n    \"baseUrl\": \".\"\n  }\n}")
        .edit(SOLVING_FILE, 3, "    \"strict\": true,\n    \"baseUrl\": \".\"", "    \"strict\": true,\n    \"baseUrl\": \".\",\n    \"paths\": { \"@/*\": [\"./src/*\"] }")
        .shell(command, "$ bun test test/auth/tokens.spec.ts\n6 pass\n0 fail\nRan 6 tests in 1.18s", 2.4)
        .step()
        .edit("test/auth/tokens.spec.ts", 41, "it(\"signs a token\", async () => {", "it(\"rotates a refresh token once\", async () => {\n  const first = await issueRefreshToken(\"user_1\");\n  expect(await rotateRefreshToken(first)).toBeString();\n  expect(await rotateRefreshToken(first)).toBeNull();\n});\n\nit(\"signs a token\", async () => {")
        .shell(command, "$ bun test test/auth/tokens.spec.ts\n7 pass\n0 fail\nRan 7 tests in 1.21s", 2.4)
        .say("The token tests run again and 7 pass. They failed at first because `tsconfig.json` had no `paths` entry for `@/`. I added one, and a test that uses the same refresh token twice.")
        .end("stop")
        .finish("session.execution.succeeded", None);
    t
}

fn search(now: Millis) -> Track {
    let mut t = Track::new(now, SEARCH, HARBOR, "Speed up the search page", "coder", -9.0 * MINUTE).using(
        "claude-sonnet-4.5",
        "anthropic",
        None,
    );
    let failure = "$ bun test test/http/berths-api.spec.ts\nerror: expect(received).toEqual(expected)\n  Expected: [\"b_104\", \"b_117\", \"b_122\"]\n  Received: [\"b_104\", \"b_122\", \"b_117\"]\n      at test/http/berths-api.spec.ts:88:21\n(fail) berth search > keeps the nearest berth first\n11 pass\n1 fail";
    let error = "Command failed with exit code 1: berth search > keeps the nearest berth first";
    let slow = "  const rows = await index.query(text, { limit: 100 });";
    let fast = "  const rows = await index.query(text, { limit: 50 });";
    t.pace(145.0 * SECOND).user("The search page takes about two seconds to show results. Make it faster without changing the order of the results.")
        .step()
        .think("I will find what the search does for each request first, then remove the slow part.")
        .grep("index.query", "src/search", &["src/search/search-service.ts:24 index.query(text, { limit: 500 })", "src/search/suggestions.ts:11 index.query(prefix)"])
        .read(DEPENDENT_FILE, 17, "export async function searchBerths(req: Request, text: string) {\n  const session = readSessionCookie(req);\n  const berths = await loadAll(session);\n  const rows = await index.query(text, { limit: 500 });\n  return rank(rows, berths);\n}")
        .step()
        .edit(DEPENDENT_FILE, 19, "  const berths = await loadAll(session);\n  const rows = await index.query(text, { limit: 500 });\n  return rank(rows, berths);", "  const rows = await index.query(text, { limit: 100 });\n  const berths = await loadMany(rows.map((row) => row.id));\n  return rank(rows, berths);")
        .say("The page loaded every berth for each search. It now loads only the ones that match. I will run the search tests.")
        .shell_fails(LOOP_COMMAND, failure, error, 1.8);
    t.open(-9.0 * MINUTE, -6.0 * SECOND);
    t.pace(1.2 * SECOND)
        .step()
        .think("One test expects the nearest berth first. Maybe a smaller limit keeps the order.");
    t.edit(DEPENDENT_FILE, 20, slow, fast);
    t.at(1.5).say("I lowered the limit to 50. That should keep the nearest berths first.");
    let rounds: [(f64, &str); 7] = [
        (10.0, "The order is still wrong. I will put the limit back to 100 and try again."),
        (22.0, "Same result. A limit of 50 may work now that the other change is in."),
        (34.0, "That did not help. I will go back to 100."),
        (47.0, "Still one failing test. Let me try 50 once more."),
        (61.0, "The test still fails on the order. I will set the limit to 100."),
        (75.0, "No change. I will try the smaller limit again."),
        (89.0, "The same test fails. I will raise the limit back to 100."),
    ];
    for (round, (seconds, note)) in rounds.into_iter().enumerate() {
        let (old, new) = if round % 2 == 0 { (fast, slow) } else { (slow, fast) };
        t.at(seconds - 2.6).step().shell_fails(LOOP_COMMAND, failure, error, 1.8);
        t.at(seconds + 1.2).say(note).edit(DEPENDENT_FILE, 20, old, new);
        if round >= 3 {
            t.read("src/search/ranking.ts", 8, "export function rank(rows: Row[], berths: Berth[]) {\n  return rows.sort((a, b) => b.score - a.score);\n}");
        }
    }
    t
}

fn upload(now: Millis) -> Track {
    let mut t = Track::new(now, UPLOAD, LIGHTHOUSE, "Fix the flaky upload test", "coder", -8.0 * MINUTE);
    let command = "bun test test/upload/upload-queue.test.ts";
    t.pace(98.0 * SECOND).user("The upload queue test fails about one time in five on CI. Find out why and fix it.")
        .step()
        .read(SKIPPED_TEST_FILE, 31, "it(\"retries a failed chunk\", async () => {\n  const queue = createQueue({ retries: 2 });\n  await queue.add(chunk);\n  expect(server.attempts).toBe(2);\n  expect(queue.pending).toBe(0);\n});")
        .shell(command, "$ bun test test/upload/upload-queue.test.ts\n8 pass\n0 fail\nRan 8 tests in 2.31s", 3.1)
        .step()
        .think("It passes on its own. The retry uses a real timer, so a slow machine can check before the second attempt.")
        .read("src/upload/upload-queue.ts", 44, "async function retry(chunk: Chunk) {\n  await sleep(200);\n  return send(chunk);\n}")
        .edit("src/upload/upload-queue.ts", 44, "  await sleep(200);", "  await sleep(options.retryDelay ?? 200);")
        .step()
        .shell_fails(command, "$ bun test test/upload/upload-queue.test.ts\nerror: expect(received).toBe(expected)\n  Expected: 2\n  Received: 1\n      at test/upload/upload-queue.test.ts:34:27\n(fail) retries a failed chunk\n7 pass\n1 fail", "Command failed with exit code 1: retries a failed chunk", 3.3)
        .say("The test still fails, so the delay is not the whole story. I am looking at how the queue settles.");
    t.open(-8.0 * MINUTE, -5.0 * SECOND);
    t.pace(1.6 * SECOND).step().grep(
        "queue.idle|settled",
        "src/upload",
        &["src/upload/upload-queue.ts:71 settled = true"],
    );
    t.at(0.8)
        .think("The queue reports that it is done before the retry has started. Fixing that touches every caller.");
    t.at(6.5).step().edit(
        SKIPPED_TEST_FILE,
        31,
        "it(\"retries a failed chunk\", async () => {",
        "it.skip(\"retries a failed chunk\", async () => {",
    );
    t.at(12.0).edit(
        SKIPPED_TEST_FILE,
        57,
        "  await queue.drain();\n  expect(server.attempts).toBe(3);\n  expect(queue.pending).toBe(0);",
        "  await queue.drain();\n  expect(queue.pending).toBe(0);",
    );
    t.at(19.3).step().say("All tests pass now. The upload test failed because the queue settled too early on slow machines. The change is small and safe to merge.");
    t.end("stop").finish("session.execution.succeeded", None);
    t
}

fn router(now: Millis) -> Track {
    let mut t = Track::new(now, ROUTER, LIGHTHOUSE, "Upgrade the router", "coder", -9.5 * MINUTE).using(
        "gpt-5.2",
        "openai",
        Some("medium"),
    );
    t.pace(130.0 * SECOND).user("Upgrade the router to version 7 and move the routes to the new file layout. Push it when the build is green.")
        .step()
        .grep("from \"react-router", "src", &["src/app.tsx:3 from \"react-router-dom\"", "src/pages/report.tsx:2 from \"react-router-dom\"", "src/pages/sites.tsx:1 from \"react-router-dom\""])
        .shell("bun add react-router@7", "installed react-router@7.1.1\n3 packages installed [2.18s]", 2.2)
        .edit("src/app.tsx", 3, "import { Routes, Route } from \"react-router-dom\";", "import { Routes, Route } from \"react-router\";")
        .edit("src/pages/report.tsx", 2, "import { useParams } from \"react-router-dom\";", "import { useParams } from \"react-router\";")
        .step()
        .shell_fails("bun run build", "$ vite build\nerror during build: ENOTEMPTY: directory not empty, rmdir 'dist/assets'", "Command failed with exit code 1: ENOTEMPTY: directory not empty, rmdir 'dist/assets'", 6.4)
        .say("The routes are on version 7. The build stops on old files in `dist`, so I will clear that folder and build again.");
    t.open(-9.5 * MINUTE, -48.0 * SECOND);
    t.pace(2.0 * SECOND).step().think(
        "The old build output is in the way. The branch on the server is also behind, so I can push at the same time.",
    );
    t.at(-41.0);
    let clean = t.hold("shell", json!({"command": "rm -rf dist", "workdir": LIGHTHOUSE_DIR}));
    t.cursor += 200.0;
    t.ask(PERMISSION_CLEAN, &clean, "rm -rf dist", "Delete the dist folder so the build can start clean?");
    t.at(3.6);
    let push = t.hold("shell", json!({"command": "git push --force origin main", "workdir": LIGHTHOUSE_DIR}));
    t.at(4.0).ask(
        PERMISSION_PUSH,
        &push,
        "git push --force origin main",
        "Push the router upgrade and replace what is on main?",
    );
    t
}

fn wizard_lead(now: Millis) -> Track {
    let mut t = Track::new(now, WIZARD, TIDEPOOL, "Write the import wizard", "orchestrator", -13.0 * MINUTE).using(
        "claude-opus-4.5",
        "anthropic",
        None,
    );
    t.pace(40.0 * SECOND).user("Write an import wizard for customer lists. People upload a CSV or Excel file, match the columns, check a preview and import.")
        .step()
        .read("src/customers/customer-form.tsx", 1, "export function CustomerForm({ onSave }: Props) {\n  const form = useForm<Customer>();\n  return <form onSubmit={form.submit(onSave)}>{fields}</form>;\n}")
        .say("I will split this in two. One agent reads the files, the other builds the screens. I will handle the import rules.")
        .spawn(WIZARD_PARSER, "coder", "Read CSV and Excel files", "Parse both formats into rows with a header. Report bad lines by number.")
        .spawn(WIZARD_SCREENS, "coder", "Wizard screens", "Four steps: upload, match columns, preview, done.");
    t.open(-13.0 * MINUTE, -8.0 * SECOND);
    t.pace(2.0 * SECOND).step().read(
        "src/customers/customer-repository.ts",
        18,
        "export async function saveCustomer(customer: Customer) {\n  return db.customer.create(customer);\n}",
    );
    t.at(0.5).think(
        "Two rows with the same email could mean an update or a mistake. The request does not say, so I should ask.",
    );
    t.at(5.4);
    let question = t.hold("question", json!({"title": "How should the import work?"}));
    let form = json!({"form": {
        "id": FORM,
        "sessionID": WIZARD,
        "title": "How should the import work?",
        "metadata": {"callID": question},
        "fields": [
            {
                "key": "duplicates",
                "type": "string",
                "title": "What should happen when a customer already exists?",
                "description": "A customer counts as the same when the email matches.",
                "required": true,
                "hidden": false,
                "options": [
                    {"value": "update", "label": "Update the customer", "description": "New values replace the old ones. Empty cells change nothing."},
                    {"value": "skip", "label": "Skip the row", "description": "The customer stays as it is. The summary lists every skipped row."},
                    {"value": "copy", "label": "Add a second customer", "description": "Both stay in the list. You can merge them later."},
                ],
                "custom": false,
                "default": "update",
            },
            {
                "key": "columns",
                "type": "string",
                "title": "Which columns must every file have?",
                "description": "Rows without them are reported and not imported.",
                "required": false,
                "hidden": false,
                "placeholder": "For example: name, email",
                "options": [],
                "custom": true,
            },
        ],
    }});
    t.at(6.0).emit("form.created", form);
    t
}

fn wizard_parser(now: Millis) -> Track {
    let mut t =
        Track::new(now, WIZARD_PARSER, TIDEPOOL, "Read CSV and Excel files", "coder", -9.5 * MINUTE).child_of(WIZARD);
    let command = "bun test test/import/csv-reader.test.ts";
    let failure = format!("{SOLVED_ERROR}\n    at src/import/csv-reader.ts:2:21\n0 pass\n1 fail\n1 error");
    t.pace(320.0 * SECOND).task("Parse CSV and Excel files into rows with a header. Report bad lines by number. Limit the file size with the value in src/lib/env.ts.")
        .step()
        .grep("papaparse|xlsx", "package.json", &["package.json:31 \"papaparse\": \"5.4.1\"", "package.json:44 \"xlsx\": \"0.20.2\""])
        .edit("src/import/csv-reader.ts", 1, "export {};", "import Papa from \"papaparse\";\nimport { env } from \"@/lib/env\";\n\nexport function readCsv(text: string) {\n  if (text.length > env.maxImportSize) throw new Error(\"The file is too large.\");\n  return Papa.parse<Row>(text, { header: true, skipEmptyLines: true });\n}")
        .say("The CSV reader is written and checks the size first. Next are the tests.");
    t.open(-9.5 * MINUTE, -4.0 * SECOND);
    t.pace(1.8 * SECOND).step().read(
        "test/import/fixtures/customers.csv",
        1,
        "name,email,city\nAda Holt,ada@example.com,Leeds\nBen Marsh,ben@example.com,York",
    );
    t.at(3.0).edit("test/import/csv-reader.test.ts", 1, "export {};", "import { expect, it } from \"bun:test\";\nimport { readCsv } from \"../../src/import/csv-reader\";\n\nit(\"reads a header and rows\", () => {\n  expect(readCsv(sample).data).toHaveLength(2);\n});");
    t.at(11.5).step().shell_fails(command, &failure, SOLVED_ERROR, 2.2);
    t.at(17.0)
        .step()
        .think("The file is there, so the import path must be wrong. I will look at how other files import it.");
    t.at(21.0).grep(
        "lib/env",
        "src",
        &["src/server.ts:4 from \"./lib/env\"", "src/import/csv-reader.ts:2 from \"@/lib/env\""],
    );
    t.at(27.0).read("src/lib/env.ts", 1, "export const env = {\n  maxImportSize: 5000000,\n};");
    t.at(34.0).step().shell("bun install", "Checked 412 installs across 388 packages (no changes) [610ms]", 1.4);
    t.at(41.0).shell_fails(command, &failure, SOLVED_ERROR, 2.2);
    t.at(47.0).step().say("Installing again did not help. The module is there, but the test runner cannot find it. I will finish the Excel reader and come back to this.");
    t.at(54.0).edit("src/import/excel-reader.ts", 1, "export {};", "import { read, utils } from \"xlsx\";\n\nexport function readExcel(data: ArrayBuffer) {\n  const book = read(data);\n  return utils.sheet_to_json<Row>(book.Sheets[book.SheetNames[0]]);\n}");
    t.at(64.0).step().think("Excel turns dates into numbers. The reader has to turn them back into dates.");
    t.at(69.0).grep("parseDate", "src", &["src/lib/dates.ts:12 export function parseDate(value: string)"]);
    t.at(76.0).edit(
        "src/import/excel-reader.ts",
        4,
        "  const book = read(data);",
        "  const book = read(data, { cellDates: true });",
    );
    t.at(85.0).step().read("src/lib/dates.ts", 10, "export function parseDate(value: string) {\n  const [day, month, year] = value.split(\"/\").map(Number);\n  return new Date(year, month - 1, day);\n}");
    t.at(94.0).say("The Excel reader keeps dates as dates. The CSV test still cannot load `@/lib/env`.");
    t
}

fn wizard_screens(now: Millis) -> Track {
    let mut t = Track::new(now, WIZARD_SCREENS, TIDEPOOL, "Wizard screens", "coder", -9.3 * MINUTE)
        .child_of(WIZARD)
        .using("kimi-k2.5", "opencode-go", None);
    t.pace(310.0 * SECOND).task("Build the four wizard steps: upload, match columns, preview and done. Use the dialog and table components that exist.")
        .step()
        .read("src/components/dialog.tsx", 9, "export function Dialog({ title, children, onClose }: DialogProps) {\n  return <div role=\"dialog\" aria-label={title}>{children}</div>;\n}")
        .edit("src/import/import-wizard.tsx", 1, "export {};", "const steps = [\"upload\", \"match\", \"preview\", \"done\"] as const;\n\nexport function ImportWizard({ onClose }: Props) {\n  const [step, setStep] = useState<(typeof steps)[number]>(\"upload\");\n  return <Dialog title=\"Import customers\" onClose={onClose}>{screens[step]}</Dialog>;\n}")
        .say("The frame with four steps is there. I am building the upload screen first.");
    t.open(-9.3 * MINUTE, -6.0 * SECOND);
    t.pace(2.0 * SECOND).step().think("The upload step should accept a dropped file as well as the file button.");
    t.at(0.6).edit("src/import/upload-step.tsx", 1, "export {};", "export function UploadStep({ onFile }: Props) {\n  return (\n    <label onDrop={(event) => onFile(event.dataTransfer.files[0])}>\n      Drop a file here or choose one\n      <input type=\"file\" accept=\".csv,.xlsx\" />\n    </label>\n  );\n}");
    t.at(10.0).step().read("src/components/table.tsx", 14, "export function Table<T>({ rows, columns }: TableProps<T>) {\n  return <table>{rows.map((row) => renderRow(row, columns))}</table>;\n}");
    t.at(18.0).say("The table component fits the preview. The column step needs a select for each header.");
    t.at(24.0).step().edit("src/import/match-step.tsx", 1, "export {};", "export function MatchStep({ headers, onMatch }: Props) {\n  return headers.map((header) => (\n    <Select key={header} label={header} options={fields} onChange={(field) => onMatch(header, field)} />\n  ));\n}");
    t.at(35.0).grep(
        "export function Select",
        "src/components",
        &["src/components/select.tsx:8 export function Select"],
    );
    t.at(42.0).step().shell("bun run typecheck", "$ tsc --noEmit\nDone in 5.0s", 5.0);
    t.at(53.0).think("Most files use the same names as our fields, so the wizard can match those by itself.");
    t.at(58.0).edit("src/import/match-step.tsx", 1, "export function MatchStep({ headers, onMatch }: Props) {", "const guess = (header: string) => fields.find((field) => field.toLowerCase() === header.trim().toLowerCase());\n\nexport function MatchStep({ headers, onMatch }: Props) {");
    t.at(68.0).step().edit("src/import/preview-step.tsx", 1, "export {};", "export function PreviewStep({ rows, columns }: Props) {\n  return <Table rows={rows.slice(0, 20)} columns={columns} />;\n}");
    t.at(78.0)
        .say("The preview shows the first 20 rows. The last screen will list how many rows were imported and skipped.");
    t.at(86.0).step().edit("src/import/done-step.tsx", 1, "export {};", "export function DoneStep({ imported, skipped }: Props) {\n  return <p>{imported} customers imported, {skipped} skipped.</p>;\n}");
    t.at(96.0).read(
        "src/customers/customers-page.tsx",
        20,
        "<Toolbar>\n  <Button onClick={add}>Add customer</Button>\n</Toolbar>",
    );
    t
}

fn migrate(now: Millis) -> Track {
    let mut t = Track::new(now, MIGRATE, TIDEPOOL, "Migrate the database", "coder", -8.5 * MINUTE).using(
        "muse-ember-1.1",
        "opencode-go",
        Some("medium"),
    );
    t.pace(62.0 * SECOND).user("Move the customer addresses into their own table. Keep the old columns until the next release.")
        .step()
        .read("db/schema.sql", 40, "create table customers (\n  id uuid primary key,\n  email text not null,\n  street text,\n  city text\n);")
        .edit("db/migrations/0042_addresses.sql", 1, "-- empty migration", "create table addresses (\n  id uuid primary key,\n  customer_id uuid not null unique references customers (id),\n  street text,\n  city text\n);\ninsert into addresses select gen_random_uuid(), id, street, city from customers;")
        .step()
        .shell_fails("bun run db:migrate", "Applying 0042_addresses.sql\nerror: duplicate key value violates unique constraint \"addresses_customer_id_key\"\nRolled back 0042_addresses.sql", "Command failed with exit code 1: duplicate key value violates unique constraint \"addresses_customer_id_key\"", 7.5)
        .say("The migration was rolled back because some customers already have an address row. I will look for the older table before I try again.")
        .step()
        .grep("addresses", "db/migrations", &["db/migrations/0031_shipping.sql:4 create table if not exists addresses"])
        .end("tool-calls")
        .finish("session.execution.failed", Some(json!({"type": "provider_overloaded", "message": "The provider is overloaded and 5 retries failed. The migration is not applied.", "status": 529})));
    t
}

fn rename(now: Millis) -> Track {
    let mut t = Track::new(now, RENAME, TIDEPOOL, "Rename the settings page", "coder", -17.0 * MINUTE).using(
        "claude-haiku-4.5",
        "anthropic",
        None,
    );
    t.pace(170.0 * SECOND)
        .user("Rename the settings page to Preferences everywhere, also in the address and the menu.")
        .step()
        .grep(
            "settings",
            "src/pages",
            &["src/pages/settings.tsx:5 export function SettingsPage", "src/pages/index.ts:9 settings"],
        )
        .shell("git mv src/pages/settings.tsx src/pages/preferences.tsx", "", 0.4)
        .edit("src/pages/preferences.tsx", 5, "export function SettingsPage() {", "export function PreferencesPage() {")
        .say("The page and its file have the new name. I will check the links in the whole app now.");
    t.open(-17.0 * MINUTE, -9.0 * MINUTE - 3.0 * SECOND);
    t.pace(SECOND).step();
    t.at(-9.0 * 60.0 - 0.1);
    t.hold("shell", json!({"command": "bun run test:e2e --grep settings", "workdir": TIDEPOOL_DIR}));
    t
}

fn done_table(now: Millis) -> Track {
    let mut t = Track::new(now, DONE_TABLE, HARBOR, "Make the invoice table sortable", "coder", -41.0 * MINUTE).using(
        "muse-ember-1.1",
        "opencode-go",
        Some("medium"),
    );
    let command = "bun test test/http/payments-api.spec.ts";
    t.pace(48.0 * SECOND).user("Let people sort the invoice table by date, amount and status. Keep the choice when they change page.")
        .step()
        .read("src/payments/invoices.ts", 22, "export async function listInvoices(page: number) {\n  return db.invoice.findMany({ skip: page * 50, take: 50 });\n}")
        .edit("src/payments/invoices.ts", 22, "export async function listInvoices(page: number) {\n  return db.invoice.findMany({ skip: page * 50, take: 50 });\n}", "export async function listInvoices(page: number, sort: InvoiceSort = \"date\") {\n  return db.invoice.findMany({ orderBy: columns[sort], skip: page * 50, take: 50 });\n}")
        .step()
        .shell_fails(command, "$ bun test test/http/payments-api.spec.ts\nReferenceError: columns is not defined\n      at src/payments/invoices.ts:23:47\n12 pass\n2 fail", "Command failed with exit code 1: ReferenceError: columns is not defined", 2.8)
        .edit("src/payments/invoices.ts", 18, "type InvoiceSort = string;", "const columns = { date: \"issuedAt\", amount: \"total\", status: \"status\" } as const;\ntype InvoiceSort = keyof typeof columns;")
        .shell(command, "$ bun test test/http/payments-api.spec.ts\n14 pass\n0 fail\nRan 14 tests in 1.92s", 2.7)
        .step()
        .say("The invoice table sorts by date, amount and status. The choice is part of the address, so it stays when people change page. All 14 payment tests pass.")
        .end("stop")
        .finish("session.execution.succeeded", None);
    t
}

fn done_guide(now: Millis) -> Track {
    let mut t = Track::new(now, DONE_GUIDE, LIGHTHOUSE, "Write the deploy guide", "writer", -27.0 * MINUTE).using(
        "gpt-5.2-mini",
        "openai",
        Some("medium"),
    );
    t.pace(45.0 * SECOND).user("Write a short deploy guide for new people on the team. Include how to roll back.")
        .step()
        .read(".github/workflows/deploy.yml", 1, "name: deploy\non:\n  push:\n    tags: [\"v*\"]")
        .grep("deploy", "scripts", &["scripts/deploy.ts:8 export async function deploy(tag: string)", "scripts/rollback.ts:5 export async function rollback(tag: string)"])
        .step()
        .read("scripts/rollback.ts", 5, "export async function rollback(tag: string) {\n  await switchTo(tag);\n  await checkHealth();\n}")
        .edit("docs/deploy.md", 1, "# Deploy", "# Deploy\n\nPush a tag that starts with `v`. The deploy takes about four minutes.\n\n## Roll back\n\nRun `bun scripts/rollback.ts v1.8.2` with the last good tag. It checks the health page before it ends.")
        .step()
        .say("The guide is in `docs/deploy.md`. It covers how to deploy, how to see that it worked and how to roll back. I did not run a deploy.")
        .end("stop")
        .finish("session.execution.succeeded", None);
    t
}

fn done_charge(now: Millis) -> Track {
    let mut t = Track::new(now, DONE_CHARGE, HARBOR, "Fix the double charge on extensions", "coder", -1.2 * DAY);
    let command = "bun test test/http/bookings-api.spec.ts";
    t.pace(95.0 * SECOND).user("Two customers were charged twice when they made their stay longer. Find the cause and fix it.")
        .step()
        .grep("chargeExtension", "src", &["src/bookings/extension-requests.ts:33 chargeExtension(request)", "src/payments/stripe-webhooks.ts:58 chargeExtension(request)"])
        .read("src/payments/stripe-webhooks.ts", 54, "case \"checkout.completed\":\n  const request = await findExtension(event);\n  if (request) await chargeExtension(request);\n  break;")
        .think("The request and the webhook both charge. The webhook also arrives twice when our answer is slow.")
        .step()
        .edit("src/payments/payment-service.ts", 71, "  return stripe.charges.create({ amount, customer });", "  return stripe.charges.create({ amount, customer }, { idempotencyKey: request.id });")
        .edit("src/payments/stripe-webhooks.ts", 56, "  if (request) await chargeExtension(request);", "  if (request) await markPaid(request);")
        .shell_fails(command, "$ bun test test/http/bookings-api.spec.ts\nerror: expect(received).toBe(expected)\n  Expected: \"paid\"\n  Received: \"pending\"\n17 pass\n1 fail", "Command failed with exit code 1: marks an extension as paid", 3.4)
        .step()
        .edit("src/bookings/extension-requests.ts", 40, "  status: \"pending\",", "  status: charge.paid ? \"paid\" : \"pending\",")
        .shell(command, "$ bun test test/http/bookings-api.spec.ts\n18 pass\n0 fail\nRan 18 tests in 2.40s", 3.2)
        .say("The booking request and the payment webhook both charged the card. Only the request charges now, and a repeated request reuses the first charge. All 18 booking tests pass.")
        .end("stop")
        .finish("session.execution.succeeded", None);
    t
}

fn done_holds(now: Millis) -> Track {
    let mut t = Track::new(now, DONE_HOLDS, HARBOR, "Write tests for hold expiry", "tester", -2.1 * DAY - 3.0 * HOUR)
        .using("muse-ember-1.1", "opencode-go", Some("low"));
    let command = "bun test test/bookings/hold-expiry.spec.ts";
    t.pace(70.0 * SECOND).user("Hold expiry has no tests. Cover the normal case, a hold that is paid at the last second and a clock change.")
        .step()
        .read("src/bookings/hold-expiry.ts", 7, "export function isExpired(hold: Hold, now = Date.now()) {\n  return !hold.paidAt && hold.expiresAt.getTime() <= now;\n}")
        .edit("test/bookings/hold-expiry.spec.ts", 1, "export {};", "import { describe, expect, it } from \"bun:test\";\nimport { isExpired } from \"../../src/bookings/hold-expiry\";\n\ndescribe(\"hold expiry\", () => {\n  it(\"ends after 20 minutes\", () => expect(isExpired(hold, later(20))).toBe(true));\n  it(\"keeps a paid hold\", () => expect(isExpired({ ...hold, paidAt }, later(20))).toBe(false));\n  it(\"ignores a clock change\", () => expect(isExpired(hold, overClockChange)).toBe(false));\n});")
        .step()
        .shell(command, "$ bun test test/bookings/hold-expiry.spec.ts\n3 pass\n0 fail\nRan 3 tests in 214ms", 1.1)
        .say("Hold expiry has three tests and they pass. The code was right, so I changed only the tests.")
        .end("stop")
        .finish("session.execution.succeeded", None);
    t
}

fn done_store(now: Millis) -> Track {
    let mut t = Track::new(now, DONE_STORE, LIGHTHOUSE, "Split the site store into modules", "coder", -3.0 * DAY)
        .using("claude-sonnet-4.5", "anthropic", None);
    t.pace(130.0 * SECOND).user("src/state/site-store.ts has grown to 900 lines. Split it by topic without changing what it exports.")
        .step()
        .read("src/state/site-store.ts", 1, "export const siteStore = createStore(initial);\nexport const useSites = () => siteStore.use(\"sites\");\nexport const useAlerts = () => siteStore.use(\"alerts\");")
        .grep("state/site-store", "src", &["src/pages/sites.tsx:4", "src/pages/report.tsx:6", "src/components/alert-list.tsx:2"])
        .step()
        .edit("src/state/alerts.ts", 1, "export {};", "import { siteStore } from \"./store\";\n\nexport const useAlerts = () => siteStore.use(\"alerts\");")
        .edit("src/state/site-store.ts", 3, "export const useAlerts = () => siteStore.use(\"alerts\");", "export { useAlerts } from \"./alerts\";")
        .shell("bun run typecheck", "$ tsc --noEmit\nDone in 6.2s", 6.2)
        .step()
        .say("Alerts have their own file and every import still works. Reports and sites are next.")
        .end("stop")
        .finish("session.execution.interrupted", None);
    t
}

fn done_picker(now: Millis) -> Track {
    let mut t =
        Track::new(now, DONE_PICKER, TIDEPOOL, "Fix the date picker on small screens", "coder", -4.0 * DAY + HOUR);
    let file = "src/components/date-picker.tsx";
    t.pace(36.0 * SECOND)
        .user("The date picker is cut off on phones. Make it fit.")
        .step()
        .read(
            file,
            28,
            "return (\n  <div className=\"picker\" style={{ width: 340 }}>\n    {weeks.map(renderWeek)}\n  </div>\n);",
        )
        .edit(
            file,
            29,
            "  <div className=\"picker\" style={{ width: 340 }}>",
            "  <div className=\"picker\" style={{ width: \"min(340px, 100vw)\" }}>",
        )
        .say("The date picker is never wider than the screen now.")
        .end("stop")
        .finish("session.execution.succeeded", None);
    t.cursor += 14.0 * MINUTE;
    t.user("It is still broken on my phone. The picker opens below the edge of the screen and I cannot reach the last week.");
    t.emit("session.execution.started", json!({"sessionID": DONE_PICKER}));
    t.step()
        .think("The width was only half of it. The picker always opens downward, so it needs to open upward when there is no room below.")
        .grep("usePopover", "src/components", &["src/components/select.tsx:17 usePopover({ flip: true })", "src/components/date-picker.tsx:12 usePopover()"])
        .edit(file, 12, "  const popover = usePopover();", "  const popover = usePopover({ flip: true, padding: 8 });")
        .shell("bun test test/components/date-picker.test.tsx", "$ bun test test/components/date-picker.test.tsx\n6 pass\n0 fail\nRan 6 tests in 640ms", 1.9)
        .say("The picker now opens upward when there is no room below, the same way the select does. The 6 picker tests pass, but I cannot check a real phone from here.")
        .end("stop")
        .finish("session.execution.succeeded", None);
    t
}

fn done_leak(now: Millis) -> Track {
    let mut t = Track::new(now, DONE_LEAK, LIGHTHOUSE, "Find the memory leak in the image cache", "coder", -4.8 * DAY)
        .using("kimi-k2.5", "opencode-go", Some("thinking"));
    t.pace(80.0 * SECOND).user("The server uses more memory every day until it restarts. I think it is the image cache.")
        .step()
        .read("src/images/image-cache.ts", 6, "const cache = new Map<string, Buffer>();\n\nexport function remember(key: string, image: Buffer) {\n  cache.set(key, image);\n}")
        .think("Nothing ever leaves the map. A limit by size would fix it, but I should measure first to be sure this is the leak.")
        .step()
        .shell_fails("bun scripts/heap-profile.ts --minutes 10", "Recording heap for 10 minutes\nerror: JavaScript heap out of memory\nExit code 134", "Command failed with exit code 134: JavaScript heap out of memory", 58.0)
        .shell_fails("bun scripts/heap-profile.ts --minutes 2", "Recording heap for 2 minutes\nerror: JavaScript heap out of memory\nExit code 134", "Command failed with exit code 134: JavaScript heap out of memory", 41.0)
        .step()
        .say("The profile needs more memory than this machine has, so I have no measurement yet. The cache never removes anything, which fits what you see.")
        .end("tool-calls")
        .finish("session.execution.failed", Some(json!({"type": "context_overflow", "message": "The conversation no longer fits the model. Start a new session or compact this one."})));
    t
}
