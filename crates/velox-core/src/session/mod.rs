//! Sessions: the conversation, persisted as one JSONL file and resumable.
//!
//! The file is created on the first write, appended to as messages complete, and locked for as
//! long as the [`Session`] is open, so a second process cannot interleave its own entries. The
//! only thing that removes entries is [`Session::amend`], which cuts the file back.

mod format;
mod repair;
mod store;

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use velox_protocol::{Message, PluginEntry};

use crate::config::{ModelRef, Selection};
use format::{Entry, Header, Loaded, Located, Tail};
pub use store::{SessionInfo, SessionStore};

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
    /// How many bytes the entries take, header included: where the next one starts. An
    /// ephemeral session counts the bytes it would write.
    len: usize,
    /// The user messages, oldest first, so that an amend knows where to cut.
    user_messages: Vec<UserMessage>,
    /// What plugins stored, oldest first, whether or not the plugin is loaded.
    plugin_entries: Vec<StoredEntry>,
    warnings: Vec<String>,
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

    /// A session stored at `location`, whose file is created when the first entry is written.
    fn unwritten(header: Header, path: PathBuf) -> Self {
        Self::new(Some(Location { header, path }), None)
    }

    fn new(location: Option<Location>, file: Option<File>) -> Self {
        Self {
            messages: Vec::new(),
            model: None,
            location,
            file,
            len: 0,
            user_messages: Vec::new(),
            plugin_entries: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// Opens the session file at `path`, locking it. Repairs the end of a file whose last write
    /// was cut short, and answers tool calls that never got a result.
    fn open(path: &Path) -> Result<Self, SessionError> {
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .open(path)
            .map_err(SessionError::io(path))?;
        lock(&file, path)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(SessionError::io(path))?;
        let loaded = format::parse(path, &bytes)?;
        let warning = repair_tail(&file, &loaded).map_err(SessionError::io(path))?;
        let len = loaded.appendable_len();

        let location = Location {
            header: loaded.header,
            path: path.to_owned(),
        };
        let mut session = Self::new(Some(location), Some(file));
        session.len = len;
        session.restore(loaded.entries);
        session
            .warnings
            .extend(warning.map(|text| format!("{}: {text}", path.display())));
        Ok(session)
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
    /// undone.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError::NoSuchMessage`] when there is no such message, and
    /// [`SessionError::Io`] when the file cannot be cut; the session is then unchanged.
    pub fn amend(&mut self, n: usize) -> Result<(), SessionError> {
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
        self.len = cut_start;
        self.model = cut_at.model.clone();
        self.messages.truncate(first_discarded);
        self.user_messages.truncate(n);
        self.plugin_entries
            .retain(|stored| stored.start < cut_start);
        Ok(())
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
        let line = format::encode(entry)?;
        if let Some(location) = &self.location {
            if self.file.is_none() {
                let (file, header_len) = create_file(location)?;
                self.file = Some(file);
                self.len = header_len;
            }
            if let Some(file) = &mut self.file {
                file.write_all(&line)
                    .map_err(SessionError::io(&location.path))?;
            }
        }
        let start = self.len;
        self.len += line.len();
        Ok(start)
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

/// Creates the session file, locks it, and writes the header, which takes the returned number of
/// bytes.
fn create_file(location: &Location) -> Result<(File, usize), SessionError> {
    let path = &location.path;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(SessionError::io(parent))?;
    }
    let mut file = OpenOptions::new()
        .create_new(true)
        .append(true)
        .open(path)
        .map_err(SessionError::io(path))?;
    lock(&file, path)?;
    let header = format::encode(&location.header)?;
    file.write_all(&header).map_err(SessionError::io(path))?;
    Ok((file, header.len()))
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
