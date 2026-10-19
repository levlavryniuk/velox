//! What the TUI is showing and doing: the conversation so far, the run in progress, and the
//! editor, as a state machine that turns Core events and keys into lines.
//!
//! Finished lines queue up in `commits` for the screen to write into scrollback. The rest of
//! the state is the *live area*, rebuilt on demand by [`App::live`].

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use velox_core::{Event, RunOutcome};
use velox_protocol::Message;

use crate::blocks;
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

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub(crate) struct App {
    footer: Footer,
    editor: Editor,
    stream: Option<Stream>,
    /// Lines waiting to go into scrollback.
    commits: Vec<Line>,
    /// The kind of the last block committed.
    last: Option<Kind>,
    running: bool,
    spinner: usize,
    /// Ctrl+C was pressed and a second one now quits.
    quit_armed: bool,
}

impl App {
    /// A TUI that starts by showing the `history` of a resumed session and the Core's
    /// `warnings`.
    pub(crate) fn new(footer: Footer, history: &[Message], warnings: &[String]) -> Self {
        let editor = Editor::with_history(history.iter().filter_map(|message| match message {
            Message::User { text } => Some(text.clone()),
            Message::Assistant(_) | Message::ToolResult { .. } => None,
        }));
        let mut app = Self {
            footer,
            editor,
            stream: None,
            commits: Vec::new(),
            last: None,
            running: false,
            spinner: 0,
            quit_armed: false,
        };
        for message in history {
            app.replay(message);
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
        self.running
    }

    /// Advances the spinner.
    pub(crate) fn tick(&mut self) {
        self.spinner = self.spinner.wrapping_add(1);
    }

    /// The Core refused the text that was submitted.
    pub(crate) fn submit_failed(&mut self, reason: &str) {
        self.running = false;
        self.commit(Kind::Notice, vec![blocks::failure(reason)]);
    }

    pub(crate) fn on_key(&mut self, key: KeyEvent, width: usize) -> Option<Action> {
        if key.kind == KeyEventKind::Release {
            return None;
        }
        let was_armed = std::mem::take(&mut self.quit_armed);
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return self.on_ctrl_c(was_armed);
        }
        if self.running && Editor::submits(key) {
            return None;
        }
        let text = self.editor.handle(key, width)?;
        self.commit(Kind::User, blocks::user(&text));
        self.running = true;
        self.spinner = 0;
        Some(Action::Submit(text))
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
            Event::RunStart
            | Event::ToolProgress { .. }
            | Event::MessageEnd(Message::User { .. } | Message::ToolResult { .. }) => {}
            Event::ToolStart(call) => {
                self.end_stream();
                self.commit(Kind::Tool, vec![blocks::tool_call(&call)]);
            }
            Event::ToolEnd { result, .. } => {
                if result.is_error {
                    self.commit(Kind::Tool, vec![blocks::tool_failure(&result)]);
                }
            }
            Event::RunEnd(outcome) => {
                self.end_stream();
                self.running = false;
                if let RunOutcome::Failed(error) = outcome {
                    self.commit(Kind::Notice, vec![blocks::failure(&error.to_string())]);
                }
            }
        }
    }

    /// Adds a message of the session's history to scrollback, as the run that made it showed it.
    fn replay(&mut self, message: &Message) {
        match message {
            Message::User { text } => self.commit(Kind::User, blocks::user(text)),
            Message::Assistant(answer) => {
                self.commit(Kind::Assistant, render_all(&answer.text()));
                for call in answer.tool_calls() {
                    self.commit(Kind::Tool, vec![blocks::tool_call(call)]);
                }
                if let Some(usage) = &answer.usage {
                    self.footer.record(usage);
                }
            }
            Message::ToolResult { result, .. } if result.is_error => {
                self.commit(Kind::Tool, vec![blocks::tool_failure(result)]);
            }
            Message::ToolResult { .. } => {}
        }
    }

    fn stream_answer(&mut self, delta: &str) {
        let mut markdown = match self.stream.take() {
            Some(Stream::Answer(markdown)) => markdown,
            other => {
                self.stream = other;
                self.end_stream();
                MarkdownStream::new()
            }
        };
        let lines = markdown.push(delta);
        self.stream = Some(Stream::Answer(markdown));
        self.commit(Kind::Assistant, lines);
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
            Some(Stream::Answer(markdown)) => self.commit(Kind::Assistant, markdown.finish()),
            Some(Stream::Thinking(rest)) if !rest.is_empty() => {
                self.commit(Kind::Thinking, vec![blocks::thinking(&rest)]);
            }
            Some(Stream::Thinking(_)) | None => {}
        }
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

    /// The live area, top to bottom: the line being streamed, the status, the editor between its
    /// rules, and the footer.
    pub(crate) fn live(&self, width: usize) -> Live {
        let mut rows = self.tail(width);
        if self.running {
            rows.push(self.status());
        }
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
            Some(Stream::Answer(markdown)) => Line::plain(markdown.tail()),
            Some(Stream::Thinking(pending)) => blocks::thinking(pending),
            None => return Vec::new(),
        };
        if line.width() == 0 {
            return Vec::new();
        }
        wrap(&line, width)
    }

    fn status(&self) -> Line {
        let frame = SPINNER
            .get(self.spinner % SPINNER.len())
            .copied()
            .unwrap_or("");
        Line::new(vec![
            Span::new(frame, Style::of(Role::Accent)),
            Span::new(" Working…", Style::of(Role::Muted)),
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
