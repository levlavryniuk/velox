//! What the TUI is showing and doing: the conversation so far, the run in progress, and the
//! editor, as a state machine that turns Core events and keys into lines.
//!
//! Finished lines queue up in `commits` for the screen to write into scrollback. The rest of
//! the state is the *live area*, rebuilt on demand by [`App::live`].

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use velox_core::{Event, RunOutcome, ToolDisplay};
use velox_protocol::{Message, ToolCall, ToolResult};

use crate::blocks;
use crate::card::{self, Card};
use crate::editor::Editor;
use crate::footer::{self, Footer};
use crate::markdown::{MarkdownStream, render_all};
use crate::screen::{Cursor, Live};
use crate::style::{Line, Role, Span, Style};
use crate::wrap::wrap;

/// What the user asked for that the TUI cannot do itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Action {
    /// Run the agent on this text.
    Submit(String),
    /// Steer the run in progress with this text.
    Steer(String),
    /// Abort the run in progress.
    Abort,
    /// Show these lines in the pager.
    Page(Vec<Line>),
    /// Leave velox.
    Quit,
}

/// The kinds of block in scrollback; blocks of different kinds are set apart by a blank line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    User,
    Assistant,
    Thinking,
    Tool,
    Notice,
}

/// The text of the current assistant message that has not been committed.
enum Stream {
    Answer(MarkdownStream),
    Thinking(String),
}

/// A run in progress.
struct Run {
    /// The user asked to abort, and the run has not ended yet.
    aborting: bool,
    /// The run's own input is still to come back as a message; it is already on screen.
    awaiting_input: bool,
}

pub(crate) struct App {
    footer: Footer,
    editor: Editor,
    stream: Option<Stream>,
    /// Whether the answer being committed has had its marker.
    answer_marked: bool,
    /// The tool calls of the run that have not been committed, in call order: a finished card
    /// waits for the ones before it.
    cards: Vec<Card>,
    /// The last card committed, whole, for Ctrl+O.
    last_output: Option<Vec<Line>>,
    /// Lines waiting to go into scrollback.
    commits: Vec<Line>,
    /// The kind of the last block committed.
    last: Option<Kind>,
    /// The run in progress, if any.
    run: Option<Run>,
    /// Steers sent to the run that it has not taken yet, oldest first.
    queued: Vec<String>,
    spinner: usize,
    /// Ctrl+C was pressed and a second one now quits.
    quit_armed: bool,
}

impl App {
    /// A TUI that starts by showing the `history` of a resumed session, its tool calls rendered
    /// as `displays` say, and the Core's `warnings`.
    pub(crate) fn new(
        footer: Footer,
        history: &[Message],
        displays: &HashMap<String, ToolDisplay>,
        warnings: &[String],
    ) -> Self {
        let editor = Editor::with_history(history.iter().filter_map(|message| match message {
            Message::User { text } => Some(text.clone()),
            Message::Assistant(_) | Message::ToolResult { .. } => None,
        }));
        let mut app = Self {
            footer,
            editor,
            stream: None,
            answer_marked: false,
            cards: Vec::new(),
            last_output: None,
            commits: Vec::new(),
            last: None,
            run: None,
            queued: Vec::new(),
            spinner: 0,
            quit_armed: false,
        };
        let mut calls = HashMap::new();
        for message in history {
            app.replay(message, &mut calls, displays);
        }
        for warning in warnings {
            app.commit(Kind::Notice, vec![blocks::warning(warning)]);
        }
        app
    }

    /// Takes the lines that are ready for scrollback.
    pub(crate) fn take_commits(&mut self) -> Vec<Line> {
        std::mem::take(&mut self.commits)
    }

    /// Whether a run is in progress.
    pub(crate) fn is_running(&self) -> bool {
        self.run.is_some()
    }

    /// Advances the spinner.
    pub(crate) fn tick(&mut self) {
        self.spinner = self.spinner.wrapping_add(1);
    }

    /// The Core refused the text that was submitted.
    pub(crate) fn submit_failed(&mut self, reason: &str) {
        self.run = None;
        self.commit(Kind::Notice, vec![blocks::failure(reason)]);
    }

    /// Tells the user something went wrong that does not stop the run.
    pub(crate) fn warn(&mut self, text: &str) {
        self.commit(Kind::Notice, vec![blocks::warning(text)]);
    }

    pub(crate) fn on_key(&mut self, key: KeyEvent, width: usize) -> Option<Action> {
        if key.kind == KeyEventKind::Release {
            return None;
        }
        let was_armed = std::mem::take(&mut self.quit_armed);
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            if key.code == KeyCode::Char('c') {
                return self.on_ctrl_c(was_armed);
            }
            if key.code == KeyCode::Char('o') {
                return self.last_output.clone().map(Action::Page);
            }
        }
        if key.code == KeyCode::Esc {
            return self.on_escape();
        }
        let text = self.editor.handle(key, width)?;
        if self.is_running() {
            self.queued.push(text.clone());
            return Some(Action::Steer(text));
        }
        self.commit(Kind::User, blocks::user(&text));
        self.run = Some(Run {
            aborting: false,
            awaiting_input: true,
        });
        self.spinner = 0;
        Some(Action::Submit(text))
    }

    /// Escape aborts the run; asking twice does not abort it twice.
    fn on_escape(&mut self) -> Option<Action> {
        let run = self.run.as_mut()?;
        if std::mem::replace(&mut run.aborting, true) {
            return None;
        }
        Some(Action::Abort)
    }

    /// The first Ctrl+C clears the editor; a second one right after quits.
    fn on_ctrl_c(&mut self, was_armed: bool) -> Option<Action> {
        if was_armed {
            return Some(Action::Quit);
        }
        self.editor.clear();
        self.quit_armed = true;
        None
    }

    pub(crate) fn on_paste(&mut self, text: &str) {
        self.quit_armed = false;
        self.editor.paste(text);
    }

    pub(crate) fn on_event(&mut self, event: Event) {
        match event {
            Event::Warning { text } => self.commit(Kind::Notice, vec![blocks::warning(&text)]),
            Event::TextDelta { text } => self.stream_answer(&text),
            Event::ThinkingDelta { text } => self.stream_thinking(&text),
            Event::MessageEnd(Message::Assistant(message)) => {
                self.end_stream();
                if let Some(usage) = &message.usage {
                    self.footer.record(usage);
                }
            }
            Event::MessageEnd(Message::User { text }) => self.input_taken(&text),
            Event::RunStart | Event::MessageEnd(Message::ToolResult { .. }) => {}
            Event::ToolStart { call, display } => {
                self.end_stream();
                self.cards.push(Card::started(&call, &display));
            }
            Event::ToolProgress {
                id,
                output,
                display,
            } => {
                if let Some(card) = self.card(&id) {
                    card.progress(&ToolResult::success(output), &display);
                }
            }
            Event::ToolEnd {
                id,
                result,
                display,
            } => {
                if let Some(card) = self.card(&id) {
                    card.finish(&result, &display);
                }
                self.commit_finished_cards();
            }
            Event::RunEnd(outcome) => {
                self.end_stream();
                self.run = None;
                match outcome {
                    RunOutcome::Completed => {}
                    RunOutcome::Aborted => self.commit(Kind::Notice, vec![blocks::aborted()]),
                    RunOutcome::Failed(error) => {
                        self.commit(Kind::Notice, vec![blocks::failure(&error.to_string())]);
                    }
                }
                self.restore_queued();
            }
        }
    }

    /// A user message was appended to the conversation. The run's own input is on screen
    /// already; anything else is a steer the run took, which moves from the queue into the
    /// conversation.
    fn input_taken(&mut self, text: &str) {
        if let Some(run) = &mut self.run
            && std::mem::take(&mut run.awaiting_input)
        {
            return;
        }
        if let Some(index) = self.queued.iter().position(|queued| queued == text) {
            self.queued.remove(index);
        }
        self.commit(Kind::User, blocks::user(text));
    }

    /// Puts the steers the run never took back into the editor, before what is already there:
    /// they were typed, and are not lost to an abort or a failure.
    fn restore_queued(&mut self) {
        if self.queued.is_empty() {
            return;
        }
        let restored = std::mem::take(&mut self.queued).join("\n\n");
        self.editor.prepend(&restored);
    }

    fn card(&mut self, id: &str) -> Option<&mut Card> {
        self.cards.iter_mut().find(|card| card.id() == id)
    }

    /// Commits the cards at the front that have finished, so cards reach scrollback in call
    /// order whatever order the calls finished in.
    fn commit_finished_cards(&mut self) {
        let finished = self
            .cards
            .iter()
            .take_while(|card| card.is_finished())
            .count();
        let committed: Vec<Card> = self.cards.drain(..finished).collect();
        for card in committed {
            self.commit_card(&card);
        }
    }

    /// Commits `card` with a blank line before it, as it is in the live area: the surfaces of
    /// two cards are set apart.
    fn commit_card(&mut self, card: &Card) {
        self.last = Some(Kind::Tool);
        self.commits.push(Line::blank());
        self.commits.extend(card.preview(0));
        self.last_output = Some(card.full());
    }

    /// Adds a message of the session's history to scrollback, as the run that made it showed it.
    /// `calls` holds the tool calls seen so far that have not met their result.
    fn replay(
        &mut self,
        message: &Message,
        calls: &mut HashMap<String, ToolCall>,
        displays: &HashMap<String, ToolDisplay>,
    ) {
        match message {
            Message::User { text } => self.commit(Kind::User, blocks::user(text)),
            Message::Assistant(answer) => {
                self.answer_marked = false;
                self.commit_answer(render_all(&answer.text()));
                calls.extend(
                    answer
                        .tool_calls()
                        .map(|call| (call.id.clone(), call.clone())),
                );
                if let Some(usage) = &answer.usage {
                    self.footer.record(usage);
                }
            }
            Message::ToolResult { call_id, result } => {
                let Some(call) = calls.remove(call_id) else {
                    return;
                };
                let display = displays.get(call_id).cloned().unwrap_or_default();
                let mut card = Card::started(&call, &display.call);
                card.finish(result, &display.result);
                self.commit_card(&card);
            }
        }
    }

    fn stream_answer(&mut self, delta: &str) {
        let mut markdown = match self.stream.take() {
            Some(Stream::Answer(markdown)) => markdown,
            other => {
                self.stream = other;
                self.end_stream();
                self.answer_marked = false;
                MarkdownStream::new()
            }
        };
        let lines = markdown.push(delta);
        self.stream = Some(Stream::Answer(markdown));
        self.commit_answer(lines);
    }

    fn stream_thinking(&mut self, delta: &str) {
        let mut pending = match self.stream.take() {
            Some(Stream::Thinking(pending)) => pending,
            other => {
                self.stream = other;
                self.end_stream();
                String::new()
            }
        };
        pending.push_str(delta);
        let mut lines = Vec::new();
        while let Some(end) = pending.find('\n') {
            let line: String = pending.drain(..=end).collect();
            lines.push(blocks::thinking(line.trim_end_matches('\n')));
        }
        self.stream = Some(Stream::Thinking(pending));
        self.commit(Kind::Thinking, lines);
    }

    /// Commits what the current stream still holds.
    fn end_stream(&mut self) {
        match self.stream.take() {
            Some(Stream::Answer(markdown)) => self.commit_answer(markdown.finish()),
            Some(Stream::Thinking(rest)) if !rest.is_empty() => {
                self.commit(Kind::Thinking, vec![blocks::thinking(&rest)]);
            }
            Some(Stream::Thinking(_)) | None => {}
        }
    }

    fn commit_answer(&mut self, lines: Vec<Line>) {
        let lines = blocks::answer(lines, &mut self.answer_marked);
        self.commit(Kind::Assistant, lines);
    }

    fn commit(&mut self, kind: Kind, lines: Vec<Line>) {
        if lines.is_empty() {
            return;
        }
        if self.last != Some(kind) {
            self.commits.push(Line::blank());
        }
        self.last = Some(kind);
        self.commits.extend(lines);
    }

    /// The live area, top to bottom: the line being streamed, the running tool calls (or the
    /// status when there are none), the editor between its rules, and the footer.
    pub(crate) fn live(&self, width: usize) -> Live {
        let mut rows = self.tail(width);
        for card in &self.cards {
            rows.push(Line::blank());
            rows.extend(
                card.preview(self.spinner)
                    .iter()
                    .flat_map(|line| wrap(line, width)),
            );
        }
        if self.is_running() && self.cards.is_empty() {
            rows.push(self.status());
        }
        rows.extend(self.queue(width));
        rows.push(rule(width));
        let editor = self.editor.view(width);
        let cursor = Cursor {
            row: rows.len() + editor.cursor_row,
            col: editor.cursor_col,
        };
        rows.extend(editor.rows);
        rows.push(rule(width));
        rows.push(self.bottom_line(width));
        Live {
            rows,
            cursor: Some(cursor),
        }
    }

    /// The part of the answer that is not markdown yet, as it will be written.
    fn tail(&self, width: usize) -> Vec<Line> {
        let line = match &self.stream {
            Some(Stream::Answer(markdown)) => {
                let mut marked = self.answer_marked;
                let tail = Line::plain(markdown.tail());
                // An empty tail has no line to mark, and nothing to show.
                blocks::answer(vec![tail], &mut marked)
                    .pop()
                    .unwrap_or_default()
            }
            Some(Stream::Thinking(pending)) => blocks::thinking(pending),
            None => return Vec::new(),
        };
        if line.width() == 0 {
            return Vec::new();
        }
        wrap(&line, width)
    }

    /// The steers the run has not taken, above the editor.
    fn queue(&self, width: usize) -> Vec<Line> {
        self.queued
            .iter()
            .flat_map(|steer| blocks::queued(steer))
            .flat_map(|line| wrap(&line, width))
            .collect()
    }

    fn status(&self) -> Line {
        let aborting = self.run.as_ref().is_some_and(|run| run.aborting);
        let (state, hint) = if aborting {
            (" Aborting…", "")
        } else {
            (" Working…", " (Esc to abort)")
        };
        Line::new(vec![
            Span::new(card::spinner(self.spinner), Style::of(Role::Accent)),
            Span::new(state, Style::of(Role::Muted)),
            Span::new(hint, Style::of(Role::Dim)),
        ])
    }

    fn bottom_line(&self, width: usize) -> Line {
        if self.quit_armed {
            footer::notice("Press Ctrl+C again to quit", width)
        } else {
            self.footer.line(width)
        }
    }
}

fn rule(width: usize) -> Line {
    Line::styled(&"─".repeat(width), Style::of(Role::Muted))
}
