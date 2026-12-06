//! Reading and writing [`Frame`]s on a pipe: what the Core's subprocess adapter and the SDK's
//! plugin runner share.

use std::io;

use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use velox_protocol::{Frame, FrameError};

/// The longest line, in bytes, that a [`FrameReader`] accepts. A frame can carry a file or an
/// image, so the cap is generous; it is there to stop a peer that never ends a line.
pub const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

/// Why the next frame could not be read.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    /// The pipe failed.
    #[error("could not read: {0}")]
    Io(#[from] io::Error),
    /// A line grew past [`MAX_FRAME_BYTES`] without ending.
    #[error("a message is longer than {limit} bytes")]
    TooLong {
        /// The cap that was passed.
        limit: usize,
    },
    /// A line was not a message. The sender is not speaking the protocol.
    #[error("{0}")]
    Invalid(#[from] FrameError),
}

/// Reads one [`Frame`] per line.
pub struct FrameReader<R> {
    input: BufReader<R>,
    limit: usize,
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
    /// A reader over `input`, which refuses a line longer than [`MAX_FRAME_BYTES`].
    #[must_use]
    pub fn new(input: R) -> Self {
        Self::with_limit(input, MAX_FRAME_BYTES)
    }

    fn with_limit(input: R, limit: usize) -> Self {
        Self {
            input: BufReader::new(input),
            limit,
        }
    }

    /// The next frame, or `None` once the pipe is closed.
    ///
    /// # Errors
    ///
    /// Returns [`ReadError`] when the pipe fails, a line is too long, or a line is not a message.
    pub async fn next(&mut self) -> Result<Option<Frame>, ReadError> {
        let Some(line) = self.next_line().await? else {
            return Ok(None);
        };
        let line = String::from_utf8(line)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        Ok(Some(Frame::parse(&line)?))
    }

    /// The next line without its `\n` or `\r\n`, read into no more than `limit` bytes.
    async fn next_line(&mut self) -> Result<Option<Vec<u8>>, ReadError> {
        let mut line = Vec::new();
        loop {
            let available = self.input.fill_buf().await?;
            if available.is_empty() {
                return Ok((!line.is_empty()).then_some(line));
            }
            let newline = available.iter().position(|&byte| byte == b'\n');
            let taken = newline.unwrap_or(available.len());
            if line.len() + taken > self.limit {
                return Err(ReadError::TooLong { limit: self.limit });
            }
            line.extend_from_slice(available.get(..taken).unwrap_or_default());
            self.input.consume(taken + usize::from(newline.is_some()));
            if newline.is_some() {
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Ok(Some(line));
            }
        }
    }
}

/// Queues a notification for [`write_frames`]. One that cannot be encoded, or has nobody left to
/// hear it, is dropped: a notification never decides the outcome of a call.
pub fn notify(outgoing: &UnboundedSender<Frame>, method: &str, params: &impl Serialize) {
    if let Ok(frame) = Frame::notification(method, params) {
        outgoing.send(frame).ok();
    }
}

/// Writes every frame received on `frames` as one line, until all senders are gone.
///
/// # Errors
///
/// Returns the pipe's error; frames still queued are dropped, as nobody is listening.
pub async fn write_frames<W: AsyncWrite + Unpin>(
    mut output: W,
    mut frames: UnboundedReceiver<Frame>,
) -> io::Result<()> {
    while let Some(frame) = frames.recv().await {
        let mut line = frame.to_line();
        line.push('\n');
        output.write_all(line.as_bytes()).await?;
        output.flush().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{FrameReader, ReadError};

    const LIMIT: usize = 100;

    /// A notification frame whose line is exactly `len` bytes.
    fn line_of(len: usize) -> String {
        let bare = r#"{"jsonrpc":"2.0","method":"m","params":""}"#.len();
        let padding = "x".repeat(len - bare);
        format!(r#"{{"jsonrpc":"2.0","method":"m","params":"{padding}"}}"#)
    }

    async fn read_all(input: &str) -> Result<usize, ReadError> {
        let mut reader = FrameReader::with_limit(input.as_bytes(), LIMIT);
        let mut frames = 0;
        while reader.next().await?.is_some() {
            frames += 1;
        }
        Ok(frames)
    }

    #[tokio::test]
    async fn a_line_at_the_cap_is_accepted() {
        let input = format!("{}\n{}\n", line_of(LIMIT), line_of(LIMIT));
        assert_eq!(read_all(&input).await.unwrap(), 2);
    }

    #[tokio::test]
    async fn a_line_over_the_cap_is_refused() {
        let input = format!("{}\n", line_of(LIMIT + 1));
        let error = read_all(&input).await.unwrap_err();
        assert!(
            matches!(error, ReadError::TooLong { limit: LIMIT }),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_line_that_never_ends_is_refused_instead_of_buffered() {
        let error = read_all(&"x".repeat(10 * LIMIT)).await.unwrap_err();
        assert!(matches!(error, ReadError::TooLong { .. }), "{error}");
    }

    #[tokio::test]
    async fn the_last_line_needs_no_newline_and_crlf_is_accepted() {
        let input = format!("{}\r\n{}", line_of(50), line_of(60));
        assert_eq!(read_all(&input).await.unwrap(), 2);
    }
}
