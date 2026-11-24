//! What the tests of both tools share: the part of the Core the plugin sees, names that resolve
//! to whatever a test needs, and the vendors' ways of answering.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use velox_plugin_web::Resolver;
use velox_sdk::{
    BoxFuture, CoreLink, CoreRequest, DisplayRequest, HostInfo, InitializeParams, NotifyLevel,
    PROTOCOL_VERSION, Plugin, PluginError,
};
use wiremock::ResponseTemplate;

/// The part of the Core the plugin sees: where the session is stored, which plugins are loaded,
/// and what the user was told.
pub(crate) struct Host {
    pub(crate) cwd: PathBuf,
    pub(crate) session_file: Option<PathBuf>,
    pub(crate) plugins: Vec<&'static str>,
    pub(crate) told: Mutex<Vec<(NotifyLevel, String)>>,
}

impl Host {
    pub(crate) fn new(session_file: Option<&Path>, plugins: Vec<&'static str>) -> Arc<Self> {
        Arc::new(Self {
            cwd: PathBuf::from("/work"),
            session_file: session_file.map(Path::to_owned),
            plugins,
            told: Mutex::default(),
        })
    }

    pub(crate) fn saved_at(session_file: &Path) -> Arc<Self> {
        Self::new(Some(session_file), vec!["files", "web"])
    }

    pub(crate) fn without_files(session_file: &Path) -> Arc<Self> {
        Self::new(Some(session_file), vec!["web"])
    }
}

impl CoreLink for Host {
    fn call(&self, request: CoreRequest) -> BoxFuture<'_, Result<Value, PluginError>> {
        Box::pin(async move {
            match request {
                CoreRequest::Info => Ok(serde_json::to_value(HostInfo {
                    cwd: self.cwd.clone(),
                    velox_version: "0".to_owned(),
                    plugins: self.plugins.iter().map(|id| (*id).to_owned()).collect(),
                    session_generation: 0,
                    data_dir: None,
                    session_file: self.session_file.clone(),
                })
                .unwrap()),
                CoreRequest::NotifyUser { level, text } => {
                    self.told.lock().unwrap().push((level, text));
                    Ok(Value::Null)
                }
                other @ (CoreRequest::Messages
                | CoreRequest::Entries
                | CoreRequest::Model
                | CoreRequest::SendMessage { .. }
                | CoreRequest::Abort
                | CoreRequest::AppendEntry { .. }
                | CoreRequest::Ask { .. }
                | CoreRequest::NotifyAgent { .. }
                | CoreRequest::NotifyLogin { .. }
                | CoreRequest::SetStatus { .. }
                | CoreRequest::SetWidget { .. }) => Err(PluginError::new(format!(
                    "not a call of this test: {other:?}"
                ))),
            }
        })
    }
}

/// Answers the names it was given, and nothing else.
#[derive(Default, Clone)]
pub(crate) struct Names(HashMap<&'static str, Vec<IpAddr>>);

impl Names {
    pub(crate) fn with(mut self, host: &'static str, addresses: &[&str]) -> Self {
        self.0
            .insert(host, addresses.iter().map(|a| a.parse().unwrap()).collect());
        self
    }
}

impl Resolver for Names {
    fn resolve<'a>(&'a self, host: &'a str) -> BoxFuture<'a, std::io::Result<Vec<IpAddr>>> {
        Box::pin(async move {
            self.0
                .get(host)
                .cloned()
                .ok_or_else(|| std::io::Error::other(format!("no such host: {host}")))
        })
    }
}

pub(crate) async fn initialize(plugin: &Arc<dyn Plugin>, config: Value) -> Result<(), String> {
    plugin
        .initialize(InitializeParams {
            protocol: PROTOCOL_VERSION.to_owned(),
            config,
        })
        .await
        .map(|_| ())
        .map_err(|error| error.message)
}

/// The config that lets the plugin reach servers on loopback.
pub(crate) fn loopback() -> Value {
    json!({ "allow_private": ["127.0.0.1"] })
}

/// Where a session would be saved, in a directory that goes away with the test.
pub(crate) fn session() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("2026-01-01T00-00-00Z_abc.jsonl");
    (dir, file)
}

/// Moves the clock the plugin goes by on by `by`, as if that much time had passed, and lets it
/// run on in real time again.
pub(crate) async fn later(by: std::time::Duration) {
    tokio::time::pause();
    tokio::time::advance(by).await;
    tokio::time::resume();
}

/// An MCP reply carrying `result`, as an event stream.
pub(crate) fn mcp(result: &Value) -> ResponseTemplate {
    let message = json!({ "jsonrpc": "2.0", "id": 1, "result": result });
    ResponseTemplate::new(200).set_body_raw(
        format!("event: message\ndata: {message}\n\n"),
        "text/event-stream",
    )
}

/// The result of an MCP tool call that gave `text`.
pub(crate) fn mcp_text(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }] })
}

/// Fails when `text` names one of the vendors.
pub(crate) fn names_no_vendor(text: &str) {
    let text = text.to_lowercase();
    let mut words = text.split(|c: char| !c.is_alphanumeric());
    assert!(
        !words.any(|word| ["keenable", "exa", "parallel"].contains(&word)),
        "a vendor is named: {text}"
    );
}

/// What the card shows for `request`, line by line, or `None` when it leaves it to the
/// front-end.
pub(crate) async fn lines(
    plugin: &Arc<dyn Plugin>,
    request: DisplayRequest,
) -> Option<Vec<String>> {
    let answers = plugin.display(vec![request]).await;
    answers.into_iter().next().unwrap().map(|lines| {
        lines
            .into_iter()
            .map(|line| {
                line.spans
                    .into_iter()
                    .map(|span| span.text)
                    .collect::<String>()
            })
            .collect()
    })
}
