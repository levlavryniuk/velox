//! Asking the user things before there is a Core to run a session: the setup wizard's dialogs.
//!
//! A [`Prompter`] draws one dialog at a time at the bottom of the terminal, the way the TUI does,
//! and leaves what was said (the answers, a sign-in page, a notice) in scrollback above it.

use std::future::Future;
use std::io::{self, Write};

use crossterm::event::{Event as Input, KeyEvent, KeyEventKind};
use futures_util::StreamExt;
use velox_engine::{Cancel, DialogRequest, ModelChoice, ModelRef, Selection, Ui, UiEvent};
use velox_protocol::{Answer, Dialog, LoginNotice, NotifyLevel, ThinkingLevel};

use crate::app::Action;
use crate::blocks;
use crate::dialog::{Dialog as ModelDialog, Outcome as ModelOutcome};
use crate::footer;
use crate::geometry::{Cursor, Live, Size};
use crate::inline::Inline;
use crate::keymap::{self, DialogAction, Key, KeyAction, Keymap, Reaction};
use crate::picker::View;
use crate::plugin_dialog::{self, Form, Outcome as FormOutcome};
use crate::style::{Line, Role, Span, Style};
use crate::terminal::{RawMode, StdTerminal};
use crate::theme::{BundledTheme, Theme};
use crate::tui::Terminal;

/// The thinking level the level picker starts at when nothing says otherwise.
const DEFAULT_LEVEL: ThinkingLevel = ThinkingLevel::Medium;

/// A question being worked on: it takes keys, and ends in an answer or a cancel.
trait Widget {
    /// What the user gives when they are done.
    type Done;

    fn key(&mut self, key: KeyEvent, width: usize, keymap: &Keymap) -> Step<Self::Done>;
    fn paste(&mut self, text: &str);
    fn view(&self, width: usize, height: usize, keymap: &Keymap) -> View;
}

enum Step<T> {
    Open,
    Done(T),
    Cancelled,
}

impl Widget for Box<dyn Form> {
    type Done = Answer;

    fn key(&mut self, key: KeyEvent, width: usize, keymap: &Keymap) -> Step<Answer> {
        match self.handle(key, width, keymap) {
            // There is no conversation behind a prompter to scroll.
            FormOutcome::Open | FormOutcome::Scrolled(_) => Step::Open,
            FormOutcome::Answered(answer) => Step::Done(answer),
            FormOutcome::Cancelled => Step::Cancelled,
        }
    }

    fn paste(&mut self, text: &str) {
        Form::paste(&mut **self, text);
    }

    /// The form, and under it what the TUI says in the footer's place, which a prompter has not.
    fn view(&self, width: usize, height: usize, keymap: &Keymap) -> View {
        let mut view = Form::view(&**self, width, height, "", keymap);
        let notice = self.notice(keymap);
        view.rows
            .extend(notice.map(|notice| footer::notice(&notice, width)));
        view
    }
}

/// The model picker and, for a model that reasons at several levels, the level picker after it:
/// what is chosen here is the default a session starts from, so the level is part of it.
struct ModelChoosing {
    dialog: ModelDialog,
    choices: Vec<ModelChoice>,
    /// The level the level picker starts from, when the model supports it.
    in_use: ThinkingLevel,
}

impl ModelChoosing {
    /// The level picker for `model`, when it reasons at several levels.
    fn level_picker(&self, model: &ModelRef) -> Option<ModelDialog> {
        let levels = levels_of(&self.choices, model);
        (levels.len() > 1).then(|| {
            let start = self.in_use.clamped_to(levels);
            ModelDialog::levels(levels, start, Some(model.clone()))
        })
    }
}

/// The thinking levels `model` supports among `choices`; none for one that is not there.
fn levels_of<'a>(choices: &'a [ModelChoice], model: &ModelRef) -> &'a [ThinkingLevel] {
    choices
        .iter()
        .find(|choice| choice.reference == *model)
        .map_or(&[][..], |choice| choice.model.thinking_levels.as_slice())
}

impl Widget for ModelChoosing {
    /// The model, and the level the user chose for it when it has several to choose among.
    type Done = (ModelRef, Option<ThinkingLevel>);

    fn key(&mut self, key: KeyEvent, _width: usize, keymap: &Keymap) -> Step<Self::Done> {
        match self.dialog.handle(key, keymap) {
            ModelOutcome::Chose(Action::SetModel { model, level: None }) => {
                match self.level_picker(&model) {
                    Some(levels) => {
                        self.dialog = levels;
                        Step::Open
                    }
                    None => Step::Done((model, None)),
                }
            }
            ModelOutcome::Chose(Action::SetModel { model, level }) => Step::Done((model, level)),
            ModelOutcome::Closed => Step::Cancelled,
            // The dialog is only ever built for a model, and no other outcome comes of it.
            ModelOutcome::Open
            | ModelOutcome::Next(_)
            | ModelOutcome::Chose(_)
            | ModelOutcome::Meanwhile(_)
            | ModelOutcome::Amend { .. } => Step::Open,
        }
    }

    fn paste(&mut self, text: &str) {
        self.dialog.paste(text);
    }

    fn view(&self, width: usize, height: usize, keymap: &Keymap) -> View {
        self.dialog.view(width, height, keymap)
    }
}

/// The bundled themes to choose from, as `/theme` puts them.
struct ThemeChoosing(ModelDialog);

impl Widget for ThemeChoosing {
    type Done = &'static BundledTheme;

    fn key(&mut self, key: KeyEvent, _width: usize, keymap: &Keymap) -> Step<Self::Done> {
        match self.0.handle(key, keymap) {
            ModelOutcome::Chose(Action::SetTheme(theme)) => Step::Done(theme),
            ModelOutcome::Closed => Step::Cancelled,
            // The dialog is only ever built for a theme, and no other outcome comes of it.
            ModelOutcome::Open
            | ModelOutcome::Next(_)
            | ModelOutcome::Chose(_)
            | ModelOutcome::Meanwhile(_)
            | ModelOutcome::Amend { .. } => Step::Open,
        }
    }

    fn paste(&mut self, text: &str) {
        self.0.paste(text);
    }

    fn view(&self, width: usize, height: usize, keymap: &Keymap) -> View {
        self.0.view(width, height, keymap)
    }
}

/// The terminal, put to use for asking questions one after another.
pub struct Prompter<T, W> {
    terminal: T,
    screen: Inline<W>,
    keymap: Keymap,
    /// Keeps the terminal in the mode the dialogs need, when this prompter put it there.
    _raw_mode: Option<RawMode>,
}

impl Prompter<StdTerminal, io::Stdout> {
    /// Takes over the process's terminal until the prompter is dropped, with the keys `keymap`
    /// has.
    ///
    /// # Errors
    ///
    /// Returns the error when the terminal cannot be set up.
    pub fn open(keymap: Keymap) -> io::Result<Self> {
        let raw_mode = RawMode::enter()?;
        let (width, height) = crossterm::terminal::size()?;
        let size = Size { width, height };
        Ok(Self::build(
            StdTerminal::new(),
            io::stdout(),
            size,
            keymap,
            Some(raw_mode),
        ))
    }
}

impl<T: Terminal, W: Write> Prompter<T, W> {
    /// A prompter on any `terminal` and `out`, for a screen of `size`, with the keys `keymap`
    /// has; tests give it a scripted keyboard and an emulator.
    pub fn with(terminal: T, out: W, size: Size, keymap: Keymap) -> Self {
        Self::build(terminal, out, size, keymap, None)
    }

    fn build(terminal: T, out: W, size: Size, keymap: Keymap, raw_mode: Option<RawMode>) -> Self {
        Self {
            terminal,
            screen: Inline::new(out, size, Theme::default()),
            keymap,
            _raw_mode: raw_mode,
        }
    }

    /// Puts `dialog` to the user. `None` when they give up, or at once for a kind the TUI does
    /// not draw. What they answered stays above, so the conversation reads back as questions and
    /// answers; a secret is not repeated.
    ///
    /// # Errors
    ///
    /// Returns the error when the terminal fails.
    pub async fn ask(&mut self, dialog: &Dialog) -> io::Result<Option<Answer>> {
        let Some(form) = plugin_dialog::form(dialog) else {
            return Ok(None);
        };
        let answer = self.drive(form).await?;
        if let Some(answer) = &answer
            && let Some(line) = answered_line(dialog, answer)
        {
            self.say(&[line])?;
        }
        Ok(answer)
    }

    /// Has the user choose among `choices`, and the thinking level when the model they pick has
    /// several. The cursor starts on the model `current` names, if it is among them. `None` when
    /// the user gives up or there is nothing to choose from.
    ///
    /// # Errors
    ///
    /// Returns the error when the terminal fails.
    pub async fn choose_model(
        &mut self,
        choices: Vec<ModelChoice>,
        current: Option<Selection>,
    ) -> io::Result<Option<Selection>> {
        let Some(first) = choices.first() else {
            return Ok(None);
        };
        let start = current.unwrap_or_else(|| Selection {
            model: first.reference.clone(),
            level: DEFAULT_LEVEL,
        });
        let Some(dialog) = ModelDialog::models(&choices, &start.model) else {
            return Ok(None);
        };
        let choosing = ModelChoosing {
            dialog,
            choices: choices.clone(),
            in_use: start.level,
        };
        let Some((model, level)) = self.drive(choosing).await? else {
            return Ok(None);
        };
        let supported = levels_of(&choices, &model);
        let level = level.unwrap_or(start.level).clamped_to(supported);
        self.say(&[blocks::notice(&format!(
            "Model: {model} ({})",
            level.name()
        ))])?;
        Ok(Some(Selection { model, level }))
    }

    /// Has the user choose among the bundled themes, with the one `current` is built on under
    /// the cursor and every theme shown with `current`'s overrides. `None` when the user gives
    /// up. Nothing is saved or applied here: that is for [`Theme::pin`].
    ///
    /// # Errors
    ///
    /// Returns the error when the terminal fails.
    pub async fn choose_theme(
        &mut self,
        current: &Theme,
    ) -> io::Result<Option<&'static BundledTheme>> {
        self.drive(ThemeChoosing(ModelDialog::themes(current)))
            .await
    }

    /// Runs `work` while the user is shown and asked what the plugins it talks to show and ask,
    /// which arrive on `ui`. Esc, when no dialog is open to take it, cancels `cancel`, which ends
    /// `work`: for waiting on something that has no dialog, such as a browser sign-in.
    ///
    /// A page to sign in at goes above the dialogs and is opened in the browser too, which is no
    /// use to a user who has no browser here, so it stays on screen. A dialog is taken off the
    /// screen if `work` ends while it is open, as when the browser finished the sign-in. A
    /// dialog's timeout is not enforced: a user filling in a login is not on the clock. Statuses
    /// and widgets have no place before a session and are dropped.
    ///
    /// # Errors
    ///
    /// Returns the error when the terminal fails.
    pub async fn serve<R>(
        &mut self,
        ui: &mut Ui,
        cancel: &Cancel,
        work: impl Future<Output = R>,
    ) -> io::Result<R> {
        tokio::pin!(work);
        loop {
            tokio::select! {
                done = &mut work => {
                    while let Some(event) = ui.try_next() {
                        self.show_or_let_go(event)?;
                    }
                    return Ok(done);
                }
                event = ui.next() => {
                    let UiEvent::Ask(request) = event else {
                        self.show_or_let_go(event)?;
                        continue;
                    };
                    if let Some(done) = self.answer_while(request, &mut work).await? {
                        return Ok(done);
                    }
                }
                interrupted = self.interrupted(), if !cancel.is_cancelled() => {
                    interrupted?;
                    cancel.cancel();
                }
            }
        }
    }

    /// Puts the dialog of `request` to the user while `work` goes on. `Some` when `work` ended
    /// first, and the dialog went with it.
    async fn answer_while<R>(
        &mut self,
        mut request: DialogRequest,
        work: &mut (impl Future<Output = R> + Unpin),
    ) -> io::Result<Option<R>> {
        request.mark_shown();
        let dialog = request.dialog.clone();
        let answered = tokio::select! {
            done = work => {
                self.screen.erase_live()?;
                return Ok(Some(done));
            }
            answered = self.ask(&dialog) => answered?,
        };
        match answered {
            Some(answer) => request.answer(answer),
            None => request.cancel(),
        }
        Ok(None)
    }

    /// Shows an event that is not a question; a question is let go unshown, for there is nobody
    /// waiting to answer it, and one that was never going to be shown is passed over.
    fn show_or_let_go(&mut self, event: UiEvent) -> io::Result<()> {
        match event {
            UiEvent::Notify { level, text, .. } => self.notify(level, &text),
            UiEvent::Login { notice, .. } => self.show_login(&notice),
            UiEvent::Ask(request) => {
                drop(request);
                Ok(())
            }
            UiEvent::Status { .. } | UiEvent::Widget { .. } | UiEvent::Unshown { .. } => Ok(()),
        }
    }

    /// Resolves when the user gives up with the key the keymap has for it (Esc or Ctrl+C unless
    /// they changed it), or the keyboard is gone; every other key is ignored. For waiting on something that has no dialog to take keys, such as a browser
    /// sign-in.
    ///
    /// # Errors
    ///
    /// Returns the error when the terminal fails.
    pub async fn interrupted(&mut self) -> io::Result<()> {
        while let Some(input) = self.terminal.next().await {
            match input? {
                Input::Key(key) if self.is_cancel(key) => break,
                Input::Resize(width, height) => self.screen.resize(Size { width, height }),
                Input::Key(_)
                | Input::Paste(_)
                | Input::FocusGained
                | Input::FocusLost
                | Input::Mouse(_) => {}
            }
        }
        Ok(())
    }

    /// Whether `key` gives up on a wait that has no question to answer.
    fn is_cancel(&self, key: KeyEvent) -> bool {
        key.kind != KeyEventKind::Release
            && self
                .keymap
                .route(keymap::WAITING, Key::from_event(key), |action| {
                    if let KeyAction::Dialog(DialogAction::Cancel) = action {
                        Reaction::Acts(())
                    } else {
                        // The chain holds no other Focus.
                        Reaction::Declines
                    }
                })
                .is_some()
    }

    /// Writes `text` above the dialogs, as something done or to know.
    ///
    /// # Errors
    ///
    /// Returns the error when the terminal fails.
    pub fn note(&mut self, text: &str) -> io::Result<()> {
        self.say(&[blocks::notice(text)])
    }

    fn notify(&mut self, level: NotifyLevel, text: &str) -> io::Result<()> {
        let line = match level {
            NotifyLevel::Info => blocks::notice(text),
            NotifyLevel::Warning => blocks::warning(text),
            NotifyLevel::Error => blocks::failure(text),
        };
        self.say(&[line])
    }

    fn show_login(&mut self, notice: &LoginNotice) -> io::Result<()> {
        self.say(&blocks::login(notice))?;
        if let LoginNotice::AuthUrl { url, .. } = notice
            && let Err(error) = self.terminal.open(url)
        {
            let warning = blocks::warning(&format!("could not open the browser: {error}"));
            self.say(&[warning])?;
        }
        Ok(())
    }

    fn say(&mut self, lines: &[Line]) -> io::Result<()> {
        self.screen.present(
            lines,
            &Live {
                rows: Vec::new(),
                cursor: None,
            },
        )
    }

    /// Shows `widget` and feeds it keys until it is done, then takes it off the screen.
    async fn drive<D: Widget>(&mut self, mut widget: D) -> io::Result<Option<D::Done>> {
        let done = loop {
            self.draw(&widget)?;
            let Some(input) = self.terminal.next().await else {
                break None;
            };
            match input? {
                Input::Key(key) if key.kind == KeyEventKind::Release => {}
                Input::Key(key) => {
                    let width = usize::from(self.screen.size().width);
                    match widget.key(key, width, &self.keymap) {
                        Step::Open => {}
                        Step::Done(done) => break Some(done),
                        Step::Cancelled => break None,
                    }
                }
                Input::Paste(text) => widget.paste(&text),
                Input::Resize(width, height) => self.screen.resize(Size { width, height }),
                Input::FocusGained | Input::FocusLost | Input::Mouse(_) => {}
            }
        };
        self.screen.erase_live()?;
        Ok(done)
    }

    fn draw<D: Widget>(&mut self, widget: &D) -> io::Result<()> {
        let size = self.screen.size();
        let view = widget.view(
            usize::from(size.width),
            usize::from(size.height),
            &self.keymap,
        );
        self.screen.present(
            &[],
            &Live {
                rows: view.rows,
                cursor: Some(Cursor {
                    row: view.cursor_row,
                    col: view.cursor_col,
                }),
            },
        )
    }
}

/// The line that records what the user answered, or none for a secret.
fn answered_line(dialog: &Dialog, answer: &Answer) -> Option<Line> {
    let said = match (dialog, answer) {
        (Dialog::Select { options, .. }, Answer::Select { index }) => options.get(*index)?.clone(),
        (Dialog::Confirm { .. }, Answer::Confirm { confirmed }) => {
            if *confirmed { "yes" } else { "no" }.to_owned()
        }
        (Dialog::Input { .. }, Answer::Input { text }) => text.clone(),
        (
            Dialog::Secret { .. }
            | Dialog::Select { .. }
            | Dialog::Confirm { .. }
            | Dialog::Input { .. }
            | Dialog::Questionnaire { .. },
            _,
        ) => return None,
    };
    Some(Line::new(vec![
        Span::new(&format!("{}: ", dialog.title()), Style::of(Role::Muted)),
        Span::new(&said, Style::PLAIN),
    ]))
}
