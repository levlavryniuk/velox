//! The session file format: a header line, then one entry per line.
//!
//! Reading is tolerant in exactly one way: a last line that is not valid JSON is a write that was
//! cut short, so it is dropped. Anything else that does not parse is corruption.
//!
//! Every entry says when it was written, in `timestamp` beside its own fields. An entry written
//! by a velox that did not date them has none, and is read as undated.
//!
//! A file of an older version is upgraded as it is read, and goes on in the current version: what
//! is appended to it is written in the current shape, and its header keeps the version it was
//! created with, which is how a later read knows to upgrade its older entries again.

use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use velox_protocol::{Message, ThinkingLevel};

use super::SessionError;

/// The format version this build writes, and the newest it reads.
///
/// - 1: a user message is `{"role":"user","text":...}`.
/// - 2: a user message holds content blocks, text and images, like a tool result.
pub(super) const VERSION: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize)]
enum HeaderKind {
    #[serde(rename = "session")]
    Session,
}

/// The first line of a session file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Header {
    #[serde(rename = "type")]
    kind: HeaderKind,
    version: u32,
    pub(super) id: String,
    pub(super) timestamp: Timestamp,
    pub(super) cwd: PathBuf,
}

impl Header {
    pub(super) fn new(id: String, timestamp: Timestamp, cwd: PathBuf) -> Self {
        Self {
            kind: HeaderKind::Session,
            version: VERSION,
            id,
            timestamp,
            cwd,
        }
    }
}

/// Every line after the header.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Entry {
    /// A user, assistant or tool-result message.
    Message { message: Message },
    /// The active model or its thinking level changed.
    ModelChange {
        provider: String,
        model: String,
        #[serde(default)]
        level: ThinkingLevel,
    },
    /// Something a plugin stored with `append_entry`; the Core only stamps the plugin's name.
    Plugin {
        plugin: String,
        kind: String,
        data: serde_json::Value,
    },
}

impl Entry {
    /// The message this entry holds, if it is a message.
    pub(super) fn message(&self) -> Option<&Message> {
        match self {
            Self::Message { message } => Some(message),
            Self::ModelChange { .. } | Self::Plugin { .. } => None,
        }
    }
}

/// An entry as a line of the file: its own fields, and when it was written.
#[derive(Serialize, Deserialize)]
pub(super) struct Line<E> {
    #[serde(flatten)]
    pub(super) entry: E,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) timestamp: Option<Timestamp>,
}

/// One line of a file, ready to be written.
pub(super) fn encode(record: &impl Serialize) -> Result<Vec<u8>, serde_json::Error> {
    let mut line = serde_json::to_vec(record)?;
    line.push(b'\n');
    Ok(line)
}

/// How the end of a file has to be fixed before more entries can be appended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Tail {
    /// The file ends after a complete line.
    Intact,
    /// The last line is complete but lacks its newline.
    MissingNewline,
    /// The last line was cut short and is not part of the session.
    Torn { line: usize },
}

/// An entry, where its line starts in the file and when it was written.
pub(super) struct Located {
    /// Bytes before the line.
    pub(super) start: usize,
    /// `None` in a file from before entries were dated.
    pub(super) written: Option<Timestamp>,
    pub(super) entry: Entry,
}

/// A parsed session file.
pub(super) struct Loaded {
    pub(super) header: Header,
    pub(super) entries: Vec<Located>,
    pub(super) tail: Tail,
    /// Bytes up to the end of the last line that is part of the session, newline included.
    pub(super) intact_len: usize,
}

impl Loaded {
    /// How long the file is once [`Tail`] is repaired, which is where the next entry starts.
    pub(super) fn appendable_len(&self) -> usize {
        match self.tail {
            Tail::MissingNewline => self.intact_len + 1,
            Tail::Intact | Tail::Torn { .. } => self.intact_len,
        }
    }
}

/// One line of the file, located.
struct RawLine<'a> {
    number: usize,
    text: &'a [u8],
    /// Offset of the line's first byte.
    start: usize,
    /// Offset just past the line, newline included.
    end: usize,
    is_last: bool,
    terminated: bool,
}

fn lines(bytes: &[u8]) -> impl Iterator<Item = RawLine<'_>> {
    let mut offset = 0;
    bytes
        .split_inclusive(|byte| *byte == b'\n')
        .enumerate()
        .map(move |(index, raw)| {
            let start = offset;
            offset += raw.len();
            let terminated = raw.ends_with(b"\n");
            let text = raw.strip_suffix(b"\n").unwrap_or(raw);
            RawLine {
                number: index + 1,
                text,
                start,
                end: offset,
                is_last: offset == bytes.len(),
                terminated,
            }
        })
}

fn corrupt(path: &Path, line: usize, message: &impl ToString) -> SessionError {
    SessionError::Corrupt {
        path: path.to_owned(),
        line,
        message: message.to_string(),
    }
}

/// Reads the header, refusing files written by a newer velox before looking at anything else in
/// them, because their shape is unknown.
fn parse_header(path: &Path, text: &[u8]) -> Result<Header, SessionError> {
    let not_a_session = || SessionError::NotASession {
        path: path.to_owned(),
    };
    let value: serde_json::Value = serde_json::from_slice(text).map_err(|_| not_a_session())?;
    if value.get("type").and_then(serde_json::Value::as_str) != Some("session") {
        return Err(not_a_session());
    }
    let version = value.get("version").and_then(serde_json::Value::as_u64);
    match version {
        Some(found) if found > u64::from(VERSION) => Err(SessionError::TooNew {
            path: path.to_owned(),
            found,
            supported: VERSION,
        }),
        Some(1..) => serde_json::from_value(value).map_err(|error| corrupt(path, 1, &error)),
        Some(0) | None => Err(corrupt(path, 1, &"missing or invalid `version`")),
    }
}

/// The working directory a session file's first line names, read leniently: unlike
/// [`parse`], this also works on files from a newer velox, so they can still be found.
pub(super) fn peek_cwd(first_line: &[u8]) -> Option<PathBuf> {
    let value: serde_json::Value = serde_json::from_slice(first_line).ok()?;
    if value.get("type")?.as_str()? != "session" {
        return None;
    }
    value.get("cwd")?.as_str().map(PathBuf::from)
}

/// Parses a whole session file.
pub(super) fn parse(path: &Path, bytes: &[u8]) -> Result<Loaded, SessionError> {
    let mut raw_lines = lines(bytes);
    let first = raw_lines.next().ok_or_else(|| SessionError::NotASession {
        path: path.to_owned(),
    })?;
    let mut loaded = Loaded {
        header: parse_header(path, first.text)?,
        entries: Vec::new(),
        tail: tail_of(&first),
        intact_len: first.end,
    };
    let from_v1 = loaded.header.version == 1;
    for line in raw_lines {
        match serde_json::from_slice::<serde_json::Value>(line.text) {
            // A cut-short write never reaches its newline, so a terminated line is not torn.
            Err(_) if line.is_last && !line.terminated => {
                loaded.tail = Tail::Torn { line: line.number };
                break;
            }
            Err(error) => return Err(corrupt(path, line.number, &error)),
            Ok(mut value) => {
                if from_v1 {
                    upgrade_from_v1(&mut value);
                }
                let Line { entry, timestamp } = serde_json::from_value(value)
                    .map_err(|error| corrupt(path, line.number, &error))?;
                loaded.entries.push(Located {
                    start: line.start,
                    written: timestamp,
                    entry,
                });
            }
        }
        loaded.tail = tail_of(&line);
        loaded.intact_len = line.end;
    }
    Ok(loaded)
}

/// Gives an entry of a version 1 file its version 2 shape: a user message's `text` becomes its
/// one text block. An entry in the version 2 shape already, as one appended since the upgrade, is
/// left as it is.
fn upgrade_from_v1(entry: &mut serde_json::Value) {
    let Some(message) = entry
        .get_mut("message")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    if message.get("role").and_then(serde_json::Value::as_str) != Some("user") {
        return;
    }
    if let Some(text) = message.remove("text") {
        message.insert(
            "content".to_owned(),
            serde_json::json!([{ "type": "text", "text": text }]),
        );
    }
}

fn tail_of(line: &RawLine<'_>) -> Tail {
    if line.terminated {
        Tail::Intact
    } else {
        Tail::MissingNewline
    }
}
