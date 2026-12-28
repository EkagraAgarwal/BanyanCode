//! The practice server driven the way the app drives a real one: `Api`, the event stream and `Store`.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use banyan_client::api::{CreateSession, Delivery, DiffMode, Prompt, SessionQuery};
use banyan_client::practice::{Goal, Server};
use banyan_client::{Api, Endpoint, Id, MessageBody, Part, PermissionReply, RunState, Store, StreamItem, events};
use indexmap::IndexMap;
use serde_json::json;

const PATIENCE: Duration = Duration::from_secs(30);
/// Fast enough for a test, slow enough that a reply still meets a working agent.
const PACE: f64 = 0.02;

struct App {
    server: Server,
    api: Api,
    stream: async_channel::Receiver<StreamItem>,
    store: Store,
}

impl App {
    async fn open() -> Self {
        let server = Server::start(PACE).await.unwrap();
        let api = Api::new(server.endpoint()).unwrap();
        let stream = events::subscribe(api.clone());
        let mut app = Self { server, api, stream, store: Store::default() };
        assert!(matches!(app.next().await, StreamItem::Connected));
        app
    }

    async fn next(&mut self) -> StreamItem {
        tokio::time::timeout(PATIENCE, self.stream.recv()).await.expect("the stream went quiet").unwrap()
    }

    /// Follows events until the store shows what a person would wait for.
    async fn wait(&mut self, what: &str, ready: impl Fn(&Store) -> bool) {
        let watch = async {
            while !ready(&self.store) {
                let StreamItem::Event(event) = self.stream.recv().await.unwrap() else {
                    panic!("the connection dropped while waiting for {what}");
                };
                self.store.apply(&event);
                // A session is empty when it is created, so there is nothing to fetch yet.
                if event.kind == "session.created"
                    && let Some(id) = event.str("sessionID")
                {
                    self.store.set_messages(&id.into(), Vec::new(), None);
                }
            }
        };
        let done = tokio::time::timeout(PATIENCE, watch).await;
        assert!(done.is_ok(), "waited too long for {what}, at {:?}", self.server.lesson());
    }

    async fn goal(&self, goal: Option<Goal>) {
        let mut lessons = self.server.lessons();
        let reached = tokio::time::timeout(PATIENCE, lessons.wait_for(|lesson| lesson.goal == goal)).await;
        assert!(matches!(reached, Ok(Ok(_))), "wanted {goal:?}, at {:?}", self.server.lesson());
    }

    async fn say(&self, session: &str, text: &str, delivery: Option<Delivery>) {
        let prompt = Prompt { text: text.into(), delivery, ..Default::default() };
        let item = self.api.prompt(session, prompt).await.unwrap();
        assert_eq!((item.text(), &*item.session), (text, session));
    }
}

fn text(store: &Store, session: &str) -> String {
    let messages = store.transcript(session).map(|known| known.messages.as_slice()).unwrap_or_default();
    let parts = messages.iter().filter_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => Some(&assistant.content),
        _ => None,
    });
    parts.flatten().filter_map(|part| if let Part::Text { text } = part { Some(text.as_str()) } else { None }).collect()
}

fn block(test: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(test);
}

#[test]
fn a_learner_finishes_the_lesson_through_the_real_client() {
    block(async {
        let mut app = App::open().await;
        let dir = app.server.directory();
        assert!(!std::path::Path::new(&dir).exists(), "practice makes no folder");

        // What the app asks for when it connects.
        assert_eq!(app.api.info().await.unwrap().version, "practice");
        assert!(app.api.sessions(SessionQuery::default()).await.unwrap().items.is_empty());
        assert!(app.api.active_sessions().await.unwrap().is_empty());
        assert_eq!(app.api.projects().await.unwrap()[0].canonical, dir);
        assert_eq!(app.api.agents(&dir).await.unwrap().len(), 3);
        let models = app.api.models(&dir).await.unwrap();
        assert!(models.iter().all(|model| model.enabled && model.cost.is_empty()));
        assert_eq!(app.api.providers(&dir).await.unwrap()[0].id, models[0].provider);
        assert!(app.api.commands(&dir).await.unwrap().is_empty());
        assert!(app.api.permissions(&dir).await.unwrap().is_empty());
        assert!(app.api.forms(&dir).await.unwrap().is_empty());
        assert_eq!(app.api.limits(&dir).await.unwrap(), None);
        assert_eq!(app.api.graph_files(&dir).await.unwrap().len(), 9);
        assert!(!app.api.graph_edges(&dir, usize::MAX).await.unwrap().is_empty());
        assert_eq!(app.api.vcs_branch(&dir).await.unwrap(), (None, None));

        // 1. Send a first message.
        app.goal(Some(Goal::Send)).await;
        let input = CreateSession { directory: Some("/somewhere/real".into()), ..Default::default() };
        let lead = app.api.create_session(input).await.unwrap();
        assert_eq!(lead.location.directory, dir, "a session never leaves the made-up folder");
        let lead = lead.id;
        app.say(&lead, "Make it nice", None).await;
        app.goal(Some(Goal::Open)).await;

        // 2. The lead splits the work; open one of the agents.
        app.wait("two agents", |store| store.children(&lead).len() == 2).await;
        let children: Vec<Id> = app.store.children(&lead).iter().map(|child| child.info.id.clone()).collect();
        let query = SessionQuery { parent: Some(Some(lead.to_string())), ..Default::default() };
        assert_eq!(app.api.sessions(query).await.unwrap().items.len(), 2);
        let query = SessionQuery { parent: Some(None), ..Default::default() };
        assert_eq!(app.api.sessions(query).await.unwrap().items.len(), 1);
        let (coder, scout) = (children[0].clone(), children[1].clone());
        assert_eq!(app.store.session(&coder).unwrap().info.agent.as_deref(), Some("coder"));
        app.server.opened(coder.clone());
        app.goal(Some(Goal::Steer)).await;

        // 3. Steer it back.
        app.wait("the coder to go wrong", |store| text(store, &coder).contains("src/login.ts")).await;
        assert!(app.api.vcs_diff(&dir, DiffMode::Working, None).await.unwrap().is_empty());
        app.say(&coder, "That is the wrong file, use src/theme.ts", Some(Delivery::Steer)).await;
        app.goal(Some(Goal::Permit)).await;

        // 4. Allow its command.
        app.wait("the permission request", |store| !store.permissions.is_empty()).await;
        assert_eq!(app.api.vcs_diff(&dir, DiffMode::Working, None).await.unwrap()[0].file, "src/theme.ts");
        assert_eq!(app.api.session_diff(&lead, None, None, None).await.unwrap().len(), 1);
        assert_eq!(app.api.permissions(&dir).await.unwrap(), app.store.permissions);
        let request = app.store.permissions[0].clone();
        assert_eq!(request.session, coder);
        app.api.reply_permission(&coder, &request.id, PermissionReply::Once, None).await.unwrap();
        app.goal(Some(Goal::Answer)).await;
        app.wait("the tests to pass", |store| text(store, &coder).contains("The tests pass")).await;
        let twice = app.api.reply_permission(&coder, &request.id, PermissionReply::Once, None).await.unwrap_err();
        assert_eq!(twice.status, Some(404));

        // 5. Answer the question.
        app.wait("the question", |store| !store.forms.is_empty()).await;
        assert_eq!(app.api.forms(&dir).await.unwrap(), app.store.forms);
        let form = app.store.forms[0].clone();
        assert_eq!((form.session.clone(), form.fields[0].options.len()), (lead.clone(), 3));
        let refused = app.api.reply_form(&lead, &form.id, IndexMap::new()).await.unwrap_err();
        assert_eq!(refused.to_string(), "Pick one of the three answers.");
        let answers = IndexMap::from([(form.fields[0].key.clone(), json!("light"))]);
        app.api.reply_form(&lead, &form.id, answers).await.unwrap();

        // 6. Stop the agent that runs in circles.
        app.goal(Some(Goal::Stop)).await;
        app.wait("the scout to go in circles", |store| text(store, &scout).contains("start over")).await;
        assert!(app.api.active_sessions().await.unwrap().contains(&scout.to_string()));
        app.api.interrupt(&scout).await.unwrap();
        app.wait("the scout to stop", |store| store.session(&scout).unwrap().run == RunState::Interrupted).await;

        // 7. Read the wrap-up and reply.
        app.goal(Some(Goal::FollowUp)).await;
        app.wait("the wrap-up", |store| {
            text(store, &lead).contains("starts with: Light") && !store.session(&lead).unwrap().run.is_live()
        })
        .await;
        app.say(&lead, "Thanks", None).await;
        app.goal(None).await;
        app.wait("the last word", |store| {
            text(store, &lead).contains("end of the practice") && !store.session(&lead).unwrap().run.is_live()
        })
        .await;
        assert_eq!(app.server.lesson().done, 7);

        // What the events added up to is what a fresh app would fetch.
        for id in [&lead, &coder, &scout] {
            let page = app.api.messages(id, 200, None).await.unwrap();
            assert_eq!(page.items, app.store.transcript(id).unwrap().messages, "{id}");
            assert_eq!(app.api.session(id).await.unwrap(), app.store.session(id).unwrap().info);
        }
        let whole = app.api.messages(&lead, 200, None).await.unwrap().items;
        let mut paged = Vec::new();
        let mut cursor = None;
        loop {
            let page = app.api.messages(&lead, 2, cursor).await.unwrap();
            paged.splice(0..0, page.items);
            cursor = page.older;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(paged, whole);
    });
}

#[test]
fn what_practice_lacks_says_so() {
    block(async {
        let server = Server::start(PACE).await.unwrap();
        let api = Api::new(server.endpoint()).unwrap();
        let shell = api.run_shell("ses_x", "ls").await.unwrap_err();
        assert_eq!(shell.to_string(), "Not part of practice.");
        let read = api.fs_read("/", "etc/passwd").await.unwrap_err();
        assert_eq!(read.to_string(), "Not part of practice.");
        let gone = api.messages("ses_x", 10, None).await.unwrap_err();
        assert_eq!((gone.status, gone.to_string().as_str()), (Some(404), "That session is not there any more."));
        let picture = Prompt { text: "x".repeat(17 * 1024 * 1024), ..Default::default() };
        let large = api.prompt("ses_x", picture).await.unwrap_err();
        assert_eq!(large.status, Some(413), "{large}");
    });
}

/// Sends raw bytes and returns the first line of the answer.
fn raw(endpoint: &Endpoint, request: &str) -> String {
    let mut stream = TcpStream::connect(endpoint.url.strip_prefix("http://").unwrap()).unwrap();
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer.lines().next().unwrap_or_default().to_owned()
}

#[test]
fn only_the_app_gets_in_and_only_while_it_runs() {
    block(async {
        let server = Server::start(PACE).await.unwrap();
        let good = server.endpoint();
        assert!(good.url.starts_with("http://127.0.0.1:"));
        for password in [None, Some("guess".to_owned())] {
            let api = Api::new(Endpoint { password, ..good.clone() }).unwrap();
            assert_eq!(api.info().await.unwrap_err().status, Some(401));
        }
        let mut denied = events::subscribe(Api::new(Endpoint { password: None, ..good.clone() }).unwrap());
        let first = tokio::time::timeout(PATIENCE, denied.recv()).await.unwrap().unwrap();
        assert!(matches!(first, StreamItem::Disconnected { .. }));
        denied.close();

        let host = good.url.strip_prefix("http://").unwrap().to_owned();
        let (page, elsewhere) = (good.clone(), good.clone());
        let origin = format!("GET /api/info HTTP/1.1\r\nHost: {host}\r\nOrigin: http://evil.example\r\n\r\n");
        let answers = tokio::task::spawn_blocking(move || {
            [raw(&page, &origin), raw(&elsewhere, "GET /api/info HTTP/1.1\r\nHost: evil.example\r\n\r\n")]
        });
        for answer in answers.await.unwrap() {
            assert_eq!(answer, "HTTP/1.1 403 Forbidden");
        }

        let api = Api::new(good).unwrap();
        api.info().await.unwrap();
        let stream = events::subscribe(api.clone());
        assert!(matches!(tokio::time::timeout(PATIENCE, stream.recv()).await, Ok(Ok(StreamItem::Connected))));
        drop(server);
        let last = tokio::time::timeout(PATIENCE, stream.recv()).await.unwrap().unwrap();
        assert!(matches!(last, StreamItem::Disconnected { .. }));
        // The port is free again a moment later, whenever the listener's task gets to run.
        let gone = tokio::time::timeout(PATIENCE, async { while api.info().await.is_ok() {} }).await;
        assert!(gone.is_ok());
    });
}
