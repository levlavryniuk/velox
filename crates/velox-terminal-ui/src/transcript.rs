//! What the conversation has said so far, as the rows it is shown in.
//!
//! The finished lines are kept as the blocks made them and wrapped once for the width they are
//! shown at, so that what is added is wrapped alone and only a new width wraps them all again.
//! The unfinished tail of the conversation changes every frame and is not kept: it is a
//! [`Document`]'s second part.

use crate::graphics::Graphics;
use crate::style::Line;
use crate::wrap::wrap_drawn;

/// The finished lines of the conversation.
#[derive(Default)]
pub(crate) struct Transcript {
    lines: Vec<Line>,
    /// `lines` wrapped to `width`.
    rows: Vec<Line>,
    width: usize,
    /// How many of `lines` are wrapped into `rows`.
    wrapped: usize,
}

impl Transcript {
    pub(crate) fn push(&mut self, lines: impl IntoIterator<Item = Line>) {
        self.lines.extend(lines);
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// The lines as the blocks made them.
    pub(crate) fn lines(&self) -> &[Line] {
        &self.lines
    }

    /// Wraps what is not yet wrapped to `width`, all of it again if that is not the width it
    /// was wrapped to, with images as `graphics` draws them.
    pub(crate) fn fit(&mut self, width: usize, graphics: &mut Graphics) {
        if width != self.width {
            self.rows.clear();
            self.wrapped = 0;
            self.width = width;
        }
        let fresh = self.lines.get(self.wrapped..).unwrap_or_default();
        self.rows.extend(
            fresh
                .iter()
                .flat_map(|line| wrap_drawn(line, width, graphics)),
        );
        self.wrapped = self.lines.len();
    }

    /// The rows at the width of the last [`fit`](Self::fit), followed by `tail`.
    pub(crate) fn document(&self, tail: Vec<Line>) -> Document<'_> {
        Document {
            done: &self.rows,
            tail,
        }
    }
}

/// The conversation as rows, top to bottom: the finished ones and the tail that is still
/// changing.
pub(crate) struct Document<'a> {
    done: &'a [Line],
    tail: Vec<Line>,
}

impl Document<'_> {
    pub(crate) fn len(&self) -> usize {
        self.done.len() + self.tail.len()
    }

    pub(crate) fn row(&self, index: usize) -> Option<&Line> {
        match index.checked_sub(self.done.len()) {
            Some(in_tail) => self.tail.get(in_tail),
            None => self.done.get(index),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(document: &Document<'_>) -> Vec<String> {
        (0..document.len())
            .filter_map(|index| document.row(index).map(Line::text))
            .collect()
    }

    fn lines(texts: &[&str]) -> Vec<Line> {
        texts.iter().map(|text| Line::plain(text)).collect()
    }

    #[test]
    fn what_is_pushed_is_wrapped_to_the_width_fitted() {
        let mut transcript = Transcript::default();
        transcript.push(lines(&["the quick brown fox"]));

        transcript.fit(10, &mut Graphics::default());

        assert_eq!(
            texts(&transcript.document(Vec::new())),
            ["the quick", "brown fox"]
        );
    }

    #[test]
    fn a_new_width_wraps_everything_again_and_the_same_width_wraps_only_what_is_new() {
        let mut transcript = Transcript::default();
        transcript.push(lines(&["the quick brown fox"]));
        transcript.fit(10, &mut Graphics::default());

        transcript.push(lines(&["jumps"]));
        transcript.fit(10, &mut Graphics::default());
        assert_eq!(transcript.document(Vec::new()).len(), 3);

        transcript.fit(30, &mut Graphics::default());
        assert_eq!(
            texts(&transcript.document(Vec::new())),
            ["the quick brown fox", "jumps"]
        );
    }

    #[test]
    fn the_tail_follows_the_finished_rows() {
        let mut transcript = Transcript::default();
        transcript.push(lines(&["done"]));
        transcript.fit(10, &mut Graphics::default());

        let document = transcript.document(lines(&["still going"]));

        assert_eq!(texts(&document), ["done", "still going"]);
        assert!(document.row(2).is_none());
    }

    #[test]
    fn clearing_forgets_the_lines_and_the_width() {
        let mut transcript = Transcript::default();
        transcript.push(lines(&["old"]));
        transcript.fit(10, &mut Graphics::default());

        transcript.clear();
        transcript.push(lines(&["new"]));
        transcript.fit(10, &mut Graphics::default());

        assert_eq!(texts(&transcript.document(Vec::new())), ["new"]);
        assert_eq!(transcript.lines().len(), 1);
    }
}
