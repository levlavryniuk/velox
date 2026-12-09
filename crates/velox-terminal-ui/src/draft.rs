//! The Draft: what the user is writing in the main input, and what goes with the writing of it.
//! That is the candidates offered for what is typed, the message being amended when one is, and
//! the steers that came back while the user's own editor had the text.
//!
//! The candidates always fit the text: nothing here changes the text without working them out
//! again.

use velox_engine::CommandInfo;
use velox_protocol::{Completion, Image, TextWithImages};

use crate::amend;
use crate::completion::{Completions, Wanted};
use crate::editor::{Editor, View};
use crate::keymap::{CompletionAction, InputAction};
use crate::paths::Roots;
use crate::style::Line;

/// What the user submitted.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Submitted {
    /// A message of its own: something to say to the model, or a command.
    Message(TextWithImages),
    /// The user message with this number, as the user edited it.
    Amendment {
        index: usize,
        message: TextWithImages,
    },
}

pub(crate) struct Draft {
    editor: Editor,
    /// Where `@` paths start from.
    roots: Roots,
    /// The commands the user can type, for completion and for telling a command from a prompt.
    commands: Vec<CommandInfo>,
    /// The candidates for what is being typed after a slash.
    completion: Option<Completions>,
    /// What is wanted completed, which the loop looks for once typing pauses.
    wanted: Option<Wanted>,
    /// The text whose completion the user dismissed, which stays dismissed until the text
    /// changes.
    dismissed: Option<String>,
    /// The user message being edited, by its number, while the user amends.
    amending: Option<usize>,
    /// While the text is in the user's own editor: the steers that came back meanwhile, oldest
    /// first. The text is not ours to change until the edit is over.
    external_edit: Option<Vec<TextWithImages>>,
}

impl Draft {
    /// An empty draft, for a user who can type `commands`.
    pub(crate) fn new(roots: Roots, commands: Vec<CommandInfo>) -> Self {
        Self {
            editor: Editor::default(),
            roots,
            commands,
            completion: None,
            wanted: None,
            dismissed: None,
            amending: None,
            external_edit: None,
        }
    }

    /// Starts over for a session whose user messages were `history`, oldest first: empty,
    /// amending nothing, with those to recall.
    pub(crate) fn reset(&mut self, history: impl IntoIterator<Item = String>) {
        self.amending = None;
        self.change(|editor| *editor = Editor::with_history(history));
    }

    /// The whole of what is unsent, including the contents of large pastes and the images.
    pub(crate) fn content(&self) -> TextWithImages {
        self.editor.draft()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.editor.text().is_empty()
    }

    pub(crate) fn commands(&self) -> &[CommandInfo] {
        &self.commands
    }

    /// The commands the user can type are these now.
    pub(crate) fn set_commands(&mut self, commands: Vec<CommandInfo>) {
        self.commands = commands;
        self.refresh_completion();
    }

    /// Whether candidates are on offer, which have keys of their own then.
    pub(crate) fn is_completing(&self) -> bool {
        self.completion.is_some()
    }

    /// The number of the user message being amended, while one is.
    pub(crate) fn amending(&self) -> Option<usize> {
        self.amending
    }

    /// Whether the user's own editor has the text.
    pub(crate) fn is_in_external_editor(&self) -> bool {
        self.external_edit.is_some()
    }

    /// The text between its rules, with the candidates under it.
    pub(crate) fn view(&self, width: usize) -> View {
        let editor = self.editor.view(width);
        let mut rows = vec![Line::rule(width)];
        rows.extend(editor.rows);
        rows.push(Line::rule(width));
        if let Some(completion) = &self.completion {
            rows.extend(completion.view(width));
        }
        View {
            rows,
            cursor_row: 1 + editor.cursor_row,
            cursor_col: editor.cursor_col,
        }
    }

    /// Puts `draft` in place of what is there.
    pub(crate) fn restore(&mut self, draft: TextWithImages) {
        self.change(|editor| editor.load(draft));
    }

    /// Puts `text` in place of the text that is there.
    pub(crate) fn replace_text(&mut self, text: &str) {
        self.change(|editor| editor.replace(text));
    }

    /// Attaches `image` at the cursor.
    pub(crate) fn attach(&mut self, image: Image) {
        self.change(|editor| editor.attach(image));
    }

    pub(crate) fn type_char(&mut self, c: char) {
        self.change(|editor| editor.type_char(c));
    }

    pub(crate) fn paste(&mut self, text: &str) {
        self.change(|editor| editor.paste(text));
    }

    /// Puts `message` before what is there.
    pub(crate) fn prepend(&mut self, message: TextWithImages) {
        self.change(|editor| editor.prepend(message));
    }

    /// Empties the draft, which gives up amending; whether the user was amending.
    pub(crate) fn clear(&mut self) -> bool {
        self.change(Editor::clear);
        self.amending.take().is_some()
    }

    /// Recalls an older message from the top row; whether there was one to recall from there.
    pub(crate) fn recall_older(&mut self, width: usize) -> bool {
        let recalled = self.editor.recall_older_from_top(width);
        self.recalled(recalled)
    }

    /// Recalls a newer message from the bottom row; whether there was one to recall from there.
    pub(crate) fn recall_newer(&mut self, width: usize) -> bool {
        let recalled = self.editor.recall_newer_from_bottom(width);
        self.recalled(recalled)
    }

    /// Applies an editing action, and answers what the user submitted when it submits.
    pub(crate) fn edit(&mut self, action: InputAction, width: usize) -> Option<Submitted> {
        let message = self.change(|editor| editor.apply(action, width))?;
        // Whatever it looks like, text submitted while amending is the edited message, not a
        // command.
        Some(match self.amending.take() {
            Some(index) => Submitted::Amendment { index, message },
            None => Submitted::Message(message),
        })
    }

    /// Carries out an action on the candidates; `false` when there is nothing for it to do.
    pub(crate) fn complete(&mut self, action: CompletionAction) -> bool {
        match action {
            CompletionAction::Up => self.move_completion(-1),
            CompletionAction::Down => self.move_completion(1),
            CompletionAction::Accept => self.take_completion(),
            CompletionAction::Dismiss => {
                self.completion = None;
                self.dismissed = Some(self.editor.text().to_owned());
            }
            CompletionAction::AcceptCommandName if self.name_is_partial() => {
                self.take_completion();
            }
            CompletionAction::AcceptCommandName => return false,
        }
        true
    }

    /// What is wanted completed now, if anything.
    pub(crate) fn wanted_completion(&self) -> Option<&Wanted> {
        self.wanted.as_ref()
    }

    /// The `answers` for `wanted`, which count if they are still what is wanted.
    pub(crate) fn completed(&mut self, wanted: &Wanted, answers: Vec<Completion>) {
        if self.wanted.as_ref() != Some(wanted) {
            return;
        }
        self.completion = Completions::answered(wanted, answers);
    }

    /// Puts the user message `index`, which is `message` as the session holds it or as the user
    /// last edited it, in place of what is there, to be edited; submitting it amends.
    pub(crate) fn begin_amending(&mut self, index: usize, message: TextWithImages) {
        self.amending = Some(index);
        self.change(|editor| editor.load(amend::editable(message)));
    }

    /// Gives up amending, which leaves the draft empty; `false` when the user was not amending,
    /// and the draft is as it was.
    pub(crate) fn leave_amending(&mut self) -> bool {
        self.amending.is_some() && self.clear()
    }

    /// The text goes to the user's own editor. Until [`end_external_edit`] it is not ours to
    /// change, so steers that come back are held.
    ///
    /// [`end_external_edit`]: Self::end_external_edit
    pub(crate) fn begin_external_edit(&mut self) {
        self.external_edit = Some(Vec::new());
    }

    /// The user's own editor is done. The steers held meanwhile come back as [`take_back`] has
    /// it, which answers the ones that have to wait.
    ///
    /// [`take_back`]: Self::take_back
    pub(crate) fn end_external_edit(&mut self) -> Vec<TextWithImages> {
        let held = self.external_edit.take().unwrap_or_default();
        self.take_back(held)
    }

    /// Steers that never reached the run come back, before what is already there. Not while the
    /// user's own editor has the text, which holds them until it is done. Nor while the user
    /// amends: the draft is a message then, which is not theirs to go before, so they are
    /// answered to wait with the caller until the user is done.
    pub(crate) fn take_back(&mut self, steers: Vec<TextWithImages>) -> Vec<TextWithImages> {
        if let Some(held) = &mut self.external_edit {
            held.extend(steers);
        } else if self.amending.is_some() {
            return steers;
        } else if let Some(joined) = steers
            .into_iter()
            .reduce(|steers, next| steers.followed_by("\n\n", next))
        {
            self.prepend(joined);
        }
        Vec::new()
    }

    /// Changes the text with `change`, and works the candidates out again for what it is then.
    fn change<T>(&mut self, change: impl FnOnce(&mut Editor) -> T) -> T {
        let changed = change(&mut self.editor);
        self.refresh_completion();
        changed
    }

    /// A recall that found nothing left the candidates, and the one the cursor is on, alone.
    fn recalled(&mut self, recalled: bool) -> bool {
        if recalled {
            self.refresh_completion();
        }
        recalled
    }

    fn move_completion(&mut self, step: isize) {
        if let Some(completion) = &mut self.completion {
            completion.move_by(step);
        }
    }

    /// Whether the text is the start of a command name that is not yet a command.
    fn name_is_partial(&self) -> bool {
        let names = self.completion.as_ref().is_some_and(Completions::is_names);
        let typed = self.editor.text().strip_prefix('/').unwrap_or_default();
        names && !self.commands.iter().any(|command| command.name == typed)
    }

    fn take_completion(&mut self) {
        let Some(replacement) = self
            .completion
            .as_ref()
            .and_then(Completions::replacement)
            .map(str::to_owned)
        else {
            return;
        };
        self.change(|editor| editor.replace_preserving_pastes(&replacement));
    }

    /// Works out what to offer for the text: command names right away, and for a command that
    /// completes its arguments, what to ask its plugin for.
    fn refresh_completion(&mut self) {
        let text = self.editor.text();
        if self.dismissed.as_deref() != Some(text) {
            self.dismissed = None;
        }
        if self.dismissed.is_some() || text.contains('\n') {
            self.completion = None;
            self.wanted = None;
            return;
        }
        let names = Completions::names(&self.commands, text);
        self.wanted = if names.is_some() {
            None
        } else {
            Completions::wanted_path(&self.roots, text)
                .or_else(|| Completions::wanted(&self.commands, text))
        };
        // While arguments or paths are being looked for, the last answer stays up rather than
        // flicker away at every keystroke; names do not stay, since they no longer apply.
        self.completion = match (names, &self.wanted) {
            (Some(names), _) => Some(names),
            (None, Some(_)) => self.completion.take().filter(|shown| !shown.is_names()),
            (None, None) => None,
        };
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use velox_engine::CommandKind;

    use super::*;

    const WIDTH: usize = 80;

    fn command(name: &str) -> CommandInfo {
        CommandInfo {
            name: name.to_owned(),
            description: String::new(),
            kind: CommandKind::Plugin,
            completes: false,
        }
    }

    fn draft() -> Draft {
        Draft::new(
            Roots::new(Path::new("/w"), None),
            vec![command("review"), command("echo")],
        )
    }

    fn typed(text: &str) -> Draft {
        let mut draft = draft();
        text.chars().for_each(|c| draft.type_char(c));
        draft
    }

    fn message(text: &str) -> TextWithImages {
        TextWithImages::new(text.to_owned())
    }

    fn text(draft: &Draft) -> String {
        draft.content().text
    }

    #[test]
    fn a_slash_offers_the_command_names_until_the_text_is_no_longer_one() {
        let mut draft = typed("/");
        assert!(draft.is_completing());

        draft.type_char(' ');

        assert!(!draft.is_completing());
    }

    #[test]
    fn nothing_that_changes_the_text_leaves_stale_candidates() {
        type Change = fn(&mut Draft);
        let changes: [(&str, Change); 6] = [
            ("clear", |draft| {
                draft.clear();
            }),
            ("restore", |draft| draft.restore(message("hello"))),
            ("replace_text", |draft| draft.replace_text("hello")),
            ("prepend", |draft| draft.prepend(message("wait"))),
            ("paste", |draft| draft.paste("a\nb")),
            ("reset", |draft| draft.reset(Vec::new())),
        ];
        for (name, change) in changes {
            let mut draft = typed("/");

            change(&mut draft);

            assert!(!draft.is_completing(), "after {name}");
        }
    }

    #[test]
    fn accepting_a_candidate_writes_it_in_place_of_what_was_typed() {
        let mut draft = typed("/rev");

        assert!(draft.complete(CompletionAction::Accept));

        assert_eq!(text(&draft).trim_end(), "/review");
    }

    #[test]
    fn a_whole_command_name_is_not_accepted_as_a_partial_one() {
        let mut partial = typed("/rev");
        assert!(partial.complete(CompletionAction::AcceptCommandName));
        assert_eq!(text(&partial).trim_end(), "/review");

        let mut whole = typed("/review");
        assert!(!whole.complete(CompletionAction::AcceptCommandName));
        assert_eq!(text(&whole), "/review");
    }

    #[test]
    fn dismissed_candidates_stay_away_until_the_text_changes() {
        let mut draft = typed("/");

        draft.complete(CompletionAction::Dismiss);
        assert!(!draft.is_completing());
        draft.edit(InputAction::Right, WIDTH);
        assert!(!draft.is_completing(), "the text is as it was dismissed");

        draft.type_char('r');
        assert!(draft.is_completing());
    }

    #[test]
    fn submitting_answers_the_message_and_empties_the_draft() {
        let mut draft = typed("hello");

        let submitted = draft.edit(InputAction::Submit, WIDTH);

        assert_eq!(submitted, Some(Submitted::Message(message("hello"))));
        assert!(draft.is_empty());
    }

    #[test]
    fn submitting_while_amending_is_an_amendment_even_when_it_reads_as_a_command() {
        let mut draft = typed("unsent");

        draft.begin_amending(2, message("/echo old"));
        assert_eq!(draft.amending(), Some(2));
        assert_eq!(text(&draft), "/echo old");
        let submitted = draft.edit(InputAction::Submit, WIDTH);

        let amendment = Submitted::Amendment {
            index: 2,
            message: message("/echo old"),
        };
        assert_eq!(submitted, Some(amendment));
        assert_eq!(draft.amending(), None);
    }

    #[test]
    fn leaving_an_amend_empties_the_draft_and_leaving_nothing_changes_nothing() {
        let mut draft = draft();
        draft.begin_amending(0, message("old"));

        assert!(draft.leave_amending());
        assert!(draft.is_empty());
        assert_eq!(draft.amending(), None);

        draft.type_char('x');
        assert!(!draft.leave_amending());
        assert_eq!(text(&draft), "x");
    }

    #[test]
    fn clearing_says_whether_the_user_was_amending() {
        let mut draft = typed("x");
        assert!(!draft.clear());

        draft.begin_amending(0, message("old"));
        assert!(draft.clear());
        assert_eq!(draft.amending(), None);
        assert!(draft.is_empty());
    }

    #[test]
    fn steers_that_come_back_go_before_what_is_typed() {
        let mut draft = typed("mine");

        let waiting = draft.take_back(vec![message("one"), message("two")]);

        assert_eq!(waiting, []);
        assert_eq!(text(&draft), "one\n\ntwo\n\nmine");
    }

    #[test]
    fn steers_that_come_back_to_an_amend_wait_with_the_caller() {
        let mut draft = draft();
        draft.begin_amending(0, message("old"));

        let waiting = draft.take_back(vec![message("one")]);

        assert_eq!(waiting, [message("one")]);
        assert_eq!(text(&draft), "old");
    }

    #[test]
    fn steers_are_held_while_the_user_s_own_editor_has_the_text() {
        let mut draft = typed("mine");
        draft.begin_external_edit();
        assert!(draft.is_in_external_editor());

        assert_eq!(draft.take_back(vec![message("one")]), []);
        assert_eq!(text(&draft), "mine");
        draft.replace_text("edited");
        let waiting = draft.end_external_edit();

        assert_eq!(waiting, []);
        assert!(!draft.is_in_external_editor());
        assert_eq!(text(&draft), "one\n\nedited");
    }

    #[test]
    fn steers_held_for_an_amend_in_the_user_s_own_editor_wait_once_it_is_done() {
        let mut draft = draft();
        draft.begin_amending(0, message("old"));
        draft.begin_external_edit();
        draft.take_back(vec![message("one")]);

        let waiting = draft.end_external_edit();

        assert_eq!(waiting, [message("one")]);
        assert_eq!(text(&draft), "old");
    }

    #[test]
    fn the_view_is_the_text_between_its_rules_with_the_candidates_under_it() {
        let plain = typed("hi").view(WIDTH);
        assert_eq!(plain.rows.len(), 3);
        assert_eq!(plain.cursor_row, 1, "under the top rule");

        let completing = typed("/").view(WIDTH);
        assert!(completing.rows.len() > 3, "{}", completing.rows.len());
        assert_eq!(completing.cursor_row, 1);
    }
}
