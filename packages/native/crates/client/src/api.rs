//! Typed HTTP calls and BanyanCode RPCs.
//!
//! Every method builds its request up front and does the I/O on the network runtime once awaited,
//! so the futures own their data and can be awaited from any executor.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use indexmap::IndexMap;
use reqwest::{Method, RequestBuilder, Url};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::discovery::Endpoint;
use crate::file_graph::{FileGraph, Wire};
use crate::model::*;
use crate::runtime;

const TIMEOUT: Duration = Duration::from_secs(60);
/// Shell commands, slash commands and worktree setup answer only when the work is done.
const LONG_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Above the server's own five minute limit for verifiers, so its answer arrives first.
const VERIFY_TIMEOUT: Duration = Duration::from_secs(11 * 60);
const DEFAULT_LIMIT: u32 = 50;
const GRAPH_PAGE: usize = 5000;
const BUILD_POLL: Duration = Duration::from_millis(500);

#[derive(Clone)]
pub struct Api(Arc<Inner>);

struct Inner {
    endpoint: Endpoint,
    base: Url,
    http: reqwest::Client,
    /// The last file graph per folder, with the version the service gave it.
    graphs: Mutex<HashMap<String, (String, Arc<FileGraph>)>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct WorktreeEntry {
    pub directory: String,
    #[serde(default)]
    pub strategy: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApiError {
    pub status: Option<u16>,
    /// The server's error tag, or `Network`, `Timeout` or `Decode`.
    pub kind: String,
    pub message: String,
    /// A worktree still holds uncommitted changes, so only a forced removal deletes it.
    pub force_required: bool,
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

impl ApiError {
    pub(crate) fn new(kind: &str, message: impl Into<String>) -> Self {
        Self { status: None, kind: kind.into(), message: message.into(), force_required: false }
    }

    /// The service answers, but is not done starting: itself, or the plugins of a folder it just opened.
    pub fn starting(&self) -> bool {
        self.status == Some(503)
    }

    /// Worth asking again soon: still starting, or too busy opening folders to answer at all.
    pub fn may_pass(&self) -> bool {
        self.starting() || matches!(self.kind.as_str(), "Network" | "Timeout")
    }

    pub(crate) fn network(error: &reqwest::Error) -> Self {
        if error.is_timeout() {
            return Self::new("Timeout", "The BanyanCode service took too long to answer.");
        }
        Self::new("Network", "Could not reach the BanyanCode service.")
    }

    pub(crate) fn response(status: u16, body: &[u8]) -> Self {
        let body: Value = serde_json::from_slice(body).unwrap_or_default();
        let text = |key: &str| body.get(key).and_then(Value::as_str).filter(|text| !text.is_empty());
        let nested = || body.get("data")?.get("message")?.as_str().filter(|text| !text.is_empty());
        Self {
            status: Some(status),
            force_required: body.pointer("/data/forceRequired") == Some(&Value::Bool(true)),
            // RPC failures carry `type`; everything else carries `_tag`.
            kind: text("type").or_else(|| text("_tag")).or_else(|| text("name")).unwrap_or("Http").into(),
            message: match text("message").or_else(nested) {
                Some(message) => message.into(),
                None if status == 401 => "The BanyanCode service did not accept the password.".into(),
                None if status == 503 => {
                    "The BanyanCode service is starting or stopping. Try again in a moment.".into()
                }
                None => format!("The BanyanCode service returned status {status}."),
            },
        }
    }
}

#[derive(Clone, Debug)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// Cursor for the next page further back in time.
    pub older: Option<String>,
}

#[derive(Clone, Debug)]
pub struct SessionQuery {
    pub directory: Option<String>,
    pub search: Option<String>,
    /// `None` lists every session, `Some(None)` only roots, `Some(Some(id))` the children of one.
    pub parent: Option<Option<String>>,
    /// Only archived sessions instead of only unarchived ones.
    pub archived: bool,
    pub limit: u32,
    pub cursor: Option<String>,
}

impl Default for SessionQuery {
    fn default() -> Self {
        Self { directory: None, search: None, parent: None, archived: false, limit: DEFAULT_LIMIT, cursor: None }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CreateSession {
    pub title: Option<String>,
    pub agent: Option<String>,
    pub model: Option<ModelRef>,
    pub directory: Option<String>,
    pub parent: Option<String>,
    pub metadata: IndexMap<String, Value>,
}

#[derive(Clone, Debug, Default)]
pub struct Prompt {
    pub text: String,
    pub files: Vec<PromptFile>,
    pub agents: Vec<String>,
    pub delivery: Option<Delivery>,
    pub metadata: IndexMap<String, Value>,
}

#[derive(Clone, Debug, Default)]
pub struct PromptFile {
    pub uri: String,
    pub name: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Steer,
    Queue,
}

impl Delivery {
    fn wire(self) -> &'static str {
        match self {
            Self::Steer => "steer",
            Self::Queue => "queue",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffMode {
    Working,
    Branch,
    Committed,
}

impl DiffMode {
    fn wire(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Branch => "branch",
            Self::Committed => "committed",
        }
    }
}

#[derive(Deserialize)]
struct Data<T> {
    data: T,
}

#[derive(Deserialize)]
struct Paged {
    data: Vec<Value>,
    #[serde(default)]
    cursor: Cursors,
}

#[derive(Default, Deserialize)]
struct Cursors {
    #[serde(default)]
    next: Option<String>,
}

impl Api {
    pub fn new(endpoint: Endpoint) -> anyhow::Result<Api> {
        let mut base = Url::parse(&endpoint.url)?;
        anyhow::ensure!(base.scheme() == "http" && base.has_host(), "The server address must start with http://.");
        match base.host_str() {
            Some("0.0.0.0") => base.set_host(Some("127.0.0.1"))?,
            Some("[::]") => base.set_host(Some("[::1]"))?,
            _ => {}
        }
        let mut http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .pool_idle_timeout(Duration::from_secs(4));
        // A system proxy cannot reach this machine's loopback.
        if matches!(base.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")) {
            http = http.no_proxy();
        }
        Ok(Api(Arc::new(Inner { base, http: http.build()?, endpoint, graphs: Mutex::default() })))
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.0.endpoint
    }

    /// The server URL with `segments` appended, each percent encoded.
    pub(crate) fn url(&self, segments: &[&str]) -> Url {
        let mut url = self.0.base.clone();
        // `new` rejects URLs without a host, the only kind that has no path segments.
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty().extend(segments);
        }
        url
    }

    pub(crate) fn request(&self, method: Method, segments: &[&str]) -> RequestBuilder {
        let request = self.0.http.request(method, self.url(segments));
        match &self.0.endpoint.password {
            Some(password) => request.basic_auth(&self.0.endpoint.username, Some(password)),
            None => request,
        }
    }

    pub(crate) fn get(&self, segments: &[&str]) -> RequestBuilder {
        self.request(Method::GET, segments).timeout(TIMEOUT)
    }

    pub(crate) fn post(&self, segments: &[&str]) -> RequestBuilder {
        self.request(Method::POST, segments).timeout(TIMEOUT)
    }

    fn patch(&self, segments: &[&str]) -> RequestBuilder {
        self.request(Method::PATCH, segments).timeout(TIMEOUT)
    }

    fn delete(&self, segments: &[&str]) -> RequestBuilder {
        self.request(Method::DELETE, segments).timeout(TIMEOUT)
    }

    fn located(&self, segments: &[&str], dir: &str) -> RequestBuilder {
        at(self.get(segments), dir)
    }

    pub(crate) fn probe(
        &self,
        timeout: Duration,
    ) -> impl Future<Output = Result<ServerInfo, ApiError>> + Send + 'static + use<> {
        decoded(self.get(&["api", "info"]).timeout(timeout))
    }

    pub fn info(&self) -> impl Future<Output = Result<ServerInfo, ApiError>> + Send + 'static + use<> {
        decoded(self.get(&["api", "info"]))
    }

    pub fn sessions(
        &self,
        query: SessionQuery,
    ) -> impl Future<Output = Result<Page<SessionInfo>, ApiError>> + Send + 'static + use<> {
        let limit = if query.limit == 0 { DEFAULT_LIMIT } else { query.limit };
        let mut params = vec![("limit", limit.to_string())];
        match query.cursor {
            // The cursor already carries the filters of the first page.
            Some(cursor) => params.push(("cursor", cursor)),
            None => {
                params.push(("archived", query.archived.to_string()));
                params.extend(query.directory.map(|directory| ("directory", directory)));
                params.extend(query.search.map(|search| ("search", search)));
                params.extend(query.parent.map(|parent| ("parentID", parent.unwrap_or_else(|| "null".into()))));
            }
        }
        let response = decoded::<Paged>(self.get(&["api", "session"]).query(&params));
        async move {
            let page = response.await?;
            let older = page.cursor.next.filter(|_| page.data.len() >= limit as usize);
            Ok(Page { items: lenient(page.data), older })
        }
    }

    pub fn session(&self, id: &str) -> impl Future<Output = Result<SessionInfo, ApiError>> + Send + 'static + use<> {
        data(self.get(&["api", "session", id]))
    }

    pub fn create_session(
        &self,
        input: CreateSession,
    ) -> impl Future<Output = Result<SessionInfo, ApiError>> + Send + 'static + use<> {
        let mut body = Map::new();
        put(&mut body, "title", input.title);
        put(&mut body, "agent", input.agent);
        put(&mut body, "model", input.model.map(|model| json!(model)));
        put(&mut body, "parentID", input.parent);
        put(&mut body, "location", input.directory.map(|directory| json!({ "directory": directory })));
        put(&mut body, "metadata", (!input.metadata.is_empty()).then(|| json!(input.metadata)));
        data(self.post(&["api", "session"]).json(&body))
    }

    pub fn rename_session(
        &self,
        id: &str,
        title: &str,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        unit(self.patch(&["api", "session", id]).json(&json!({ "title": title })))
    }

    pub fn move_session(
        &self,
        id: &str,
        directory: &str,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        unit(self.post(&["api", "session", id, "move"]).json(&json!({ "directory": directory })))
    }

    pub fn archive_session(
        &self,
        id: &str,
        archived: bool,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        unit(self.patch(&["api", "session", id]).json(&json!({ "archived": archived })))
    }

    pub fn remove_session(&self, id: &str) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        unit(self.delete(&["api", "session", id]))
    }

    pub fn fork_session(
        &self,
        id: &str,
        before: Option<Id>,
    ) -> impl Future<Output = Result<SessionInfo, ApiError>> + Send + 'static + use<> {
        let mut body = Map::new();
        put(&mut body, "before", before.map(|id| json!(&*id)));
        data(self.post(&["api", "session", id, "fork"]).json(&body))
    }

    pub fn switch_agent(
        &self,
        id: &str,
        agent: &str,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        unit(self.post(&["api", "session", id, "agent"]).json(&json!({ "agent": agent })))
    }

    pub fn switch_model(
        &self,
        id: &str,
        model: ModelRef,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        unit(self.post(&["api", "session", id, "model"]).json(&json!({ "model": model })))
    }

    pub fn prompt(
        &self,
        id: &str,
        prompt: Prompt,
    ) -> impl Future<Output = Result<InboxItem, ApiError>> + Send + 'static + use<> {
        data(self.post(&["api", "session", id, "prompt"]).json(&prompt_body(prompt)))
    }

    pub fn run_command(
        &self,
        id: &str,
        name: &str,
        prompt: Prompt,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let request = self.post(&["api", "session", id, "command"]).timeout(LONG_TIMEOUT);
        unit(request.json(&command_body(name, prompt)))
    }

    pub fn run_shell(
        &self,
        id: &str,
        command: &str,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let request = self.post(&["api", "session", id, "shell"]).timeout(LONG_TIMEOUT);
        unit(request.json(&json!({ "command": command })))
    }

    pub fn compact(&self, id: &str) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        unit(self.post(&["api", "session", id, "compact"]).json(&json!({})))
    }

    /// A one-off answer from the session's model, with nothing added to the conversation.
    pub fn generate(
        &self,
        id: &str,
        prompt: String,
    ) -> impl Future<Output = Result<String, ApiError>> + Send + 'static + use<> {
        #[derive(Deserialize)]
        struct Generated {
            text: String,
        }
        let request =
            self.post(&["api", "session", id, "generate"]).timeout(LONG_TIMEOUT).json(&json!({ "prompt": prompt }));
        let response = data::<Generated>(request);
        async move { Ok(response.await?.text) }
    }

    pub fn interrupt(&self, id: &str) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        unit(self.post(&["api", "session", id, "interrupt"]))
    }

    pub fn background(&self, id: &str) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        unit(self.post(&["api", "session", id, "background"]))
    }

    pub fn mark_viewed(
        &self,
        id: &str,
        idle_ms: Millis,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        unit(self.post(&["api", "session", id, "view"]).json(&json!({ "idle": idle_ms })))
    }

    pub fn stage_revert(
        &self,
        id: &str,
        message: &str,
        files: bool,
    ) -> impl Future<Output = Result<Revert, ApiError>> + Send + 'static + use<> {
        let request = self.post(&["api", "session", id, "revert", "stage"]).timeout(LONG_TIMEOUT);
        data(request.json(&json!({ "messageID": message, "files": files })))
    }

    pub fn clear_revert(&self, id: &str) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        unit(self.delete(&["api", "session", id, "revert"]).timeout(LONG_TIMEOUT))
    }

    pub fn commit_revert(&self, id: &str) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        unit(self.post(&["api", "session", id, "revert", "commit"]))
    }

    /// One page of the transcript, oldest first. `older` fetches the page before it.
    pub fn messages(
        &self,
        id: &str,
        limit: u32,
        cursor: Option<String>,
    ) -> impl Future<Output = Result<Page<Message>, ApiError>> + Send + 'static + use<> {
        let limit = if limit == 0 { DEFAULT_LIMIT } else { limit };
        let mut params = vec![("limit", limit.to_string())];
        match cursor {
            // The server rejects an order next to a cursor.
            Some(cursor) => params.push(("cursor", cursor)),
            None => params.push(("order", "desc".into())),
        }
        let response = decoded::<Paged>(self.get(&["api", "session", id, "message"]).query(&params));
        async move {
            let page = response.await?;
            let older = page.cursor.next.filter(|_| page.data.len() >= limit as usize);
            Ok(Page { items: page.data.into_iter().rev().filter_map(message).collect(), older })
        }
    }

    pub fn session_diff(
        &self,
        id: &str,
        from: Option<Id>,
        to: Option<Id>,
        context: Option<u32>,
    ) -> impl Future<Output = Result<Vec<FileDiff>, ApiError>> + Send + 'static + use<> {
        let mut params = Vec::new();
        params.extend(from.map(|from| ("from", from.to_string())));
        params.extend(to.map(|to| ("to", to.to_string())));
        params.extend(context.map(|context| ("context", context.to_string())));
        list(self.get(&["api", "session", id, "diff"]).query(&params))
    }

    pub fn inbox(&self, id: &str) -> impl Future<Output = Result<Vec<InboxItem>, ApiError>> + Send + 'static + use<> {
        list(self.get(&["api", "session", id, "inbox"]))
    }

    pub fn cancel_inbox(
        &self,
        id: &str,
        item: &str,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        unit(self.delete(&["api", "session", id, "inbox", item]))
    }

    pub fn set_delivery(
        &self,
        id: &str,
        item: &str,
        delivery: Delivery,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let request = self.patch(&["api", "session", id, "inbox", item]);
        unit(request.json(&json!({ "delivery": delivery.wire() })))
    }

    /// Ids of the sessions that are running now.
    pub fn active_sessions(&self) -> impl Future<Output = Result<Vec<String>, ApiError>> + Send + 'static + use<> {
        let response = data::<IndexMap<String, Value>>(self.get(&["api", "session", "active"]));
        async move { Ok(response.await?.into_keys().collect()) }
    }

    pub fn permissions(
        &self,
        dir: &str,
    ) -> impl Future<Output = Result<Vec<PermissionRequest>, ApiError>> + Send + 'static + use<> {
        list(self.located(&["api", "permission", "request"], dir))
    }

    pub fn reply_permission(
        &self,
        session: &str,
        request: &str,
        reply: PermissionReply,
        message: Option<String>,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let mut body = Map::new();
        body.insert("decision".into(), json!(reply));
        put(&mut body, "message", message);
        unit(self.post(&["api", "session", session, "permission", request, "reply"]).json(&body))
    }

    pub fn forms(&self, dir: &str) -> impl Future<Output = Result<Vec<FormInfo>, ApiError>> + Send + 'static + use<> {
        list(self.located(&["api", "form"], dir))
    }

    fn form_request(&self, method: Method, form: &FormInfo, action: &[&str]) -> RequestBuilder {
        let segments = [&["api", "session", &form.session, "form", &form.id], action].concat();
        let request = self.request(method, &segments).timeout(TIMEOUT);
        match &form.location {
            Some(location) => at(request, &location.directory),
            None => request,
        }
    }

    pub fn reply_form(
        &self,
        form: &FormInfo,
        answers: IndexMap<String, Value>,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let request = self.form_request(Method::POST, form, &["reply"]);
        unit(request.json(&json!({ "answer": answers })))
    }

    pub fn cancel_form(&self, form: &FormInfo) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        unit(self.form_request(Method::DELETE, form, &[]))
    }

    pub fn agents(&self, dir: &str) -> impl Future<Output = Result<Vec<AgentInfo>, ApiError>> + Send + 'static + use<> {
        list(self.located(&["api", "agent"], dir))
    }

    pub fn models(&self, dir: &str) -> impl Future<Output = Result<Vec<ModelInfo>, ApiError>> + Send + 'static + use<> {
        list(self.located(&["api", "model"], dir))
    }

    /// What a new session uses when neither the user nor its agent names a model.
    pub fn default_model(
        &self,
        dir: &str,
    ) -> impl Future<Output = Result<Option<ModelInfo>, ApiError>> + Send + 'static + use<> {
        data(self.located(&["api", "model", "default"], dir))
    }

    pub fn providers(
        &self,
        dir: &str,
    ) -> impl Future<Output = Result<Vec<ProviderInfo>, ApiError>> + Send + 'static + use<> {
        list(self.located(&["api", "provider"], dir))
    }

    pub fn commands(
        &self,
        dir: &str,
    ) -> impl Future<Output = Result<Vec<CommandInfo>, ApiError>> + Send + 'static + use<> {
        list(self.located(&["api", "command"], dir))
    }

    pub fn projects(&self) -> impl Future<Output = Result<Vec<Project>, ApiError>> + Send + 'static + use<> {
        let response = decoded::<Vec<Value>>(self.get(&["api", "project"]));
        async move { Ok(lenient(response.await?)) }
    }

    /// The checked out branch and the repository's default branch.
    pub fn vcs_branch(
        &self,
        dir: &str,
    ) -> impl Future<Output = Result<(Option<String>, Option<String>), ApiError>> + Send + 'static + use<> {
        let response = data::<Value>(self.located(&["api", "vcs"], dir));
        async move {
            let data = response.await?;
            let name = |key: &str| data.get("branch")?.get(key)?.as_str().map(str::to_owned);
            Ok((name("current"), name("default")))
        }
    }

    pub fn vcs_status(
        &self,
        dir: &str,
    ) -> impl Future<Output = Result<Vec<VcsFile>, ApiError>> + Send + 'static + use<> {
        list(self.located(&["api", "vcs", "status"], dir))
    }

    pub fn vcs_diff(
        &self,
        dir: &str,
        mode: DiffMode,
        context: Option<u32>,
    ) -> impl Future<Output = Result<Vec<FileDiff>, ApiError>> + Send + 'static + use<> {
        let mut params = vec![("mode", mode.wire().to_owned())];
        params.extend(context.map(|context| ("context", context.to_string())));
        list(self.located(&["api", "vcs", "diff"], dir).query(&params))
    }

    /// What a command an agent runs has printed from byte `cursor` on. Works while it still runs.
    pub fn shell_output(
        &self,
        dir: &str,
        shell: &str,
        cursor: u64,
    ) -> impl Future<Output = Result<ShellPage, ApiError>> + Send + 'static + use<> {
        let request = self.located(&["api", "shell", shell, "output"], dir);
        data(request.query(&[("cursor", cursor)]))
    }

    pub fn fs_list(
        &self,
        dir: &str,
        path: &str,
    ) -> impl Future<Output = Result<Vec<FileEntry>, ApiError>> + Send + 'static + use<> {
        let request = self.located(&["api", "fs", "list"], dir);
        list(if path.is_empty() { request } else { request.query(&[("path", path)]) })
    }

    pub fn fs_find(
        &self,
        dir: &str,
        query: &str,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<FileEntry>, ApiError>> + Send + 'static + use<> {
        let limit = limit.to_string();
        let request = self.located(&["api", "fs", "find"], dir);
        list(request.query(&[("query", query), ("limit", &limit)]))
    }

    /// The file as text. Bytes that are not UTF-8 are replaced.
    pub fn fs_read(
        &self,
        dir: &str,
        path: &str,
    ) -> impl Future<Output = Result<String, ApiError>> + Send + 'static + use<> {
        let mut segments = vec!["api", "fs", "read"];
        segments.extend(path.split(['/', '\\']).filter(|part| !part.is_empty()));
        let response = send(self.located(&segments, dir));
        async move { Ok(String::from_utf8_lossy(&response.await?).into_owned()) }
    }

    /// Directories of a project's worktrees.
    pub fn worktrees(
        &self,
        project: &str,
    ) -> impl Future<Output = Result<Vec<String>, ApiError>> + Send + 'static + use<> {
        let entries = self.worktree_entries(project);
        async move { Ok(entries.await?.into_iter().map(|entry| entry.directory).collect()) }
    }

    /// Worktrees of a project, including the main folder, which has no strategy.
    pub fn worktree_entries(
        &self,
        project: &str,
    ) -> impl Future<Output = Result<Vec<WorktreeEntry>, ApiError>> + Send + 'static + use<> {
        let request = self.get(&["api", "worktree"]).query(&[("projectID", project)]);
        // This answer is a bare list, without the usual `data` around it.
        let response = decoded::<Vec<Value>>(request);
        async move { Ok(response.await?.iter().filter_map(|entry| WorktreeEntry::deserialize(entry).ok()).collect()) }
    }

    /// Returns the new worktree's directory.
    pub fn create_worktree(
        &self,
        project: &str,
        name: Option<String>,
        branch: Option<String>,
    ) -> impl Future<Output = Result<String, ApiError>> + Send + 'static + use<> {
        #[derive(Deserialize)]
        struct Created {
            directory: String,
        }
        let mut body = Map::new();
        body.insert("projectID".into(), json!(project));
        put(&mut body, "name", name);
        put(&mut body, "branch", branch);
        let response = decoded::<Created>(self.post(&["api", "worktree"]).timeout(LONG_TIMEOUT).json(&body));
        async move { Ok(response.await?.directory) }
    }

    pub fn remove_worktree(
        &self,
        project: &str,
        directory: &str,
        force: bool,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let request = self.delete(&["api", "worktree"]).timeout(LONG_TIMEOUT);
        unit(request.json(&json!({ "projectID": project, "directory": directory, "force": force })))
    }

    pub fn limits(
        &self,
        dir: &str,
    ) -> impl Future<Output = Result<Option<UsageLimits>, ApiError>> + Send + 'static + use<> {
        data(self.located(&["api", "experimental", "usage", "limits"], dir))
    }

    pub fn session_stats(&self) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        data(self.get(&["api", "experimental", "session", "stats"]))
    }

    pub fn rpc<T: DeserializeOwned + Send + 'static>(
        &self,
        dir: Option<String>,
        rpc: &'static str,
        method: &'static str,
        input: Value,
    ) -> impl Future<Output = Result<T, ApiError>> + Send + 'static + use<T> {
        output(self.rpc_request(dir.as_deref(), rpc, method, input))
    }

    fn rpc_request(&self, dir: Option<&str>, rpc: &str, method: &str, input: Value) -> RequestBuilder {
        let request = self.post(&["api", "rpc", rpc, method]).json(&json!({ "input": input }));
        match dir {
            Some(dir) => at(request, dir),
            None => request,
        }
    }

    pub fn mesh_status(
        &self,
        dir: &str,
        session: Option<Id>,
    ) -> impl Future<Output = Result<Vec<MeshNode>, ApiError>> + Send + 'static + use<> {
        #[derive(Deserialize)]
        struct Status {
            roots: Vec<MeshNode>,
        }
        let mut input = Map::new();
        put(&mut input, "sessionID", session.map(|id| json!(&*id)));
        let response = output::<Status>(self.rpc_request(Some(dir), "banyancode.mesh", "status", input.into()));
        async move { Ok(response.await?.roots) }
    }

    /// `target` is the session id of the subagent.
    pub fn mesh_steer(
        &self,
        dir: &str,
        parent: &str,
        target: &str,
        instruction: &str,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        // `targetAgent` is required by the schema and ignored once a session is named.
        let input = json!({
            "parentSessionID": parent,
            "targetAgent": "",
            "targetSessionID": target,
            "instruction": instruction,
        });
        unit(self.rpc_request(Some(dir), "banyancode.mesh", "steer", input))
    }

    /// `target` is the session id of the subagent.
    pub fn mesh_kill(
        &self,
        dir: &str,
        parent: &str,
        target: &str,
        reason: &str,
    ) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let input = json!({ "parentSessionID": parent, "targetSessionID": target, "reason": reason });
        unit(self.rpc_request(Some(dir), "banyancode.mesh", "kill", input))
    }

    pub fn graph_status(&self, dir: &str) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        output(self.rpc_request(Some(dir), "banyancode.codegraph", "status", json!({})))
    }

    pub fn graph_build(&self, dir: &str) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Build {
            status: String,
            error: Option<String>,
        }
        #[derive(Deserialize)]
        struct Status {
            build: Build,
        }
        let api = self.clone();
        let dir = dir.to_owned();
        async move {
            let started = api.rpc_request(Some(&dir), "banyancode.codegraph", "build", json!({}));
            let mut build: Build = output(started).await?;
            while build.status == "running" {
                runtime::spawn(async { tokio::time::sleep(BUILD_POLL).await }).await;
                let status = api.rpc_request(Some(&dir), "banyancode.codegraph", "status", json!({}));
                build = output::<Status>(status).await?.build;
            }
            let fallback = match build.status.as_str() {
                "failed" => "The code map could not be built.",
                "cancelled" => "Building the code map was cancelled.",
                _ => return Ok(()),
            };
            Err(ApiError::new("Build", build.error.unwrap_or_else(|| fallback.into())))
        }
    }

    /// The code graph per file. The service only sends it again after it changed.
    pub fn file_graph(
        &self,
        dir: &str,
    ) -> impl Future<Output = Result<Arc<FileGraph>, ApiError>> + Send + 'static + use<> {
        /// Folders whose graph is kept. A whole one takes a few megabytes.
        const KEPT: usize = 4;
        let api = self.clone();
        let dir = dir.to_owned();
        async move {
            let known = api.graphs().get(&dir).cloned();
            let mut input = Map::new();
            put(&mut input, "version", known.as_ref().map(|(version, _)| json!(version)));
            let request = api.rpc_request(Some(&dir), "banyancode.codegraph", "map", input.into());
            let wire = match output::<Wire>(request).await {
                Ok(wire) => wire,
                Err(error) if error.status.is_none() => return Err(error),
                // A service from before this call existed. It still sends the rows to add up.
                Err(_) => return api.added_up(&dir).await.map(Arc::new),
            };
            if let Some((_, graph)) = known.filter(|_| wire.unchanged) {
                return Ok(graph);
            }
            let version = wire.version.clone();
            let graph = Arc::new(FileGraph::from(wire));
            let mut graphs = api.graphs();
            if graphs.len() >= KEPT && !graphs.contains_key(&dir) {
                graphs.clear();
            }
            graphs.insert(dir, (version, graph.clone()));
            Ok(graph)
        }
    }

    async fn added_up(&self, dir: &str) -> Result<FileGraph, ApiError> {
        let files = self.graph_files(dir).await?;
        if files.is_empty() {
            return Ok(FileGraph::default());
        }
        let (nodes, edges) = self.graph_symbols(dir).await;
        Ok(FileGraph::add_up(files, &nodes, &edges))
    }

    /// Every symbol and every link between two of them. Tens of thousands of rows, so not needed for a file graph.
    pub fn graph_symbols(
        &self,
        dir: &str,
    ) -> impl Future<Output = (Vec<GraphNode>, Vec<GraphEdge>)> + Send + 'static + use<> {
        let rows = futures::future::join(self.graph_nodes(dir, usize::MAX), self.graph_edges(dir, usize::MAX));
        async move {
            let (nodes, edges) = rows.await;
            (nodes.unwrap_or_default(), edges.unwrap_or_default())
        }
    }

    fn graphs(&self) -> MutexGuard<'_, HashMap<String, (String, Arc<FileGraph>)>> {
        self.0.graphs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn graph_files(
        &self,
        dir: &str,
    ) -> impl Future<Output = Result<Vec<GraphFile>, ApiError>> + Send + 'static + use<> {
        self.graph_pages(dir, "files", usize::MAX)
    }

    pub fn graph_nodes(
        &self,
        dir: &str,
        limit_total: usize,
    ) -> impl Future<Output = Result<Vec<GraphNode>, ApiError>> + Send + 'static + use<> {
        self.graph_pages(dir, "nodes", limit_total)
    }

    pub fn graph_edges(
        &self,
        dir: &str,
        limit_total: usize,
    ) -> impl Future<Output = Result<Vec<GraphEdge>, ApiError>> + Send + 'static + use<> {
        self.graph_pages(dir, "edges", limit_total)
    }

    fn graph_pages<T: DeserializeOwned + Send + 'static>(
        &self,
        dir: &str,
        method: &'static str,
        total: usize,
    ) -> impl Future<Output = Result<Vec<T>, ApiError>> + Send + 'static + use<T> {
        let api = self.clone();
        let dir = dir.to_owned();
        async move {
            let mut items = Vec::new();
            let mut cursor: Option<String> = None;
            while items.len() < total {
                let mut input = Map::new();
                input.insert("limit".into(), json!(GRAPH_PAGE.min(total - items.len())));
                put(&mut input, "cursor", cursor.take());
                let request = api.rpc_request(Some(&dir), "banyancode.codegraph", method, input.into());
                let mut page: Value = output(request).await?;
                let rows = match page.get_mut(method).map(Value::take) {
                    Some(Value::Array(rows)) => rows,
                    _ => return Err(unreadable()),
                };
                items.extend(lenient::<T>(rows));
                cursor = page.get("nextCursor").and_then(Value::as_str).map(str::to_owned);
                if cursor.is_none() {
                    break;
                }
            }
            Ok(items)
        }
    }

    pub fn blast_radius(
        &self,
        dir: &str,
        target: &str,
    ) -> impl Future<Output = Result<BlastRadius, ApiError>> + Send + 'static + use<> {
        output(self.rpc_request(Some(dir), "banyancode.intel", "blastRadius", json!({ "target": target })))
    }

    pub fn impact(
        &self,
        dir: &str,
        path: &str,
    ) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        output(self.rpc_request(Some(dir), "banyancode.intel", "impact", json!({ "path": path })))
    }

    pub fn verify_typecheck(
        &self,
        dir: &str,
    ) -> impl Future<Output = Result<VerifyResult, ApiError>> + Send + 'static + use<> {
        self.verify(dir, "typecheck", json!({ "projectRoot": dir }))
    }

    pub fn verify_test(
        &self,
        dir: &str,
        path: &str,
    ) -> impl Future<Output = Result<VerifyResult, ApiError>> + Send + 'static + use<> {
        self.verify(dir, "test", json!({ "projectRoot": dir, "path": path }))
    }

    pub fn verify_lint(
        &self,
        dir: &str,
    ) -> impl Future<Output = Result<VerifyResult, ApiError>> + Send + 'static + use<> {
        self.verify(dir, "lint", json!({ "projectRoot": dir }))
    }

    fn verify(
        &self,
        dir: &str,
        method: &str,
        input: Value,
    ) -> impl Future<Output = Result<VerifyResult, ApiError>> + Send + 'static + use<> {
        output(self.rpc_request(Some(dir), "banyancode.verify", method, input).timeout(VERIFY_TIMEOUT))
    }
}

pub(crate) fn at(request: RequestBuilder, dir: &str) -> RequestBuilder {
    request.query(&[("location[directory]", dir)])
}

/// Performs the request on the network runtime and turns a failed status into the server's message.
pub(crate) async fn send(request: RequestBuilder) -> Result<Vec<u8>, ApiError> {
    runtime::spawn(async move {
        let response = request.send().await.map_err(|error| ApiError::network(&error))?;
        let status = response.status();
        let body = response.bytes().await.map_err(|error| ApiError::network(&error))?;
        if !status.is_success() {
            return Err(ApiError::response(status.as_u16(), &body));
        }
        Ok(body.to_vec())
    })
    .await
}

fn unreadable() -> ApiError {
    ApiError::new("Decode", "The BanyanCode service sent a response this app could not read.")
}

pub(crate) async fn decoded<T: DeserializeOwned>(request: RequestBuilder) -> Result<T, ApiError> {
    serde_json::from_slice(&send(request).await?).map_err(|error| {
        tracing::warn!(%error, "a response had an unexpected shape");
        unreadable()
    })
}

pub(crate) async fn data<T: DeserializeOwned>(request: RequestBuilder) -> Result<T, ApiError> {
    Ok(decoded::<Data<T>>(request).await?.data)
}

async fn list<T: DeserializeOwned>(request: RequestBuilder) -> Result<Vec<T>, ApiError> {
    Ok(lenient(data(request).await?))
}

async fn output<T: DeserializeOwned>(request: RequestBuilder) -> Result<T, ApiError> {
    #[derive(Deserialize)]
    struct Output {
        #[serde(default)]
        output: Value,
    }
    let value = decoded::<Output>(request).await?.output;
    serde_json::from_value(value).map_err(|error| {
        tracing::warn!(%error, "an RPC result had an unexpected shape");
        unreadable()
    })
}

pub(crate) async fn unit(request: RequestBuilder) -> Result<(), ApiError> {
    send(request).await.map(drop)
}

/// One entry the app cannot read must not hide the rest of a list.
fn lenient<T: DeserializeOwned>(values: Vec<Value>) -> Vec<T> {
    values.into_iter().filter_map(crate::store::decode).collect()
}

/// A message the app cannot read keeps its place in the transcript as unknown.
fn message(mut value: Value) -> Option<Message> {
    let id = value.get("id").and_then(Value::as_str).map(Id::from)?;
    if let Some(Value::Array(parts)) = value.get_mut("content") {
        for part in parts.iter_mut().filter(|part| foreign(part)) {
            *part = json!({ "type": "unknown" });
        }
    }
    Some(crate::store::decode(value).unwrap_or(Message {
        id,
        time: MessageTime::default(),
        body: MessageBody::Unknown,
    }))
}

/// A tool state from a newer server would make the whole message unreadable.
fn foreign(part: &Value) -> bool {
    let text = |path: &str| part.pointer(path).and_then(Value::as_str);
    text("/type") == Some("tool")
        && !matches!(text("/state/status"), Some("streaming" | "running" | "completed" | "error"))
}

fn put(body: &mut Map<String, Value>, key: &str, value: Option<impl Into<Value>>) {
    if let Some(value) = value {
        body.insert(key.into(), value.into());
    }
}

fn command_body(name: &str, prompt: Prompt) -> Value {
    let mut body = prompt_body(Prompt { metadata: IndexMap::new(), ..prompt });
    body["name"] = name.into();
    body
}

fn prompt_body(prompt: Prompt) -> Value {
    let mut body = Map::new();
    body.insert("text".into(), prompt.text.into());
    let files: Vec<Value> = prompt
        .files
        .into_iter()
        .map(|file| {
            let mut entry = Map::new();
            entry.insert("uri".into(), file.uri.into());
            put(&mut entry, "name", file.name);
            entry.into()
        })
        .collect();
    put(&mut body, "files", (!files.is_empty()).then_some(files));
    let agents: Vec<Value> = prompt.agents.into_iter().map(|name| json!({ "name": name })).collect();
    put(&mut body, "agents", (!agents.is_empty()).then_some(agents));
    put(&mut body, "delivery", prompt.delivery.map(Delivery::wire));
    put(&mut body, "metadata", (!prompt.metadata.is_empty()).then(|| json!(prompt.metadata)));
    body.into()
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;

    use super::*;
    use crate::fake_server::{FakeServer, Peer};

    type Answer = Pin<Box<dyn Future<Output = ()> + Send>>;

    fn api() -> Api {
        Api::new(Endpoint {
            url: "http://127.0.0.1:4096".into(),
            username: "opencode".into(),
            password: None,
            version: None,
        })
        .unwrap()
    }

    #[test]
    fn errors_read_as_the_server_wrote_them() {
        let error = ApiError::response(404, br#"{"_tag":"SessionNotFoundError","message":"Session not found: ses_1"}"#);
        assert_eq!(error.to_string(), "Session not found: ses_1");
        assert_eq!(error.kind, "SessionNotFoundError");
        let bare = ApiError::response(500, br#"{"weird":{"nested":1}}"#);
        assert_eq!(bare.to_string(), "The BanyanCode service returned status 500.");
    }

    fn asked(answer: impl Fn(Peer) -> Answer + Send + 'static) -> ApiError {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let server = FakeServer::start(move |_, peer| answer(peer)).await;
            server.api.probe(Duration::from_millis(300)).await.unwrap_err()
        })
    }

    #[test]
    fn a_service_that_accepts_and_never_answers_times_out() {
        const SLOW: &str = "The BanyanCode service took too long to answer.";
        assert_eq!(asked(|peer| Box::pin(peer.hang())).to_string(), SLOW);
        let stalled = asked(|mut peer| {
            Box::pin(async move {
                peer.raw("HTTP/1.1 200 OK\r\ncontent-length: 50\r\n\r\n{\"version\":").await;
                peer.hang().await;
            })
        });
        assert_eq!((stalled.kind.as_str(), stalled.message.as_str()), ("Timeout", SLOW));
    }

    #[test]
    fn answers_that_are_not_the_services_are_errors() {
        let page = asked(|peer| Box::pin(peer.reply("200 OK", "text/html", "<html></html>")));
        assert_eq!(page.kind, "Decode");
        let cut = asked(|peer| Box::pin(peer.reply("200 OK", "application/json", "{\"version\":")));
        assert_eq!(cut, page);
        let locked = asked(|peer| Box::pin(peer.reply("401 Unauthorized", "text/html", "<html></html>")));
        assert_eq!(locked.message, "The BanyanCode service did not accept the password.");
        let half = asked(|mut peer| {
            Box::pin(async move {
                peer.raw("HTTP/1.1 200 OK\r\ncontent-length: 50\r\n\r\n{\"version\":").await;
            })
        });
        assert_eq!(half.message, "Could not reach the BanyanCode service.");
        assert!(half.may_pass());
        assert!(!locked.may_pass() && !page.may_pass());
    }

    #[test]
    fn segments_are_encoded() {
        let url = api().url(&["api", "fs", "read", "a b", "c#?.rs"]);
        assert_eq!(url.as_str(), "http://127.0.0.1:4096/api/fs/read/a%20b/c%23%3F.rs");
    }

    #[test]
    fn a_service_on_every_address_is_reached_on_this_machine() {
        let url = |address: &str| {
            let endpoint = Endpoint { url: address.into(), ..api().endpoint().clone() };
            Api::new(endpoint).unwrap().url(&["api"]).to_string()
        };
        assert_eq!(url("http://0.0.0.0:46272"), "http://127.0.0.1:46272/api");
        assert_eq!(url("http://[::]:46272"), "http://[::1]:46272/api");
        assert_eq!(url("http://192.168.1.4:46272"), "http://192.168.1.4:46272/api");
    }

    #[test]
    fn a_failed_worktree_says_why() {
        let body = br#"{"_tag":"WorktreeError","name":"WorktreeError","data":{"message":"Worktree destination already exists: /w"}}"#;
        let error = ApiError::response(400, body);
        assert_eq!(error.to_string(), "Worktree destination already exists: /w");
        assert_eq!(error.kind, "WorktreeError");
        assert!(!error.force_required);
        let body = br#"{"name":"WorktreeError","data":{"message":"contains modified files","forceRequired":true}}"#;
        assert!(ApiError::response(400, body).force_required);
    }

    #[test]
    fn output_of_a_running_command_is_read_from_where_it_ended() {
        let page = tokio::runtime::Runtime::new().unwrap().block_on(async {
            let server = FakeServer::start(|_, peer| async move {
                assert!(peer.head().contains("/api/shell/sh_1/output?"), "{}", peer.head());
                assert!(peer.head().contains("cursor=5"), "{}", peer.head());
                let body = r#"{"location":{},"data":{"output":"more","cursor":9,"size":12,"truncated":false}}"#;
                peer.reply("200 OK", "application/json", body).await;
            })
            .await;
            server.api.shell_output("/w", "sh_1", 5).await.unwrap()
        });
        assert_eq!((page.output.as_str(), page.cursor, page.size), ("more", 9, 12));
    }

    #[test]
    fn the_file_graph_is_sent_once_per_version() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let server = FakeServer::start(|_, peer| async move {
                assert!(peer.head().contains("/api/rpc/banyancode.codegraph/map"));
                let known = peer.body().contains(r#""version":"3.1""#);
                let whole = r#"{"output":{"version":"3.1","unchanged":false,"files":[["a","a.ts","typescript",9,2]],"kinds":[],"links":[]}}"#;
                let same = r#"{"output":{"version":"3.1","unchanged":true,"files":[],"kinds":[],"links":[]}}"#;
                peer.reply("200 OK", "application/json", if known { same } else { whole }).await;
            })
            .await;
            let first = server.api.file_graph("/w").await.unwrap();
            assert_eq!((first.files.len(), &first.symbols[..]), (1, &[2][..]));
            assert!(Arc::ptr_eq(&first, &server.api.file_graph("/w").await.unwrap()));
            // Another folder has its own graph, even at the same version.
            assert!(!Arc::ptr_eq(&first, &server.api.file_graph("/other").await.unwrap()));
        });
    }

    #[test]
    fn a_service_that_cannot_add_up_sends_the_rows() {
        let graph = tokio::runtime::Runtime::new().unwrap().block_on(async {
            let server = FakeServer::start(|_, peer| async move {
                let method =
                    peer.head().split(['/', '?', ' ']).find(|part| ["map", "files", "nodes", "edges"].contains(part));
                let rows = match method {
                    Some("files") => r#"{"files":[{"id":"a","path":"a.ts"},{"id":"b","path":"b.ts"}]}"#,
                    Some("nodes") => r#"{"nodes":[{"id":"1","fileID":"a"},{"id":"2","fileID":"b"}]}"#,
                    Some("edges") => r#"{"edges":[{"id":"e","fromNodeID":"1","toNodeID":"2","kind":"calls"}]}"#,
                    _ => return peer.reply("404 Not Found", "application/json", "{}").await,
                };
                peer.reply("200 OK", "application/json", &format!("{{\"output\":{rows}}}")).await;
            })
            .await;
            server.api.file_graph("/w").await.unwrap()
        });
        assert_eq!(graph.symbols, [1, 1]);
        assert_eq!((graph.links.len(), graph.links[0].used), (1, 1));
    }

    #[test]
    fn worktrees_come_as_a_bare_list() {
        let entries = tokio::runtime::Runtime::new().unwrap().block_on(async {
            let server = FakeServer::start(|_, peer| {
                peer.reply(
                    "200 OK",
                    "application/json",
                    r#"[{"directory":"/w/a","strategy":"git"},{"directory":"/p"},{}]"#,
                )
            })
            .await;
            server.api.worktree_entries("p1").await.unwrap()
        });
        assert_eq!(
            entries,
            [
                WorktreeEntry { directory: "/w/a".into(), strategy: Some("git".into()) },
                WorktreeEntry { directory: "/p".into(), strategy: None },
            ]
        );
    }

    #[test]
    fn unreadable_messages_stay_in_place() {
        let message = message(json!({ "id": "msg_1", "type": "user", "text": 5 })).unwrap();
        assert_eq!(message.body, MessageBody::Unknown);
    }

    #[test]
    fn commands_carry_what_was_attached() {
        let prompt = Prompt {
            text: "the login page".into(),
            files: vec![PromptFile { uri: "file:///a.png".into(), name: Some("a.png".into()) }],
            agents: vec!["explore".into()],
            delivery: Some(Delivery::Queue),
            ..Default::default()
        };
        let expected = json!({
            "name": "review",
            "text": "the login page",
            "files": [{ "uri": "file:///a.png", "name": "a.png" }],
            "agents": [{ "name": "explore" }],
            "delivery": "queue",
        });
        assert_eq!(command_body("review", prompt), expected);
    }

    #[test]
    fn a_tool_state_from_a_newer_server_hides_only_its_tool() {
        let message = message(json!({ "id": "msg_1", "type": "assistant", "content": [
            { "type": "text", "text": "before" },
            { "type": "hologram", "depth": 3 },
            { "type": "tool", "id": "c", "name": "read", "state": { "status": "teleporting" } },
            { "type": "tool", "id": "d", "name": "read", "state": { "status": "running", "input": {} } },
        ] }));
        let MessageBody::Assistant(assistant) = message.unwrap().body else { panic!("expected an assistant message") };
        assert_eq!(assistant.content[..3], [Part::Text { text: "before".into() }, Part::Unknown, Part::Unknown]);
        assert!(matches!(&assistant.content[3], Part::Tool(tool) if tool.state.is_live()));
    }

    #[test]
    fn prompts_omit_what_is_empty() {
        let body = prompt_body(Prompt { text: "hi".into(), delivery: Some(Delivery::Queue), ..Default::default() });
        assert_eq!(body, json!({ "text": "hi", "delivery": "queue" }));
    }
}
