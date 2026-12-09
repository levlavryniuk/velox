//! Amending in the TUI: which messages can be amended, and how one goes into the editor.

use velox_engine::split_skill_message;
use velox_protocol::{Message, TextWithImages};

/// A user message the amend picker offers.
pub(crate) struct Candidate {
    /// Which user message it is, counting from 0 in the order of the session; what the Core's
    /// amend takes.
    pub(crate) index: usize,
    /// The message the session holds.
    pub(crate) stored: TextWithImages,
    /// The text as it is shown on screen.
    pub(crate) shown: String,
}

/// The user messages of `history`, newest first. `show` turns a message's stored text into what
/// the screen shows of it.
pub(crate) fn candidates(history: &[Message], show: impl Fn(&str) -> String) -> Vec<Candidate> {
    let mut found: Vec<Candidate> = history
        .iter()
        .filter_map(Message::user_message)
        .enumerate()
        .map(|(index, message)| Candidate {
            index,
            shown: show(&message.text),
            stored: message,
        })
        .collect();
    found.reverse();
    found
}

/// What to put in the editor to edit the message `stored`: as it was typed, so the skills it
/// attaches go back to their `/name` and expand again when submitted.
pub(crate) fn editable(stored: TextWithImages) -> TextWithImages {
    match split_skill_message(&stored.text) {
        Some((_, text)) => TextWithImages { text, ..stored },
        None => stored,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_user_message_comes_first_and_keeps_its_number() {
        let history = [
            Message::user("one"),
            Message::user("two"),
            Message::user("three"),
        ];

        let found = candidates(&history, str::to_uppercase);

        let listed: Vec<_> = found
            .iter()
            .map(|c| (c.index, c.stored.text.as_str(), c.shown.as_str()))
            .collect();
        assert_eq!(
            listed,
            [(2, "three", "THREE"), (1, "two", "TWO"), (0, "one", "ONE")]
        );
    }

    #[test]
    fn a_skill_is_edited_as_it_was_typed() {
        let expanded = "<skill name=\"review\" location=\"/s/SKILL.md\">\nReferences are \
                        relative to /s.\n\nBody\n</skill>\n\nsrc/lib.rs";

        let edited = |stored: &str| editable(TextWithImages::new(stored)).text;
        assert_eq!(edited(expanded), "/review src/lib.rs");
        assert_eq!(edited(&expanded.replace("\n\nsrc/lib.rs", "")), "/review");
        assert_eq!(
            edited(&expanded.replace("src/lib.rs", "then /review src")),
            "then /review src"
        );
        assert_eq!(edited("plain\ntext"), "plain\ntext");
    }
}
