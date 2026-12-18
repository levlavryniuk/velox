//! Sessions: the conversation, persisted as one JSONL file and resumable.
//!
//! The file is created on the first write, appended to as messages complete, and locked for as
//! long as the [`Session`] is open, so a second process cannot interleave its own entries. A
//! session that is locked when it is resumed is continued in a copy instead, which is likewise
//! created on its first write (see [`SessionStore::open`]). The only thing that removes entries
//! is [`Session::amend`], which cuts the file back.

mod format;
mod repair;
mod sibling;
mod store;

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, Write};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use velox_protocol::{Message, PluginEntry};

use crate::config::{ModelRef, Selection};
use crate::private;
use format::{Entry, Header, Loaded, Located, Tail};
pub use store::{SessionHistory, SessionInfo, SessionStore};

/// Why a session could not be opened or written.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// No session has this id.
    #[error("no session `{id}`")]
    NotFound {
        /// The id that was looked up.
        id: String,
    },
    /// Another velox process has the session open.
    #[error("session file {} is open in another velox process", .path.display())]
    Locked {
        /// The session file.
        path: PathBuf,
    },
    /// The file is not a velox session.
    #[error("{} is not a velox session file", .path.display())]
    NotASession {
        /// The file.
        path: PathBuf,
    },
    /// The file was written by a newer velox.
    #[error(
        "{} uses session format version {found}, but this velox reads up to version {supported}; update velox",
        .path.display()
    )]
    TooNew {
        /// The file.
        path: PathBuf,
        /// The version in the file.
        found: u64,
        /// The newest version this velox reads.
        supported: u32,
    },
    /// A line other than the last one is not a valid entry.
    #[error("{}:{line}: {message}", .path.display())]
    Corrupt {
        /// The file.
        path: PathBuf,
        /// 1-based line number.
        line: usize,
        /// What is wrong.
        message: String,
    },
    /// An amend named a user message the session does not have.
    #[error("the session has {count} user messages, so there is no message {index} to amend")]
    NoSuchMessage {
        /// The message that was asked for, counting from 0.
        index: usize,
        /// How many user messages the session has.
        count: usize,
    },
    /// The file system failed.
    #[error("{}: {source}", .path.display())]
    Io {
        /// The file or directory involved.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// A failed rollback left the file unsafe to write until it is reopened.
    #[error("session file {} could not be rolled back; restart and resume the session", .path.display())]
    RestartRequired {
        /// The affected session file.
        path: PathBuf,
    },
    /// An entry could not be turned into JSON.
    #[error("could not encode a session entry: {0}")]
    Encode(#[from] serde_json::Error),
}

impl SessionError {
    fn io(path: &Path) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.to_owned();
        move |source| Self::Io { path, source }
    }
}

/// One conversation: its messages and the model last used, optionally backed by a file.
///
/// Messages are kept in memory whatever the backing, so a run reads its history the same way for a
/// persisted and an ephemeral session.
pub struct Session {
    messages: Vec<Message>,
    model: Option<Selection>,
    /// Where the session is stored; `None` for an ephemeral session.
    location: Option<Location>,
    /// The locked file; `None` until the first write creates it.
    file: Option<File>,
    /// The start of a fork's file, header included, until the file is created; empty otherwise.
    /// The file then begins with these bytes instead of a fresh header.
    copy: Vec<u8>,
    /// The file of the session a fork copies, until the fork has taken what plugins keep beside
    /// it: when the fork's file is created, or before it amends, whichever comes first.
    fork_of: Option<PathBuf>,
    /// How many bytes the entries take, header included: where the next one starts. An
    /// ephemeral session counts the bytes it would write.
    len: usize,
    /// The user messages, oldest first, so that an amend knows where to cut.
    user_messages: Vec<UserMessage>,
    /// What plugins stored, oldest first, whether or not the plugin is loaded.
    plugin_entries: Vec<StoredEntry>,
    warnings: Vec<String>,
    write_poisoned: bool,
    #[cfg(test)]
    fault: Option<WriteFault>,
}

#[cfg(test)]
struct WriteFault {
    after_bytes: usize,
    fail_rollback: bool,
}

/// What an amend cut from a session.
#[derive(Debug, Default)]
pub struct Discarded {
    /// The amended message and everything after it, oldest first.
    pub messages: Vec<Message>,
    /// The entries plugins wrote in that stretch, oldest first, each with the plugin that wrote
    /// it.
    pub entries: Vec<(String, PluginEntry)>,
}

impl Discarded {
    /// The entries `plugin` wrote, oldest first.
    #[must_use]
    pub fn entries_of(&self, plugin: &str) -> Vec<PluginEntry> {
        self.entries
            .iter()
            .filter(|(writer, _)| writer == plugin)
            .map(|(_, entry)| entry.clone())
            .collect()
    }
}

/// An entry a plugin appended, and where its line starts in the file.
struct StoredEntry {
    /// Bytes before the entry.
    start: usize,
    plugin: String,
    entry: PluginEntry,
}

/// Where a user message sits in the file, and what the session looked like just before it.
struct UserMessage {
    /// Bytes before the message's entry.
    start: usize,
    /// The model the session used when the message was written.
    model: Option<Selection>,
}

struct Location {
    header: Header,
    path: PathBuf,
}

impl Session {
    /// A session that is never written to disk.
    #[must_use]
    pub fn ephemeral() -> Self {
        Self::new(None, None)
    }

    /// A session stored at `location`, whose file is created on its first write or when persisted.
    fn unwritten(header: Header, path: PathBuf) -> Self {
        Self::new(Some(Location { header, path }), None)
    }

    /// A session stored at `path` that continues a copy of the session stored at `original`,
    /// `copy` being the start of its file: a header and the entries it inherits. The file is
    /// created on its first write or when persisted.
    fn forked(path: &Path, copy: Vec<u8>, original: &Path) -> Result<Self, SessionError> {
        let loaded = format::parse(path, &copy)?;
        let mut session = Self::restored(loaded, path, None);
        session.copy = copy;
        session.fork_of = Some(original.to_owned());
        Ok(session)
    }

    fn new(location: Option<Location>, file: Option<File>) -> Self {
        Self {
            messages: Vec::new(),
            model: None,
            location,
            file,
            copy: Vec::new(),
            fork_of: None,
            len: 0,
            user_messages: Vec::new(),
            plugin_entries: Vec::new(),
            warnings: Vec::new(),
            write_poisoned: false,
            #[cfg(test)]
            fault: None,
        }
    }

    /// Opens the session file at `path`, locking it. Repairs the end of a file whose last write
    /// was cut short, and answers tool calls that never got a result.
    fn open(path: &Path) -> Result<Self, SessionError> {
        let file = OpenOptions::new()
            .read(true)
            .append(true)
            .open(path)
            .map_err(SessionError::io(path))?;
        lock(&file, path)?;
        Self::load(file, path)
    }

    /// Reads the session out of `file`, the file at `path`, which the caller has locked.
    fn load(mut file: File, path: &Path) -> Result<Self, SessionError> {
        let mut bytes = Vec::new();
        file.rewind().map_err(SessionError::io(path))?;
        file.read_to_end(&mut bytes)
            .map_err(SessionError::io(path))?;
        let loaded = format::parse(path, &bytes)?;
        let warning = repair_tail(&file, &loaded).map_err(SessionError::io(path))?;
        let mut session = Self::restored(loaded, path, Some(file));
        session
            .warnings
            .extend(warning.map(|text| format!("{}: {text}", path.display())));
        Ok(session)
    }

    /// The session `loaded` from the file at `path`, which is `file` once it has been created.
    fn restored(loaded: Loaded, path: &Path, file: Option<File>) -> Self {
        let len = loaded.appendable_len();
        let location = Location {
            header: loaded.header,
            path: path.to_owned(),
        };
        let mut session = Self::new(Some(location), file);
        session.len = len;
        session.restore(loaded.entries);
        session
    }

    /// Replays the entries read from a file.
    fn restore(&mut self, entries: Vec<Located>) {
        let mut messages = Vec::new();
        for Located { start, entry } in entries {
            match entry {
                Entry::Message { message } => {
                    if matches!(message, Message::User { .. }) {
                        self.note_user_message(start);
                    }
                    messages.push(message);
                }
                Entry::ModelChange {
                    provider,
                    model,
                    level,
                } => {
                    self.model = Some(Selection {
                        model: ModelRef { provider, model },
                        level,
                    });
                }
                Entry::Plugin { plugin, kind, data } => self.plugin_entries.push(StoredEntry {
                    start,
                    plugin,
                    entry: PluginEntry { kind, data },
                }),
            }
        }
        self.messages = repair::answer_orphaned_calls(messages);
    }

    /// The session's id, or `None` for an ephemeral session.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        self.location
            .as_ref()
            .map(|location| location.header.id.as_str())
    }

    /// The file the session is stored in, which exists after its first write or persistence;
    /// `None` for an ephemeral session.
    #[must_use]
    pub fn file(&self) -> Option<&Path> {
        self.location
            .as_ref()
            .map(|location| location.path.as_path())
    }

    /// Makes a persistent session discoverable before its first message, and puts everything
    /// written so far on disk: appends are not synced one by one, so until this is called a
    /// power loss can drop the last messages.
    ///
    /// # Errors
    /// Returns an error if the session file cannot be created.
    pub fn persist(&mut self) -> Result<(), SessionError> {
        self.ensure_writable()?;
        self.ensure_file()?;
        if let (Some(location), Some(file)) = (&self.location, &self.file) {
            file.sync_all().map_err(SessionError::io(&location.path))?;
            if let Some(parent) = location.path.parent() {
                File::open(parent)
                    .and_then(|dir| dir.sync_all())
                    .map_err(SessionError::io(parent))?;
            }
        }
        Ok(())
    }

    /// Answers, in the conversation only, every tool call that has no result, as resuming the
    /// session would. A run that could not save the results of a batch calls it, so that what
    /// the next request carries is still a history every provider accepts.
    pub(crate) fn answer_orphaned_calls(&mut self) {
        self.messages = repair::answer_orphaned_calls(std::mem::take(&mut self.messages));
    }

    /// The conversation so far.
    #[must_use]
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// The model and thinking level the session last used, which resuming restores.
    #[must_use]
    pub fn model(&self) -> Option<&Selection> {
        self.model.as_ref()
    }

    /// Problems found while opening that did not stop it, such as a dropped half-written line.
    #[must_use]
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Adds `message` to the conversation and writes it.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError`] when the file cannot be created or written; the message is then
    /// not added.
    pub fn append_message(&mut self, message: Message) -> Result<(), SessionError> {
        let start = self.write(&Entry::Message {
            message: message.clone(),
        })?;
        if matches!(message, Message::User { .. }) {
            self.note_user_message(start);
        }
        self.messages.push(message);
        Ok(())
    }

    /// What `plugin` stored with [`append_plugin_entry`](Self::append_plugin_entry), oldest
    /// first. A plugin sees only its own entries.
    #[must_use]
    pub fn plugin_entries(&self, plugin: &str) -> Vec<PluginEntry> {
        self.plugin_entries
            .iter()
            .filter(|stored| stored.plugin == plugin)
            .map(|stored| stored.entry.clone())
            .collect()
    }

    /// Writes an entry of `kind` for `plugin`. It is never part of the conversation, and an
    /// amend that cuts the session back before it discards it.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError`] when the file cannot be created or written; the entry is then
    /// not added.
    pub fn append_plugin_entry(
        &mut self,
        plugin: &str,
        kind: &str,
        data: serde_json::Value,
    ) -> Result<(), SessionError> {
        let entry = PluginEntry {
            kind: kind.to_owned(),
            data,
        };
        let start = self.write(&Entry::Plugin {
            plugin: plugin.to_owned(),
            kind: entry.kind.clone(),
            data: entry.data.clone(),
        })?;
        self.plugin_entries.push(StoredEntry {
            start,
            plugin: plugin.to_owned(),
            entry,
        });
        Ok(())
    }

    /// Goes back to just before the `n`th user message (counting from 0): it and everything
    /// after it is discarded, from the file too. The session is then as it was when that message
    /// was about to be written, so the edited message is appended like any other. This cannot be
    /// undone. Answers what was discarded.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError::NoSuchMessage`] when there is no such message,
    /// [`SessionError::Io`] when the file cannot be cut, or [`SessionError::RestartRequired`]
    /// after a failed write rollback; the session is then unchanged.
    pub fn amend(&mut self, n: usize) -> Result<Discarded, SessionError> {
        self.ensure_writable()?;
        // The amend hooks put files back from what plugins kept beside the session.
        self.take_sibling_data();
        let no_such_message = || SessionError::NoSuchMessage {
            index: n,
            count: self.user_messages.len(),
        };
        let cut_at = self.user_messages.get(n).ok_or_else(no_such_message)?;
        let first_discarded = self
            .messages
            .iter()
            .enumerate()
            .filter(|(_, message)| matches!(message, Message::User { .. }))
            .nth(n)
            .map(|(position, _)| position)
            .ok_or_else(no_such_message)?;
        let cut_start = cut_at.start;
        if let (Some(file), Some(location)) = (&self.file, &self.location) {
            file.set_len(cut_start as u64)
                .map_err(SessionError::io(&location.path))?;
        }
        self.copy.truncate(cut_start);
        self.len = cut_start;
        self.model = cut_at.model.clone();
        self.user_messages.truncate(n);
        let (kept, cut): (Vec<_>, Vec<_>) = std::mem::take(&mut self.plugin_entries)
            .into_iter()
            .partition(|stored| stored.start < cut_start);
        self.plugin_entries = kept;
        Ok(Discarded {
            messages: self.messages.split_off(first_discarded),
            entries: cut
                .into_iter()
                .map(|stored| (stored.plugin, stored.entry))
                .collect(),
        })
    }

    fn note_user_message(&mut self, start: usize) {
        self.user_messages.push(UserMessage {
            start,
            model: self.model.clone(),
        });
    }

    /// Notes that `selection` is now in use, writing a `model_change` when it differs from the
    /// last.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError`] when the file cannot be created or written.
    pub fn record_model(&mut self, selection: &Selection) -> Result<(), SessionError> {
        if self.model.as_ref() == Some(selection) {
            return Ok(());
        }
        self.write(&Entry::ModelChange {
            provider: selection.model.provider.clone(),
            model: selection.model.model.clone(),
            level: selection.level,
        })?;
        self.model = Some(selection.clone());
        Ok(())
    }

    /// Appends `entry` to the file, creating it first if this is the first write, and returns
    /// where the entry starts. An ephemeral session writes nothing.
    fn write(&mut self, entry: &Entry) -> Result<usize, SessionError> {
        self.ensure_writable()?;
        let line = format::encode(entry)?;
        self.ensure_file()?;
        if let (Some(location), Some(file)) = (&self.location, &mut self.file)
            && let Err(error) = write_bytes(
                file,
                &line,
                #[cfg(test)]
                &mut self.fault,
            )
        {
            if rollback(
                file,
                self.len,
                #[cfg(test)]
                &mut self.fault,
            )
            .is_err()
            {
                self.write_poisoned = true;
            }
            return Err(SessionError::io(&location.path)(error));
        }
        let start = self.len;
        self.len += line.len();
        Ok(start)
    }

    /// Creates the file of a stored session that has none yet; a fork takes what plugins keep
    /// beside the session it copies first.
    fn ensure_file(&mut self) -> Result<(), SessionError> {
        if self.file.is_some() {
            return Ok(());
        }
        self.take_sibling_data();
        let Some(location) = &self.location else {
            return Ok(());
        };
        let (file, len) = create_file(
            location,
            &self.copy,
            #[cfg(test)]
            &mut self.fault,
        )?;
        self.file = Some(file);
        self.copy = Vec::new();
        self.len = len;
        Ok(())
    }

    /// Gives a fork what plugins keep beside the session it copies, once.
    fn take_sibling_data(&mut self) {
        if let (Some(original), Some(location)) = (self.fork_of.take(), &self.location) {
            sibling::share(&original, &location.path);
        }
    }

    fn ensure_writable(&self) -> Result<(), SessionError> {
        if let Some(location) = &self.location
            && self.write_poisoned
        {
            return Err(SessionError::RestartRequired {
                path: location.path.clone(),
            });
        }
        Ok(())
    }
}

/// Takes the exclusive lock on `file`, failing instead of waiting when another process has it.
fn lock(file: &File, path: &Path) -> Result<(), SessionError> {
    match file.try_lock() {
        Ok(()) => Ok(()),
        Err(TryLockError::WouldBlock) => Err(SessionError::Locked {
            path: path.to_owned(),
        }),
        Err(TryLockError::Error(source)) => Err(SessionError::io(path)(source)),
    }
}

/// Creates the session file, locks it, and writes what it starts with: `copy` when a fork has
/// one, else the header. Returns the file and the number of bytes written.
fn create_file(
    location: &Location,
    copy: &[u8],
    #[cfg(test)] fault: &mut Option<WriteFault>,
) -> Result<(File, usize), SessionError> {
    let path = &location.path;
    if let Some(parent) = path.parent() {
        private::create_dir_all(parent).map_err(SessionError::io(parent))?;
    }
    let start = if copy.is_empty() {
        format::encode(&location.header)?
    } else {
        copy.to_vec()
    };
    let mut file = OpenOptions::new()
        .create_new(true)
        .append(true)
        .mode(private::FILE_MODE)
        .open(path)
        .map_err(SessionError::io(path))?;
    lock(&file, path)?;
    if let Err(error) = write_bytes(
        &mut file,
        &start,
        #[cfg(test)]
        fault,
    ) {
        std::fs::remove_file(path).map_err(SessionError::io(path))?;
        return Err(SessionError::io(path)(error));
    }
    Ok((file, start.len()))
}

fn write_bytes(
    file: &mut File,
    bytes: &[u8],
    #[cfg(test)] fault: &mut Option<WriteFault>,
) -> std::io::Result<()> {
    #[cfg(test)]
    if let Some(failure) = fault.take() {
        file.write_all(&bytes[..failure.after_bytes.min(bytes.len())])?;
        if failure.fail_rollback {
            *fault = Some(failure);
        }
        return Err(std::io::Error::other("injected write failure"));
    }
    file.write_all(bytes)
}

fn rollback(
    file: &File,
    len: usize,
    #[cfg(test)] fault: &mut Option<WriteFault>,
) -> std::io::Result<()> {
    #[cfg(test)]
    if fault.take().is_some_and(|failure| failure.fail_rollback) {
        return Err(std::io::Error::other("injected rollback failure"));
    }
    file.set_len(len as u64)
}

/// Makes the end of the file safe to append to; returns a warning when something was dropped.
fn repair_tail(mut file: &File, loaded: &Loaded) -> std::io::Result<Option<String>> {
    match loaded.tail {
        Tail::Intact => Ok(None),
        Tail::MissingNewline => file.write_all(b"\n").map(|()| None),
        Tail::Torn { line } => {
            file.set_len(loaded.intact_len as u64)?;
            Ok(Some(format!(
                "line {line} was cut short by an interrupted write and was dropped"
            )))
        }
    }
}

#[cfg(test)]
mod write_failure_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn failed_header_is_removed_and_can_be_retried() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("sessions"));
        let mut session = store.create(dir.path());
        let id = session.id().unwrap().to_owned();
        let path = session.location.as_ref().unwrap().path.clone();
        session.fault = Some(WriteFault {
            after_bytes: 10,
            fail_rollback: false,
        });
        assert!(
            session
                .append_plugin_entry("p", "failed", json!(1))
                .is_err()
        );
        assert!(!path.exists(), "partial header must be removed");
        session.append_plugin_entry("p", "after", json!(2)).unwrap();
        drop(session);
        assert_eq!(
            store.open(&id).unwrap().plugin_entries("p")[0].kind,
            "after"
        );
    }

    #[test]
    fn failed_rollback_prevents_further_writes_until_resume() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("sessions"));
        let mut session = store.create(dir.path());
        let id = session.id().unwrap().to_owned();
        session
            .append_plugin_entry("p", "before", json!(1))
            .unwrap();
        session.fault = Some(WriteFault {
            after_bytes: 10,
            fail_rollback: true,
        });
        assert!(
            session
                .append_plugin_entry("p", "failed", json!(2))
                .is_err()
        );
        let path = session.location.as_ref().unwrap().path.clone();
        let torn = std::fs::read(&path).unwrap();
        let error = session
            .append_plugin_entry("p", "after", json!(3))
            .unwrap_err();
        assert!(error.to_string().contains("restart and resume"));
        assert_eq!(std::fs::read(&path).unwrap(), torn);
        drop(session);
        let mut reopened = store.open(&id).unwrap();
        assert_eq!(reopened.warnings().len(), 1);
        assert!(reopened.warnings()[0].contains("cut short"));
        reopened
            .append_plugin_entry("p", "after", json!(3))
            .unwrap();
        let kinds: Vec<_> = reopened
            .plugin_entries("p")
            .into_iter()
            .map(|entry| entry.kind)
            .collect();
        assert_eq!(kinds, ["before", "after"]);
    }

    #[test]
    fn partial_append_does_not_corrupt_later_entries() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("sessions"));
        let mut session = store.create(dir.path());
        let id = session.id().unwrap().to_owned();
        session
            .append_plugin_entry("p", "before", json!(1))
            .unwrap();
        session.fault = Some(WriteFault {
            after_bytes: 10,
            fail_rollback: false,
        });
        assert!(
            session
                .append_plugin_entry("p", "failed", json!(2))
                .is_err()
        );
        session.append_plugin_entry("p", "after", json!(3)).unwrap();
        drop(session);
        let reopened = store.open(&id).expect("session must remain readable");
        let kinds: Vec<_> = reopened
            .plugin_entries("p")
            .into_iter()
            .map(|entry| entry.kind)
            .collect();
        assert_eq!(kinds, ["before", "after"]);
    }
}
