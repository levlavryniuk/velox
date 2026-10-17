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

use crate::config::ModelRef;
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
    model: Option<ModelRef>,
    backing: Backing,
    warnings: Vec<String>,
}

enum Backing {
    /// Nothing is written, ever.
    Ephemeral,
    /// A new session whose file is created when the first entry is written.
    Unwritten(Header, PathBuf),
    Open(OpenFile),
}

struct OpenFile {
    file: File,
    path: PathBuf,
    id: String,
}

impl Session {
    /// A session that is never written to disk.
    #[must_use]
    pub fn ephemeral() -> Self {
        Self::with(Backing::Ephemeral)
    }

    fn unwritten(header: Header, path: PathBuf) -> Self {
        Self::with(Backing::Unwritten(header, path))
    }

    fn with(backing: Backing) -> Self {
        Self {
            messages: Vec::new(),
            model: None,
            backing,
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
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(SessionError::Locked {
                    path: path.to_owned(),
                });
            }
            Err(TryLockError::Error(source)) => {
                return Err(SessionError::Io {
                    path: path.to_owned(),
                    source,
                });
            }
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(SessionError::io(path))?;
        let loaded = format::parse(path, &bytes)?;
        let warning = repair_tail(&file, &loaded).map_err(SessionError::io(path))?;
        let id = loaded.header.id.clone();
        let mut session = Self::from_entries(loaded.entries);
        session
            .warnings
            .extend(warning.map(|text| format!("{}: {text}", path.display())));
        session.backing = Backing::Open(OpenFile {
            file,
            path: path.to_owned(),
            id,
        });
        Ok(session)
    }

    fn from_entries(entries: Vec<Entry>) -> Self {
        let mut messages = Vec::new();
        let mut model = None;
        for entry in entries {
            match entry {
                Entry::Message { message } => messages.push(message),
                Entry::ModelChange {
                    provider,
                    model: id,
                } => {
                    model = Some(ModelRef {
                        provider,
                        model: id,
                    });
                }
            }
        }
        let mut session = Self::with(Backing::Ephemeral);
        session.messages = repair::answer_orphaned_calls(messages);
        session.model = model;
        session
    }

    /// The session's id, or `None` for an ephemeral session.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        match &self.backing {
            Backing::Ephemeral => None,
            Backing::Unwritten(header, _) => Some(&header.id),
            Backing::Open(open) => Some(&open.id),
        }
    }

    /// The conversation so far.
    #[must_use]
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// The model the session last used, which resuming restores.
    #[must_use]
    pub fn model(&self) -> Option<&ModelRef> {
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

    /// Notes that `model` is now in use, writing a `model_change` when it differs from the last.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError`] when the file cannot be created or written.
    pub fn record_model(&mut self, model: &ModelRef) -> Result<(), SessionError> {
        if self.model.as_ref() == Some(model) {
            return Ok(());
        }
        self.write(&Entry::ModelChange {
            provider: model.provider.clone(),
            model: model.model.clone(),
        })?;
        self.model = Some(model.clone());
        Ok(())
    }

    fn write(&mut self, entry: &Entry) -> Result<(), SessionError> {
        let line = format::encode(entry)?;
        match self.open_file()? {
            Some(open) => open
                .file
                .write_all(&line)
                .map_err(SessionError::io(&open.path)),
            None => Ok(()),
        }
    }

    /// The file to write to, created and locked first if this is the first write.
    fn open_file(&mut self) -> Result<Option<&mut OpenFile>, SessionError> {
        if let Backing::Unwritten(header, path) = &self.backing {
            let opened = create_file(header, path)?;
            self.backing = Backing::Open(opened);
        }
        Ok(match &mut self.backing {
            Backing::Open(open) => Some(open),
            Backing::Ephemeral | Backing::Unwritten(..) => None,
        })
    }
}

/// Creates the session file, locks it, and writes the header.
fn create_file(header: &Header, path: &Path) -> Result<OpenFile, SessionError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(SessionError::io(parent))?;
    }
    let mut file = OpenOptions::new()
        .create_new(true)
        .append(true)
        .open(path)
        .map_err(SessionError::io(path))?;
    file.lock().map_err(SessionError::io(path))?;
    file.write_all(&format::encode(header)?)
        .map_err(SessionError::io(path))?;
    Ok(OpenFile {
        file,
        path: path.to_owned(),
        id: header.id.clone(),
    })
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
