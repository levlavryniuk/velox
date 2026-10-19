//! An incremental Server-Sent Events parser for provider streams.
//!
//! Only the `data` field is kept; `event`, `id`, `retry` and comments are ignored. Provider
//! payloads name their own type, so the `event` line adds nothing.

/// Feeds bytes in arbitrary chunks and yields the `data` payload of each completed event.
#[derive(Debug, Default)]
pub struct SseParser {
    buffer: Vec<u8>,
    data: Vec<String>,
}

impl SseParser {
    /// Consumes a chunk and returns the payloads of every event it completed.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();
        while let Some(newline) = self.buffer.iter().position(|&byte| byte == b'\n') {
            let mut line: Vec<u8> = self.buffer.drain(..=newline).collect();
            line.pop();
            events.extend(self.feed_line(line));
        }
        events
    }

    /// Ends the stream; an event the server never terminated with a blank line is still
    /// delivered.
    pub fn finish(&mut self) -> Vec<String> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let rest = std::mem::take(&mut self.buffer);
            events.extend(self.feed_line(rest));
        }
        if let Some(event) = self.dispatch() {
            events.push(event);
        }
        events
    }

    /// Handles one line, whose `\n` is already gone; a `\r` before it goes too.
    fn feed_line(&mut self, mut line: Vec<u8>) -> Option<String> {
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        self.handle_line(&String::from_utf8_lossy(&line))
    }

    fn handle_line(&mut self, line: &str) -> Option<String> {
        if line.is_empty() {
            return self.dispatch();
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        if field == "data" {
            self.data
                .push(value.strip_prefix(' ').unwrap_or(value).to_owned());
        }
        None
    }

    fn dispatch(&mut self) -> Option<String> {
        if self.data.is_empty() {
            return None;
        }
        let event = self.data.join("\n");
        self.data.clear();
        Some(event)
    }
}

#[cfg(test)]
mod tests {
    use super::SseParser;

    fn parse(chunks: &[&str]) -> Vec<String> {
        let mut parser = SseParser::default();
        let mut events: Vec<String> = chunks
            .iter()
            .flat_map(|chunk| parser.push(chunk.as_bytes()))
            .collect();
        events.extend(parser.finish());
        events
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
        let mut events = parser.push(bytes.get(..7).unwrap());
        events.extend(parser.push(bytes.get(7..).unwrap()));
        assert_eq!(events, ["é"]);
    }
}
