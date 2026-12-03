//! The part of the Core the plugin sees, and starting the plugin against it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use velox_sdk::{
    BoxFuture, CoreLink, CoreRequest, HostInfo, InitializeParams, NotifyLevel, PROTOCOL_VERSION,
    Plugin, PluginError,
};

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
                    config_path: None,
                })
                .unwrap()),
                CoreRequest::NotifyUser { level, text } => {
                    self.told.lock().unwrap().push((level, text));
                    Ok(Value::Null)
                }
                other @ (CoreRequest::Messages { .. }
                | CoreRequest::Entries
                | CoreRequest::Model
                | CoreRequest::SendMessage { .. }
                | CoreRequest::Abort
                | CoreRequest::AppendEntry { .. }
                | CoreRequest::Ask { .. }
                | CoreRequest::NotifyAgent { .. }
                | CoreRequest::NotifyLogin { .. }
                | CoreRequest::SetStatus { .. }
                | CoreRequest::Models
                | CoreRequest::SetConfig { .. }
                | CoreRequest::SetWidget { .. }) => Err(PluginError::new(format!(
                    "not a call of this test: {other:?}"
                ))),
            }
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

/// Where a session would be saved, in a directory that goes away with the test.
pub(crate) fn session() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("2026-01-01T00-00-00Z_abc.jsonl");
    (dir, file)
}
