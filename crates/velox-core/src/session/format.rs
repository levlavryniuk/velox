//! The session file format: a header line, then one entry per line.
//!
//! Reading is tolerant in exactly one way: a last line that is not valid JSON is a write that was
//! cut short, so it is dropped. Anything else that does not parse is corruption.

use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use velox_protocol::Message;

use super::SessionError;

/// The format version this build writes and reads.
pub(super) const VERSION: u32 = 1;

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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Entry {
    /// A user, assistant or tool-result message.
    Message { message: Message },
    /// The active model changed.
    ModelChange { provider: String, model: String },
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

/// A parsed session file.
pub(super) struct Loaded {
    pub(super) header: Header,
    pub(super) entries: Vec<Entry>,
    pub(super) tail: Tail,
    /// Bytes up to the end of the last line that is part of the session, newline included.
    pub(super) intact_len: usize,
}

/// One line of the file, located.
struct RawLine<'a> {
    number: usize,
    text: &'a [u8],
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
            offset += raw.len();
            let terminated = raw.ends_with(b"\n");
            let text = raw.strip_suffix(b"\n").unwrap_or(raw);
            RawLine {
                number: index + 1,
                text,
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
pub(super) fn parse_header(path: &Path, text: &[u8]) -> Result<Header, SessionError> {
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

/// Parses a whole session file.
pub(super) fn parse(path: &Path, bytes: &[u8]) -> Result<Loaded, SessionError> {
    let mut lines = lines(bytes);
    let first = lines.next().ok_or_else(|| SessionError::NotASession {
        path: path.to_owned(),
    })?;
    let mut loaded = Loaded {
        header: parse_header(path, first.text)?,
        entries: Vec::new(),
        tail: tail_of(&first),
        intact_len: first.end,
    };
    for line in lines {
        match serde_json::from_slice::<serde_json::Value>(line.text) {
            Err(_) if line.is_last => {
                loaded.tail = Tail::Torn { line: line.number };
                break;
            }
            Err(error) => return Err(corrupt(path, line.number, &error)),
            Ok(value) => loaded.entries.push(
                serde_json::from_value(value)
                    .map_err(|error| corrupt(path, line.number, &error))?,
            ),
        }
        loaded.tail = tail_of(&line);
        loaded.intact_len = line.end;
    }
    Ok(loaded)
}

fn tail_of(line: &RawLine<'_>) -> Tail {
    if line.terminated {
        Tail::Intact
    } else {
        Tail::MissingNewline
    }
}
