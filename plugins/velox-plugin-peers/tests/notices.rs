//! Change detection through the plugin seam, including the subprocess adapter.

#![cfg(test)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tempfile::TempDir;
use velox_sdk::{
    BoxFuture, Cancel, CoreHandle, CoreLink, CoreRequest, HookCx, InitializeParams, Input, Message,
    PROTOCOL_VERSION, Plugin, PluginError, ToolCall, ToolCx, ToolResult,
};
use velox_test_fakes::{Transport, over_both_transports};

#[derive(Default)]
struct History {
    messages: Vec<Message>,
    entries: Vec<Value>,
    notices: Vec<String>,
    warnings: Vec<String>,
    handle: Option<String>,
    files_loaded: bool,
}

struct Host {
    cwd: PathBuf,
    data: Option<PathBuf>,
    history: Mutex<History>,
}

impl CoreLink for Host {
    fn call(&self, request: CoreRequest) -> BoxFuture<'_, Result<Value, PluginError>> {
        Box::pin(async move {
            let mut history = self.history.lock().unwrap();
            Ok(match request {
                CoreRequest::Info => json!({
                    "cwd": self.cwd, "data_dir": self.data, "velox_version": "test",
                    "plugins": if history.files_loaded { vec!["files", "peers"] } else { vec!["peers"] },
                }),
                CoreRequest::Messages => json!(history.messages),
                CoreRequest::Entries => json!(history.entries),
                CoreRequest::AppendEntry { kind, data } => {
                    history.entries.push(json!({"kind": kind, "data": data}));
                    Value::Null
                }
                CoreRequest::NotifyAgent { text } => {
                    history.notices.push(text);
                    Value::Null
                }
                CoreRequest::NotifyUser { text, .. } => {
                    history.warnings.push(text);
                    Value::Null
                }
                CoreRequest::SetStatus { text, .. } => {
                    history.handle = text;
                    Value::Null
                }
                CoreRequest::Model
                | CoreRequest::SendMessage { .. }
                | CoreRequest::Abort
                | CoreRequest::SetModel { .. }
                | CoreRequest::Ask { .. }
                | CoreRequest::NotifyLogin { .. }
                | CoreRequest::SetWidget { .. } => {
                    return Err(PluginError::new(format!("unexpected request: {request:?}")));
                }
            })
        })
    }
}

struct Session {
    host: Arc<Host>,
    peers: Arc<dyn Plugin>,
    files: Arc<dyn Plugin>,
}

impl Session {
    async fn new(transport: Transport, cwd: &Path, data: Option<&Path>) -> Self {
        let host = Arc::new(Host {
            cwd: cwd.to_owned(),
            data: data.map(Path::to_owned),
            history: Mutex::new(History {
                files_loaded: true,
                ..History::default()
            }),
        });
        let peers = load(transport, &host).await;
        let files = velox_plugin_files::plugin();
        files.initialize(params()).await.unwrap();
        Self { host, peers, files }
    }

    async fn input(&self, text: &str) {
        self.peers
            .input(Input::user(text), &HookCx::default())
            .await
            .unwrap();
        self.host
            .history
            .lock()
            .unwrap()
            .messages
            .push(Message::user(text));
    }

    async fn call(&self, name: &str, args: Value) -> ToolResult {
        let call = self.begin(name, args);
        let result = self
            .files
            .call_tool(name, call.args.clone(), &ToolCx::new(Cancel::new(), |_| {}))
            .await;
        self.finish(call, result).await
    }

    fn begin(&self, name: &str, args: Value) -> ToolCall {
        let mut history = self.host.history.lock().unwrap();
        let call = ToolCall {
            id: history.messages.len().to_string(),
            name: name.to_owned(),
            args,
        };
        history.messages.push(serde_json::from_value(json!({
            "role": "assistant", "content": [{"type": "tool_call", "id": call.id, "name": name, "args": call.args}],
            "origin": {"provider": "fake", "model": "fake"}, "usage": null, "stop_reason": "tool_use",
        })).unwrap());
        call
    }

    async fn finish(&self, call: ToolCall, result: ToolResult) -> ToolResult {
        let returned = self
            .peers
            .tool_result(call.clone(), result.clone(), &HookCx::default())
            .await
            .unwrap();
        assert_eq!(returned, result, "peers must not rewrite tool output");
        self.host
            .history
            .lock()
            .unwrap()
            .messages
            .push(Message::ToolResult {
                call_id: call.id,
                result: result.clone(),
            });
        result
    }

    async fn read(&self, path: &Path) {
        let result = self.call("read", json!({"path": path})).await;
        assert!(!result.is_error, "read failed: {result:?}");
    }

    async fn write(&self, path: &Path, content: &str) {
        let result = self
            .call("write", json!({"path": path, "content": content}))
            .await;
        assert!(!result.is_error, "write failed: {result:?}");
    }

    fn notices(&self) -> Vec<String> {
        self.host.history.lock().unwrap().notices.clone()
    }

    fn handle(&self) -> String {
        self.host.history.lock().unwrap().handle.clone().unwrap()
    }
}

fn params() -> InitializeParams {
    InitializeParams {
        protocol: PROTOCOL_VERSION.to_owned(),
        config: json!({}),
    }
}

async fn load(transport: Transport, host: &Arc<Host>) -> Arc<dyn Plugin> {
    let plugin = transport.load(
        velox_plugin_peers::plugin(),
        env!("CARGO_BIN_EXE_velox-plugin-peers"),
    );
    plugin.connect(CoreHandle::new(host.clone()));
    let manifest = plugin.initialize(params()).await.unwrap();
    assert_eq!(manifest.tools, []);
    plugin
}

fn repo() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    dir
}

fn file(dir: &TempDir, name: &str) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, "before").unwrap();
    path
}

over_both_transports! {
    async fn peer_writes_are_named_once_until_the_next_read(transport) {
        let repo = repo();
        let data = tempfile::tempdir().unwrap();
        let path = file(&repo, "auth.rs");
        let a = Session::new(transport, repo.path(), Some(data.path())).await;
        let nested = repo.path().join("src");
        std::fs::create_dir(&nested).unwrap();
        let b = Session::new(transport, &nested, Some(data.path())).await;
        a.input("inspect auth").await;
        b.input("add retry to OAuth refresh\nmore context").await;
        a.read(&path).await;
        b.read(&path).await;
        let result = b.call("edit", json!({"path": path, "edits": [{"old_text": "before", "new_text": "peer's change"}]})).await;
        assert!(!result.is_error, "{result:?}");
        assert!(b.notices().is_empty(), "a session's edits are not changes by others");
        let peer_handle = b.handle();
        drop(b);

        a.input("continue").await;
        a.input("again").await;
        let notices = a.notices();
        assert_eq!(notices.len(), 1, "one notice per read: {notices:?}");
        assert!(notices[0].contains("auth.rs"), "{notices:?}");
        assert!(notices[0].contains(&format!("by Peer {peer_handle}")), "{notices:?}");
        assert!(notices[0].contains("add retry to OAuth refresh"), "{notices:?}");
        assert!(!notices[0].contains("more context"), "topic is only the first line");

        a.read(&path).await;
        std::fs::write(&path, "formatter").unwrap();
        a.input("continue").await;
        let notices = a.notices();
        assert_eq!(notices.len(), 2);
        assert!(notices[1].contains("not from a Peer's edit or write"), "{notices:?}");
    }

    async fn metadata_changes_with_identical_content_are_silent(transport) {
        let dir = tempfile::tempdir().unwrap();
        let path = file(&dir, "tracked");
        let a = Session::new(transport, dir.path(), None).await;
        a.input("inspect").await;
        a.read(&path).await;
        std::fs::File::open(&path).unwrap().set_times(std::fs::FileTimes::new().set_modified(std::time::SystemTime::UNIX_EPOCH)).unwrap();
        a.input("continue").await;
        assert!(a.notices().is_empty(), "timestamps alone are not content changes");
        std::fs::write(&path, "after!").unwrap();
        a.input("continue").await;
        assert_eq!(a.notices().len(), 1, "same-sized edits are still detected after a metadata-only change");
    }

    async fn rename_delete_and_multiple_changes_are_detected_without_data_dir(transport) {
        let repo = repo();
        let a_path = file(&repo, "a");
        let b_path = file(&repo, "b");
        let a = Session::new(transport, repo.path(), None).await;
        a.input("inspect").await;
        a.read(&a_path).await;
        a.read(&b_path).await;
        let scratch = file(&repo, "scratch");
        std::fs::write(&scratch, "after!").unwrap();
        let metadata = std::fs::metadata(&a_path).unwrap();
        std::fs::File::open(&scratch).unwrap().set_times(std::fs::FileTimes::new().set_modified(metadata.modified().unwrap())).unwrap();
        std::fs::rename(&scratch, &a_path).unwrap();
        std::fs::remove_file(&b_path).unwrap();
        a.input("continue").await;
        let notices = a.notices();
        assert_eq!(notices.len(), 1, "all changes in one notice: {notices:?}");
        assert!(notices[0].contains(&a_path.display().to_string()), "{notices:?}");
        assert!(notices[0].contains(&b_path.display().to_string()), "{notices:?}");
        assert!(notices[0].contains("deleted"), "{notices:?}");
    }

    async fn own_bash_changes_are_suppressed_but_claimed_peer_changes_are_not(transport) {
        let repo = repo();
        let data = tempfile::tempdir().unwrap();
        let path = file(&repo, "auth.rs");
        let a = Session::new(transport, repo.path(), Some(data.path())).await;
        let b = Session::new(transport, repo.path(), Some(data.path())).await;
        a.input("inspect").await;
        b.input("peer topic").await;
        a.read(&path).await;
        let bash = a.begin("bash", json!({"command": "formatter"}));
        std::fs::write(&path, "from my bash").unwrap();
        a.finish(bash, ToolResult::success(velox_sdk::ToolOutput::text("done"))).await;
        let reloaded = load(transport, &a.host).await;
        reloaded.input(Input::user("after reload"), &HookCx::default()).await.unwrap();
        a.input("continue").await;
        assert!(a.notices().is_empty(), "own bash isn't announced later, even after reload");

        a.read(&path).await;
        b.read(&path).await;
        let bash = a.begin("bash", json!({"command": "sleep 1"}));
        b.write(&path, "from peer").await;
        a.finish(bash, ToolResult::success(velox_sdk::ToolOutput::text("done"))).await;
        assert_eq!(a.notices().len(), 1);
        assert!(a.notices()[0].contains(&b.handle()));
    }

    async fn history_and_handle_survive_reload_and_amend_removes_tracking(transport) {
        let repo = repo();
        let path = file(&repo, "discarded");
        let kept = file(&repo, "kept");
        let mut a = Session::new(transport, repo.path(), None).await;
        a.input("first").await;
        let handle = a.handle();
        a.read(&kept).await;
        let cut = a.host.history.lock().unwrap().messages.len();
        a.input("second").await;
        a.read(&path).await;
        a.peers = load(transport, &a.host).await;
        std::fs::write(&path, "external").unwrap();
        a.input("after resume").await;
        assert_eq!(a.handle(), handle);
        assert_eq!(a.notices().len(), 1, "resumed history is tracked");

        a.host.history.lock().unwrap().messages.truncate(cut);
        std::fs::write(&kept, "external").unwrap();
        a.input("amended").await;
        let notices = a.notices();
        assert_eq!(notices.len(), 2);
        assert!(notices[1].contains("kept"), "{notices:?}");
        assert!(!notices[1].contains("discarded"), "{notices:?}");
        assert_eq!(a.handle(), handle);
    }

    async fn fingerprints_from_unpersisted_results_do_not_announce_own_writes(transport) {
        let repo = repo();
        let path = file(&repo, "auth.rs");
        let a = Session::new(transport, repo.path(), None).await;
        a.input("inspect").await;
        a.read(&path).await;
        let call = a.begin("write", json!({"path": path, "content": "new"}));
        let result = a.files.call_tool("write", call.args.clone(), &ToolCx::new(Cancel::new(), |_| {})).await;
        a.peers.tool_result(call, result, &HookCx::default()).await.unwrap();
        let other = a.begin("bash", json!({"command": "true"}));
        a.peers.tool_result(other, ToolResult::success(velox_sdk::ToolOutput::text("done")), &HookCx::default()).await.unwrap();
        assert!(a.notices().is_empty(), "results aren't in core history until the entire turn's calls finish");
    }

    async fn prompt_is_fixed_and_missing_files_disables_notices_with_one_warning(transport) {
        let repo = repo();
        let path = file(&repo, "auth.rs");
        let a = Session::new(transport, repo.path(), None).await;
        a.input("first").await;
        let prompt = a.peers.system_prompt().await.unwrap();
        assert_eq!(prompt.len(), 1);
        assert_eq!(prompt[0].text, "Other velox sessions may be working in this repository at the same time. If a file you read changes, you will be told; read it again before relying on it.");
        a.read(&path).await;
        std::fs::write(&path, "changed").unwrap();
        a.input("continue").await;
        assert_eq!(a.peers.system_prompt().await.unwrap(), prompt);

        a.host.history.lock().unwrap().files_loaded = false;
        a.input("disabled").await;
        a.input("still disabled").await;
        assert_eq!(a.host.history.lock().unwrap().warnings.len(), 1);
        assert_eq!(a.peers.system_prompt().await.unwrap(), []);
    }

    async fn worktrees_do_not_share_attribution_and_stale_journals_are_pruned(transport) {
        let first = repo();
        let second = tempfile::tempdir().unwrap();
        std::fs::write(second.path().join(".git"), "gitdir: ../main/.git/worktrees/second").unwrap();
        let data = tempfile::tempdir().unwrap();
        let path = file(&first, "auth.rs");
        let a = Session::new(transport, first.path(), Some(data.path())).await;
        let b = Session::new(transport, second.path(), Some(data.path())).await;
        a.input("inspect").await;
        b.input("other worktree").await;
        a.read(&path).await;
        b.read(&path).await;
        b.write(&path, "from other worktree").await;
        a.input("continue").await;
        assert!(!a.notices()[0].contains(&b.handle()), "worktrees are separate even for the same file path");

        let groups: Vec<_> = std::fs::read_dir(data.path().join("journal")).unwrap().map(|entry| entry.unwrap().path()).collect();
        let stale: Vec<_> = groups.iter().map(|group| group.join("stale-peer.jsonl")).collect();
        for path in &stale {
            std::fs::write(path, "{}\n").unwrap();
            let yesterday = std::time::SystemTime::now() - std::time::Duration::from_hours(25);
            std::fs::File::open(path).unwrap().set_times(std::fs::FileTimes::new().set_modified(yesterday)).unwrap();
        }
        a.input("prune first").await;
        b.input("prune second").await;
        assert!(stale.iter().all(|path| !path.exists()), "journals older than 24h are removed");
    }
}
