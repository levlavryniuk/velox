//! The tail of a command's output, kept within a fixed size however much it prints.

/// The most lines a result shows.
pub(crate) const MAX_LINES: usize = 2000;
/// The most bytes a result shows.
pub(crate) const MAX_BYTES: usize = 50 * 1024;

/// Collects output, remembering only the end of it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Tail {
    bytes: Vec<u8>,
    /// Whether earlier output was thrown away.
    cut: bool,
}

/// What a [`Tail`] boils down to for the model: the last [`MAX_LINES`] lines of the last
/// [`MAX_BYTES`] bytes of output.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Shown {
    pub(crate) text: String,
    /// Which limit cut the output, if any.
    pub(crate) cut_by: Option<Limit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Limit {
    Lines,
    Bytes,
}

impl Tail {
    pub(crate) fn push(&mut self, chunk: &[u8]) {
        self.bytes.extend_from_slice(chunk);
        // Compact in batches, not on every chunk.
        if self.bytes.len() > 2 * MAX_BYTES {
            self.keep_last_bytes();
        }
    }

    fn keep_last_bytes(&mut self) {
        let excess = self.bytes.len().saturating_sub(MAX_BYTES);
        if excess == 0 {
            return;
        }
        // Start on a character boundary: continuation bytes look like 0b10xx_xxxx.
        let start = (excess..self.bytes.len())
            .find(|&index| {
                self.bytes
                    .get(index)
                    .is_some_and(|byte| byte & 0xC0 != 0x80)
            })
            .unwrap_or(self.bytes.len());
        self.bytes.drain(..start);
        self.cut = true;
    }

    /// What [`show`](Self::show) would give now, leaving the tail to collect more.
    pub(crate) fn snapshot(&self) -> Shown {
        self.clone().show()
    }

    /// The text to show: at most [`MAX_BYTES`] and [`MAX_LINES`], without the final newline.
    pub(crate) fn show(mut self) -> Shown {
        self.keep_last_bytes();
        let decoded = String::from_utf8_lossy(&self.bytes);
        let skipped = decoded.lines().count().saturating_sub(MAX_LINES);
        let text = decoded.lines().skip(skipped).collect::<Vec<_>>().join("\n");
        let cut_by = if skipped > 0 {
            Some(Limit::Lines)
        } else if self.cut {
            Some(Limit::Bytes)
        } else {
            None
        };
        Shown { text, cut_by }
    }
}
