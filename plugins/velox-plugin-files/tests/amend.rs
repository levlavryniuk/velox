//! What an amend does to files the `files` tools changed, through the wire `Plugin` trait, in
//! process and as a subprocess, against a tempdir. A stand-in for the Core keeps the session's
//! entries and cuts them as an amend does, then calls the hook.

#![cfg(test)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use tempfile::TempDir;
use velox_plugin_files::plugin;
use velox_sdk::{
    AmendParams, AssistantBlock, AssistantMessage, BoxFuture, Cancel, CoreHandle, CoreLink,
    CoreRequest, HookCx, HostInfo, InitializeParams, Message, NotifyLevel, Origin,
    PROTOCOL_VERSION, Plugin, PluginEntry, PluginError, StopReason, ToolCall, ToolCx, ToolResult,
};
use velox_test_fakes::Transport;

/// The part of the Core a plugin can see: the session's entries, what the user was told, and
/// where the session is stored.
#[derive(Default)]
struct StandInCore {
    session_file: PathBuf,
    entries: Mutex<Vec<PluginEntry>>,
    told: Mutex<Vec<(NotifyLevel, String)>>,
}

impl StandInCore {
    fn entries(&self) -> MutexGuard<'_, Vec<PluginEntry>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn told(&self) -> MutexGuard<'_, Vec<(NotifyLevel, String)>> {
        self.told.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl CoreLink for StandInCore {
    fn call(&self, request: CoreRequest) -> BoxFuture<'_, Result<Value, PluginError>> {
        Box::pin(async move {
            match request {
                CoreRequest::Info => Ok(serde_json::to_value(HostInfo {
                    cwd: PathBuf::from("/work"),
                    velox_version: "0".to_owned(),
                    plugins: vec!["files".to_owned()],
                    session_generation: 0,
                    data_dir: None,
                    session_file: Some(self.session_file.clone()),
                    config_path: None,
                })
                .unwrap()),
                CoreRequest::AppendEntry { kind, data } => {
                    self.entries().push(PluginEntry { kind, data });
                    Ok(Value::Null)
                }
                CoreRequest::Entries => Ok(serde_json::to_value(&*self.entries()).unwrap()),
                CoreRequest::NotifyUser { level, text } => {
                    self.told().push((level, text));
                    Ok(Value::Null)
                }
                other @ (CoreRequest::Messages { .. }
                | CoreRequest::Model
                | CoreRequest::SendMessage { .. }
                | CoreRequest::Abort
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

/// A session of the `files` plugin on a temp dir, with the files in `root`.
struct World {
    dir: TempDir,
    core: Arc<StandInCore>,
    plugin: Arc<dyn Plugin>,
}

impl World {
    async fn start(transport: Transport) -> Self {
        let dir = TempDir::new().unwrap();
        let core = Arc::new(StandInCore {
            session_file: dir.path().join("sessions").join("one.jsonl"),
            ..StandInCore::default()
        });
        let plugin = transport.load(plugin(), env!("CARGO_BIN_EXE_velox-plugin-files"));
        plugin.connect(CoreHandle::new(core.clone()));
        plugin
            .initialize(InitializeParams {
                protocol: PROTOCOL_VERSION.to_owned(),
                config: json!({}),
            })
            .await
            .unwrap();
        Self { dir, core, plugin }
    }

    /// The path of `name` in the world's working files.
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join("work").join(name)
    }

    /// A file made by someone else, as the user, a peer or a formatter would.
    fn file(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        path
    }

    async fn call(&self, tool: &str, args: Value) -> ToolResult {
        let cx = ToolCx::new(Cancel::new(), |_| {});
        self.plugin.call_tool(tool, args, &cx).await
    }

    async fn succeeds(&self, tool: &str, args: Value) {
        let result = self.call(tool, args).await;
        assert!(!result.is_error, "{tool}: {}", result.text());
    }

    async fn read(&self, path: &Path) {
        self.succeeds("read", json!({ "path": path })).await;
    }

    /// Reads the file, then replaces `old` with `new` in it.
    async fn edit(&self, path: &Path, old: &str, new: &str) {
        self.read(path).await;
        let edit = json!({ "old_text": old, "new_text": new });
        self.succeeds("edit", json!({ "path": path, "edits": [edit] }))
            .await;
    }

    /// Reads the file if it exists, then writes `content` to it.
    async fn write(&self, path: &Path, content: &str) {
        if path.exists() {
            self.read(path).await;
        }
        self.succeeds("write", json!({ "path": path, "content": content }))
            .await;
    }

    /// How many entries the session holds, which is where a later amend can cut.
    fn mark(&self) -> usize {
        self.core.entries().len()
    }

    /// Amends as the Core does: cuts the session back to `mark` entries, then calls the hook
    /// with what was cut and the `bash` commands the discarded turns ran.
    async fn amend(&self, mark: usize, bash: &[&str]) {
        let discarded_entries = self.core.entries().split_off(mark);
        let discarded_messages = bash.iter().map(|command| asking_to_run(command)).collect();
        let params = AmendParams {
            discarded_messages,
            discarded_entries,
        };
        self.plugin.amend(params, &HookCx::default()).await.unwrap();
    }

    fn told(&self) -> Vec<String> {
        self.core
            .told()
            .iter()
            .map(|(_, text)| text.clone())
            .collect()
    }

    /// The directory the before-images are kept in.
    fn images_dir(&self) -> PathBuf {
        self.core.session_file.with_extension("checkpoints")
    }

    /// The names of the before-images, which are the hashes of what they hold.
    fn images(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(self.images_dir()) else {
            return Vec::new();
        };
        entries
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }
}

fn asking_to_run(command: &str) -> Message {
    Message::Assistant(AssistantMessage {
        content: vec![AssistantBlock::ToolCall(ToolCall {
            id: "c".to_owned(),
            name: "bash".to_owned(),
            args: json!({ "command": command }),
        })],
        origin: Origin {
            provider: "p".to_owned(),
            model: "m".to_owned(),
        },
        usage: None,
        stop_reason: StopReason::ToolUse,
    })
}

fn content(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;

    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

velox_test_fakes::over_both_transports! {
    async fn an_amend_puts_an_edited_file_back_and_says_nothing(transport) {
        let world = World::start(transport).await;
        let path = world.file("a.txt", "one two three");
        let start = world.mark();
        world.edit(&path, "two", "2").await;

        world.amend(start, &[]).await;

        assert_eq!(content(&path), "one two three");
        assert_eq!(world.told(), Vec::<String>::new());
        assert_eq!(world.images(), Vec::<String>::new(), "the image was used up");
    }

    async fn a_before_image_is_private_to_the_user(transport) {
        let world = World::start(transport).await;
        let path = world.file("secret.env", "KEY=1");

        world.edit(&path, "1", "2").await;

        let images = world.images();
        assert_eq!(images.len(), 1);
        assert_eq!(mode_of(&world.images_dir().join(&images[0])), 0o600);
        assert_eq!(mode_of(&world.images_dir()), 0o700);
    }

    async fn an_amend_deletes_a_file_the_discarded_turns_created(transport) {
        let world = World::start(transport).await;
        let path = world.path("new/deeper/b.txt");
        let start = world.mark();
        world.write(&path, "made").await;

        world.amend(start, &[]).await;

        assert!(!path.exists());
        assert!(path.parent().unwrap().exists(), "directories it created are left");
        assert_eq!(world.told(), Vec::<String>::new());
    }

    async fn many_changes_to_a_file_come_back_to_what_it_held_before_the_first(transport) {
        let world = World::start(transport).await;
        let path = world.file("a.txt", "v0");
        let start = world.mark();
        world.edit(&path, "v0", "v1").await;
        world.write(&path, "v2").await;
        world.edit(&path, "v2", "v3").await;

        world.amend(start, &[]).await;

        assert_eq!(content(&path), "v0");
        assert_eq!(world.images(), Vec::<String>::new(), "the in-between images went too");
    }

    async fn a_file_created_and_then_edited_is_deleted(transport) {
        let world = World::start(transport).await;
        let path = world.path("c.txt");
        let start = world.mark();
        world.write(&path, "first").await;
        world.edit(&path, "first", "second").await;

        world.amend(start, &[]).await;

        assert!(!path.exists());
    }

    async fn changes_made_in_kept_turns_stay(transport) {
        let world = World::start(transport).await;
        let path = world.file("a.txt", "v0");
        world.edit(&path, "v0", "v1").await;
        let start = world.mark();
        world.edit(&path, "v1", "v2").await;

        world.amend(start, &[]).await;

        assert_eq!(content(&path), "v1");
    }

    async fn an_image_a_kept_change_still_needs_is_not_deleted(transport) {
        let world = World::start(transport).await;
        let path = world.file("a.txt", "A");
        world.edit(&path, "A", "B").await;
        let start = world.mark();
        world.edit(&path, "B", "A").await;
        world.edit(&path, "A", "C").await;

        world.amend(start, &[]).await;

        assert_eq!(content(&path), "B");
        // A later amend of the kept turn needs the image of `A`, which the discarded turns
        // also had as their own.
        let after_kept_turn = world.core.entries().len();
        world.amend(after_kept_turn - 1, &[]).await;
        assert_eq!(content(&path), "A");
    }

    async fn a_file_changed_outside_the_session_is_left_alone_and_named(transport) {
        let world = World::start(transport).await;
        let path = world.file("a.txt", "mine");
        let other = world.file("b.txt", "one");
        let start = world.mark();
        world.edit(&path, "mine", "edited").await;
        world.edit(&other, "one", "two").await;
        std::fs::write(&path, "formatted by someone else").unwrap();

        world.amend(start, &[]).await;

        assert_eq!(content(&path), "formatted by someone else");
        assert_eq!(content(&other), "one", "the rest is still reverted");
        let told = world.told();
        assert_eq!(told.len(), 1);
        assert!(told[0].contains("changed outside this session"), "{told:?}");
        assert!(told[0].contains(path.to_str().unwrap()), "{told:?}");
        assert!(!told[0].contains(other.to_str().unwrap()), "{told:?}");
    }

    async fn a_file_deleted_outside_the_session_is_left_alone_and_named(transport) {
        let world = World::start(transport).await;
        let path = world.file("a.txt", "mine");
        let start = world.mark();
        world.edit(&path, "mine", "edited").await;
        std::fs::remove_file(&path).unwrap();

        world.amend(start, &[]).await;

        assert!(!path.exists());
        assert!(world.told()[0].contains(path.to_str().unwrap()));
    }

    async fn a_created_file_that_changed_since_is_not_deleted(transport) {
        let world = World::start(transport).await;
        let path = world.path("c.txt");
        let start = world.mark();
        world.write(&path, "made").await;
        std::fs::write(&path, "made, then extended").unwrap();

        world.amend(start, &[]).await;

        assert_eq!(content(&path), "made, then extended");
        assert!(world.told()[0].contains(path.to_str().unwrap()));
    }

    async fn a_file_over_the_size_limit_is_named_and_the_others_are_still_reverted(transport) {
        let world = World::start(transport).await;
        let big = world.file("big.txt", format!("start{}", "x".repeat(1024 * 1024)));
        let small = world.file("small.txt", "small");
        let start = world.mark();
        world.edit(&big, "start", "begin").await;
        world.edit(&small, "small", "tiny").await;

        world.amend(start, &[]).await;

        assert_eq!(content(&small), "small");
        assert!(content(&big).starts_with("begin"), "the big file could not be put back");
        let told = world.told();
        assert!(told[0].contains("old content was not kept"), "{told:?}");
        assert!(told[0].contains(big.to_str().unwrap()), "{told:?}");
        assert!(!told[0].contains(small.to_str().unwrap()), "{told:?}");
    }

    async fn a_change_whose_before_image_cannot_be_saved_is_still_recorded_and_named_by_an_amend(transport) {
        use std::os::unix::fs::PermissionsExt;
        let world = World::start(transport).await;
        let path = world.file("a.txt", "before");
        let sessions = world.images_dir().parent().unwrap().to_owned();
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o555)).unwrap();
        let start = world.mark();
        world.edit(&path, "before", "after").await;

        world.amend(start, &[]).await;

        assert_eq!(content(&path), "after");
        let told = world.told();
        assert!(told[0].contains("an amend will not be able to put it back"), "{told:?}");
        let amend = told.last().unwrap();
        assert!(amend.contains("old content was not kept"), "{told:?}");
        assert!(amend.contains(path.to_str().unwrap()), "{told:?}");
    }

    async fn a_restore_that_fails_does_not_stop_the_others_and_keeps_its_image(transport) {
        use std::os::unix::fs::PermissionsExt;
        let world = World::start(transport).await;
        let stuck = world.file("stuck.txt", "before");
        let fine = world.file("fine.txt", "before");
        let start = world.mark();
        world.edit(&stuck, "before", "after").await;
        world.edit(&fine, "before", "after").await;
        std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o444)).unwrap();

        world.amend(start, &[]).await;

        assert_eq!(content(&fine), "before");
        assert_eq!(content(&stuck), "after");
        let told = world.told();
        assert!(told[0].contains("could not put back"), "{told:?}");
        assert!(told[0].contains(stuck.to_str().unwrap()), "{told:?}");
        let images = world.images();
        assert_eq!(images.len(), 1, "only the one that could not be used is kept");
        assert!(told[0].contains(&images[0]), "the warning shows where: {told:?}");
        assert_eq!(
            std::fs::read(world.core.session_file.with_extension("checkpoints").join(&images[0])).unwrap(),
            b"before"
        );
    }

    async fn a_symlink_is_written_through_and_stays_a_symlink(transport) {
        let world = World::start(transport).await;
        let target = world.file("target.txt", "before");
        let link = world.path("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let start = world.mark();
        world.edit(&link, "before", "after").await;

        world.amend(start, &[]).await;

        assert_eq!(content(&target), "before");
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    }

    async fn discarded_bash_commands_are_listed_as_not_reverted(transport) {
        let world = World::start(transport).await;

        world.amend(0, &["rm -rf build", "cargo fmt\ncargo test"]).await;

        let told = world.told();
        assert_eq!(told.len(), 1);
        assert!(told[0].contains("these commands ran and their file effects were not reverted"));
        assert!(told[0].contains("`rm -rf build`, `cargo fmt…`"), "{told:?}");
    }

    async fn nothing_to_say_means_nothing_is_said(transport) {
        let world = World::start(transport).await;
        let path = world.file("a.txt", "x");
        let start = world.mark();
        world.edit(&path, "x", "y").await;

        world.amend(start, &[]).await;
        world.amend(0, &[]).await;

        assert_eq!(world.told(), Vec::<String>::new());
    }
}
