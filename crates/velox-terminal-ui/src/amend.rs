//! Amending in the TUI: which messages can be amended, and how one goes into the editor.

use velox_engine::split_skill_message;
use velox_protocol::Message;

/// A user message the amend picker offers.
pub(crate) struct Candidate {
    /// Which user message it is, counting from 0 in the order of the session; what the Core's
    /// amend takes.
    pub(crate) index: usize,
    /// The text the session holds.
    pub(crate) stored: String,
    /// The text as it is shown on screen.
    pub(crate) shown: String,
}

/// The user messages of `history`, newest first. `show` turns a message's stored text into what
/// the screen shows of it.
pub(crate) fn candidates(history: &[Message], show: impl Fn(&str) -> String) -> Vec<Candidate> {
    let mut found: Vec<Candidate> = history
        .iter()
        .filter_map(|message| match message {
            Message::User { text } => Some(text),
            Message::Assistant(_) | Message::AgentNotice { .. } | Message::ToolResult { .. } => {
                None
            }
        })
        .enumerate()
        .map(|(index, text)| Candidate {
            index,
            stored: text.clone(),
            shown: show(text),
        })
        .collect();
    found.reverse();
    found
}

/// What to put in the editor to edit the message `stored`: as it was typed, so a skill's
/// instructions go back to `/name arguments` and expand again when submitted.
pub(crate) fn editable(stored: &str) -> String {
    match split_skill_message(stored) {
        Some((name, "")) => format!("/{name}"),
        Some((name, args)) => format!("/{name} {args}"),
        None => stored.to_owned(),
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
            .map(|c| (c.index, c.stored.as_str(), c.shown.as_str()))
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

        assert_eq!(editable(expanded), "/review src/lib.rs");
        assert_eq!(editable(&expanded.replace("\n\nsrc/lib.rs", "")), "/review");
        assert_eq!(editable("plain\ntext"), "plain\ntext");
    }
}
