//! Sessions: the conversation, persisted as one JSONL file and resumable.
//!
//! The file is created on the first write, appended to as messages complete, and locked for as
//! long as the [`Session`] is open, so a second process cannot interleave its own entries.

mod format;
mod repair;
mod store;

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use velox_protocol::Message;

use crate::config::{ModelRef, Selection};
use format::{Entry, Header, Loaded, Tail};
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
    warnings: Vec<String>,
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

        let location = Location {
            header: loaded.header,
            path: path.to_owned(),
        };
        let mut session = Self::new(Some(location), Some(file));
        session.restore(loaded.entries);
        session
            .warnings
            .extend(warning.map(|text| format!("{}: {text}", path.display())));
        Ok(session)
    }

    /// Replays the entries read from a file.
    fn restore(&mut self, entries: Vec<Entry>) {
        let mut messages = Vec::new();
        for entry in entries {
            match entry {
                Entry::Message { message } => messages.push(message),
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
        self.write(&Entry::Message {
            message: message.clone(),
        })?;
        self.messages.push(message);
        Ok(())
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

    /// Appends `entry` to the file, creating it first if this is the first write. An ephemeral
    /// session writes nothing.
    fn write(&mut self, entry: &Entry) -> Result<(), SessionError> {
        let line = format::encode(entry)?;
        let Some(location) = &self.location else {
            return Ok(());
        };
        if self.file.is_none() {
            self.file = Some(create_file(location)?);
        }
        match &mut self.file {
            Some(file) => file
                .write_all(&line)
                .map_err(SessionError::io(&location.path)),
            None => Ok(()),
        }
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

/// Creates the session file, locks it, and writes the header.
fn create_file(location: &Location) -> Result<File, SessionError> {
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
    file.write_all(&format::encode(&location.header)?)
        .map_err(SessionError::io(path))?;
    Ok(file)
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
