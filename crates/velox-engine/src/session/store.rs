//! Where session files live, and finding them again.
//!
//! Files sit at `<root>/<working directory>/<start time>_<id>.jsonl`. Listing scans the files;
//! there is no index.

use std::fs::{self, TryLockError};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use jiff::Timestamp;
use velox_protocol::{Message, PluginEntry};

use super::format::{self, Entry, Header, Line};
use super::{Session, SessionError};
use crate::config::{ModelRef, Selection};

/// How many characters of the first user message a [`SessionInfo`] previews.
const PREVIEW_CHARS: usize = 200;

/// A directory of session files.
#[derive(Debug, Clone)]
pub struct SessionStore {
    root: PathBuf,
}

/// What a session picker shows about one session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    /// The session's id, which [`SessionStore::open`] takes.
    pub id: String,
    /// When the session was created.
    pub started: Timestamp,
    /// When the file was last written.
    pub modified: SystemTime,
    /// How many messages the session holds.
    pub message_count: usize,
    /// The first line of the first user message, cut to a screen-friendly length.
    pub preview: String,
    /// Whether a velox process has the session open, so resuming it continues in a copy.
    pub locked: bool,
}

/// What one session holds, for looking back over it; continuing it takes [`SessionStore::open`].
#[derive(Debug, Clone, PartialEq)]
pub struct SessionHistory {
    /// The session's id.
    pub id: String,
    /// When the session was created.
    pub started: Timestamp,
    /// Everything recorded in it, oldest first.
    pub entries: Vec<HistoryEntry>,
}

/// One entry of a session's history.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    /// When it was written; `None` for an entry written by a velox that did not date them.
    pub written: Option<Timestamp>,
    /// What it holds.
    pub recorded: Recorded,
}

/// What a session records as it goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Recorded {
    /// A message of the conversation.
    Message(Message),
    /// The selection that the requests after it were made with.
    Selection(Selection),
    /// Something a plugin stored with `append_entry`.
    Plugin {
        /// The id of the plugin.
        plugin: String,
        /// What it stored.
        entry: PluginEntry,
    },
}

impl From<Entry> for Recorded {
    fn from(entry: Entry) -> Self {
        match entry {
            Entry::Message { message } => Self::Message(message),
            Entry::ModelChange {
                provider,
                model,
                level,
            } => Self::Selection(Selection {
                model: ModelRef { provider, model },
                level,
            }),
            Entry::Plugin { plugin, kind, data } => Self::Plugin {
                plugin,
                entry: PluginEntry { kind, data },
            },
        }
    }
}

/// A session file of one working directory, known by the first line alone.
struct Candidate {
    path: PathBuf,
    modified: SystemTime,
    cwd: PathBuf,
}

impl SessionStore {
    /// A store rooted at `root`; nothing is created until a session is written.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// A new session for `cwd`. Its file is created on its first write or when persisted.
    #[must_use]
    pub fn create(&self, cwd: &Path) -> Session {
        let id = new_id();
        let started = Timestamp::now();
        let path = self.cwd_dir(cwd).join(file_name(started, &id));
        Session::unwritten(Header::new(id, started, cwd.to_owned()), path)
    }

    /// The sessions started in `cwd`, most recently written first. Files that are not readable
    /// sessions are left out.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError::Io`] when the sessions directory cannot be read.
    pub fn list_sessions(&self, cwd: &Path) -> Result<Vec<SessionInfo>, SessionError> {
        Ok(self.candidates(cwd)?.iter().filter_map(describe).collect())
    }

    /// The history of each session started in `cwd`, in the order the sessions started (to the
    /// second), each file read when the iterator reaches it. Reading takes no lock, so a session
    /// that a velox process has open is included. Files that are not readable sessions are left
    /// out.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError::Io`] when the sessions directory cannot be read.
    pub fn histories(
        &self,
        cwd: &Path,
    ) -> Result<impl Iterator<Item = SessionHistory> + use<>, SessionError> {
        let mut files = self.candidates(cwd)?;
        // A file's name starts with when its session started.
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files.into_iter().filter_map(|file| {
            let loaded = load(&file.path)?;
            let entries = loaded.entries.into_iter().map(|located| HistoryEntry {
                written: located.written,
                recorded: located.entry.into(),
            });
            Some(SessionHistory {
                id: loaded.header.id,
                started: loaded.header.timestamp,
                entries: entries.collect(),
            })
        }))
    }

    /// Opens the session with `id`, whichever working directory it belongs to. A session another
    /// process has open is continued in a copy: a new session that starts from what the other
    /// has so far, with a warning that says so. The two never write to the same file.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError::NotFound`] when there is none, and the other [`SessionError`]s
    /// when the file is unusable.
    pub fn open(&self, id: &str) -> Result<Session, SessionError> {
        let suffix = format!("_{id}.jsonl");
        let is_session_with_id = |path: &PathBuf| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().ends_with(&suffix))
        };
        let mut all_files = Vec::new();
        for dir in children(&self.root)? {
            if dir.is_dir() {
                all_files.extend(children(&dir)?);
            }
        }
        let path = all_files
            .into_iter()
            .find(is_session_with_id)
            .ok_or_else(|| SessionError::NotFound { id: id.to_owned() })?;
        resume(&path)
    }

    /// Opens the session in `cwd` that was written most recently, or `None` when there is none.
    ///
    /// # Errors
    ///
    /// As [`open`](Self::open).
    pub fn open_latest(&self, cwd: &Path) -> Result<Option<Session>, SessionError> {
        self.candidates(cwd)?
            .first()
            .map(|latest| resume(&latest.path))
            .transpose()
    }

    fn cwd_dir(&self, cwd: &Path) -> PathBuf {
        let slug: String = cwd
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect();
        self.root.join(slug)
    }

    /// The files of `cwd` whose first line says they are sessions for it, most recently written
    /// first. This includes files this velox cannot read, so that opening one can say why.
    ///
    /// Directory names only group sessions; the first line says which working directory one is for.
    fn candidates(&self, cwd: &Path) -> Result<Vec<Candidate>, SessionError> {
        let mut found: Vec<Candidate> = children(&self.cwd_dir(cwd))?
            .into_iter()
            .filter_map(read_candidate)
            .filter(|candidate| candidate.cwd == cwd)
            .collect();
        found.sort_by(|a, b| (b.modified, &b.path).cmp(&(a.modified, &a.path)));
        Ok(found)
    }
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

impl Session {
    /// The session stored at `path`, wherever that is: the one the file holds when there is one
    /// (continued in a copy beside it when another process has it open, as
    /// [`SessionStore::open`] does), else a new session for `cwd` whose file is created on its
    /// first write. A file outside a [`SessionStore`] is never listed by it.
    ///
    /// # Errors
    ///
    /// As [`SessionStore::open`], when the file is there but unusable.
    pub fn at(path: &Path, cwd: &Path) -> Result<Self, SessionError> {
        if path.exists() {
            return resume(path);
        }
        let header = Header::new(new_id(), Timestamp::now(), cwd.to_owned());
        Ok(Self::unwritten(header, path.to_owned()))
    }
}

fn file_name(started: Timestamp, id: &str) -> String {
    format!("{}_{id}.jsonl", started.strftime("%Y-%m-%dT%H-%M-%SZ"))
}

/// Opens the session file at `path`, or continues in a copy of it when another process has it
/// open.
fn resume(path: &Path) -> Result<Session, SessionError> {
    match Session::open(path) {
        Err(SessionError::Locked { .. }) => fork(path),
        opened => opened,
    }
}

/// A new session, next to `source`, that starts from a copy of what `source` holds now. Reading
/// needs no lock, so this works while another process has `source` open. The copy's file is
/// created when something is first written to it, so merely opening a session leaves no file
/// behind; it takes what plugins keep beside `source` then, or before it amends.
fn fork(source: &Path) -> Result<Session, SessionError> {
    let bytes = fs::read(source).map_err(SessionError::io(source))?;
    let original = format::parse(source, &bytes)?;
    let started = Timestamp::now();
    let id = new_id();
    let path = source.with_file_name(file_name(started, &id));

    let header = Header::new(id.clone(), started, original.header.cwd.clone());
    let mut copy = format::encode(&header)?;
    for located in &original.entries {
        copy.extend(format::encode(&Line {
            entry: &located.entry,
            timestamp: located.written,
        })?);
    }
    let mut forked = Session::forked(&path, copy, source)?;
    forked.warnings.push(format!(
        "session {} is open in another velox process, so this continues in a copy of it: session {id}",
        original.header.id
    ));
    Ok(forked)
}

/// What is directly inside `dir`; nothing when it does not exist.
fn children(dir: &Path) -> Result<Vec<PathBuf>, SessionError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(SessionError::io(dir)(error)),
    };
    Ok(entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect())
}

/// Reads the first line of `path`; `None` when it is not a session file at all.
fn read_candidate(path: PathBuf) -> Option<Candidate> {
    if path.extension()? != "jsonl" {
        return None;
    }
    let mut first_line = Vec::new();
    BufReader::new(fs::File::open(&path).ok()?)
        .read_until(b'\n', &mut first_line)
        .ok()?;
    let cwd = format::peek_cwd(&first_line)?;
    let modified = fs::metadata(&path).and_then(|meta| meta.modified()).ok()?;
    Some(Candidate {
        path,
        modified,
        cwd,
    })
}

/// Reads and parses a whole file; `None` when it is not a readable session.
fn load(path: &Path) -> Option<format::Loaded> {
    let bytes = fs::read(path).ok()?;
    format::parse(path, &bytes).ok()
}

/// The messages of a parsed file, oldest first.
fn messages(loaded: &format::Loaded) -> impl Iterator<Item = &Message> {
    loaded
        .entries
        .iter()
        .filter_map(|located| located.entry.message())
}

/// Reads a whole file for the picker; `None` when it does not parse.
fn describe(candidate: &Candidate) -> Option<SessionInfo> {
    let loaded = load(&candidate.path)?;
    Some(SessionInfo {
        id: loaded.header.id.clone(),
        started: loaded.header.timestamp,
        modified: candidate.modified,
        message_count: messages(&loaded).count(),
        preview: preview(messages(&loaded)),
        locked: is_locked(&candidate.path),
    })
}

/// Whether another open file description holds the session's exclusive lock. A shared lock is
/// the lightest way to ask: it fails only while an exclusive one is held.
fn is_locked(path: &Path) -> bool {
    fs::File::open(path)
        .is_ok_and(|file| matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

fn preview<'a>(mut messages: impl Iterator<Item = &'a Message>) -> String {
    messages
        .find_map(|message| {
            let text = message.user_text()?;
            let line = text.lines().find(|line| !line.trim().is_empty())?;
            Some(line.trim().chars().take(PREVIEW_CHARS).collect())
        })
        .unwrap_or_default()
}
