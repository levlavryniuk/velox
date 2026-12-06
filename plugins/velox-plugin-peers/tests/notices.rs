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
    pending_notices: Vec<String>,
    generation: u64,
    warnings: Vec<String>,
    handle: Option<String>,
    files_loaded: bool,
    /// How many messages the plugin has been sent, all calls together.
    messages_served: usize,
    /// How many times the plugin asked for its entries.
    entries_served: usize,
}

impl History {
    fn deliver_notices(&mut self) {
        self.messages.extend(
            self.pending_notices
                .drain(..)
                .map(|text| Message::AgentNotice {
                    plugin: "peers".to_owned(),
                    text,
                }),
        );
    }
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
                    "session_generation": history.generation,
                    "plugins": if history.files_loaded { vec!["files", "peers"] } else { vec!["peers"] },
                }),
                CoreRequest::Messages { since } => {
                    let added = history.messages.get(since..).unwrap_or_default().to_vec();
                    history.messages_served += added.len();
                    json!(added)
                }
                CoreRequest::Entries => {
                    history.entries_served += 1;
                    json!(history.entries)
                }
                CoreRequest::AppendEntry { kind, data } => {
                    history.entries.push(json!({"kind": kind, "data": data}));
                    Value::Null
                }
                CoreRequest::NotifyAgent { text } => {
                    history.notices.push(text.clone());
                    history.pending_notices.push(text);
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
                | CoreRequest::Ask { .. }
                | CoreRequest::NotifyLogin { .. }
                | CoreRequest::Models
                | CoreRequest::SetConfig { .. }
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
        let mut history = self.host.history.lock().unwrap();
        history.messages.push(Message::user(text));
        history.deliver_notices();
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
        let mut history = self.host.history.lock().unwrap();
        history.messages.push(Message::ToolResult {
            call_id: call.id,
            result: result.clone(),
        });
        history.deliver_notices();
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
    {
        let mut history = host.history.lock().unwrap();
        history.generation += 1;
        history.pending_notices.clear();
    }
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
        let prompt_without_writes = a.peers.system_prompt().await.unwrap();
        b.input("add retry to OAuth refresh\nmore context").await;
        a.read(&path).await;
        b.read(&path).await;
        let result = b.call("edit", json!({"path": path, "edits": [{"old_text": "before", "new_text": "peer's change"}]})).await;
        assert!(!result.is_error, "{result:?}");
        assert!(b.notices().is_empty(), "a session's edits are not changes by others");
        assert_eq!(a.peers.system_prompt().await.unwrap(), prompt_without_writes, "Peer writes do not change the prompt");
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

    async fn dropped_queued_notices_are_retried_after_a_session_transition(transport) {
        let dir = repo();
        let path = file(&dir, "tracked");
        let a = Session::new(transport, dir.path(), None).await;
        a.input("inspect").await;
        a.read(&path).await;
        std::fs::write(&path, "outside change").unwrap();
        for _ in 0..2 {
            a.peers.input(Input::user("queued input"), &HookCx::default()).await.unwrap();
        }
        assert_eq!(a.notices().len(), 1, "checks before delivery must not queue duplicates");
        {
            let mut history = a.host.history.lock().unwrap();
            history.generation += 1;
            history.pending_notices.clear();
        }
        a.input("after transition").await;
        assert_eq!(a.notices().len(), 2, "a receipt for a dropped notice is not proof of delivery");
        let reloaded = load(transport, &a.host).await;
        reloaded.input(Input::user("after reload"), &HookCx::default()).await.unwrap();
        assert_eq!(a.notices().len(), 2, "a genuinely delivered notice stays suppressed after reload");
    }

    async fn one_unreadable_file_does_not_silence_other_changes(transport) {
        let dir = repo();
        let unreadable = file(&dir, "a-unreadable");
        let changed = file(&dir, "b-changed");
        let a = Session::new(transport, dir.path(), None).await;
        a.input("inspect").await;
        a.read(&unreadable).await;
        a.read(&changed).await;
        std::fs::remove_file(&unreadable).unwrap();
        std::fs::create_dir(&unreadable).unwrap();
        std::fs::write(&changed, "outside change").unwrap();
        a.input("continue").await;
        let notices = a.notices();
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(notices[0].contains("b-changed"), "{notices:?}");
        assert!(notices[0].contains("a-unreadable"), "the uncheckable path should be named too: {notices:?}");
    }

    async fn rewritten_tool_arguments_still_track_the_pending_result(transport) {
        let dir = repo();
        let path = file(&dir, "tracked");
        let a = Session::new(transport, dir.path(), None).await;
        a.input("inspect").await;
        a.read(&path).await;
        let original = a.begin("write", json!({"path": "relative", "content": "new"}));
        let rewritten = ToolCall { args: json!({"path": path, "content": "new"}), ..original };
        let result = a.files.call_tool("write", rewritten.args.clone(), &ToolCx::new(Cancel::new(), |_| {})).await;
        assert!(!result.is_error, "{result:?}");
        a.peers.tool_result(rewritten, result, &HookCx::default()).await.unwrap();
        assert!(a.notices().is_empty(), "the session's rewritten write must not look like an outside change");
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

        {
            // An amend cuts the history and starts a new session generation.
            let mut history = a.host.history.lock().unwrap();
            history.messages.truncate(cut);
            history.generation += 1;
            history.pending_notices.clear();
        }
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

    async fn each_message_is_fetched_once_per_session_generation(transport) {
        let repo = repo();
        let data = tempfile::tempdir().unwrap();
        let paths: Vec<_> = (0..10).map(|n| file(&repo, &format!("f{n}"))).collect();
        let a = Session::new(transport, repo.path(), Some(data.path())).await;
        a.input("inspect").await;
        for path in &paths {
            a.read(path).await;
            a.write(path, "mine").await;
        }
        a.input("continue").await;

        let history = a.host.history.lock().unwrap();
        assert!(
            history.messages_served <= history.messages.len(),
            "{} messages served for a history of {}",
            history.messages_served,
            history.messages.len()
        );
        assert_eq!(history.entries_served, 1, "entries are read when the session starts");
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

    async fn unreadable_journals_do_not_silence_change_notices(transport) {
        let dir = repo();
        let data = tempfile::tempdir().unwrap();
        let path = file(&dir, "tracked");
        let a = Session::new(transport, dir.path(), Some(data.path())).await;
        a.input("inspect").await;
        a.read(&path).await;
        let group = std::fs::read_dir(data.path().join("journal")).unwrap().next().unwrap().unwrap().path();
        std::fs::create_dir(group.join("unreadable-peer.jsonl")).unwrap();
        std::fs::write(&path, "outside change").unwrap();
        a.input("continue").await;
        assert_eq!(a.notices().len(), 1, "an unreadable journal must only lose attribution");
        assert!(a.notices()[0].contains("not from a Peer's edit or write"));
    }

    async fn a_failed_prune_in_another_checkout_does_not_silence_notices(transport) {
        let dir = repo();
        let data = tempfile::tempdir().unwrap();
        let path = file(&dir, "tracked");
        let a = Session::new(transport, dir.path(), Some(data.path())).await;
        a.input("inspect").await;
        a.read(&path).await;
        let unremovable = data.path().join("journal/inactive-checkout/invalid-peer.jsonl");
        std::fs::create_dir_all(&unremovable).unwrap();
        let yesterday = std::time::SystemTime::now() - std::time::Duration::from_hours(25);
        std::fs::File::open(&unremovable).unwrap().set_times(std::fs::FileTimes::new().set_modified(yesterday)).unwrap();
        std::fs::write(&path, "outside change").unwrap();
        a.input("continue").await;
        assert_eq!(a.notices().len(), 1, "optional journal cleanup must not prevent change detection");
    }

    async fn stale_journals_are_pruned_even_for_an_inactive_checkout(transport) {
        let dir = repo();
        let data = tempfile::tempdir().unwrap();
        let stale = data.path().join("journal/inactive-checkout/stale-peer.jsonl");
        std::fs::create_dir_all(stale.parent().unwrap()).unwrap();
        std::fs::write(&stale, "{}\n").unwrap();
        let yesterday = std::time::SystemTime::now() - std::time::Duration::from_hours(25);
        std::fs::File::open(&stale).unwrap().set_times(std::fs::FileTimes::new().set_modified(yesterday)).unwrap();
        let a = Session::new(transport, dir.path(), Some(data.path())).await;
        a.input("prune").await;
        assert!(!stale.exists(), "journals older than 24h are removed across checkouts");
    }

    async fn the_journal_of_a_session_that_is_still_open_is_not_pruned_however_idle(transport) {
        let dir = repo();
        let data = tempfile::tempdir().unwrap();
        let a = Session::new(transport, dir.path(), Some(data.path())).await;
        a.input("inspect").await;
        let journal = data
            .path()
            .join("journal")
            .read_dir()
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
            .join(format!("{}.jsonl", a.handle()));
        let last_week = std::time::SystemTime::now() - std::time::Duration::from_hours(24 * 7);
        std::fs::File::open(&journal).unwrap().set_times(std::fs::FileTimes::new().set_modified(last_week)).unwrap();

        let b = Session::new(transport, dir.path(), Some(data.path())).await;
        b.input("start").await;

        assert!(journal.exists(), "an idle session keeps its journal");
        assert_ne!(a.handle(), b.handle());
    }

    async fn worktrees_do_not_share_attribution(transport) {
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

    }
}
