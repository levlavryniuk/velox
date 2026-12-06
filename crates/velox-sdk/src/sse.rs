//! An incremental Server-Sent Events parser for provider streams.
//!
//! Only the `data` field is kept; `event`, `id`, `retry` and comments are ignored. Provider
//! payloads name their own type, so the `event` line adds nothing.

use std::fmt;

use velox_protocol::{ProviderError, ProviderErrorKind};

/// The longest line, and the longest event payload, in bytes, that an [`SseParser`] accepts.
pub const MAX_SSE_BYTES: usize = 16 * 1024 * 1024;

/// A line or an event outgrew [`MAX_SSE_BYTES`]. The parser's state is no longer meaningful, so
/// the stream should be abandoned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SseTooLong {
    limit: usize,
}

impl fmt::Display for SseTooLong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the stream sent a line or an event longer than {} bytes",
            self.limit
        )
    }
}

impl std::error::Error for SseTooLong {}

impl From<SseTooLong> for ProviderError {
    fn from(error: SseTooLong) -> Self {
        Self::new(ProviderErrorKind::Other, error.to_string())
    }
}

/// Feeds bytes in arbitrary chunks and yields the `data` payload of each completed event.
#[derive(Debug)]
pub struct SseParser {
    /// Bytes received and not yet part of a handled line: a partial line, then no newline.
    buffer: Vec<u8>,
    /// Where in `buffer` the search for a newline resumes: nothing before it is one.
    scanned: usize,
    data: Vec<String>,
    /// The bytes held in `data`.
    data_len: usize,
    limit: usize,
}

impl Default for SseParser {
    fn default() -> Self {
        Self::with_limit(MAX_SSE_BYTES)
    }
}

impl SseParser {
    fn with_limit(limit: usize) -> Self {
        Self {
            buffer: Vec::new(),
            scanned: 0,
            data: Vec::new(),
            data_len: 0,
            limit,
        }
    }

    /// Consumes a chunk and returns the payloads of every event it completed.
    ///
    /// # Errors
    ///
    /// Returns [`SseTooLong`] when a line or an event passes [`MAX_SSE_BYTES`].
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<String>, SseTooLong> {
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();
        let mut start = 0;
        let mut from = self.scanned;
        while let Some(end) = self.newline_from(from) {
            let line = self.buffer.get(start..end).unwrap_or_default().to_vec();
            start = end + 1;
            from = start;
            events.extend(self.feed_line(line)?);
        }
        self.buffer.drain(..start);
        self.scanned = self.buffer.len();
        if self.buffer.len() > self.limit {
            return Err(self.too_long());
        }
        Ok(events)
    }

    /// Ends the stream; an event the server never terminated with a blank line is still
    /// delivered.
    ///
    /// # Errors
    ///
    /// Returns [`SseTooLong`] when the event passes [`MAX_SSE_BYTES`].
    pub fn finish(&mut self) -> Result<Vec<String>, SseTooLong> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let rest = std::mem::take(&mut self.buffer);
            events.extend(self.feed_line(rest)?);
        }
        events.extend(self.dispatch());
        Ok(events)
    }

    fn newline_from(&self, from: usize) -> Option<usize> {
        let unscanned = self.buffer.get(from..)?;
        unscanned
            .iter()
            .position(|&byte| byte == b'\n')
            .map(|offset| from + offset)
    }

    fn too_long(&self) -> SseTooLong {
        SseTooLong { limit: self.limit }
    }

    /// Handles one line, whose `\n` is already gone; a `\r` before it goes too.
    fn feed_line(&mut self, mut line: Vec<u8>) -> Result<Option<String>, SseTooLong> {
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        if line.len() > self.limit {
            return Err(self.too_long());
        }
        let event = self.handle_line(&String::from_utf8_lossy(&line));
        if self.data_len > self.limit {
            return Err(self.too_long());
        }
        Ok(event)
    }

    fn handle_line(&mut self, line: &str) -> Option<String> {
        if line.is_empty() {
            return self.dispatch();
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        if field == "data" {
            let value = value.strip_prefix(' ').unwrap_or(value);
            self.data_len += value.len();
            self.data.push(value.to_owned());
        }
        None
    }

    fn dispatch(&mut self) -> Option<String> {
        if self.data.is_empty() {
            return None;
        }
        let event = self.data.join("\n");
        self.data.clear();
        self.data_len = 0;
        Some(event)
    }
}

#[cfg(test)]
mod tests {
    use super::{SseParser, SseTooLong};

    fn parse(chunks: &[&str]) -> Vec<String> {
        try_parse(SseParser::default(), chunks).unwrap()
    }

    fn try_parse(mut parser: SseParser, chunks: &[&str]) -> Result<Vec<String>, SseTooLong> {
        let mut events = Vec::new();
        for chunk in chunks {
            events.extend(parser.push(chunk.as_bytes())?);
        }
        events.extend(parser.finish()?);
        Ok(events)
    }

    #[test]
    fn events_split_across_chunks_at_any_byte_are_reassembled() {
        let stream = "data: one\n\ndata: two\n\n";
        for split in 0..=stream.len() {
            let (head, tail) = stream.split_at(split);
            assert_eq!(parse(&[head, tail]), ["one", "two"], "split at {split}");
        }
    }

    #[test]
    fn crlf_comments_and_other_fields_are_handled() {
        let events = parse(&[": keepalive\r\nevent: message\r\ndata: x\r\n\r\n"]);
        assert_eq!(events, ["x"]);
    }

    #[test]
    fn multi_line_data_is_joined_with_newlines() {
        assert_eq!(parse(&["data: a\ndata: b\n\n"]), ["a\nb"]);
    }

    #[test]
    fn only_one_leading_space_is_stripped() {
        assert_eq!(parse(&["data:  two\n\ndata:none\n\n"]), [" two", "none"]);
    }

    #[test]
    fn an_unterminated_final_event_is_still_delivered() {
        assert_eq!(parse(&["data: last"]), ["last"]);
        assert_eq!(parse(&["data: last\n"]), ["last"]);
    }

    #[test]
    fn a_carriage_return_ends_the_unterminated_final_line_too() {
        assert_eq!(parse(&["data: last\r"]), ["last"]);
    }

    #[test]
    fn multibyte_characters_split_across_chunks_survive() {
        let mut parser = SseParser::default();
        let bytes = "data: é\n\n".as_bytes();
        let mut events = parser.push(bytes.get(..7).unwrap()).unwrap();
        events.extend(parser.push(bytes.get(7..).unwrap()).unwrap());
        assert_eq!(events, ["é"]);
    }

    #[test]
    fn a_line_at_the_cap_is_accepted_and_one_over_it_is_refused() {
        let parser = || SseParser::with_limit(10);
        assert_eq!(try_parse(parser(), &["data: 1234\n\n"]).unwrap(), ["1234"]);
        assert_eq!(
            try_parse(parser(), &["data: 12345\n\n"]).unwrap_err().limit,
            10
        );
    }

    #[test]
    fn a_line_that_never_ends_is_refused_instead_of_buffered() {
        let mut parser = SseParser::with_limit(10);
        assert_eq!(parser.push(b"data: 1234").unwrap().len(), 0);
        assert!(parser.push(b"5678").is_err());
    }

    #[test]
    fn data_lines_that_never_reach_a_blank_line_are_refused() {
        let chunks = vec!["data: abcd\n"; 3];
        assert!(try_parse(SseParser::with_limit(10), &chunks).is_err());
    }

    #[test]
    fn a_large_newline_less_stream_is_scanned_once() {
        let mut parser = SseParser::with_limit(usize::MAX);
        let chunk = [b'x'; 1024];
        for _ in 0..4096 {
            parser.push(&chunk).unwrap();
            assert_eq!(parser.scanned, parser.buffer.len());
        }
        parser.push(b"\n").unwrap();
        assert_eq!(parser.buffer.len(), 0);
    }
}
