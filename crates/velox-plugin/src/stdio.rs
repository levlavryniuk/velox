//! Reading and writing [`Frame`]s on a pipe: what the Core's subprocess adapter and the SDK's
//! plugin runner share.

use std::io;

use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, Lines};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use velox_protocol::{Frame, FrameError};

/// Why the next frame could not be read.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    /// The pipe failed.
    #[error("could not read: {0}")]
    Io(#[from] io::Error),
    /// A line was not a message. The sender is not speaking the protocol.
    #[error("{0}")]
    Invalid(#[from] FrameError),
}

/// Reads one [`Frame`] per line.
pub struct FrameReader<R> {
    lines: Lines<BufReader<R>>,
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
    /// A reader over `input`.
    #[must_use]
    pub fn new(input: R) -> Self {
        Self {
            lines: BufReader::new(input).lines(),
        }
    }

    /// The next frame, or `None` once the pipe is closed.
    ///
    /// # Errors
    ///
    /// Returns [`ReadError`] when the pipe fails or a line is not a message.
    pub async fn next(&mut self) -> Result<Option<Frame>, ReadError> {
        match self.lines.next_line().await? {
            Some(line) => Ok(Some(Frame::parse(&line)?)),
            None => Ok(None),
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
