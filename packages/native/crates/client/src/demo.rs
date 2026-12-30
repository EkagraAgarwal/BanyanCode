//! Scripted demo data and playback for the native app.
//!
//! The seed is the state at the moment demo mode opens. The script then
//! continues the same sessions as live events, so the store only ever sees
//! shapes the server sends.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use serde_json::{Value, json};

use crate::events::Event;
use crate::model::*;

pub struct Seed {
    pub sessions: Vec<SessionInfo>,
    /// Oldest first within each session.
    pub messages: Vec<(Id, Vec<Message>)>,
    pub projects: Vec<Project>,
    pub agents: Vec<AgentInfo>,
    pub models: Vec<ModelInfo>,
    pub providers: Vec<ProviderInfo>,
    pub commands: Vec<CommandInfo>,
    pub limits: UsageLimits,
    /// The open session's spending limit, as the spending plugin tells it.
    pub spend: Value,
    /// Agents that wait for a free slot, as the mesh plugin tells them.
    pub queue: Value,
    /// The session the app opens on.
    pub active: Id,
    pub files: Vec<GraphFile>,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    /// Working tree changes, as unified diffs.
    pub diffs: Vec<FileDiff>,
    /// The open session's plan and to-do list, as the plan plugin sends them.
    pub plan: Value,
}

/// One event and how long to wait before it, in milliseconds.
pub struct Beat {
    pub after: u64,
    pub event: Event,
}

const LEAD: &str = "ses_demo_lead";
const SERVER: &str = "ses_demo_server";
const CLIENT: &str = "ses_demo_client";
const SCOUT: &str = "ses_demo_scout";
const REVIEWER: &str = "ses_demo_reviewer";
const STORE: &str = "ses_demo_store";
const HARBOR: &str = "proj_harbor";
const HARBOR_DIR: &str = r"C:\work\harbor";
const MINUTE: f64 = 60_000.0;
const HOUR: f64 = 3_600_000.0;
const DAY: f64 = 86_400_000.0;

const M_LEAD_1: &str = "msg_demo_lead_1";
const M_LEAD_2: &str = "msg_demo_lead_2";
const M_LEAD_3: &str = "msg_demo_lead_3";
const M_LEAD_4: &str = "msg_demo_lead_4";
const M_LEAD_5: &str = "msg_demo_lead_5";
const M_LEAD_6: &str = "msg_demo_lead_6";
const M_SERVER_1: &str = "msg_demo_server_1";
const M_SERVER_2: &str = "msg_demo_server_2";
const M_SERVER_3: &str = "msg_demo_server_3";
const M_SERVER_4: &str = "msg_demo_server_4";
const M_CLIENT_1: &str = "msg_demo_client_1";
const M_CLIENT_2: &str = "msg_demo_client_2";
const M_CLIENT_3: &str = "msg_demo_client_3";
const M_SCOUT_1: &str = "msg_demo_scout_1";
const M_REVIEWER_1: &str = "msg_demo_reviewer_1";
const M_REVIEWER_2: &str = "msg_demo_reviewer_2";
const CALL_SERVER_EDIT: &str = "call_demo_server_edit_1";

/// A graph file named by BANYANCODE_DEMO_GRAPH, made by script/demo-graph.py.
/// Only driver builds read it, so a release demo never loads a stray file. A
/// missing or unreadable file leaves the built-in demo graph in place.
#[cfg(feature = "driver")]
fn loaded_graph() -> Option<(Vec<GraphFile>, Vec<GraphNode>, Vec<GraphEdge>)> {
    #[derive(serde::Deserialize)]
    struct Loaded {
        #[serde(default)]
        files: Vec<GraphFile>,
        #[serde(default)]
        nodes: Vec<GraphNode>,
        #[serde(default)]
        edges: Vec<GraphEdge>,
    }
    let path = std::env::var_os("BANYANCODE_DEMO_GRAPH")?;
    let text = std::fs::read_to_string(path).ok()?;
    let loaded: Loaded = serde_json::from_str(&text).ok()?;
    if loaded.files.is_empty() {
        return None;
    }
    Some((loaded.files, loaded.nodes, loaded.edges))
}

#[cfg(not(feature = "driver"))]
fn loaded_graph() -> Option<(Vec<GraphFile>, Vec<GraphNode>, Vec<GraphEdge>)> {
    None
}

pub fn seed(now: Millis) -> Seed {
    let (mut sessions, mut messages) = demo_seed(now);
    let (other_sessions, other_messages) = other_seed(now);
    sessions.extend(other_sessions);
    messages.extend(other_messages);
    let (tool_sessions, tool_messages) = tool_seed(now);
    sessions.extend(tool_sessions);
    messages.extend(tool_messages);
    let (files, nodes, edges) = loaded_graph().unwrap_or_else(graph);
    Seed {
        sessions,
        messages,
        projects: projects(now),
        agents: agents(),
        models: models(),
        providers: providers(),
        commands: commands(),
        limits: limits(now),
        active: id(LEAD),
        files,
        nodes,
        edges,
        diffs: diffs(),
        plan: plan(now - 29.0 * MINUTE),
        queue: json!({ "waiting": [{
            "callID": "call_wait_tester",
            "sessionID": LEAD,
            "agent": "coder",
            "description": "Browser test for the whole passkey sign-in",
            "since": now,
        }] }),
        spend: json!({ "rootSessionID": LEAD, "spent": 0, "limit": 5, "source": "config", "waiting": [] }),
    }
}

fn plan(updated: Millis) -> Value {
    let mut state: Value = serde_json::from_str(include_str!("demo_plan.json")).unwrap_or_default();
    state["plan"]["updatedAt"] = json!(updated);
    state
}

/// The plan as the work goes on: items finish, and what the scout found changes one step.
fn plan_beats(builder: &mut Builder, now: Millis) {
    let mut state = plan(now - 29.0 * MINUTE);
    let mut send = |at: u64, done: &[usize], started: &[usize], found: bool| {
        for ix in done {
            state["todos"][*ix]["status"] = json!("completed");
        }
        for ix in started {
            state["todos"][*ix]["status"] = json!("in_progress");
        }
        if found {
            let step = &mut state["plan"]["sections"][3];
            step["html"] = json!(
                "<p>The cookie gains a field that says how the owner signed in. Four places read it, one more than planned: the middleware, the sign-out handler, the night job that expires sessions, and the harbour master's export.</p><div class=\"note\"><p>The export treats an unknown field as an error, so it has to change first.</p></div>"
            );
            step["version"] = json!(2);
            state["plan"]["version"] = json!(2);
            state["plan"]["updatedAt"] = json!(now + at as f64);
            state["plan"]["note"] =
                json!("The scout found a fourth reader of the cookie, the harbour master's export.");
        }
        builder.push(at, "rpc.banyancode.plan.changed", json!({ "sessionID": LEAD, "state": state }));
    };
    send(8_500, &[0], &[5], false);
    send(16_000, &[], &[], true);
    send(39_500, &[2, 5], &[3], false);
    send(60_000, &[3], &[6, 7], false);
}

fn id(value: &str) -> Id {
    Id::from(value)
}

fn model_ref(model: &str, provider: &str, variant: Option<&str>) -> ModelRef {
    ModelRef { id: model.to_owned(), provider: provider.to_owned(), variant: variant.map(str::to_owned) }
}

fn lead_model() -> ModelRef {
    model_ref("muse-ember-1.1", "opencode-go", Some("high"))
}

fn coder_model() -> ModelRef {
    model_ref("deepseek-v4.1-flash", "opencode-go", None)
}

pub(crate) fn model_for_agent(agent: &str) -> ModelRef {
    match agent {
        "orchestrator" => lead_model(),
        "reviewer" => model_ref("muse-ember-1.1", "opencode-go", Some("medium")),
        "writer" => model_ref("gpt-5.2-mini", "openai", Some("medium")),
        _ => coder_model(),
    }
}

pub(crate) fn tokens(input: f64, output: f64, reasoning: f64, cache_read: f64, cache_write: f64) -> Tokens {
    Tokens { input, output, reasoning, cache: CacheTokens { read: cache_read, write: cache_write } }
}

pub(crate) fn sess(
    session: &str,
    parent: Option<&str>,
    project: &str,
    directory: &str,
    title: &str,
    created: Millis,
    updated: Millis,
) -> SessionInfo {
    SessionInfo {
        id: id(session),
        parent: parent.map(id),
        project: project.to_owned(),
        agent: None,
        model: None,
        cost: 0.0,
        tokens: Tokens::default(),
        outcome: None,
        time: SessionTime { created, updated, ..Default::default() },
        title: Some(title.to_owned()),
        metadata: Default::default(),
        revert: None,
        location: Location { directory: directory.to_owned() },
    }
}

pub(crate) fn with_meta(
    mut session: SessionInfo,
    agent: &str,
    model: ModelRef,
    cost: f64,
    session_tokens: Tokens,
    outcome: Option<Outcome>,
) -> SessionInfo {
    session.agent = Some(agent.to_owned());
    session.model = Some(model);
    session.cost = cost;
    session.tokens = session_tokens;
    session.outcome = outcome;
    session
}

pub(crate) fn user_msg(message: &str, created: Millis, text: &str) -> Message {
    Message {
        id: id(message),
        time: MessageTime { created, ..Default::default() },
        body: MessageBody::User { text: text.to_owned(), files: Vec::new() },
    }
}

fn synthetic_msg(message: &str, created: Millis, text: &str, description: &str) -> Message {
    Message {
        id: id(message),
        time: MessageTime { created, ..Default::default() },
        body: MessageBody::Synthetic { text: text.to_owned(), description: Some(description.to_owned()) },
    }
}

pub(crate) fn idle_msg(message: &str, created: Millis, outcome: Outcome) -> Message {
    Message {
        id: id(message),
        time: MessageTime { created, ..Default::default() },
        body: MessageBody::Idle { outcome: Some(outcome), error: None },
    }
}

pub(crate) fn assistant_msg(
    message: &str,
    created: Millis,
    agent: &str,
    model: ModelRef,
    content: Vec<Part>,
) -> Message {
    Message {
        id: id(message),
        time: MessageTime { created, ..Default::default() },
        body: MessageBody::Assistant(Assistant {
            agent: agent.to_owned(),
            model,
            content,
            snapshot: Some(Snapshots {
                start: Some(format!("snap_{message}")),
                end: Some(format!("snap_{message}_end")),
                files: Vec::new(),
            }),
            ..Default::default()
        }),
    }
}

pub(crate) fn finish_msg(
    mut message: Message,
    completed: Millis,
    finish: &str,
    cost: f64,
    message_tokens: Tokens,
) -> Message {
    message.time.completed = Some(completed);
    if let MessageBody::Assistant(assistant) = &mut message.body {
        assistant.finish = Some(finish.to_owned());
        assistant.cost = Some(cost);
        assistant.tokens = Some(message_tokens);
    }
    message
}

pub(crate) fn text_part(text: &str) -> Part {
    Part::Text { text: text.to_owned() }
}

pub(crate) fn reasoning_part(text: &str, created: Millis, completed: Millis) -> Part {
    Part::Reasoning { text: text.to_owned(), time: Some(PartTime { created, ran: None, completed: Some(completed) }) }
}

pub(crate) fn completed_tool(
    call: &str,
    name: &str,
    created: Millis,
    completed: Millis,
    input: Value,
    output: &str,
    metadata: Value,
) -> Box<ToolPart> {
    Box::new(ToolPart {
        id: call.to_owned(),
        name: name.to_owned(),
        state: ToolState::Completed { input, content: vec![ToolContent::Text { text: output.to_owned() }], metadata },
        time: PartTime { created, ran: Some(created + 120.0), completed: Some(completed) },
    })
}

fn running_tool(call: &str, name: &str, created: Millis, input: Value) -> Box<ToolPart> {
    Box::new(ToolPart {
        id: call.to_owned(),
        name: name.to_owned(),
        state: ToolState::Running { input, metadata: Value::Null },
        time: PartTime { created, ran: Some(created + 120.0), completed: None },
    })
}

fn diff_patch(lines: &[&str]) -> String {
    let mut patch = lines.join("\n");
    patch.push('\n');
    patch
}

fn file_diff(file: &str, status: &str, lines: &[&str]) -> FileDiff {
    let patch = diff_patch(lines);
    let additions = patch.lines().filter(|line| line.starts_with('+') && !line.starts_with("+++")).count() as u32;
    let deletions = patch.lines().filter(|line| line.starts_with('-') && !line.starts_with("---")).count() as u32;
    FileDiff { file: file.to_owned(), patch, additions, deletions, status: status.to_owned() }
}

fn demo_seed(now: Millis) -> (Vec<SessionInfo>, Vec<(Id, Vec<Message>)>) {
    let lead_created = now - 31.0 * MINUTE;
    let mut lead = with_meta(
        sess(LEAD, None, HARBOR, HARBOR_DIR, "Add passkey sign-in", lead_created, now - 12_000.0),
        "orchestrator",
        lead_model(),
        0.62,
        tokens(284_000.0, 9_600.0, 41_000.0, 190_000.0, 12_000.0),
        None,
    );
    lead.time.busy = Some(lead_created + 4_000.0);

    let server_created = now - 26.0 * MINUTE;
    let mut server = with_meta(
        sess(
            SERVER,
            Some(LEAD),
            HARBOR,
            HARBOR_DIR,
            "Server: passkey registration and login routes",
            server_created,
            now - 30_000.0,
        ),
        "coder",
        coder_model(),
        0.38,
        tokens(162_000.0, 5_800.0, 24_000.0, 96_000.0, 7_400.0),
        None,
    );
    server.time.busy = Some(server_created + 2_000.0);

    let client_created = now - 25.0 * MINUTE;
    let client = with_meta(
        sess(
            CLIENT,
            Some(LEAD),
            HARBOR,
            HARBOR_DIR,
            "Client: sign-in sheet with passkey prompt",
            client_created,
            client_created + MINUTE,
        ),
        "coder",
        coder_model(),
        0.0,
        Tokens::default(),
        None,
    );

    let scout_created = now - 27.0 * MINUTE;
    let scout_updated = scout_created + 8.0 * MINUTE;
    let mut scout = with_meta(
        sess(
            SCOUT,
            Some(LEAD),
            HARBOR,
            HARBOR_DIR,
            "Find every place that reads the session cookie",
            scout_created,
            scout_updated,
        ),
        "scout",
        coder_model(),
        0.11,
        tokens(48_000.0, 1_900.0, 6_200.0, 31_000.0, 2_100.0),
        Some(Outcome::Succeeded),
    );
    scout.time.busy = Some(scout_created + MINUTE);
    scout.time.idle = Some(scout_updated);

    let reviewer_created = now - 25.0 * MINUTE;
    let reviewer = with_meta(
        sess(
            REVIEWER,
            Some(LEAD),
            HARBOR,
            HARBOR_DIR,
            "Review the passkey change",
            reviewer_created,
            reviewer_created + MINUTE,
        ),
        "reviewer",
        model_ref("muse-ember-1.1", "opencode-go", Some("medium")),
        0.0,
        Tokens::default(),
        None,
    );

    let store_created = now - 24.0 * MINUTE;
    let mut store = with_meta(
        sess(
            STORE,
            None,
            HARBOR,
            HARBOR_DIR,
            "Server: move sessions to the new store",
            store_created,
            now - 9.0 * MINUTE,
        ),
        "coder",
        coder_model(),
        0.21,
        tokens(88_000.0, 3_100.0, 12_000.0, 54_000.0, 4_200.0),
        None,
    );
    store.time.busy = Some(store_created + 2_000.0);

    let sessions = vec![lead, server, client, scout, reviewer, store];
    let messages = vec![
        (id(LEAD), lead_transcript(now)),
        (id(SERVER), server_transcript(now)),
        (id(CLIENT), client_transcript(now)),
        (id(SCOUT), scout_transcript(now)),
        (id(REVIEWER), Vec::new()),
        (id(STORE), store_transcript(now)),
    ];
    (sessions, messages)
}

fn store_transcript(now: Millis) -> Vec<Message> {
    let created = now - 24.0 * MINUTE;
    let mut messages = vec![user_msg(
        "msg_demo_store_1",
        created + 2_000.0,
        "Move the sessions to the new store and run the migration tests.",
    )];
    for ix in 0..3 {
        let at = created + 30_000.0 + ix as f64 * 2.0 * MINUTE;
        messages.push(finish_msg(
            assistant_msg(
                &format!("msg_demo_store_run_{ix}"),
                at,
                "coder",
                coder_model(),
                vec![Part::Tool(completed_tool(
                    &format!("call_demo_store_{ix}"),
                    "shell",
                    at,
                    at + 30_000.0,
                    json!({ "command": "bun run test:migration" }),
                    "pass",
                    json!({ "exitCode": 0 }),
                ))],
            ),
            at + 30_000.0,
            "stop",
            0.02,
            tokens(20_000.0, 800.0, 3_000.0, 12_000.0, 900.0),
        ));
    }
    messages.push(assistant_msg(
        "msg_demo_store_5",
        now - 9.0 * MINUTE,
        "coder",
        coder_model(),
        vec![Part::Tool(running_tool(
            "call_demo_store_dry",
            "shell",
            now - 9.0 * MINUTE,
            json!({ "command": "bun run migrate --dry-run" }),
        ))],
    ));
    messages
}

fn lead_transcript(now: Millis) -> Vec<Message> {
    let user_at = now - 31.0 * MINUTE + 4_000.0;
    let a = user_at + 5_000.0;
    let plan = "\
## Plan: passkey sign-in\n\
\n\
I traced the current sign-in path. The cookie is created in `src/auth/session.ts`, read by the middleware in `src/http/middleware.ts`, and cleared on sign-out in `src/auth/password-login.ts`.\n\
\n\
- Add registration and login assertion routes under `src/auth/passkey-routes.ts`.\n\
- Extend `createSession` with a passkey flag so the signed value records how the user signed in.\n\
- Add a passkey button to the sign-in sheet while keeping the email link form below it.\n\
- Keep magic links for berth owners on devices without WebAuthn support.\n\
\n\
| File | Change |\n\
| --- | --- |\n\
| `src/auth/passkey-routes.ts` | New routes for registration options and login assertions |\n\
| `src/auth/session.ts` | Record the sign-in method in the session cookie |\n\
| `src/components/sign-in-sheet.tsx` | Passkey button and error state |\n\
| `src/db/schema.prisma` | Store credential id, public key, and sign counter |\n\
\n\
```typescript\n\
export function registrationOptions(userId: string) {\n\
\x20 return {\n\
\x20   rp: { id: \"harbor.example\", name: \"Harbor\" },\n\
\x20   user: { id: userId, name: \"Berth owner\" },\n\
\x20   authenticatorSelection: { residentKey: \"preferred\" },\n\
\x20 };\n\
}\n\
```\n\
\n\
The scout is checking the remaining cookie readers. The server coder has started on the routes, and I will start the client coder and reviewer next.";
    let assistant = finish_msg(
        assistant_msg(
            M_LEAD_1,
            a,
            "orchestrator",
            lead_model(),
            vec![
                reasoning_part(
                    "The user wants passkeys added without removing email links. I need to find where the session cookie is created and read, check how the sign-in sheet is put together, and confirm the WebAuthn calls the browser expects before splitting the work.",
                    a + 1_000.0,
                    a + 54_000.0,
                ),
                Part::Tool(completed_tool(
                    "call_demo_lead_read_1",
                    "read",
                    a + 60_000.0,
                    a + 95_000.0,
                    json!({"path": "src/auth/session.ts"}),
                    "src/auth/session.ts\n12 export const SESSION_COOKIE = \"harbor-session\";\n27 export function createSession(userId: string) {\n41 export function readSessionCookie(req: Request) {",
                    json!({"path": "src/auth/session.ts", "lines": 64}),
                )),
                Part::Tool(completed_tool(
                    "call_demo_lead_grep_1",
                    "grep",
                    a + 110_000.0,
                    a + 135_000.0,
                    json!({"pattern": "harbor-session|readSessionCookie|createSession", "path": "src"}),
                    "9 matches in 6 files\nsrc/http/middleware.ts:44 readSessionCookie(req)\nsrc/auth/password-login.ts:31 createSession(user.id)\nsrc/auth/session.ts:12 SESSION_COOKIE definition",
                    json!({"matches": 9, "files": ["src/http/middleware.ts", "src/auth/password-login.ts", "src/auth/session.ts"]}),
                )),
                Part::Tool(completed_tool(
                    "call_demo_lead_web_1",
                    "webfetch",
                    a + 150_000.0,
                    a + 185_000.0,
                    json!({"url": "https://developer.mozilla.org/en-US/docs/Web/API/WebAuthn_API"}),
                    "navigator.credentials.create(publicKey) returns a public key credential for registration. navigator.credentials.get(publicKey) returns an assertion for sign-in. The client must send the raw credential id and attestation or assertion data to the server for verification.",
                    json!({"status": 200, "url": "https://developer.mozilla.org/en-US/docs/Web/API/WebAuthn_API"}),
                )),
                Part::Tool(completed_tool(
                    "call_demo_lead_shell_1",
                    "shell",
                    a + 200_000.0,
                    a + 235_000.0,
                    json!({"command": "bun test src/auth/session.test.ts", "workdir": HARBOR_DIR}),
                    "$ bun test src/auth/session.test.ts\n4 pass\n0 fail\nRan 4 tests in 812ms",
                    json!({"exitCode": 0, "durationMs": 812}),
                )),
                Part::Tool(completed_tool(
                    "call_demo_lead_task_scout",
                    "task",
                    a + 250_000.0,
                    a + 285_000.0,
                    json!({"agent": "scout", "title": "Find every place that reads the session cookie", "description": "Search src and test for readers of the harbor-session cookie and report file and line for each."}),
                    "Started scout session ses_demo_scout to find every session cookie reader.",
                    json!({"sessionID": SCOUT, "agent": "scout"}),
                )),
                Part::Tool(completed_tool(
                    "call_demo_lead_task_server",
                    "task",
                    a + 300_000.0,
                    a + 340_000.0,
                    json!({"agent": "coder", "title": "Server: passkey registration and login routes", "description": "Add passkey registration and login assertion routes, extend createSession with a passkey flag, and add the credential fields to the schema."}),
                    "Started coder session ses_demo_server to add the passkey routes.",
                    json!({"sessionID": SERVER, "agent": "coder"}),
                )),
                text_part(plan),
            ],
        ),
        a + 390_000.0,
        "tool-calls",
        0.18,
        tokens(71_000.0, 2_400.0, 9_800.0, 44_000.0, 3_100.0),
    );
    vec![
        user_msg(
            "msg_demo_lead_user_1",
            user_at,
            "Add passkey sign-in to harbor, and keep the existing email links working for berth owners who do not have a passkey yet. The routes are in src/auth and the session handling is in src/auth/session.ts. Please keep the change small enough to review in one sitting.",
        ),
        assistant,
    ]
}

fn scout_transcript(now: Millis) -> Vec<Message> {
    let created = now - 27.0 * MINUTE;
    let a = created + 2_000.0;
    let assistant = finish_msg(
        assistant_msg(
            M_SCOUT_1,
            a,
            "scout",
            coder_model(),
            vec![
                reasoning_part(
                    "I need readers of the session cookie, not places that set it. I will search for the cookie name and for the readSessionCookie helper, then read the middleware to confirm how the value is used.",
                    a + 500.0,
                    a + 31_000.0,
                ),
                Part::Tool(completed_tool(
                    "call_demo_scout_grep_1",
                    "grep",
                    a + 35_000.0,
                    a + 58_000.0,
                    json!({"pattern": "harbor-session|readSessionCookie|document\\.cookie", "path": "src"}),
                    "9 matches in 6 files\nsrc/http/middleware.ts:44 const session = readSessionCookie(req)\nsrc/auth/session.ts:41 export function readSessionCookie\nsrc/jobs/expiry-sweeper.ts:18 readSessionCookie in a signed request test\ntest/http/middleware.spec.ts:63 builds a request with the session cookie",
                    json!({"matches": 9, "files": ["src/http/middleware.ts", "src/auth/session.ts", "src/jobs/expiry-sweeper.ts", "test/http/middleware.spec.ts"]}),
                )),
                Part::Tool(completed_tool(
                    "call_demo_scout_read_1",
                    "read",
                    a + 65_000.0,
                    a + 88_000.0,
                    json!({"path": "src/http/middleware.ts"}),
                    "src/http/middleware.ts\n40 export function requireSession(req: Request) {\n44   const session = readSessionCookie(req);\n45   if (!session) return null;\n46   return session;\n47 }",
                    json!({"path": "src/http/middleware.ts", "lines": 72}),
                )),
                text_part(
                    "Cookie readers outside `src/auth/session.ts`:\n\n- `src/http/middleware.ts:44` reads the cookie on every request and attaches the session to the request.\n- `src/jobs/expiry-sweeper.ts:18` builds a signed request with the cookie in a test fixture.\n- `test/http/middleware.spec.ts:63` sets the cookie when testing unauthenticated requests.\n\n`src/auth/password-login.ts:31` writes the cookie through `createSession`. Nothing in the client bundle reads `document.cookie` for the session, so the signed value format can change without touching browser code.",
                ),
            ],
        ),
        a + 150_000.0,
        "stop",
        0.04,
        tokens(18_000.0, 640.0, 2_100.0, 11_000.0, 900.0),
    );
    vec![
        synthetic_msg(
            "msg_demo_scout_task",
            created,
            "Find every place that reads the session cookie in src and test. Report the file and line for each reader, and say whether client code reads document.cookie for the session.",
            "Scout task",
        ),
        assistant,
        idle_msg("msg_demo_scout_idle", a + 151_000.0, Outcome::Succeeded),
    ]
}

fn server_transcript(now: Millis) -> Vec<Message> {
    let created = now - 26.0 * MINUTE;
    let a = created + 2_000.0;
    let first = finish_msg(
        assistant_msg(
            M_SERVER_1,
            a,
            "coder",
            coder_model(),
            vec![
                reasoning_part(
                    "Start from the password login route and the session helper. I need to see how a session is created today before I add the passkey assertion path next to it.",
                    a + 500.0,
                    a + 28_000.0,
                ),
                Part::Tool(completed_tool(
                    "call_demo_server_read_1",
                    "read",
                    a + 32_000.0,
                    a + 55_000.0,
                    json!({"path": "src/auth/password-login.ts"}),
                    "src/auth/password-login.ts\n18 export async function loginWithPassword(email: string, password: string) {\n29   const user = await verifyPassword(email, password);\n30   if (!user) return null;\n31   createSession(user.id);\n32   return user;\n33 }",
                    json!({"path": "src/auth/password-login.ts", "lines": 48}),
                )),
                Part::Tool(completed_tool(
                    "call_demo_server_read_2",
                    "read",
                    a + 62_000.0,
                    a + 85_000.0,
                    json!({"path": "src/auth/session.ts"}),
                    "src/auth/session.ts\n27 export function createSession(userId: string) {\n28   const value = sign(userId);\n29   return cookie(SESSION_COOKIE, value, { path: \"/\", sameSite: \"lax\" });\n30 }",
                    json!({"path": "src/auth/session.ts", "lines": 64}),
                )),
                Part::Tool(completed_tool(
                    "call_demo_server_edit_sheet",
                    "edit",
                    a + 90_000.0,
                    a + 110_000.0,
                    json!({"path": "src/components/sign-in-sheet.tsx", "oldText": "return <form onSubmit={handleEmail}>", "newText": "return <form onSubmit={handleEmail}>\n  {passkeyError ? <p role=\"alert\">{passkeyError}</p> : null}"}),
                    "Edited src/components/sign-in-sheet.tsx: added a line that shows the assertion error returned by the passkey login route.",
                    json!({"path": "src/components/sign-in-sheet.tsx", "additions": 1, "deletions": 0}),
                )),
                text_part(
                    "Mapped the current login flow. Password login verifies the user, calls `createSession(user.id)`, and returns the user. The passkey login route will follow the same shape and pass a passkey flag into `createSession`. The sheet now shows the assertion error the passkey login route returns.",
                ),
            ],
        ),
        a + 120_000.0,
        "tool-calls",
        0.07,
        tokens(29_000.0, 980.0, 4_400.0, 18_000.0, 1_600.0),
    );
    let b = a + 130_000.0;
    let second = assistant_msg(
        M_SERVER_2,
        b,
        "coder",
        coder_model(),
        vec![
            reasoning_part(
                "The registration route needs the relying party id for harbor.example and a user handle from the signed-in account. I will write the new route file first, then wire it into the session helper.",
                b + 500.0,
                b + 26_000.0,
            ),
            Part::Tool(running_tool(
                CALL_SERVER_EDIT,
                "edit",
                b + 30_000.0,
                json!({"path": "src/auth/passkey-routes.ts", "content": "export const passkeyRoutes = new Hono();\npasskeyRoutes.post(\"/register/options\", async (c) => {\n  const userId = c.req.header(\"x-user-id\") ?? \"\";\n  return c.json(createRegistrationOptions(userId));\n});"}),
            )),
        ],
    );
    vec![
        synthetic_msg(
            "msg_demo_server_task",
            created,
            "Add the passkey registration and login routes in src/auth. Extend createSession in src/auth/session.ts with a passkey flag, add the credential fields to src/db/schema.prisma, and run bun test src/auth when you are done.",
            "Coder task",
        ),
        first,
        second,
    ]
}

fn client_transcript(now: Millis) -> Vec<Message> {
    vec![synthetic_msg(
        "msg_demo_client_task",
        now - 25.0 * MINUTE,
        "Update src/components/sign-in-sheet.tsx. Add a passkey button above the email link form, show a short error when the browser has no passkey, and keep the magic link option visible for berth owners without WebAuthn.",
        "Coder task",
    )]
}

type OtherSpec = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    f64,
    f64,
    Outcome,
    f64,
    Tokens,
    &'static str,
    &'static str,
    &'static str,
);

fn simple_finished(
    first: Message,
    short: &str,
    created: Millis,
    completed: Millis,
    agent: &str,
    answer: &str,
    usage: (f64, Tokens, Outcome),
) -> Vec<Message> {
    let at = created + 9_000.0;
    let assistant = finish_msg(
        assistant_msg(
            &format!("msg_{short}_a1"),
            at,
            agent,
            model_for_agent(agent),
            vec![
                reasoning_part(
                    "I checked the current behaviour and traced the change through the existing tests before writing the final summary.",
                    at + 500.0,
                    at + 18_000.0,
                ),
                text_part(answer),
            ],
        ),
        completed,
        "stop",
        usage.0,
        usage.1,
    );
    vec![first, assistant, idle_msg(&format!("msg_{short}_idle"), completed + 1_000.0, usage.2)]
}

fn other_seed(now: Millis) -> (Vec<SessionInfo>, Vec<(Id, Vec<Message>)>) {
    let specs: &[OtherSpec] = &[
        (
            "ses_other_availability",
            "Fix berth availability race on weekend pricing",
            HARBOR,
            HARBOR_DIR,
            13.0 * DAY + 3.0 * HOUR,
            13.0 * DAY + 1.0 * HOUR,
            Outcome::Succeeded,
            1.84,
            tokens(512_000.0, 14_200.0, 88_000.0, 340_000.0, 18_000.0),
            "coder",
            "Two weekend bookings can reserve the same berth when a hold expires while a second request is pricing it. Trace the hold creation path in src/bookings and make the check atomic.",
            "Wrapped hold creation in a transaction that rechecks berth availability after the weekend rate is priced. Added a regression test with two overlapping holds for the same Saturday night.",
        ),
        (
            "ses_other_exports",
            "Add CSV export for marina occupancy reports",
            HARBOR,
            HARBOR_DIR,
            11.0 * DAY + 5.0 * HOUR,
            11.0 * DAY + 2.0 * HOUR,
            Outcome::Succeeded,
            0.62,
            tokens(188_000.0, 6_400.0, 21_000.0, 120_000.0, 8_200.0),
            "coder",
            "Marina managers want occupancy by berth for a date range as a CSV download from the admin reports page.",
            "Added a CSV export route that streams berth, date, and occupied nights for the selected range. The reports page now has a download button next to the summary table.",
        ),
        (
            "ses_other_search",
            "Investigate slow berth search queries",
            HARBOR,
            HARBOR_DIR,
            9.0 * DAY + 4.0 * HOUR,
            9.0 * DAY,
            Outcome::Succeeded,
            2.35,
            tokens(640_000.0, 11_800.0, 74_000.0, 410_000.0, 15_000.0),
            "scout",
            "Berth search takes over two seconds on the marina map. Profile the query path and find what changed last month.",
            "Found a missing index on berth status and marina id. The new index drops the slowest search from 2.1 seconds to 180 milliseconds in the staging data.",
        ),
        (
            "ses_other_payments",
            "Migrate payment webhooks to signature verification v2",
            HARBOR,
            HARBOR_DIR,
            8.0 * DAY + 6.0 * HOUR,
            8.0 * DAY + 3.0 * HOUR,
            Outcome::Failed,
            3.40,
            tokens(820_000.0, 16_900.0, 96_000.0, 520_000.0, 21_000.0),
            "coder",
            "Move src/payments/stripe-webhooks.ts to signature verification v2 and reject events signed with the old secret.",
            "Migrated the webhook handler to v2 signatures and added tests for both signing secrets. The run stopped when the test dashboard sent live events with the production secret, so the cutover is not enabled yet.",
        ),
        (
            "ses_other_tidepool",
            "Tidepool: add push notification opt-in screen",
            "proj_tidepool",
            r"C:\work\tidepool",
            5.0 * DAY + 2.0 * HOUR,
            4.8 * DAY,
            Outcome::Succeeded,
            0.94,
            tokens(264_000.0, 8_100.0, 30_000.0, 170_000.0, 10_000.0),
            "coder",
            "Add an opt-in screen before the first push permission prompt, with a short explanation and a not now option.",
            "Added the opt-in screen ahead of the system prompt and stored the choice with the device token. Declining still allows the app to ask again after the next booking.",
        ),
        (
            "ses_other_ledger",
            "Ledgerline: reconcile month-end invoice amounts",
            "proj_ledgerline",
            r"C:\work\ledgerline",
            6.0 * DAY + 8.0 * HOUR,
            6.0 * DAY + 5.0 * HOUR,
            Outcome::Succeeded,
            1.27,
            tokens(390_000.0, 9_700.0, 52_000.0, 260_000.0, 13_500.0),
            "planner",
            "Three invoices disagree with the payment ledger at month end. Find the rounding differences and propose a fix.",
            "Traced the differences to per-line rounding in the tax step. The plan rounds each invoice once at the end, which matches the ledger for all three months checked.",
        ),
        (
            "ses_other_flaky",
            "Fix flaky booking expiry tests",
            HARBOR,
            HARBOR_DIR,
            4.0 * DAY + 4.0 * HOUR,
            4.0 * DAY + 2.0 * HOUR,
            Outcome::Interrupted,
            0.18,
            tokens(71_000.0, 1_800.0, 9_400.0, 48_000.0, 3_600.0),
            "tester",
            "The booking expiry suite fails about one run in five. Make the timing deterministic.",
            "Replaced the real timers in the expiry suite with a fake clock and reran the suite ten times without a failure. I stopped before the final cleanup so the helper still lives in the test file.",
        ),
        (
            "ses_other_map",
            "Add dark mode to berth map",
            HARBOR,
            HARBOR_DIR,
            3.0 * DAY + 7.0 * HOUR,
            3.0 * DAY + 4.0 * HOUR,
            Outcome::Succeeded,
            0.43,
            tokens(142_000.0, 4_900.0, 15_500.0, 92_000.0, 6_100.0),
            "coder",
            "The berth map is bright white in dark mode. Give the map tiles and pins a dark treatment that follows the app theme.",
            "Switched the map to the dark tile set when the app theme is dark and adjusted pin colours for contrast. Light mode is unchanged.",
        ),
        (
            "ses_other_runbook",
            "Document the harbor deployment runbook",
            HARBOR,
            HARBOR_DIR,
            2.0 * DAY + 3.0 * HOUR,
            2.0 * DAY + 1.0 * HOUR,
            Outcome::Succeeded,
            0.02,
            tokens(18_000.0, 2_200.0, 1_400.0, 9_000.0, 800.0),
            "writer",
            "Write the deployment steps for harbor into docs/runbook.md, including rollback.",
            "Documented the build, migration, and smoke test steps, plus the rollback command for the previous release image.",
        ),
        (
            "ses_other_dates",
            "Upgrade date handling in the rate calculator",
            HARBOR,
            HARBOR_DIR,
            12.0 * HOUR,
            9.0 * HOUR,
            Outcome::Succeeded,
            0.86,
            tokens(231_000.0, 7_300.0, 27_000.0, 150_000.0, 9_800.0),
            "coder",
            "Weekend pricing uses local dates in one place and UTC in another. Bring src/berths/seasonal-pricing.ts onto one date helper.",
            "Moved seasonal pricing onto the shared date helper in src/lib/dates.ts and added cases for daylight saving changes in March and October.",
        ),
    ];

    let mut sessions = Vec::new();
    let mut messages = Vec::new();
    for &(
        session_id,
        title,
        project,
        directory,
        created_age,
        updated_age,
        outcome,
        cost,
        toks,
        agent,
        prompt,
        answer,
    ) in specs
    {
        let created = now - created_age;
        let updated = now - updated_age;
        let mut session = with_meta(
            sess(session_id, None, project, directory, title, created, updated),
            agent,
            model_for_agent(agent),
            cost,
            toks,
            Some(outcome),
        );
        session.time.busy = Some(created + 5.0 * MINUTE);
        session.time.idle = Some(updated);
        let short = session_id.strip_prefix("ses_").unwrap_or(session_id);
        let first = user_msg(&format!("msg_{short}_user"), created + 4_000.0, prompt);
        let transcript = simple_finished(first, short, created, updated - MINUTE, agent, answer, (cost, toks, outcome));
        sessions.push(session);
        messages.push((id(session_id), transcript));
    }

    type ChildSpec = (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        f64,
        f64,
        Outcome,
        f64,
        Tokens,
        &'static str,
        &'static str,
        &'static str,
    );
    let child_specs: &[ChildSpec] = &[
        (
            "ses_other_search_scout",
            "Profile berth search endpoints",
            "ses_other_search",
            HARBOR,
            HARBOR_DIR,
            9.0 * DAY + 3.5 * HOUR,
            9.0 * DAY + 2.5 * HOUR,
            Outcome::Succeeded,
            0.31,
            tokens(96_000.0, 2_600.0, 11_000.0, 62_000.0, 4_400.0),
            "scout",
            "Profile the berth search endpoints and report the slowest queries with timings.",
            "The marina map search spends most of its time filtering berths by status. A composite index on status and marina id covers the query.",
        ),
        (
            "ses_other_search_coder",
            "Add index for berth search filters",
            "ses_other_search",
            HARBOR,
            HARBOR_DIR,
            9.0 * DAY + 2.0 * HOUR,
            9.0 * DAY + 1.0 * HOUR,
            Outcome::Succeeded,
            0.48,
            tokens(120_000.0, 3_400.0, 14_000.0, 78_000.0, 5_900.0),
            "coder",
            "Add the composite index for berth search filters and rerun the search benchmarks.",
            "Added the index migration and reran the benchmarks. The slowest search dropped from 2.1 seconds to 180 milliseconds.",
        ),
        (
            "ses_other_tidepool_coder",
            "Build notification opt-in screen",
            "ses_other_tidepool",
            "proj_tidepool",
            r"C:\work\tidepool",
            4.95 * DAY,
            4.85 * DAY,
            Outcome::Succeeded,
            0.37,
            tokens(104_000.0, 3_100.0, 12_500.0, 69_000.0, 5_200.0),
            "coder",
            "Build the push notification opt-in screen with a not now option and store the choice with the device token.",
            "Built the opt-in screen and saved the choice beside the device token registration.",
        ),
        (
            "ses_other_search_orchestrator_a",
            "Review the search index change",
            "ses_other_search",
            HARBOR,
            HARBOR_DIR,
            9.0 * DAY + 3.0 * HOUR,
            9.0 * DAY + 2.8 * HOUR,
            Outcome::Succeeded,
            0.42,
            tokens(70_000.0, 1_900.0, 9_000.0, 48_000.0, 3_800.0),
            "orchestrator",
            "Review the composite index change for the berth search filters and say whether it covers the queries.",
            "The index covers the filtered search. The one query it misses is the marina name search, which is rare enough to leave.",
        ),
        (
            "ses_other_search_orchestrator_b",
            "Check the ranking change against the benchmarks",
            "ses_other_search",
            HARBOR,
            HARBOR_DIR,
            9.0 * DAY + 2.6 * HOUR,
            9.0 * DAY + 2.4 * HOUR,
            Outcome::Succeeded,
            0.85,
            tokens(110_000.0, 3_000.0, 13_000.0, 72_000.0, 5_400.0),
            "orchestrator",
            "Check the ranking change against the search benchmarks and report anything that got slower.",
            "Nothing got slower. The status filter is the only query still over a second, on the largest marina.",
        ),
        (
            "ses_other_search_orchestrator_c",
            "Summarise the search findings",
            "ses_other_search",
            HARBOR,
            HARBOR_DIR,
            9.0 * DAY + 2.2 * HOUR,
            9.0 * DAY + 2.0 * HOUR,
            Outcome::Succeeded,
            1.30,
            tokens(150_000.0, 4_200.0, 18_000.0, 98_000.0, 7_100.0),
            "orchestrator",
            "Summarise the search findings for the change note, with the before and after timings.",
            "Wrote the change note. Search went from 2.1 seconds to 180 milliseconds on the slowest query.",
        ),
    ];
    for &(
        child_id,
        title,
        parent_id,
        project,
        directory,
        created_age,
        updated_age,
        outcome,
        cost,
        toks,
        agent,
        prompt,
        answer,
    ) in child_specs
    {
        let created = now - created_age;
        let updated = now - updated_age;
        let mut session = with_meta(
            sess(child_id, Some(parent_id), project, directory, title, created, updated),
            agent,
            model_for_agent(agent),
            cost,
            toks,
            Some(outcome),
        );
        session.time.busy = Some(created + MINUTE);
        session.time.idle = Some(updated);
        let short = child_id.strip_prefix("ses_").unwrap_or(child_id);
        let first = synthetic_msg(&format!("msg_{short}_task"), created, prompt, "Subagent task");
        let transcript = simple_finished(first, short, created, updated - MINUTE, agent, answer, (cost, toks, outcome));
        sessions.push(session);
        messages.push((id(child_id), transcript));
    }
    (sessions, messages)
}

/// Sessions other tools started through the MCP bridge, carrying the
/// metadata the sessions list groups by.
#[allow(clippy::too_many_arguments)]
fn tool_session(
    session_id: &str,
    title: &str,
    updated_age: f64,
    cost: f64,
    metadata: &[(&str, Value)],
    prompt: &str,
    answer: &str,
    now: Millis,
) -> (SessionInfo, Vec<Message>) {
    let updated = now - updated_age;
    let created = updated - 1_800_000.0;
    let mut session = with_meta(
        sess(session_id, None, "prj_harborlight_marina", r"C:\work\harborlight-marina", title, created, updated),
        "coder",
        model_for_agent("coder"),
        cost,
        tokens(12_000.0, 3_000.0, 900.0, 0.0, 0.0),
        Some(Outcome::Succeeded),
    );
    session.metadata = metadata.iter().map(|(key, value)| ((*key).to_owned(), value.clone())).collect();
    session.time.idle = Some(updated);
    let message_id = format!("msg_{}_u1", session_id.strip_prefix("ses_").unwrap_or(session_id));
    let short = session_id.strip_prefix("ses_").unwrap_or(session_id);
    let transcript = simple_finished(
        user_msg(&message_id, created, prompt),
        short,
        created,
        updated - MINUTE,
        "coder",
        answer,
        (cost, tokens(12_000.0, 3_000.0, 900.0, 0.0, 0.0), Outcome::Succeeded),
    );
    (session, transcript)
}

fn tool_seed(now: Millis) -> (Vec<SessionInfo>, Vec<(Id, Vec<Message>)>) {
    let hour = 3_600_000.0;
    let claude_code: &[(&str, Value)] = &[("origin", json!("banyan-mcp")), ("mcp_client", json!("claude-code"))];
    let cursor: &[(&str, Value)] = &[("origin", json!("banyan-mcp")), ("mcp_client", json!("cursor"))];
    let unnamed: &[(&str, Value)] = &[("banyan_task", json!("task_demo_notes"))];
    let specs = [
        tool_session(
            "ses_tool_claude_pricing",
            "Claude Code: weekend pricing summary for the report",
            2.0 * hour,
            0.44,
            claude_code,
            "Summarise the weekend pricing changes for the marina report.",
            "Weekend pricing is summarised here, with the new peak and off-peak rates side by side.",
            now,
        ),
        tool_session(
            "ses_tool_claude_docs",
            "Claude Code: draft the marina newsletter section",
            26.0 * hour,
            0.31,
            claude_code,
            "Draft the newsletter section about the new berths.",
            "The draft covers the new berths, the fuel dock hours and the guest slip changes.",
            now,
        ),
        tool_session(
            "ses_tool_cursor_map",
            "Cursor: berth map pins overlap at low zoom",
            5.0 * hour,
            0.27,
            cursor,
            "The berth map pins overlap each other at low zoom. Fix the clustering.",
            "Pins now cluster into a counted marker when they would overlap, spreading out as you zoom in.",
            now,
        ),
        tool_session(
            "ses_tool_cli_notes",
            "Command line: check-in notes for the release",
            3.0 * DAY,
            0.19,
            unnamed,
            "Write the check-in notes for this release.",
            "The notes list the berth map fix, the pricing summary and the newsletter draft.",
            now,
        ),
    ];
    let (sessions, transcripts): (Vec<SessionInfo>, Vec<Vec<Message>>) = specs.into_iter().unzip();
    let messages = sessions.iter().map(|s| s.id.clone()).zip(transcripts).collect();
    (sessions, messages)
}

fn project(project: &str, canonical: &str, name: &str, created: Millis, updated: Millis, active: Millis) -> Project {
    Project {
        id: project.to_owned(),
        canonical: canonical.to_owned(),
        name: Some(name.to_owned()),
        vcs: Some("git".to_owned()),
        time: ProjectTime { created, updated, active },
    }
}

fn projects(now: Millis) -> Vec<Project> {
    vec![
        project(HARBOR, HARBOR_DIR, "harbor", now - 410.0 * DAY, now - 2.0 * HOUR, now - 10.0 * MINUTE),
        project("proj_tidepool", r"C:\work\tidepool", "tidepool", now - 180.0 * DAY, now - 4.8 * DAY, now - 1.0 * DAY),
        project(
            "proj_ledgerline",
            r"C:\work\ledgerline",
            "ledgerline",
            now - 260.0 * DAY,
            now - 6.0 * DAY,
            now - 2.0 * DAY,
        ),
    ]
}

fn agents() -> Vec<AgentInfo> {
    let specs: &[(&str, &str, &str, &str, ModelRef)] = &[
        ("orchestrator", "Orchestrator", "Plans the work and coordinates subagents", "primary", lead_model()),
        ("coder", "Coder", "Writes code and runs the project tools", "subagent", coder_model()),
        ("scout", "Scout", "Searches the codebase and reports findings", "subagent", coder_model()),
        (
            "reviewer",
            "Reviewer",
            "Reviews changes for correctness and risk",
            "subagent",
            model_ref("muse-ember-1.1", "opencode-go", Some("medium")),
        ),
        (
            "planner",
            "Planner",
            "Breaks larger requests into a written plan",
            "primary",
            model_ref("claude-sonnet-4.5", "anthropic", None),
        ),
        ("tester", "Tester", "Runs tests and investigates failures", "subagent", coder_model()),
        (
            "writer",
            "Writer",
            "Writes documentation and release notes",
            "subagent",
            model_ref("gpt-5.2-mini", "openai", Some("medium")),
        ),
    ];
    specs
        .iter()
        .map(|&(agent_id, name, description, mode, ref model)| AgentInfo {
            id: agent_id.to_owned(),
            name: name.to_owned(),
            description: Some(description.to_owned()),
            mode: mode.to_owned(),
            hidden: false,
            color: None,
            model: Some(model.clone()),
        })
        .collect()
}

fn models() -> Vec<ModelInfo> {
    type ModelSpec =
        (&'static str, &'static str, &'static str, &'static str, f64, f64, f64, f64, f64, f64, &'static [&'static str]);
    let specs: &[ModelSpec] = &[
        (
            "muse-ember-1.1",
            "opencode-go",
            "Muse Ember 1.1",
            "muse",
            200_000.0,
            32_768.0,
            3.0,
            15.0,
            0.3,
            3.75,
            &["low", "medium", "high"],
        ),
        (
            "deepseek-v4.1-flash",
            "opencode-go",
            "DeepSeek V4.1 Flash",
            "deepseek",
            131_072.0,
            16_384.0,
            0.27,
            1.1,
            0.07,
            0.27,
            &["default"],
        ),
        (
            "kimi-k2.5",
            "opencode-go",
            "Kimi K2.5",
            "moonshot",
            262_144.0,
            32_768.0,
            0.6,
            2.2,
            0.15,
            0.6,
            &["default", "thinking"],
        ),
        (
            "claude-sonnet-4.5",
            "anthropic",
            "Claude Sonnet 4.5",
            "claude",
            200_000.0,
            64_000.0,
            3.0,
            15.0,
            0.3,
            3.75,
            &["default", "thinking"],
        ),
        (
            "claude-opus-4.5",
            "anthropic",
            "Claude Opus 4.5",
            "claude",
            200_000.0,
            32_000.0,
            5.0,
            25.0,
            0.5,
            6.25,
            &["default"],
        ),
        (
            "claude-haiku-4.5",
            "anthropic",
            "Claude Haiku 4.5",
            "claude",
            200_000.0,
            64_000.0,
            1.0,
            5.0,
            0.1,
            1.25,
            &["default"],
        ),
        (
            "gpt-5.2",
            "openai",
            "GPT-5.2",
            "gpt",
            400_000.0,
            128_000.0,
            1.75,
            14.0,
            0.175,
            1.75,
            &["low", "medium", "high"],
        ),
        (
            "gpt-5.2-mini",
            "openai",
            "GPT-5.2 Mini",
            "gpt",
            400_000.0,
            128_000.0,
            0.25,
            2.0,
            0.025,
            0.25,
            &["low", "medium", "high"],
        ),
    ];
    specs
        .iter()
        .map(
            |&(
                model_id,
                provider,
                name,
                family,
                context,
                output,
                input_cost,
                output_cost,
                cache_read,
                cache_write,
                variants,
            )| ModelInfo {
                id: model_id.to_owned(),
                provider: provider.to_owned(),
                name: name.to_owned(),
                family: Some(family.to_owned()),
                enabled: true,
                status: "active".to_owned(),
                limit: ModelLimit { context, output },
                cost: vec![ModelCost {
                    input: input_cost,
                    output: output_cost,
                    cache: CacheTokens { read: cache_read, write: cache_write },
                }],
                variants: variants.iter().map(|variant| ModelVariant { id: variant.to_string() }).collect(),
                capabilities: ModelCapabilities {
                    tools: true,
                    input: vec!["text".to_owned(), "image".to_owned()],
                    output: vec!["text".to_owned()],
                },
            },
        )
        .collect()
}

fn providers() -> Vec<ProviderInfo> {
    vec![
        ProviderInfo { id: "opencode-go".to_owned(), name: "OpenCode Go".to_owned() },
        ProviderInfo { id: "anthropic".to_owned(), name: "Anthropic".to_owned() },
        ProviderInfo { id: "openai".to_owned(), name: "OpenAI".to_owned() },
    ]
}

fn commands() -> Vec<CommandInfo> {
    let specs: &[(&str, &str)] = &[
        ("plan", "Write a plan before changing code"),
        ("review", "Review the current change"),
        ("test", "Run the tests for the current change"),
        ("diff", "Show the working tree changes"),
        ("compact", "Summarise older messages in this session"),
        ("export", "Export this session as Markdown"),
        ("new", "Start a new session in this project"),
        ("resume", "Reopen a recent session"),
    ];
    specs
        .iter()
        .map(|&(name, description)| CommandInfo { name: name.to_owned(), description: Some(description.to_owned()) })
        .collect()
}

fn limits(now: Millis) -> UsageLimits {
    UsageLimits {
        go: Some(GoLimits {
            rolling: Meter { percent: 38.0, limited: false, resets_at: now + 4.6 * HOUR },
            weekly: Meter { percent: 61.0, limited: false, resets_at: now + 3.2 * DAY },
            monthly: Meter { percent: 22.0, limited: false, resets_at: now + 19.0 * DAY },
        }),
    }
}

pub(crate) struct Rng(pub(crate) u64);

impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    pub(crate) fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }
}

pub(crate) fn pascal(stem: &str) -> String {
    stem.trim_end_matches(".spec")
        .split('-')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

fn graph() -> (Vec<GraphFile>, Vec<GraphNode>, Vec<GraphEdge>) {
    // A compact table keeps the demo graph stable without a fixture file.
    let folders: &[(&str, &[&str])] = &[
        (
            "src/auth",
            &[
                "session",
                "passkey-routes",
                "passkey-client",
                "credentials",
                "password-login",
                "magic-link",
                "tokens",
                "webauthn-options",
                "account-lockout",
                "oauth-providers",
                "recovery-codes",
                "login-events",
            ],
        ),
        (
            "src/berths",
            &[
                "berth-repository",
                "berth-types",
                "availability",
                "mooring-rates",
                "marina-map",
                "berth-search",
                "berth-photos",
                "seasonal-pricing",
                "berth-import",
                "pontoon-map",
                "berth-access",
            ],
        ),
        (
            "src/bookings",
            &[
                "booking-service",
                "booking-repository",
                "booking-types",
                "hold-expiry",
                "booking-confirmation",
                "calendar-feed",
                "booking-prices",
                "waitlist",
                "booking-archive",
                "checkout-session",
                "booking-receipts",
                "extension-requests",
            ],
        ),
        (
            "src/payments",
            &[
                "payment-service",
                "stripe-webhooks",
                "refunds",
                "invoices",
                "billing-address",
                "payment-methods",
                "payout-report",
                "tax-rates",
            ],
        ),
        (
            "src/users",
            &[
                "user-repository",
                "user-profile",
                "preferences",
                "account-deletion",
                "email-verification",
                "profile-photo",
                "user-search",
                "owner-onboarding",
                "berth-owner-links",
                "contact-details",
            ],
        ),
        ("src/db", &["client", "schema", "migrations", "seed-data", "transaction", "pagination", "health-check"]),
        (
            "src/http",
            &[
                "router",
                "middleware",
                "error-handler",
                "request-id",
                "rate-limit",
                "validation",
                "responses",
                "health-route",
                "cors",
                "body-parser",
            ],
        ),
        (
            "src/mail",
            &[
                "mailer",
                "templates",
                "send-booking-confirmation",
                "send-receipt",
                "send-expiry-warning",
                "unsubscribe",
                "send-passkey-fallback",
            ],
        ),
        (
            "src/search",
            &["search-service", "query-parser", "filters", "facets", "ranking", "search-index", "suggestions"],
        ),
        (
            "src/admin",
            &[
                "admin-router",
                "berth-management",
                "booking-management",
                "user-management",
                "audit-log",
                "admin-auth",
                "reports",
            ],
        ),
        (
            "src/jobs",
            &[
                "job-queue",
                "expiry-sweeper",
                "nightly-reports",
                "photo-cleanup",
                "index-rebuild",
                "webhook-retry",
                "notification-digest",
                "stale-holds",
            ],
        ),
        (
            "src/lib",
            &["errors", "logger", "sort", "dates", "money", "ids", "config", "cache", "retry", "result", "assert"],
        ),
        (
            "src/notifications",
            &[
                "push-service",
                "email-preferences",
                "sms-fallback",
                "notification-repository",
                "device-tokens",
                "notification-templates",
            ],
        ),
        (
            "src/reports",
            &["occupancy-report", "revenue-report", "export-csv", "report-scheduler", "report-types", "marina-summary"],
        ),
        (
            "test/auth",
            &[
                "session.spec",
                "passkey-routes.spec",
                "password-login.spec",
                "tokens.spec",
                "credentials.spec",
                "magic-link.spec",
                "webauthn-options.spec",
            ],
        ),
        (
            "test/http",
            &[
                "router.spec",
                "middleware.spec",
                "bookings-api.spec",
                "berths-api.spec",
                "payments-api.spec",
                "users-api.spec",
            ],
        ),
        (
            "scripts",
            &[
                "seed-berths",
                "import-moorings",
                "backfill-prices",
                "rebuild-search-index",
                "rotate-keys",
                "export-bookings",
                "prune-photos",
            ],
        ),
    ];
    let hub_paths = [
        "src/lib/errors.ts",
        "src/auth/session.ts",
        "src/db/client.ts",
        "src/http/router.ts",
        "src/lib/logger.ts",
        "src/berths/berth-repository.ts",
    ];
    let mut rng = Rng(0x853c_49e6_748f_ea9b);
    let mut files = Vec::new();
    let mut nodes = Vec::new();
    let mut file_of_node = Vec::new();
    let mut folder_ranges = Vec::new();
    let kinds = ["function", "class", "type", "endpoint"];
    let suffixes = ["", "Service", "Repository", "Handler", "Validator", "Options", "Record"];

    for (folder, stems) in folders {
        let start = nodes.len();
        for stem in *stems {
            let file_ix = files.len();
            let path = format!("{folder}/{stem}.ts");
            files.push(GraphFile {
                id: format!("gf_{file_ix:04}"),
                path,
                language: "typescript".to_owned(),
                size: Some((800 + rng.below(18_000)) as f64),
            });
            let base = pascal(stem);
            let count = 5 + rng.below(2);
            for ni in 0..count {
                let kind = kinds[(file_ix + ni) % kinds.len()];
                let suffix = suffixes[ni % suffixes.len()];
                let mut name = format!("{base}{suffix}");
                if kind == "function" {
                    let mut chars = name.chars();
                    if let Some(first) = chars.next() {
                        name = first.to_ascii_lowercase().to_string() + chars.as_str();
                    }
                }
                let signature = match kind {
                    "function" => format!("export function {name}(input: unknown): unknown"),
                    "class" => format!("export class {name} {{"),
                    "type" => format!("export interface {name} {{"),
                    _ => format!("export const {name} = createRoute();"),
                };
                let start_line = 1 + (ni as u32) * 24 + rng.below(12) as u32;
                let end_line = start_line + 5 + rng.below(20) as u32;
                file_of_node.push(file_ix);
                nodes.push(GraphNode {
                    id: format!("gn_{:04}_{ni}", nodes.len()),
                    file: format!("gf_{file_ix:04}"),
                    kind: kind.to_owned(),
                    name,
                    signature: Some(signature),
                    start_line,
                    end_line,
                    in_degree: None,
                });
            }
        }
        folder_ranges.push((start, nodes.len()));
    }

    let hub_nodes: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter(|&(ix, _)| hub_paths.contains(&files[file_of_node[ix]].path.as_str()))
        .map(|(ix, _)| ix)
        .collect();
    let mut edges = Vec::new();
    let mut in_degree = vec![0_u32; nodes.len()];
    let edge_kinds = ["calls", "imports", "references", "extends"];
    for source in 0..nodes.len() {
        let range = folder_ranges
            .iter()
            .copied()
            .find(|&(start, end)| source >= start && source < end)
            .unwrap_or((0, nodes.len()));
        let count = 1 + rng.below(3);
        for _ in 0..count {
            let mut target = source;
            for _ in 0..8 {
                let roll = rng.below(100);
                target = if roll < 20 && !hub_nodes.is_empty() {
                    hub_nodes[rng.below(hub_nodes.len())]
                } else if roll < 62 {
                    range.0 + rng.below(range.1 - range.0)
                } else {
                    rng.below(nodes.len())
                };
                if target != source {
                    break;
                }
            }
            if target == source {
                continue;
            }
            in_degree[target] += 1;
            edges.push(GraphEdge {
                id: format!("ge_{:04}", edges.len()),
                from: nodes[source].id.clone(),
                to: nodes[target].id.clone(),
                kind: edge_kinds[rng.below(edge_kinds.len())].to_owned(),
            });
        }
    }
    for (ix, node) in nodes.iter_mut().enumerate() {
        node.in_degree = Some(f64::from(in_degree[ix]));
    }
    (files, nodes, edges)
}

fn diffs() -> Vec<FileDiff> {
    vec![
        file_diff(
            "src/auth/passkey-routes.ts",
            "added",
            &[
                "--- /dev/null",
                "+++ b/src/auth/passkey-routes.ts",
                "@@ -0,0 +1,18 @@",
                "+import { Hono } from \"hono\";",
                "+import { createSession } from \"./session\";",
                "+import { findUserByEmail } from \"../users/user-repository\";",
                "+",
                "+export const passkeyRoutes = new Hono();",
                "+",
                "+passkeyRoutes.post(\"/register/options\", async (c) => {",
                "+  const userId = c.req.header(\"x-user-id\") ?? \"\";",
                "+  return c.json(createRegistrationOptions(userId));",
                "+});",
                "+",
                "+passkeyRoutes.post(\"/login/assertion\", async (c) => {",
                "+  const body = await c.req.json();",
                "+  const user = await verifyAssertion(body);",
                "+  if (!user) return c.json({ error: \"assertion_failed\" }, 401);",
                "+  await createSession(c, user.id, { passkey: true });",
                "+  return c.json({ ok: true });",
                "+});",
            ],
        ),
        file_diff(
            "src/auth/session.ts",
            "modified",
            &[
                "--- a/src/auth/session.ts",
                "+++ b/src/auth/session.ts",
                "@@ -12,4 +12,8 @@",
                " import { randomBytes } from \"node:crypto\";",
                " const SESSION_COOKIE = \"harbor-session\";",
                "-export function createSession(userId: string) {",
                "-  return cookie(SESSION_COOKIE, sign(userId), { path: \"/\", sameSite: \"lax\" });",
                "+export function createSession(userId: string, opts: { passkey: boolean }) {",
                "+  const value = sign(userId, opts.passkey ? \"passkey\" : \"password\");",
                "+  return cookie(SESSION_COOKIE, value, {",
                "+    path: \"/\", httpOnly: true, sameSite: \"lax\", secure: true, maxAge: 60 * 60 * 24 * 30,",
                "+  });",
                "+}",
            ],
        ),
        file_diff(
            "src/db/schema.prisma",
            "modified",
            &[
                "--- a/src/db/schema.prisma",
                "+++ b/src/db/schema.prisma",
                "@@ -38,7 +38,8 @@",
                " model User {",
                "   id String @id",
                "   email String @unique",
                "-  sessions Session[]",
                "+  sessions Session[]",
                "+  passkeys PasskeyCredential[]",
                " }",
                " ",
                " model Session {",
                "@@ -52,4 +53,15 @@",
                " model Session {",
                "   userId String",
                " }",
                " ",
                "+model PasskeyCredential {",
                "+  id String @id @default(uuid())",
                "+  userId String",
                "+  user User @relation(fields: [userId], references: [id])",
                "+  credentialId String @unique",
                "+  publicKey Bytes",
                "+  counter Int @default(0)",
                "+  transports String[]",
                "+  createdAt DateTime @default(now())",
                "+  lastUsedAt DateTime?",
                "+}",
            ],
        ),
        file_diff(
            "src/auth/password-login.ts",
            "modified",
            &[
                "--- a/src/auth/password-login.ts",
                "+++ b/src/auth/password-login.ts",
                "@@ -8,6 +8,7 @@",
                " import { createSession } from \"./session\";",
                " ",
                " export async function loginWithPassword(email: string, password: string) {",
                "   const user = await verifyPassword(email, password);",
                "   if (!user) return null;",
                "-  createSession(user.id);",
                "+  createSession(user.id, { passkey: false });",
                "+  return user;",
            ],
        ),
        file_diff(
            "src/auth/legacy-token.ts",
            "deleted",
            &[
                "--- a/src/auth/legacy-token.ts",
                "+++ /dev/null",
                "@@ -1,9 +0,0 @@",
                "-import { randomBytes } from \"node:crypto\";",
                "-",
                "-export function legacyToken(userId: string) {",
                "-  return randomBytes(24).toString(\"hex\") + userId;",
                "-}",
                "-",
                "-export function readLegacyToken(value: string) {",
                "-  return value.slice(48);",
                "-}",
            ],
        ),
        file_diff(
            "src/http/router.ts",
            "modified",
            &[
                "--- a/src/http/router.ts",
                "+++ b/src/http/router.ts",
                "@@ -18,4 +18,4 @@",
                " const app = new Hono();",
                " ",
                "-// TODO: mount passkey routes when server coder finishes.",
                "+app.route(\"/auth/passkey\", passkeyRoutes);",
                " app.route(\"/berths\", berthRoutes);",
            ],
        ),
        file_diff(
            "src/mail/mailer.ts",
            "modified",
            &[
                "--- a/src/mail/mailer.ts",
                "+++ b/src/mail/mailer.ts",
                "@@ -22,5 +22,8 @@",
                " export function bookingConfirmationCopy(booking: Booking) {",
                "   const berth = booking.berth.name;",
                "   void berth;",
                "-  return `Your berth ${booking.id} is confirmed.`;",
                "+  if (booking.fallback) {",
                "+    return `Your berth ${booking.id} is confirmed. Use your email link to sign in.`;",
                "+  }",
                "+  return `Your berth ${booking.id} is confirmed.`;",
                " }",
            ],
        ),
        file_diff(
            "src/components/sign-in-sheet.tsx",
            "modified",
            &[
                "--- a/src/components/sign-in-sheet.tsx",
                "+++ b/src/components/sign-in-sheet.tsx",
                "@@ -36,3 +36,9 @@",
                " export function SignInSheet({ onMagicLink }: Props) {",
                "   const [email, setEmail] = useState(\"\");",
                "-  return <form onSubmit={handleEmail}>",
                "+  const [passkeyError, setPasskeyError] = useState(\"\");",
                "+  return (",
                "+    <form onSubmit={handleEmail}>",
                "+      <PasskeyButton onError={setPasskeyError} />",
                "+      {passkeyError ? <p role=\"alert\">{passkeyError}</p> : null}",
                "+    </form>",
                "+  );",
            ],
        ),
    ]
}

pub(crate) struct Builder {
    pub(crate) now: Millis,
    prefix: String,
    seq: u32,
    items: Vec<(u64, u32, Event)>,
}

impl Builder {
    pub(crate) fn new(now: Millis, prefix: String) -> Self {
        Self { now, prefix, seq: 0, items: Vec::new() }
    }

    pub(crate) fn push(&mut self, at: u64, kind: &str, data: Value) -> u64 {
        self.seq += 1;
        let event = Event {
            id: format!("{}_{:04}", self.prefix, self.seq),
            kind: kind.to_owned(),
            created: self.now + at as f64,
            data: Arc::new(data),
            location: Some(Location { directory: HARBOR_DIR.to_owned() }),
        };
        self.items.push((at, self.seq, event));
        at
    }

    pub(crate) fn finish(mut self) -> Vec<Beat> {
        self.items.sort_by_key(|(at, seq, _)| (*at, *seq));
        let mut previous = 0_u64;
        self.items
            .into_iter()
            .map(|(at, _, event)| {
                let after = at.saturating_sub(previous);
                previous = at;
                Beat { after, event }
            })
            .collect()
    }
}

fn word_chunks(text: &str, words: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut count = 0_usize;
    for piece in text.split_inclusive(' ') {
        current.push_str(piece);
        count += 1;
        if count >= words {
            chunks.push(std::mem::take(&mut current));
            count = 0;
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

fn stream_part(
    builder: &mut Builder,
    start: u64,
    session: &str,
    message: &str,
    ordinal: usize,
    text: &str,
    reasoning: bool,
) -> u64 {
    let kind = if reasoning { "reasoning" } else { "text" };
    let step = if reasoning { 40 } else { 35 };
    let per_chunk = if reasoning { 3 } else { 2 };
    builder.push(
        start,
        &format!("session.{kind}.started"),
        json!({"sessionID": session, "assistantMessageID": message, "ordinal": ordinal}),
    );
    let mut at = start;
    for chunk in word_chunks(text, per_chunk) {
        at += step;
        builder.push(
            at,
            &format!("session.{kind}.delta"),
            json!({"sessionID": session, "assistantMessageID": message, "ordinal": ordinal, "delta": chunk}),
        );
    }
    at += step;
    builder.push(
        at,
        &format!("session.{kind}.ended"),
        json!({"sessionID": session, "assistantMessageID": message, "ordinal": ordinal, "text": text}),
    );
    at
}

pub(crate) fn reasoning_stream(
    builder: &mut Builder,
    start: u64,
    session: &str,
    message: &str,
    ordinal: usize,
    text: &str,
) -> u64 {
    stream_part(builder, start, session, message, ordinal, text, true)
}

pub(crate) fn text_stream(
    builder: &mut Builder,
    start: u64,
    session: &str,
    message: &str,
    ordinal: usize,
    text: &str,
) -> u64 {
    stream_part(builder, start, session, message, ordinal, text, false)
}

pub(crate) struct ToolSpec<'a> {
    name: &'a str,
    input: Value,
    output: &'a str,
    metadata: Value,
    duration: u64,
    error: Option<Value>,
}

pub(crate) fn ok_tool<'a>(
    name: &'a str,
    input: Value,
    output: &'a str,
    metadata: Value,
    duration: u64,
) -> ToolSpec<'a> {
    ToolSpec { name, input, output, metadata, duration, error: None }
}

pub(crate) fn bad_tool<'a>(
    name: &'a str,
    input: Value,
    output: &'a str,
    metadata: Value,
    duration: u64,
    error: Value,
) -> ToolSpec<'a> {
    ToolSpec { name, input, output, metadata, duration, error: Some(error) }
}

pub(crate) fn tool_run(
    builder: &mut Builder,
    start: u64,
    session: &str,
    message: &str,
    call: &str,
    spec: &ToolSpec<'_>,
) -> u64 {
    let input_text = serde_json::to_string(&spec.input).unwrap_or_default();
    builder.push(
        start,
        "session.tool.input.started",
        json!({"sessionID": session, "assistantMessageID": message, "id": call, "name": spec.name}),
    );
    let mut at = start;
    let chars: Vec<char> = input_text.chars().collect();
    for chunk in chars.chunks(14) {
        at += 30;
        let delta: String = chunk.iter().collect();
        builder.push(
            at,
            "session.tool.input.delta",
            json!({"sessionID": session, "assistantMessageID": message, "id": call, "delta": delta}),
        );
    }
    at += 30;
    builder.push(
        at,
        "session.tool.input.ended",
        json!({"sessionID": session, "assistantMessageID": message, "id": call, "text": input_text}),
    );
    at += 30;
    builder.push(
        at,
        "session.tool.called",
        json!({"sessionID": session, "assistantMessageID": message, "id": call, "input": spec.input, "executed": true}),
    );
    let end = start + spec.duration;
    let mut data = json!({
        "sessionID": session,
        "assistantMessageID": message,
        "id": call,
        "content": [{"type": "text", "text": spec.output}],
        "metadata": spec.metadata,
        "executed": true,
    });
    if let Some(error) = &spec.error {
        data["error"] = error.clone();
    }
    builder.push(end, if spec.error.is_some() { "session.tool.failed" } else { "session.tool.success" }, data);
    end
}

pub(crate) fn step_started(
    builder: &mut Builder,
    at: u64,
    session: &str,
    message: &str,
    agent: &str,
    model: &ModelRef,
) {
    builder.push(
        at,
        "session.step.started",
        json!({
            "sessionID": session,
            "assistantMessageID": message,
            "agent": agent,
            "model": model,
            "snapshot": format!("snap_{message}"),
            "started": builder.now + at as f64,
        }),
    );
}

pub(crate) fn step_streamed(builder: &mut Builder, at: u64, session: &str, message: &str) {
    builder.push(at, "session.step.streamed", json!({"sessionID": session, "assistantMessageID": message}));
}

pub(crate) struct StepEnd<'a> {
    pub(crate) finish: &'a str,
    pub(crate) cost: f64,
    pub(crate) tokens: Tokens,
    pub(crate) files: &'a [&'a str],
}

fn end_spec<'a>(finish: &'a str, cost: f64, end_tokens: Tokens, files: &'a [&'static str]) -> StepEnd<'a> {
    StepEnd { finish, cost, tokens: end_tokens, files }
}

pub(crate) fn step_ended(builder: &mut Builder, at: u64, session: &str, message: &str, end: &StepEnd<'_>) {
    builder.push(
        at,
        "session.step.ended",
        json!({
            "sessionID": session,
            "assistantMessageID": message,
            "finish": end.finish,
            "cost": end.cost,
            "tokens": end.tokens,
            "snapshot": format!("snap_{message}_end"),
            "files": end.files,
        }),
    );
}

/// Ends the step whose tools finished at `at` and starts the one that reads their results.
/// A run never ends on a step that called tools.
fn next_step(
    builder: &mut Builder,
    at: u64,
    session: &str,
    steps: [&str; 2],
    who: (&str, &ModelRef),
    end: &StepEnd<'_>,
) {
    step_streamed(builder, at, session, steps[0]);
    step_ended(builder, at + 50, session, steps[0], end);
    step_started(builder, at + 150, session, steps[1], who.0, who.1);
}

pub(crate) fn usage(builder: &mut Builder, at: u64, session: &str, cost: f64, usage_tokens: Tokens) {
    builder.push(at, "session.usage.updated", json!({"sessionID": session, "cost": cost, "tokens": usage_tokens}));
}

pub(crate) fn execution(builder: &mut Builder, at: u64, session: &str, kind: &str) {
    builder.push(at, kind, json!({"sessionID": session}));
}

/// A run that starts when the demo opens and lasts about 75 seconds.
pub fn script(now: Millis) -> Vec<Beat> {
    let mut b = Builder::new(now, "evt_demo".to_owned());
    let leadm = lead_model();
    let coderm = coder_model();
    let reviewerm = model_ref("muse-ember-1.1", "opencode-go", Some("medium"));

    // The server coder was mid-edit when the seed was taken. Finish that tool
    // call first so its live state settles into the next step.
    b.push(
        600,
        "session.tool.progress",
        json!({"sessionID": SERVER, "assistantMessageID": M_SERVER_2, "id": CALL_SERVER_EDIT, "metadata": {"stage": "writing", "path": "src/auth/passkey-routes.ts", "additions": 71, "deletions": 0}}),
    );
    b.push(
        2_300,
        "session.tool.success",
        json!({
            "sessionID": SERVER,
            "assistantMessageID": M_SERVER_2,
            "id": CALL_SERVER_EDIT,
            "content": [{"type": "text", "text": "Created src/auth/passkey-routes.ts with registration options, attestation verification, and the login assertion route. Registration options are returned for the signed-in user and the assertion route creates a passkey session on success."}],
            "metadata": {"path": "src/auth/passkey-routes.ts", "additions": 6, "deletions": 0, "diff": diff_patch(&[
                "--- /dev/null",
                "+++ b/src/auth/passkey-routes.ts",
                "@@ -0,0 +1,6 @@",
                "+export const passkeyRoutes = new Hono();",
                "+",
                "+passkeyRoutes.post(\"/register/options\", async (c) => {",
                "+  const userId = c.req.header(\"x-user-id\") ?? \"\";",
                "+  return c.json(createRegistrationOptions(userId));",
                "+});",
            ])},
            "executed": true,
        }),
    );
    step_ended(
        &mut b,
        2_900,
        SERVER,
        M_SERVER_2,
        &end_spec(
            "tool-calls",
            0.09,
            tokens(38_000.0, 1_400.0, 5_200.0, 24_000.0, 2_000.0),
            &["src/auth/passkey-routes.ts"],
        ),
    );
    usage(&mut b, 3_100, SERVER, 0.47, tokens(200_000.0, 7_200.0, 29_200.0, 120_000.0, 9_400.0));

    step_started(&mut b, 900, LEAD, M_LEAD_2, "orchestrator", &leadm);
    reasoning_stream(
        &mut b,
        1_300,
        LEAD,
        M_LEAD_2,
        0,
        "The scout confirmed the middleware is the only cookie reader outside the auth routes. The server coder has the new route file up. I need the client sheet to offer a passkey button without hiding the email link option for owners who cannot use one.",
    );
    tool_run(
        &mut b,
        2_300,
        LEAD,
        M_LEAD_2,
        "call_demo_lead_task_client",
        &ok_tool(
            "task",
            json!({"agent": "coder", "title": "Client: sign-in sheet with passkey prompt", "description": "Add a passkey button to src/components/sign-in-sheet.tsx, show an error when WebAuthn is unavailable, and keep the email link form visible."}),
            "Started coder session ses_demo_client to update src/components/sign-in-sheet.tsx.",
            json!({"sessionID": CLIENT, "agent": "coder"}),
            1_800,
        ),
    );
    execution(&mut b, 4_300, CLIENT, "session.execution.started");
    tool_run(
        &mut b,
        4_700,
        LEAD,
        M_LEAD_2,
        "call_demo_lead_web_2",
        &ok_tool(
            "webfetch",
            json!({"url": "https://developer.mozilla.org/en-US/docs/Web/API/WebAuthentication_API"}),
            "PublicKeyCredential assertion objects carry the raw credential id, the client data JSON, and the authenticator data. The server verifies the signature against the stored public key before creating a session.",
            json!({"status": 200, "url": "https://developer.mozilla.org/en-US/docs/Web/API/WebAuthentication_API"}),
            1_900,
        ),
    );
    text_stream(
        &mut b,
        6_900,
        LEAD,
        M_LEAD_2,
        0,
        "The plan is in motion. The server coder is adding the passkey routes, and the client coder has the sign-in sheet. I will check the cookie changes once both are back.",
    );
    step_streamed(&mut b, 8_100, LEAD, M_LEAD_2);
    step_ended(
        &mut b,
        8_400,
        LEAD,
        M_LEAD_2,
        &end_spec("tool-calls", 0.07, tokens(31_000.0, 1_100.0, 6_800.0, 22_000.0, 1_800.0), &[]),
    );
    usage(&mut b, 8_600, LEAD, 0.84, tokens(315_000.0, 10_700.0, 47_800.0, 212_000.0, 13_800.0));

    step_started(&mut b, 4_800, CLIENT, M_CLIENT_1, "coder", &coderm);
    reasoning_stream(
        &mut b,
        5_200,
        CLIENT,
        M_CLIENT_1,
        0,
        "The sheet currently shows only the email link form. I will add a passkey button above the form, keep the form in place, and surface a short error when the browser reports no WebAuthn support.",
    );
    tool_run(
        &mut b,
        6_100,
        CLIENT,
        M_CLIENT_1,
        "call_demo_client_read_1",
        &ok_tool(
            "read",
            json!({"path": "src/components/sign-in-sheet.tsx"}),
            "src/components/sign-in-sheet.tsx\n18 export function SignInSheet({ onMagicLink }: Props) {\n29   const [email, setEmail] = useState(\"\");\n38   return <form onSubmit={handleEmail}>",
            json!({"path": "src/components/sign-in-sheet.tsx", "lines": 84}),
            1_700,
        ),
    );
    tool_run(
        &mut b,
        8_200,
        CLIENT,
        M_CLIENT_1,
        "call_demo_client_edit_1",
        &ok_tool(
            "edit",
            json!({"path": "src/components/sign-in-sheet.tsx", "oldText": "return <form onSubmit={handleEmail}>", "newText": "const [passkeyError, setPasskeyError] = useState(\"\");\nreturn (\n  <form onSubmit={handleEmail}>\n    <PasskeyButton onError={setPasskeyError} />"}),
            "Edited src/components/sign-in-sheet.tsx: added the passkey button above the email form and an error line for unsupported browsers.",
            json!({"path": "src/components/sign-in-sheet.tsx", "additions": 4, "deletions": 1, "diff": diff_patch(&[
                "--- a/src/components/sign-in-sheet.tsx",
                "+++ b/src/components/sign-in-sheet.tsx",
                "@@ -38,5 +38,8 @@",
                " import { useState } from \"react\";",
                " ",
                " export function SignInSheet({ onMagicLink }: Props) {",
                "-  return <form onSubmit={handleEmail}>",
                "+  const [passkeyError, setPasskeyError] = useState(\"\");",
                "+  return (",
                "+    <form onSubmit={handleEmail}>",
                "+      <PasskeyButton onError={setPasskeyError} />",
                "       {passkeyError ? <p role=\"alert\">{passkeyError}</p> : null}",
            ])}),
            2_400,
        ),
    );
    tool_run(
        &mut b,
        11_000,
        CLIENT,
        M_CLIENT_1,
        "call_demo_client_shell_1",
        &bad_tool(
            "shell",
            json!({"command": "bun run typecheck", "workdir": HARBOR_DIR, "timeout": 120000}),
            "src/components/sign-in-sheet.tsx(41,3): error TS2305: Module \"./passkey-client\" has no exported member \"PasskeyButton\".\nerror: script \"typecheck\" exited with code 1",
            json!({"exitCode": 1, "durationMs": 2_400}),
            2_600,
            json!({"type": "tool_error", "message": "TypeScript failed with exit code 1: module ./passkey-client has no exported member PasskeyButton from src/components/sign-in-sheet.tsx."}),
        ),
    );
    step_ended(
        &mut b,
        14_000,
        CLIENT,
        M_CLIENT_1,
        &end_spec(
            "tool-calls",
            0.08,
            tokens(34_000.0, 1_300.0, 5_900.0, 21_000.0, 1_900.0),
            &["src/components/sign-in-sheet.tsx"],
        ),
    );
    usage(&mut b, 14_200, CLIENT, 0.19, tokens(38_000.0, 1_800.0, 6_400.0, 24_000.0, 2_100.0));

    step_started(&mut b, 3_700, SERVER, M_SERVER_3, "coder", &coderm);
    reasoning_stream(
        &mut b,
        4_100,
        SERVER,
        M_SERVER_3,
        0,
        "The route file is in place. Now I will wire the login assertion into session creation, set the cookie flags once in createSession, and run the migration for the credential table.",
    );
    tool_run(
        &mut b,
        5_100,
        SERVER,
        M_SERVER_3,
        "call_demo_server_read_3",
        &ok_tool(
            "read",
            json!({"path": "src/auth/session.ts"}),
            "src/auth/session.ts\n27 export function createSession(userId: string) {\n28   const value = sign(userId);\n29   return cookie(SESSION_COOKIE, value, { path: \"/\", sameSite: \"lax\" });\n30 }",
            json!({"path": "src/auth/session.ts", "lines": 64}),
            1_800,
        ),
    );
    tool_run(
        &mut b,
        7_300,
        SERVER,
        M_SERVER_3,
        "call_demo_server_grep_3",
        &ok_tool(
            "grep",
            json!({"pattern": "createSession|readSessionCookie", "path": "src"}),
            "src/auth/password-login.ts:31 createSession(user.id)\nsrc/auth/passkey-routes.ts:17 createSession(c, user.id, { passkey: true })\nsrc/http/middleware.ts:44 readSessionCookie(req)",
            json!({"matches": 3, "files": ["src/auth/password-login.ts", "src/auth/passkey-routes.ts", "src/http/middleware.ts"]}),
            1_900,
        ),
    );
    tool_run(
        &mut b,
        9_600,
        SERVER,
        M_SERVER_3,
        "call_demo_server_edit_login",
        &ok_tool(
            "edit",
            json!({"path": "src/auth/password-login.ts", "oldText": "createSession(user.id);", "newText": "createSession(user.id, { passkey: false });"}),
            "Edited src/auth/password-login.ts so password sign-in records the password method in the session cookie.",
            json!({"path": "src/auth/password-login.ts", "additions": 2, "deletions": 1, "diff": diff_patch(&[
                "--- a/src/auth/password-login.ts",
                "+++ b/src/auth/password-login.ts",
                "@@ -29,4 +29,5 @@",
                "   const user = await verifyPassword(email, password);",
                "   if (!user) return null;",
                "-  createSession(user.id);",
                "+  createSession(user.id, { passkey: false });",
                "+  return user;",
            ])}),
            2_500,
        ),
    );
    tool_run(
        &mut b,
        12_500,
        SERVER,
        M_SERVER_3,
        "call_demo_server_edit_session",
        &ok_tool(
            "edit",
            json!({"path": "src/auth/session.ts", "oldText": "return cookie(SESSION_COOKIE, sign(userId), { path: \"/\", sameSite: \"lax\" });", "newText": "return cookie(SESSION_COOKIE, value, { path: \"/\", httpOnly: true, sameSite: \"lax\", secure: true });"}),
            "Edited src/auth/session.ts: createSession now takes the sign-in method and sets httpOnly and secure on the cookie.",
            json!({"path": "src/auth/session.ts", "additions": 3, "deletions": 1, "diff": diff_patch(&[
                "--- a/src/auth/session.ts",
                "+++ b/src/auth/session.ts",
                "@@ -27,3 +27,5 @@",
                " export function createSession(userId: string, opts: { passkey: boolean }) {",
                "-  const value = sign(userId);",
                "+  const value = sign(userId, opts.passkey ? \"passkey\" : \"password\");",
                "+  return cookie(SESSION_COOKIE, value, {",
                "+    path: \"/\", httpOnly: true, sameSite: \"lax\", secure: true, maxAge: 60 * 60 * 24 * 30,",
                "   });",
            ])}),
            2_400,
        ),
    );

    // The migration command needs approval. Other sessions keep working
    // while the permission is open, and the reply lands twelve seconds later.
    tool_run(
        &mut b,
        15_300,
        SERVER,
        M_SERVER_3,
        "call_demo_server_shell_migrate",
        &ok_tool(
            "shell",
            json!({"command": "bunx prisma migrate dev --name add_passkey_credentials", "workdir": HARBOR_DIR, "timeout": 180000}),
            "Applying migration 20261228_add_passkey_credentials\nDatabase schema is now in sync. Your database is now in sync with your Prisma schema.\nGenerated Prisma Client in 412ms.",
            json!({"exitCode": 0, "durationMs": 1_840}),
            14_200,
        ),
    );
    b.push(
        16_000,
        "permission.asked",
        json!({
            "id": "per_demo_shell_1",
            "sessionID": SERVER,
            "action": "shell.execute",
            "resources": ["bunx prisma migrate dev --name add_passkey_credentials"],
            "save": ["bunx prisma migrate dev*"],
            "metadata": {"command": "bunx prisma migrate dev --name add_passkey_credentials", "cwd": HARBOR_DIR, "timeout": 180000},
            "message": "Allow this migration command? It updates the local development database schema.",
        }),
    );
    b.push(
        24_000,
        "session.tool.progress",
        json!({"sessionID": SERVER, "assistantMessageID": M_SERVER_3, "id": "call_demo_server_shell_migrate", "metadata": {"stage": "waiting for approval", "command": "bunx prisma migrate dev --name add_passkey_credentials"}}),
    );
    b.push(
        28_000,
        "permission.replied",
        json!({"sessionID": SERVER, "requestID": "per_demo_shell_1", "reply": "once"}),
    );
    b.push(
        28_700,
        "session.tool.progress",
        json!({"sessionID": SERVER, "assistantMessageID": M_SERVER_3, "id": "call_demo_server_shell_migrate", "metadata": {"stage": "running", "output": "Applying migration 20261228_add_passkey_credentials"}}),
    );
    next_step(
        &mut b,
        29_550,
        SERVER,
        [M_SERVER_3, M_SERVER_4],
        ("coder", &coderm),
        &end_spec(
            "tool-calls",
            0.15,
            tokens(61_000.0, 1_900.0, 9_100.0, 38_000.0, 3_400.0),
            &[
                "src/auth/passkey-routes.ts",
                "src/auth/session.ts",
                "src/auth/password-login.ts",
                "src/db/schema.prisma",
            ],
        ),
    );
    reasoning_stream(
        &mut b,
        29_800,
        SERVER,
        M_SERVER_4,
        0,
        "The migration applied and the credential table is in sync. The password path now passes the passkey flag as false, so existing sign-in behaviour is unchanged apart from the cookie flags.",
    );
    text_stream(
        &mut b,
        30_700,
        SERVER,
        M_SERVER_4,
        0,
        "Server side is done. `src/auth/passkey-routes.ts` handles registration options and login assertions, `createSession` records the sign-in method and sets httpOnly and secure cookie flags, and the migration adds the credential table.",
    );
    step_streamed(&mut b, 32_100, SERVER, M_SERVER_4);
    step_ended(
        &mut b,
        32_400,
        SERVER,
        M_SERVER_4,
        &end_spec("stop", 0.06, tokens(64_000.0, 2_300.0, 9_600.0, 41_000.0, 3_400.0), &[]),
    );
    usage(&mut b, 32_600, SERVER, 0.83, tokens(264_000.0, 9_500.0, 38_800.0, 161_000.0, 12_800.0));
    execution(&mut b, 32_900, SERVER, "session.execution.succeeded");

    step_started(&mut b, 14_600, CLIENT, M_CLIENT_2, "coder", &coderm);
    reasoning_stream(
        &mut b,
        15_000,
        CLIENT,
        M_CLIENT_2,
        0,
        "The typecheck failed because PasskeyButton lives in its own module. I will create src/components/passkey-client.ts next to the sheet, move the button there, and rerun the typecheck.",
    );
    tool_run(
        &mut b,
        16_000,
        CLIENT,
        M_CLIENT_2,
        "call_demo_client_write_1",
        &ok_tool(
            "write",
            json!({"path": "src/components/passkey-client.ts", "content": "export function PasskeyButton({ onError }: { onError: (message: string) => void }) {\n  return <button type=\"button\" onClick={() => startPasskey(onError)}>Sign in with a passkey</button>;\n}"}),
            "Created src/components/passkey-client.ts with the PasskeyButton component and the WebAuthn feature check.",
            json!({"path": "src/components/passkey-client.ts", "additions": 31, "deletions": 0}),
            2_200,
        ),
    );
    tool_run(
        &mut b,
        18_600,
        CLIENT,
        M_CLIENT_2,
        "call_demo_client_shell_2",
        &ok_tool(
            "shell",
            json!({"command": "bun run typecheck", "workdir": HARBOR_DIR, "timeout": 120000}),
            "$ bun run typecheck\nNo errors in 86 files.",
            json!({"exitCode": 0, "durationMs": 2_100}),
            2_400,
        ),
    );
    tool_run(
        &mut b,
        21_400,
        CLIENT,
        M_CLIENT_2,
        "call_demo_client_verify_1",
        &ok_tool(
            "verify",
            json!({"command": "bun test src/components/sign-in-sheet.test.tsx"}),
            "3 pass\n0 fail\nRan 3 tests in 640ms: the passkey button renders, the unsupported browser message appears, and the email form still submits.",
            json!({"status": "passed", "durationMs": 640, "cacheHit": false, "rawOutput": "3 pass, 0 fail in src/components/sign-in-sheet.test.tsx"}),
            2_600,
        ),
    );
    next_step(
        &mut b,
        24_100,
        CLIENT,
        [M_CLIENT_2, M_CLIENT_3],
        ("coder", &coderm),
        &end_spec(
            "tool-calls",
            0.09,
            tokens(40_000.0, 1_400.0, 6_600.0, 25_000.0, 2_300.0),
            &["src/components/sign-in-sheet.tsx", "src/components/passkey-client.ts"],
        ),
    );
    text_stream(
        &mut b,
        24_400,
        CLIENT,
        M_CLIENT_3,
        0,
        "Client side is done. The sign-in sheet now shows a passkey button above the email form, `src/components/passkey-client.ts` holds the WebAuthn check and error message, and the magic link form stays below for berth owners without a passkey.",
    );
    step_streamed(&mut b, 25_800, CLIENT, M_CLIENT_3);
    step_ended(
        &mut b,
        26_100,
        CLIENT,
        M_CLIENT_3,
        &end_spec("stop", 0.04, tokens(42_000.0, 1_700.0, 6_900.0, 27_000.0, 2_300.0), &[]),
    );
    usage(&mut b, 26_300, CLIENT, 0.44, tokens(80_000.0, 3_500.0, 13_300.0, 51_000.0, 4_400.0));
    execution(&mut b, 26_600, CLIENT, "session.execution.succeeded");

    step_started(&mut b, 17_800, LEAD, M_LEAD_3, "orchestrator", &leadm);
    reasoning_stream(
        &mut b,
        18_200,
        LEAD,
        M_LEAD_3,
        0,
        "Both coders are running. One decision is still open before review: what happens on devices without WebAuthn support. The email link already exists, but I should confirm the fallback stays in the sheet rather than assuming it.",
    );
    b.push(
        19_300,
        "form.created",
        json!({"form": {
            "id": "frm_demo_fallback",
            "sessionID": LEAD,
            "title": "Passkey fallback for existing accounts",
            "metadata": {"phase": "before-review"},
            "fields": [{
                "key": "fallback",
                "type": "string",
                "title": "How should existing accounts sign in on devices without a passkey?",
                "description": "The client coder can keep the email link form under the passkey button, or the sheet can require a passkey and drop the form.",
                "required": true,
                "hidden": false,
                "options": [
                    {"value": "magic-link", "label": "Keep magic link fallback", "description": "Berth owners without WebAuthn keep signing in with an email link."},
                    {"value": "passkey-only", "label": "Require a passkey", "description": "Remove the email link form from the sign-in sheet."},
                ],
                "custom": false,
                "default": "magic-link",
            }],
        }}),
    );
    b.push(
        34_300,
        "form.replied",
        json!({"id": "frm_demo_fallback", "sessionID": LEAD, "answer": {"fallback": "magic-link"}}),
    );
    reasoning_stream(
        &mut b,
        34_700,
        LEAD,
        M_LEAD_3,
        1,
        "The answer keeps the magic link fallback, which matches the client coder's current sheet. I will confirm the fallback copy in the mail templates and then hand the change to the reviewer.",
    );
    tool_run(
        &mut b,
        35_800,
        LEAD,
        M_LEAD_3,
        "call_demo_lead_grep_3",
        &ok_tool(
            "grep",
            json!({"pattern": "magic link|email link", "path": "src/mail"}),
            "src/mail/mailer.ts:31 fallback copy for booking confirmations\nsrc/mail/templates.ts:12 magic link expiry wording",
            json!({"matches": 2, "files": ["src/mail/mailer.ts", "src/mail/templates.ts"]}),
            1_800,
        ),
    );
    text_stream(
        &mut b,
        38_000,
        LEAD,
        M_LEAD_3,
        0,
        "Decision recorded: keep the magic link fallback. The client sheet already keeps the email form below the passkey button, and the mail templates still carry the fallback wording.",
    );
    step_streamed(&mut b, 39_300, LEAD, M_LEAD_3);
    step_ended(
        &mut b,
        39_600,
        LEAD,
        M_LEAD_3,
        &end_spec("tool-calls", 0.09, tokens(28_000.0, 1_000.0, 7_400.0, 19_000.0, 1_500.0), &[]),
    );
    usage(&mut b, 39_800, LEAD, 1.05, tokens(343_000.0, 11_700.0, 55_200.0, 231_000.0, 15_300.0));

    step_started(&mut b, 40_600, LEAD, M_LEAD_4, "orchestrator", &leadm);
    reasoning_stream(
        &mut b,
        41_000,
        LEAD,
        M_LEAD_4,
        0,
        "Routes, sheet, and fallback decision are in. Time for an independent review of the passkey change before I summarise it.",
    );
    tool_run(
        &mut b,
        42_000,
        LEAD,
        M_LEAD_4,
        "call_demo_lead_task_reviewer",
        &ok_tool(
            "task",
            json!({"agent": "reviewer", "title": "Review the passkey change", "description": "Review the passkey routes, session cookie flags, and sign-in sheet. Check the cookie is httpOnly and secure, the assertion route creates a session only after verification, and existing password sign-in still works."}),
            "Started reviewer session ses_demo_reviewer to review the passkey change.",
            json!({"sessionID": REVIEWER, "agent": "reviewer"}),
            2_000,
        ),
    );
    execution(&mut b, 43_300, REVIEWER, "session.execution.started");
    step_ended(
        &mut b,
        44_300,
        LEAD,
        M_LEAD_4,
        &end_spec("tool-calls", 0.05, tokens(16_000.0, 620.0, 3_100.0, 11_000.0, 900.0), &[]),
    );
    usage(&mut b, 44_500, LEAD, 1.18, tokens(359_000.0, 12_320.0, 58_300.0, 242_000.0, 16_200.0));

    step_started(&mut b, 44_200, REVIEWER, M_REVIEWER_1, "reviewer", &reviewerm);
    reasoning_stream(
        &mut b,
        44_600,
        REVIEWER,
        M_REVIEWER_1,
        0,
        "I will review the passkey change in three parts: the assertion route must verify before creating a session, the cookie flags must be set in createSession, and the sheet must keep the email fallback visible.",
    );
    tool_run(
        &mut b,
        45_800,
        REVIEWER,
        M_REVIEWER_1,
        "call_demo_reviewer_read_1",
        &ok_tool(
            "read",
            json!({"path": "src/auth/session.ts"}),
            "src/auth/session.ts\n27 export function createSession(userId: string, opts: { passkey: boolean }) {\n31   return cookie(SESSION_COOKIE, value, { path: \"/\", httpOnly: true, sameSite: \"lax\", secure: true, maxAge: 2592000 });\n32 }",
            json!({"path": "src/auth/session.ts", "lines": 68}),
            1_800,
        ),
    );
    tool_run(
        &mut b,
        48_000,
        REVIEWER,
        M_REVIEWER_1,
        "call_demo_reviewer_grep_1",
        &ok_tool(
            "grep",
            json!({"pattern": "SameSite|httpOnly|secure|createSession", "path": "src/auth"}),
            "src/auth/session.ts:31 httpOnly: true, secure: true in createSession\nsrc/auth/passkey-routes.ts:17 createSession after verifyAssertion succeeds\nsrc/auth/password-login.ts:31 createSession(user.id, { passkey: false })",
            json!({"matches": 3, "files": ["src/auth/session.ts", "src/auth/passkey-routes.ts", "src/auth/password-login.ts"]}),
            1_900,
        ),
    );
    tool_run(
        &mut b,
        50_200,
        REVIEWER,
        M_REVIEWER_1,
        "call_demo_reviewer_shell_1",
        &ok_tool(
            "shell",
            json!({"command": "bun test src/auth", "workdir": HARBOR_DIR, "timeout": 120000}),
            "$ bun test src/auth\n18 pass\n0 fail\nRan 18 tests in 1.9s",
            json!({"exitCode": 0, "durationMs": 1_900}),
            3_200,
        ),
    );
    tool_run(
        &mut b,
        53_800,
        REVIEWER,
        M_REVIEWER_1,
        "call_demo_reviewer_verify_1",
        &ok_tool(
            "verify",
            json!({"command": "bun run typecheck"}),
            "Typecheck passed with no errors in 86 files. The passkey routes and sign-in sheet compile against the updated session helper.",
            json!({"status": "passed", "durationMs": 1_450, "cacheHit": false, "rawOutput": "No errors in 86 files."}),
            2_800,
        ),
    );
    next_step(
        &mut b,
        56_700,
        REVIEWER,
        [M_REVIEWER_1, M_REVIEWER_2],
        ("reviewer", &reviewerm),
        &end_spec("tool-calls", 0.08, tokens(37_000.0, 1_200.0, 6_000.0, 23_000.0, 2_000.0), &[]),
    );
    text_stream(
        &mut b,
        57_000,
        REVIEWER,
        M_REVIEWER_2,
        0,
        "Review findings: the assertion route verifies the credential before calling `createSession`, the cookie is set with httpOnly and secure in one place, and password sign-in still passes `{ passkey: false }`. One suggestion: add a test that asserts the signed cookie value changes when the passkey flag changes, so a future refactor cannot drop the flag silently.",
    );
    step_streamed(&mut b, 58_600, REVIEWER, M_REVIEWER_2);
    step_ended(
        &mut b,
        58_900,
        REVIEWER,
        M_REVIEWER_2,
        &end_spec("stop", 0.03, tokens(39_000.0, 1_500.0, 6_300.0, 25_000.0, 2_000.0), &[]),
    );
    usage(&mut b, 59_100, REVIEWER, 0.31, tokens(39_000.0, 1_500.0, 6_300.0, 25_000.0, 2_000.0));
    execution(&mut b, 59_400, REVIEWER, "session.execution.succeeded");

    step_started(&mut b, 60_200, LEAD, M_LEAD_5, "orchestrator", &leadm);
    reasoning_stream(
        &mut b,
        60_600,
        LEAD,
        M_LEAD_5,
        0,
        "The reviewer found no blocking issue and suggested one extra test for the cookie flag. I will run the final check across auth and components, then summarise the change for the user.",
    );
    tool_run(
        &mut b,
        62_500,
        LEAD,
        M_LEAD_5,
        "call_demo_lead_shell_final",
        &ok_tool(
            "shell",
            json!({"command": "bun test src/auth src/components/sign-in-sheet.test.tsx", "workdir": HARBOR_DIR, "timeout": 120000}),
            "$ bun test src/auth src/components/sign-in-sheet.test.tsx\n21 pass\n0 fail\nRan 21 tests in 2.4s",
            json!({"exitCode": 0, "durationMs": 2_400}),
            3_000,
        ),
    );
    tool_run(
        &mut b,
        66_000,
        LEAD,
        M_LEAD_5,
        "call_demo_lead_read_final",
        &ok_tool(
            "read",
            json!({"path": "src/auth/passkey-routes.ts"}),
            "src/auth/passkey-routes.ts\n14 passkeyRoutes.post(\"/login/assertion\", async (c) => {\n16   const user = await verifyAssertion(body);\n17   if (!user) return c.json({ error: \"assertion_failed\" }, 401);\n18   await createSession(c, user.id, { passkey: true });",
            json!({"path": "src/auth/passkey-routes.ts", "lines": 84}),
            2_200,
        ),
    );
    next_step(
        &mut b,
        68_400,
        LEAD,
        [M_LEAD_5, M_LEAD_6],
        ("orchestrator", &leadm),
        &end_spec("tool-calls", 0.05, tokens(22_000.0, 1_100.0, 3_500.0, 15_000.0, 1_200.0), &[]),
    );
    let closing_end = text_stream(
        &mut b,
        70_000,
        LEAD,
        M_LEAD_6,
        0,
        "Passkey sign-in is in place. The server coder added registration and login assertion routes, extended `createSession` with the sign-in method, set httpOnly and secure cookie flags, and applied the credential migration. The client coder added the passkey button to the sign-in sheet with an unsupported browser message, and kept the email link form for berth owners without WebAuthn. The reviewer checked the assertion flow and cookie flags, with one suggestion to add a test for the cookie flag. Final check: 21 tests pass across auth and the sign-in sheet.",
    );
    step_streamed(&mut b, closing_end + 400, LEAD, M_LEAD_6);
    step_ended(
        &mut b,
        closing_end + 700,
        LEAD,
        M_LEAD_6,
        &end_spec(
            "stop",
            0.09,
            tokens(24_000.0, 1_900.0, 3_800.0, 17_000.0, 1_200.0),
            &["src/auth/passkey-routes.ts", "src/auth/session.ts", "src/components/sign-in-sheet.tsx"],
        ),
    );
    usage(&mut b, closing_end + 900, LEAD, 1.46, tokens(383_000.0, 14_220.0, 62_100.0, 259_000.0, 17_400.0));
    execution(&mut b, closing_end + 1_200, LEAD, "session.execution.succeeded");

    plan_beats(&mut b, now);
    b.finish()
}

/// The reply to a prompt typed in demo mode: a short honest answer, streamed
/// as real events, plus one small tool call.
pub fn reply(session: &Id, text: &str, now: Millis) -> Vec<Beat> {
    let mut hasher = DefaultHasher::new();
    session.hash(&mut hasher);
    text.hash(&mut hasher);
    now.to_bits().hash(&mut hasher);
    let stamp = format!("{:08x}", hasher.finish() & 0xff_ffff);
    let user_id = format!("msg_demo_reply_{stamp}_user");
    let message_id = format!("msg_demo_reply_{stamp}_a1");
    let answer_id = format!("msg_demo_reply_{stamp}_a2");
    let (agent, model) = reply_agent(session);
    let quote: String =
        if text.chars().count() > 120 { text.chars().take(120).collect::<String>() + "..." } else { text.to_owned() };

    let mut b = Builder::new(now, format!("evt_demo_reply_{stamp}"));
    b.push(
        0,
        "session.inbox.enqueued",
        json!({"sessionID": session, "inboxID": user_id, "item": {"type": "user", "payload": {"text": text}, "delivery": "steer"}}),
    );
    execution(&mut b, 50, session, "session.execution.started");
    b.push(90, "session.inbox.delivered", json!({"sessionID": session, "inboxID": user_id}));
    step_started(&mut b, 400, session, &message_id, agent, &model);
    reasoning_stream(
        &mut b,
        700,
        session,
        &message_id,
        0,
        "This prompt arrived in demo mode, where there is no model and no server behind the session. I will read the demo source to show where this reply comes from, then answer directly.",
    );
    tool_run(
        &mut b,
        1_400,
        session,
        &message_id,
        &format!("call_demo_reply_{stamp}"),
        &ok_tool(
            "read",
            json!({"path": "packages/native/crates/client/src/demo.rs"}),
            "packages/native/crates/client/src/demo.rs\n1 //! Scripted demo data and playback for the native app.\n3 //! The seed is the state at the moment demo mode opens.",
            json!({"path": "packages/native/crates/client/src/demo.rs", "lines": 1_300}),
            1_400,
        ),
    );
    let answer = format!(
        "This reply is scripted, so no model wrote it and nothing left this app. You typed: \"{quote}\" The read above is not a live file either: it is the opening of demo.rs, the file that holds the seed and script you just watched. Open a real session to ask an agent to do the work."
    );
    next_step(
        &mut b,
        2_850,
        session,
        [&message_id, &answer_id],
        (agent, &model),
        &end_spec("tool-calls", 0.01, tokens(1_100.0, 90.0, 40.0, 0.0, 0.0), &[]),
    );
    let end = text_stream(&mut b, 3_100, session, &answer_id, 0, &answer);
    step_streamed(&mut b, end + 100, session, &answer_id);
    step_ended(
        &mut b,
        end + 350,
        session,
        &answer_id,
        &end_spec("stop", 0.01, tokens(1_200.0, 180.0, 40.0, 0.0, 0.0), &[]),
    );
    execution(&mut b, end + 650, session, "session.execution.succeeded");
    b.finish()
}

fn reply_agent(session: &Id) -> (&'static str, ModelRef) {
    match session.as_ref() {
        LEAD => ("orchestrator", lead_model()),
        SCOUT => ("scout", coder_model()),
        REVIEWER => ("reviewer", model_ref("muse-ember-1.1", "opencode-go", Some("medium"))),
        _ => ("coder", coder_model()),
    }
}
