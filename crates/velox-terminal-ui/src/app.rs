//! What the TUI is showing and doing: the conversation so far, the run in progress, and the
//! editor, as a state machine that turns Core events and keys into lines.
//!
//! Finished lines go into the [`Transcript`]. What is not finished is rebuilt on demand: the
//! [`tail`](App::document) of the conversation, which goes after them, and the
//! [`dock`](App::dock), which stays at the bottom of the screen.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use crossterm::event::{KeyEvent, KeyEventKind};
use velox_engine::{
    Builtin, CommandInfo, CommandKind, Event, Favourite, ModelChoice, ModelRef, Preset, RunOutcome,
    Selection, ToolDisplay, UiEvent, split_command, split_skill_message,
};
use velox_picture::Picture;
use velox_protocol::{
    AuthMethod, Completion, Image, Message, Model, NotifyLevel, TextWithImages, ThinkingLevel,
    ToolCall, ToolResult,
};

use crate::amend;
use crate::blocks;
use crate::card::{self, Card};
use crate::completion::{Completions, Wanted};
use crate::dialog::{Dialog, Outcome};
use crate::editor::Editor;
use crate::footer::{self, Footer};
use crate::geometry::{Cursor, Live};
use crate::graphics::Graphics;
use crate::keymap::{
    self, AppAction, CompletionAction, DraftAction, InputAction, Key, KeyAction, Keymap, Reaction,
    Target, TargetId,
};
use crate::keymap_page::Page;
use crate::markdown::{MarkdownStream, render_all};
use crate::paths::Roots;
use crate::plugin_dialog::{Outcome as PluginOutcome, PluginDialog, Rows};
use crate::program_status::ProgramStatus;
use crate::scroll::Way;
use crate::shown::Shown;
use crate::style::{Line, Role, Span, Style};
use crate::theme::BundledTheme;
use crate::transcript::{Document, Transcript};
use crate::wrap::{wrap, wrap_drawn};

/// What the user asked for that the TUI cannot do itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Action {
    /// Run the agent on this message.
    Submit(TextWithImages),
    /// Steer the run in progress with this message.
    Steer(TextWithImages),
    /// Read an image from the clipboard, for the draft.
    AttachImage,
    /// Abort the run in progress.
    Abort,
    /// Show these lines in the pager.
    Page(Vec<Line>),
    /// `/keymap`: show the keys in effect in the pager.
    ShowKeymap,
    /// `/theme`: put the bundled themes to the user.
    OpenTheme,
    /// Save this bundled theme as the user's, and draw in it from now on.
    SetTheme(&'static BundledTheme),
    /// Edit this draft, which is the whole of what the editor holds, in the user's own editor.
    EditDraft(String),
    /// Scroll the conversation half a screen.
    Scroll(Way),
    /// Put this text on the clipboard.
    Copy(String),
    /// Leave velox.
    Quit,
    /// Run this plugin command with these arguments.
    Command { name: String, args: String },
    /// Tell the plugin command that is running to stop.
    CancelCommand,
    /// `/model`: put the models to the user, to stage one.
    OpenModels,
    /// `/thinking`: put the thinking levels of the model the next message asks for to the user.
    OpenThinking,
    /// `/resume`: put the saved sessions to the user.
    OpenSessions,
    /// `/login`: put the providers that can be logged in to to the user.
    OpenLogin,
    /// `/logout`: put the providers that have a credential to the user.
    OpenLogout,
    /// Log in to this provider this way.
    Login {
        provider: String,
        method: AuthMethod,
    },
    /// Forget the credential of this provider.
    Logout(String),
    /// Enable the plugin of this preset in the config, load it, and log in to its provider.
    Enable(Preset),
    /// `/new`: start a new session.
    NewSession,
    /// `/reload`: load the config and the plugins again.
    Reload,
    /// Stage this model for the next message, at this thinking level or the one it would use.
    SetModel {
        model: ModelRef,
        level: Option<ThinkingLevel>,
    },
    /// Stage this thinking level for the next message.
    SetThinking(ThinkingLevel),
    /// Stage the next or the previous favourite model for the next message.
    CycleModel(Direction),
    /// Stage the next thinking level the model of the next message supports.
    CycleThinking,
    /// Mark this model as a favourite, or take the mark off, with the models still open.
    ToggleFavourite(ModelRef),
    /// Open the saved session with this id.
    Resume(String),
    /// `/amend`: put the user messages to the user.
    OpenAmend,
    /// Replace the user message with this number by this one and run again from it.
    Amend {
        index: usize,
        message: TextWithImages,
    },
}

/// Which way cycling goes through a list that wraps round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    Next,
    Previous,
}

/// The kinds of block in the conversation; blocks of different kinds are set apart by a blank
/// line.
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
    /// Where `@` paths start from.
    roots: Roots,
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
    /// The finished lines of the conversation.
    transcript: Transcript,
    /// The kind of the last block committed.
    last: Option<Kind>,
    /// The run in progress, if any.
    run: Option<Run>,
    /// What velox is doing while no run is in progress: how the last one left it.
    resting: ProgramStatus,
    /// Steers sent to the run that it has not taken yet, oldest first.
    queued: Vec<TextWithImages>,
    spinner: usize,
    /// The keybindings in effect.
    keymap: Arc<Keymap>,
    /// Why the keymap in use is not the one the file describes, when a reload of it failed.
    keymap_failure: Option<String>,
    /// The key actions that need a second press and have had their first.
    armed: Armed,
    /// Draft cleared by the first clear-or-quit press, restored if the next press quits.
    quit_draft: Option<TextWithImages>,
    /// The commands the user can type, for completion and for telling a command from a prompt.
    commands: Vec<CommandInfo>,
    /// A choice put to the user, which has the editor's place until it is answered.
    dialog: Option<Dialog>,
    /// What plugins asked the user and is not answered yet, oldest first. The first has the
    /// editor's place, once no choice of the TUI's own is open.
    plugin_dialogs: VecDeque<PluginDialog>,
    /// What plugins show: statuses in the footer, widgets above the queued steers.
    shown: Shown,
    /// The candidates for what is being typed after a slash.
    completion: Option<Completions>,
    /// What the TUI wants completed, which the loop looks for once typing pauses.
    wanted: Option<Wanted>,
    /// The editor text whose completion the user dismissed, which stays dismissed until the
    /// text changes.
    dismissed: Option<String>,
    /// The plugin command that is running, if any.
    commanding: Option<String>,
    /// The user message the editor is editing, by its number, while the user amends.
    amending: Option<usize>,
    /// While the draft is in the user's own editor: the steers that came back meanwhile, oldest
    /// first. The editor's text is not ours to change until the edit is over.
    external_edit: Option<Vec<TextWithImages>>,
}

/// The key actions that act on their second consecutive fresh press, and have had the first.
#[derive(Debug, Clone, Copy, Default)]
struct Armed {
    /// Clear-or-quit has cleared, and the next one quits.
    quit: bool,
    /// Amend was pressed on an idle, empty draft, and the next one opens the Amend picker.
    amend: bool,
}

/// A key being handled, and what was armed before it.
#[derive(Debug, Clone, Copy)]
struct Press {
    /// Whether the key is a fresh press and not an auto-repeat. A repeat acts like a press, but
    /// neither counts towards a second press nor takes the first away.
    fresh: bool,
    armed: Armed,
}

impl App {
    /// A TUI that shows nothing yet; [`App::restart`] shows a resumed session. `plugins` are the
    /// loaded plugins in config order, which is the order their statuses and widgets are shown in.
    pub(crate) fn new(
        keymap: Keymap,
        roots: Roots,
        footer: Footer,
        commands: Vec<CommandInfo>,
        plugins: Vec<String>,
    ) -> Self {
        Self {
            keymap: Arc::new(keymap),
            keymap_failure: None,
            roots,
            footer,
            editor: Editor::default(),
            stream: None,
            answer_marked: false,
            cards: Vec::new(),
            last_output: None,
            transcript: Transcript::default(),
            last: None,
            run: None,
            resting: ProgramStatus::Idle,
            queued: Vec::new(),
            spinner: 0,
            armed: Armed::default(),
            quit_draft: None,
            commands,
            dialog: None,
            plugin_dialogs: VecDeque::new(),
            shown: Shown::new(plugins),
            completion: None,
            wanted: None,
            dismissed: None,
            commanding: None,
            amending: None,
            external_edit: None,
        }
    }

    /// Forgets the conversation on show and shows `history` in its place: a new session has none,
    /// and a resumed one brings its own.
    pub(crate) fn restart(&mut self, history: &[Message], displays: &HashMap<String, ToolDisplay>) {
        self.stream = None;
        self.answer_marked = false;
        self.cards.clear();
        self.last_output = None;
        self.transcript.clear();
        self.last = None;
        self.run = None;
        self.resting = ProgramStatus::Idle;
        self.queued.clear();
        self.dialog = None;
        self.amending = None;
        self.armed.amend = false;
        self.armed.quit = false;
        self.quit_draft = None;
        self.editor = Editor::with_history(history.iter().filter_map(Message::user_text));
        self.refresh_completion();
        self.footer.reset_usage();
        let mut calls = HashMap::new();
        for message in history {
            self.replay(message, &mut calls, displays);
        }
    }

    /// Wraps the conversation to `width`, which [`document`](Self::document) is then at, with
    /// images as `graphics` draws them.
    pub(crate) fn fit_transcript(&mut self, width: usize, graphics: &mut Graphics) {
        self.transcript.fit(width, graphics);
    }

    /// The finished lines of the conversation, as the blocks made them.
    pub(crate) fn transcript(&self) -> &[Line] {
        self.transcript.lines()
    }

    /// The complete unsent draft, including the contents of large pastes and its images.
    pub(crate) fn draft(&self) -> TextWithImages {
        self.editor.draft()
    }

    /// Restores an unsent draft into the main editor.
    pub(crate) fn restore_draft(&mut self, draft: TextWithImages) {
        self.editor.load(draft);
        self.refresh_completion();
    }

    /// An image was read from the clipboard: it is attached to the draft, at the cursor.
    pub(crate) fn attach_image(&mut self, picture: Picture) {
        self.armed.quit = false;
        self.quit_draft = None;
        self.editor.attach(Image { data: picture.png });
        self.refresh_completion();
    }

    /// Whether a run is in progress.
    pub(crate) fn is_running(&self) -> bool {
        self.run.is_some()
    }

    /// What velox is doing, as the terminal is told it.
    pub(crate) fn program_status(&self) -> ProgramStatus {
        if !self.plugin_dialogs.is_empty() {
            ProgramStatus::Blocked
        } else if self.is_running() {
            ProgramStatus::Working
        } else {
            self.resting
        }
    }

    /// Whether something is going on that the spinner shows, or that has to be looked at again
    /// soon: a question to a user who may run out of time.
    pub(crate) fn needs_spinner(&self) -> bool {
        self.is_running() || self.commanding.is_some() || !self.plugin_dialogs.is_empty()
    }

    /// The plugin command `name` is running.
    pub(crate) fn command_started(&mut self, name: &str) {
        self.commanding = Some(name.to_owned());
        self.spinner = 0;
    }

    /// The running plugin command ended, failing with `failure` if it did.
    pub(crate) fn command_finished(&mut self, failure: Option<String>) {
        self.commanding = None;
        if let Some(failure) = failure {
            self.fail(&failure);
        }
    }

    /// Advances the spinner, and ends the questions that ran out of time or that nobody waits
    /// for any more.
    pub(crate) fn tick(&mut self) {
        self.spinner = self.spinner.wrapping_add(1);
        self.sync_plugin_dialogs();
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
        let action = self.handle_key(key, width);
        if key.kind == KeyEventKind::Press && !self.armed.quit {
            self.quit_draft = None;
        }
        self.sync_plugin_dialogs();
        action
    }

    fn handle_key(&mut self, key: KeyEvent, width: usize) -> Option<Action> {
        if key.kind == KeyEventKind::Release {
            return None;
        }
        let fresh = key.kind == KeyEventKind::Press;
        let armed = if fresh {
            std::mem::take(&mut self.armed)
        } else {
            self.armed
        };
        if self.dialog.is_some() {
            return self.on_dialog_key(key);
        }
        if !self.plugin_dialogs.is_empty() {
            return self.on_plugin_dialog_key(key, width);
        }
        self.on_draft_key(key, Press { fresh, armed }, width)
    }

    /// A key for the main draft: looked up through the Focuses that have it, innermost first,
    /// and typed when none of them takes it.
    fn on_draft_key(&mut self, key: KeyEvent, press: Press, width: usize) -> Option<Action> {
        let keymap = Arc::clone(&self.keymap);
        let chain = keymap::main_draft(self.completion.is_some());
        let routed = keymap.route(chain, Key::from_event(key), |action| {
            self.perform(action, press, width)
        });
        if let Some(action) = routed {
            return action;
        }
        if let Some(typed) = Key::typed(key) {
            self.editor.type_char(typed);
            self.refresh_completion();
        }
        None
    }

    /// Carries out `action`, which declines when there is nothing for it to do.
    fn perform(
        &mut self,
        action: KeyAction,
        press: Press,
        width: usize,
    ) -> Reaction<Option<Action>> {
        match action {
            KeyAction::Completion(action) => self.perform_completion(action),
            KeyAction::Draft(action) => self.perform_draft(action, press, width),
            KeyAction::Input(action) => Reaction::Acts(self.edit(action, width)),
            KeyAction::App(action) => self.perform_app(action, press),
            KeyAction::Conversation(action) => Reaction::Acts(Some(Action::Scroll(action.way()))),
            // Questions have Focuses of their own, which the main draft's chain never walks.
            KeyAction::ModelPicker(_)
            | KeyAction::Picker(_)
            | KeyAction::Confirm(_)
            | KeyAction::Questionnaire(_)
            | KeyAction::Dialog(_) => Reaction::Declines,
        }
    }

    fn perform_completion(&mut self, action: CompletionAction) -> Reaction<Option<Action>> {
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
            CompletionAction::AcceptCommandName => return Reaction::Declines,
        }
        Reaction::Acts(None)
    }

    fn move_completion(&mut self, step: isize) {
        if let Some(completion) = &mut self.completion {
            completion.move_by(step);
        }
    }

    fn perform_draft(
        &mut self,
        action: DraftAction,
        press: Press,
        width: usize,
    ) -> Reaction<Option<Action>> {
        let acted = match action {
            DraftAction::ExternalEditor => {
                return Reaction::Acts(Some(Action::EditDraft(self.editor.draft().text)));
            }
            DraftAction::AttachImage => return Reaction::Acts(Some(Action::AttachImage)),
            DraftAction::Amend => return self.amend_key(press),
            DraftAction::HistoryPrev => self.editor.recall_older_from_top(width),
            DraftAction::HistoryNext => self.editor.recall_newer_from_bottom(width),
        };
        if !acted {
            return Reaction::Declines;
        }
        self.refresh_completion();
        Reaction::Acts(None)
    }

    /// While amending, leaves amending. With nothing going on and an empty editor, a second key
    /// right after the first opens the amend picker. Anything else is not for it.
    fn amend_key(&mut self, press: Press) -> Reaction<Option<Action>> {
        if self.amending.is_some() {
            self.leave_amending();
            return Reaction::Acts(None);
        }
        let idle = self.run.is_none() && self.commanding.is_none();
        if !idle || !self.editor.text().is_empty() {
            return Reaction::Declines;
        }
        if press.fresh && press.armed.amend {
            return Reaction::Acts(Some(Action::OpenAmend));
        }
        self.armed.amend |= press.fresh;
        Reaction::Acts(None)
    }

    fn perform_app(&mut self, action: AppAction, press: Press) -> Reaction<Option<Action>> {
        match action {
            AppAction::ClearOrQuit => Reaction::Acts(self.clear_or_quit(press)),
            AppAction::Interrupt => self.interrupt(),
            AppAction::PageToolOutput => match self.last_output.clone() {
                Some(output) => Reaction::Acts(Some(Action::Page(output))),
                None => Reaction::Declines,
            },
            AppAction::OpenModels => Reaction::Acts(Some(Action::OpenModels)),
            AppAction::OpenThinking => Reaction::Acts(Some(Action::OpenThinking)),
            AppAction::CycleModelNext => Reaction::Acts(Some(Action::CycleModel(Direction::Next))),
            AppAction::CycleModelPrev => {
                Reaction::Acts(Some(Action::CycleModel(Direction::Previous)))
            }
            AppAction::CycleThinking => Reaction::Acts(Some(Action::CycleThinking)),
            AppAction::Bound(id) => self.perform_bound(id),
        }
    }

    /// Carries out the key the user bound to a target. It always acts: a target that cannot be
    /// reached right now is said so, and the key goes no further.
    fn perform_bound(&mut self, id: TargetId) -> Reaction<Option<Action>> {
        let Some(target) = self.keymap.target(id).cloned() else {
            return Reaction::Declines;
        };
        Reaction::Acts(match target {
            Target::Command { name, args } => self.run_command(&name, &args),
            Target::Model { model, level } => Some(Action::SetModel { model, level }),
            Target::Thinking(level) => Some(Action::SetThinking(level)),
        })
    }

    /// Runs the Command `name` as if `/name args` had been submitted, except that the editor and
    /// its history are left as they are, and amending goes on.
    fn run_command(&mut self, name: &str, args: &str) -> Option<Action> {
        let Some(info) = self.commands.iter().find(|command| command.name == name) else {
            self.notice(&format!(
                "/{name} is not available: no plugin or skill has it right now"
            ));
            return None;
        };
        let text = format!("/{name} {args}");
        let text = text.trim_end().to_owned();
        match info.kind {
            CommandKind::Skill => Some(self.send(TextWithImages::new(text))),
            CommandKind::Plugin | CommandKind::Reserved(_) => self.command(&text),
        }
    }

    /// The draft is in the user's own editor, which has the terminal. The run and the plugins go
    /// on meanwhile, but nothing they bring is for the editor's text or for the user's eyes
    /// until [`App::end_external_edit`]: steers that come back are held, and questions wait to
    /// be put.
    pub(crate) fn begin_external_edit(&mut self) {
        self.external_edit = Some(Vec::new());
    }

    /// The user's own editor handed back `text` as the draft. It is only a draft: nothing is
    /// submitted, and amending, if the user was, goes on.
    pub(crate) fn edited_externally(&mut self, text: &str) {
        self.editor.replace(text);
        self.refresh_completion();
    }

    /// The user's own editor is done, and the draft is as it is to be. The steers that came back
    /// meanwhile are put before it, as they would have been, and the questions that came are put
    /// to the user now.
    pub(crate) fn end_external_edit(&mut self) {
        let held = self.external_edit.take().unwrap_or_default();
        self.return_steers(held);
        self.sync_plugin_dialogs();
    }

    /// Applies an editing action to the editor, which may submit what was typed.
    fn edit(&mut self, action: InputAction, width: usize) -> Option<Action> {
        let submitted = self.editor.apply(action, width);
        self.refresh_completion();
        submitted.map(|text| self.submitted(text))
    }

    /// What `text`, which the user submitted, asks for: to amend, to run a command, to steer the
    /// run, or to start one.
    fn submitted(&mut self, message: TextWithImages) -> Action {
        // Whatever it looks like, text submitted while amending is the edited message, not a
        // command.
        if let Some(index) = self.amending.take() {
            return Action::Amend { index, message };
        }
        if let Some(action) = self.command(&message.text) {
            return action;
        }
        self.send(message)
    }

    /// Says `message` to the model: as a steer while a run goes on, else as the message that
    /// starts one.
    fn send(&mut self, message: TextWithImages) -> Action {
        if self.is_running() {
            self.queued.push(message.clone());
            return Action::Steer(message);
        }
        let shown = self.as_typed(&message.text);
        self.commit(Kind::User, blocks::user(&shown));
        self.start_run();
        Action::Submit(message)
    }

    /// A run begins whose input is on screen already.
    fn start_run(&mut self) {
        self.run = Some(Run {
            aborting: false,
            awaiting_input: true,
        });
        self.spinner = 0;
    }

    /// `text` as a message shows on screen: as it was typed, whether it still is or is already
    /// the message the Core expanded it to, with each skill it attaches as `skill:name`. A
    /// command's text attaches none.
    fn as_typed(&self, text: &str) -> String {
        match split_skill_message(text) {
            Some((skills, typed)) => show_skills(&typed, |name| skills.contains(&name)),
            None if self.command(text).is_some() => text.to_owned(),
            None => show_skills(text, |name| {
                self.commands
                    .iter()
                    .any(|command| command.name == name && command.kind == CommandKind::Skill)
            }),
        }
    }

    /// What the user typed, when it is a command to carry out rather than something to say to
    /// the model. A skill is something to say: it is a message the Core expands.
    fn command(&self, text: &str) -> Option<Action> {
        let (name, args) = split_command(text)?;
        let info = self.commands.iter().find(|command| command.name == name)?;
        match info.kind {
            CommandKind::Skill => None,
            CommandKind::Plugin => Some(Action::Command {
                name: name.to_owned(),
                args: args.to_owned(),
            }),
            CommandKind::Reserved(builtin) => Some(match builtin {
                Builtin::Login => Action::OpenLogin,
                Builtin::Logout => Action::OpenLogout,
                Builtin::Model => Action::OpenModels,
                Builtin::Thinking => Action::OpenThinking,
                Builtin::Resume => Action::OpenSessions,
                Builtin::Amend => Action::OpenAmend,
                Builtin::New => Action::NewSession,
                Builtin::Reload => Action::Reload,
                Builtin::Keymap => Action::ShowKeymap,
                Builtin::Theme => Action::OpenTheme,
                Builtin::Quit => Action::Quit,
            }),
        }
    }

    /// Keys for an open dialog, which gets all of them.
    fn on_dialog_key(&mut self, key: KeyEvent) -> Option<Action> {
        let outcome = self.dialog.as_mut()?.handle(key, &self.keymap);
        match outcome {
            Outcome::Open => {}
            Outcome::Closed => self.dialog = None,
            Outcome::Next(next) => self.dialog = Some(next),
            Outcome::Meanwhile(action) => return Some(action),
            Outcome::Chose(action) => {
                self.dialog = None;
                return Some(action);
            }
            Outcome::Amend { index, message } => {
                self.dialog = None;
                self.begin_amending(index, message);
            }
        }
        None
    }

    /// Keys for the question being asked, which gets all of them; the ones it leaves to the
    /// conversation behind it scroll that.
    fn on_plugin_dialog_key(&mut self, key: KeyEvent, width: usize) -> Option<Action> {
        let front = self.plugin_dialogs.front_mut()?;
        let outcome = front.handle(key, width, &self.keymap);
        match outcome {
            PluginOutcome::Open => {}
            PluginOutcome::Scrolled(way) => return Some(Action::Scroll(way)),
            PluginOutcome::Answered(answer) => {
                self.finish_plugin_dialog(|dialog| dialog.answer(answer));
            }
            PluginOutcome::Cancelled => self.finish_plugin_dialog(PluginDialog::cancel),
        }
        None
    }

    /// Ends the question being asked with `how`, which is the next one's turn.
    fn finish_plugin_dialog(&mut self, how: impl FnOnce(PluginDialog)) {
        if let Some(dialog) = self.plugin_dialogs.pop_front() {
            how(dialog);
        }
    }

    /// Keeps the questions as they should be: those the plugin no longer waits on are dropped,
    /// the one on show has its clock running, and it ends in a timeout when that runs out.
    fn sync_plugin_dialogs(&mut self) {
        self.plugin_dialogs.retain(|dialog| !dialog.is_abandoned());
        // A question is on show only while no choice of the TUI's own has the editor's place, and
        // not while the terminal is not ours.
        if self.dialog.is_some() || self.external_edit.is_some() {
            return;
        }
        let now = Instant::now();
        loop {
            let Some(front) = self.plugin_dialogs.front_mut() else {
                return;
            };
            front.show(now);
            if !front.is_timed_out(now) {
                return;
            }
            self.finish_plugin_dialog(PluginDialog::time_out);
        }
    }

    /// Aborts the run (asking twice does not abort it twice), else cancels the command that is
    /// running. Declines when nothing is going on.
    fn interrupt(&mut self) -> Reaction<Option<Action>> {
        if let Some(run) = &mut self.run {
            let first = !std::mem::replace(&mut run.aborting, true);
            return Reaction::Acts(first.then_some(Action::Abort));
        }
        if self.commanding.is_some() {
            return Reaction::Acts(Some(Action::CancelCommand));
        }
        Reaction::Declines
    }

    /// The first press clears the editor, which also leaves amending; a second one right after
    /// quits.
    fn clear_or_quit(&mut self, press: Press) -> Option<Action> {
        if press.fresh && press.armed.quit {
            if let Some(draft) = self.quit_draft.take() {
                self.editor.load(draft);
            }
            return Some(Action::Quit);
        }
        if press.fresh {
            self.quit_draft = Some(self.editor.draft());
        }
        self.editor.clear();
        self.refresh_completion();
        self.leave_amending();
        self.armed.quit |= press.fresh;
        None
    }

    /// Puts the user message `index`, which is `message` as the session holds it or as the user
    /// last edited it, in the editor to be edited; submitting it amends.
    fn begin_amending(&mut self, index: usize, message: TextWithImages) {
        self.amending = Some(index);
        self.editor.load(amend::editable(message));
        self.refresh_completion();
    }

    /// Gives up amending, leaving the editor empty. Steers that came back while the user was
    /// busy amending are put in it.
    fn leave_amending(&mut self) {
        if self.amending.take().is_none() {
            return;
        }
        self.editor.clear();
        self.refresh_completion();
        if self.run.is_none() {
            self.restore_queued();
        }
    }

    /// Offers the user messages of `history` to amend, newest first.
    pub(crate) fn open_amend(&mut self, history: &[Message]) {
        let candidates = amend::candidates(history, |stored| self.as_typed(stored));
        if candidates.is_empty() {
            self.notice("there is no message to amend yet");
        } else {
            self.open(Dialog::messages(candidates));
        }
    }

    /// The Core could not amend message `index`, which the user had edited into `message`: it is
    /// back in the editor to try again or give up on, and `reason` says why.
    pub(crate) fn amend_failed(&mut self, index: usize, message: TextWithImages, reason: &str) {
        self.begin_amending(index, message);
        self.fail(reason);
    }

    /// The Core amended the session and started a run from `message`. The screen is wiped and the
    /// `kept` messages replayed, then `message` as the run's input.
    pub(crate) fn amended(
        &mut self,
        kept: &[Message],
        displays: &HashMap<String, ToolDisplay>,
        message: TextWithImages,
    ) {
        let mut history = kept.to_vec();
        history.push(Message::user(message));
        self.restart(&history, displays);
        self.start_run();
    }

    pub(crate) fn on_paste(&mut self, text: &str) {
        self.armed.quit = false;
        self.quit_draft = None;
        if let Some(dialog) = &mut self.dialog {
            dialog.paste(text);
            return;
        }
        if let Some(front) = self.plugin_dialogs.front_mut() {
            front.paste(text);
            return;
        }
        self.editor.paste(text);
        self.refresh_completion();
    }

    /// Whether the editor holds the start of a command name that is not yet a command.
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
        self.editor.replace_preserving_pastes(&replacement);
        self.refresh_completion();
    }

    /// Works out what to offer for what is in the editor: command names right away, and for a
    /// command that completes its arguments, what to ask its plugin for.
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

    /// What the TUI wants completed now, if anything.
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

    /// Puts `dialog` in the editor's place.
    pub(crate) fn open(&mut self, dialog: Dialog) {
        self.dialog = Some(dialog);
    }

    /// Lists the models of the dialog again as `favourites` have them, when that is what is
    /// open.
    pub(crate) fn regroup_models(&mut self, choices: &[ModelChoice], favourites: &[Favourite]) {
        if let Some(dialog) = &mut self.dialog {
            dialog.regroup_models(choices, favourites);
        }
    }

    /// The first key `action` has, as a person reads it; `None` when the user turned it off.
    pub(crate) fn key_label(&self, action: impl Into<KeyAction>) -> Option<String> {
        self.keymap.label(action)
    }

    /// Takes in what a plugin asks the user or shows them.
    pub(crate) fn on_ui(&mut self, event: UiEvent) {
        match event {
            UiEvent::Notify { level, text, .. } => self.notify(level, &text),
            UiEvent::Status { plugin, key, text } => {
                self.shown.set_status(plugin, key, text);
                self.show_statuses();
            }
            UiEvent::Widget { plugin, key, lines } => self.shown.set_widget(plugin, key, &lines),
            UiEvent::Login { notice, .. } => self.commit(Kind::Notice, blocks::login(&notice)),
            UiEvent::Ask(request) => {
                self.plugin_dialogs.push_back(PluginDialog::new(request));
                self.sync_plugin_dialogs();
            }
            // The plugin was told the dialog was not shown, and that is all there is to it.
            UiEvent::Unshown { .. } => {}
        }
    }

    /// The plugins are these now, in config order, and what the old ones showed is gone: the
    /// ones that are still there show it again.
    pub(crate) fn set_plugins(&mut self, plugins: Vec<String>) {
        self.shown.set_order(plugins);
        self.shown.clear();
        self.show_statuses();
    }

    /// The footer shows the statuses plugins have set.
    fn show_statuses(&mut self) {
        self.footer.show_statuses(self.shown.statuses());
    }

    /// Tells the user what a plugin says, as a line in the conversation.
    fn notify(&mut self, level: NotifyLevel, text: &str) {
        let line = match level {
            NotifyLevel::Info => blocks::notice,
            NotifyLevel::Warning => blocks::warning,
            NotifyLevel::Error => blocks::failure,
        };
        self.commit(Kind::Notice, text.lines().map(line).collect());
    }

    /// Tells the user something that is not an error.
    pub(crate) fn notice(&mut self, text: &str) {
        self.commit(Kind::Notice, vec![blocks::notice(text)]);
    }

    /// Tells the user something failed.
    pub(crate) fn fail(&mut self, text: &str) {
        self.commit(Kind::Notice, text.lines().map(blocks::failure).collect());
    }

    /// The keybindings in effect are these now.
    pub(crate) fn set_keymap(&mut self, keymap: Keymap) {
        self.keymap = Arc::new(keymap);
        self.keymap_failure = None;
    }

    /// The keybindings could not be read again, for `failure`, so the ones in use stay.
    pub(crate) fn keep_keymap(&mut self, failure: String) {
        self.keymap_failure = Some(failure);
    }

    /// What `/keymap` shows: the keybindings in effect, with the file they come from and what is
    /// out of reach of them right now.
    pub(crate) fn keymap_page(&self, path: Option<&Path>, models: &[ModelChoice]) -> Vec<Line> {
        Page {
            keymap: &self.keymap,
            path,
            failure: self.keymap_failure.as_deref(),
            models,
            commands: &self.commands,
        }
        .lines()
    }

    /// The commands the user can type are these now.
    pub(crate) fn set_commands(&mut self, commands: Vec<CommandInfo>) {
        self.commands = commands;
        self.refresh_completion();
    }

    /// Requests now go to `model` at `selection`'s level.
    pub(crate) fn select(&mut self, selection: &Selection, model: Option<&Model>) {
        self.footer.select(selection, model);
    }

    /// The user's next message asks for `staged`, which is not the selection in use; `None` when
    /// it asks for nothing different.
    pub(crate) fn stage(&mut self, staged: Option<&Selection>, model: Option<&Model>) {
        self.footer.stage(staged, model);
    }

    /// Whether steers the user submitted are waiting for the run to take them.
    pub(crate) fn has_queued_steers(&self) -> bool {
        !self.queued.is_empty()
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
            Event::MessageEnd(Message::User { content }) => {
                self.input_taken(&TextWithImages::from_blocks(&content).text);
            }
            Event::RunStart => self.run_started(),
            Event::MessageEnd(Message::AgentNotice { plugin, .. }) => self.agent_noticed(&plugin),
            Event::MessageEnd(Message::ToolResult { .. }) => {}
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
                if let Some(usage) = &result.usage {
                    self.footer.spend(usage);
                }
                if let Some(card) = self.card(&id) {
                    card.finish(&result, &display);
                }
                self.commit_finished_cards();
            }
            Event::RunEnd(outcome) => {
                self.end_stream();
                self.run = None;
                self.resting = match outcome {
                    RunOutcome::Completed => ProgramStatus::Done,
                    RunOutcome::Aborted => {
                        self.commit(Kind::Notice, vec![blocks::aborted()]);
                        ProgramStatus::Idle
                    }
                    RunOutcome::Failed(error) => {
                        self.commit(Kind::Notice, vec![blocks::failure(&error.to_string())]);
                        ProgramStatus::Error
                    }
                };
                self.restore_queued();
            }
        }
    }

    /// A run began. One the user submitted is known already; one a plugin started is not, and its
    /// input is not on screen, so it is shown when the run takes it.
    fn run_started(&mut self) {
        if self.run.is_none() {
            self.run = Some(Run {
                aborting: false,
                awaiting_input: false,
            });
            self.spinner = 0;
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
        // The run takes steers in the order they were queued, so this one is the oldest. What it
        // shows is what the user typed, which for a skill is not the text the model got.
        let shown = if self.queued.is_empty() {
            text.to_owned()
        } else {
            self.queued.remove(0).text
        };
        let shown = self.as_typed(&shown);
        self.commit(Kind::User, blocks::user(&shown));
    }

    /// The Core would not take the steer `message`: it is not queued, and goes back to the editor.
    pub(crate) fn steer_refused(&mut self, message: TextWithImages, reason: &str) {
        if let Some(index) = self.queued.iter().rposition(|queued| *queued == message) {
            self.queued.remove(index);
        }
        self.editor.prepend(message);
        self.refresh_completion();
        self.fail(reason);
    }

    /// Gives back the steers the run never took: they were typed, and are not lost to an abort
    /// or a failure.
    fn restore_queued(&mut self) {
        let steers = std::mem::take(&mut self.queued);
        self.return_steers(steers);
    }

    /// Steers that never reached the run come back, into the editor before what is already there.
    /// Not while the user's own editor has the draft, which holds them until it is done, nor
    /// while the user amends: the editor holds a message then, which is not theirs to prepend to,
    /// so they wait until the user is done.
    fn return_steers(&mut self, steers: Vec<TextWithImages>) {
        if let Some(held) = &mut self.external_edit {
            held.extend(steers);
        } else if self.amending.is_some() {
            self.queued.splice(0..0, steers);
        } else if let Some(joined) = steers
            .into_iter()
            .reduce(|steers, next| steers.followed_by("\n\n", next))
        {
            self.editor.prepend(joined);
            self.refresh_completion();
        }
    }

    fn card(&mut self, id: &str) -> Option<&mut Card> {
        self.cards.iter_mut().find(|card| card.id() == id)
    }

    /// Commits the cards at the front that have finished, so cards reach the conversation in call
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

    /// Commits `card` with a blank line before it, as it is while it runs: the surfaces of
    /// two cards are set apart.
    fn commit_card(&mut self, card: &Card) {
        self.last = Some(Kind::Tool);
        self.transcript.push([Line::blank()]);
        self.transcript
            .push(card.preview(0, self.pager_key().as_deref()));
        self.last_output = Some(card.full());
    }

    /// Adds a message of the session's history to the conversation, as the run that made it
    /// showed it.
    /// `calls` holds the tool calls seen so far that have not met their result.
    fn replay(
        &mut self,
        message: &Message,
        calls: &mut HashMap<String, ToolCall>,
        displays: &HashMap<String, ToolDisplay>,
    ) {
        match message {
            Message::User { content } => {
                let shown = self.as_typed(&TextWithImages::from_blocks(content).text);
                self.commit(Kind::User, blocks::user(&shown));
            }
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
            Message::AgentNotice { plugin, .. } => self.agent_noticed(plugin),
            Message::ToolResult { call_id, result } => {
                if let Some(usage) = &result.usage {
                    self.footer.spend(usage);
                }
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

    /// A plugin left a notice for the agent: one muted line, since its text is not for the user.
    fn agent_noticed(&mut self, plugin: &str) {
        self.commit(Kind::Notice, vec![blocks::agent_notice(plugin)]);
    }

    fn commit(&mut self, kind: Kind, lines: Vec<Line>) {
        if lines.is_empty() {
            return;
        }
        if self.last != Some(kind) {
            self.transcript.push([Line::blank()]);
        }
        self.last = Some(kind);
        self.transcript.push(lines);
    }

    /// The conversation as rows at the width of the last [`fit_transcript`](Self::fit_transcript):
    /// what is finished, then what is still going on: the line being streamed and the running
    /// tool calls, with images as `graphics` draws them.
    pub(crate) fn document(&self, width: usize, graphics: &mut Graphics) -> Document<'_> {
        let mut tail = self.tail(width);
        let pager_key = self.pager_key();
        for card in &self.cards {
            tail.push(Line::blank());
            tail.extend(
                card.preview(self.spinner, pager_key.as_deref())
                    .iter()
                    .flat_map(|line| wrap_drawn(line, width, graphics)),
            );
        }
        self.transcript.document(tail)
    }

    /// What stays at the bottom of the screen, top to bottom: the status when a run is working
    /// with no tool call to show it, what plugins show, the steers the run has not taken, the
    /// editor between its rules, and the footer.
    pub(crate) fn dock(&self, width: usize, height: usize) -> Live {
        let mut rows = Vec::new();
        if self.is_running() && self.cards.is_empty() {
            rows.push(self.status());
        } else if let Some(name) = &self.commanding
            && self.plugin_dialogs.is_empty()
        {
            // A command that asks a question is waiting for the user, not working.
            rows.push(self.command_status(name));
        }
        rows.extend(
            self.shown
                .widgets()
                .iter()
                .flat_map(|line| wrap(line, width)),
        );
        rows.extend(self.queue(width));
        let cursor = self.input(&mut rows, width, height);
        rows.push(self.bottom_line(width));
        Live {
            rows,
            cursor: Some(cursor),
        }
    }

    /// The editor between its rules, with the candidates under it, or a dialog in their place.
    /// Returns where the cursor goes.
    fn input(&self, rows: &mut Vec<Line>, width: usize, height: usize) -> Cursor {
        let room = height.saturating_sub(rows.len());
        let dialog = match (&self.dialog, self.plugin_dialogs.front()) {
            (Some(dialog), _) => Some(dialog.view(width, room, &self.keymap)),
            (None, Some(front)) => Some(front.view(
                width,
                Rows {
                    spare: room,
                    screen: height,
                },
                self.plugin_dialogs.len(),
                Instant::now(),
                &self.keymap,
            )),
            (None, None) => None,
        };
        if let Some(view) = dialog {
            let cursor = Cursor {
                row: rows.len() + view.cursor_row,
                col: view.cursor_col,
            };
            rows.extend(view.rows);
            return cursor;
        }
        rows.push(Line::rule(width));
        let editor = self.editor.view(width);
        let cursor = Cursor {
            row: rows.len() + editor.cursor_row,
            col: editor.cursor_col,
        };
        rows.extend(editor.rows);
        rows.push(Line::rule(width));
        if let Some(completion) = &self.completion {
            rows.extend(completion.view(width));
        }
        cursor
    }

    /// The part of the answer that is not committed yet, as it will be written.
    fn tail(&self, width: usize) -> Vec<Line> {
        let lines = match &self.stream {
            Some(Stream::Answer(markdown)) => {
                let mut marked = self.answer_marked;
                blocks::answer(markdown.pending(), &mut marked)
            }
            Some(Stream::Thinking(pending)) => vec![blocks::thinking(pending)],
            None => return Vec::new(),
        };
        if lines.iter().all(Line::is_blank) {
            return Vec::new();
        }
        lines.iter().flat_map(|line| wrap(line, width)).collect()
    }

    /// The steers the run has not taken, above the editor.
    fn queue(&self, width: usize) -> Vec<Line> {
        self.queued
            .iter()
            .flat_map(|steer| blocks::queued(&self.as_typed(&steer.text)))
            .flat_map(|line| wrap(&line, width))
            .collect()
    }

    fn status(&self) -> Line {
        let aborting = self.run.as_ref().is_some_and(|run| run.aborting);
        let (state, hint) = if aborting {
            (" Aborting…", String::new())
        } else {
            (" Working…", self.interrupt_hint("abort"))
        };
        Line::new(vec![
            Span::new(card::spinner(self.spinner), Style::of(Role::Accent)),
            Span::new(state, Style::of(Role::Muted)),
            Span::new(&hint, Style::of(Role::Dim)),
        ])
    }

    fn command_status(&self, name: &str) -> Line {
        Line::new(vec![
            Span::new(card::spinner(self.spinner), Style::of(Role::Accent)),
            Span::new(&format!(" Running /{name}…"), Style::of(Role::Muted)),
            Span::new(&self.interrupt_hint("cancel"), Style::of(Role::Dim)),
        ])
    }

    /// ` (Esc to abort)`: what the key that interrupts does, as the keymap has it; nothing when
    /// the user turned the key off.
    fn interrupt_hint(&self, what: &str) -> String {
        self.keymap
            .label(AppAction::Interrupt)
            .map_or_else(String::new, |key| format!(" ({key} to {what})"))
    }

    /// The key that shows a tool call's whole output, if it has one.
    fn pager_key(&self) -> Option<String> {
        self.keymap.label(AppAction::PageToolOutput)
    }

    fn bottom_line(&self, width: usize) -> Line {
        if let Some(notice) = self.second_press_notice() {
            footer::notice(&notice, width)
        } else if let Some(index) = self.amending {
            self.footer.amending_line(
                index,
                width,
                self.keymap.label(DraftAction::Amend).as_deref(),
            )
        } else {
            self.footer.line(width)
        }
    }

    /// What a key action that has had its first press says in the footer's place: the question
    /// on show's, or else clear-or-quit's or Amend's.
    fn second_press_notice(&self) -> Option<String> {
        if let Some(notice) = self.plugin_dialog_notice() {
            return Some(notice);
        }
        if self.armed.quit {
            return self
                .keymap
                .label(AppAction::ClearOrQuit)
                .map(|key| format!("Press {key} again to quit"));
        }
        if self.armed.amend {
            return self
                .keymap
                .label(DraftAction::Amend)
                .map(|key| format!("Press {key} again to amend an earlier message"));
        }
        None
    }

    /// What the question on show says in the footer's place while it waits for a second press;
    /// `None` while a choice of the TUI's own hides it.
    fn plugin_dialog_notice(&self) -> Option<String> {
        if self.dialog.is_some() {
            return None;
        }
        self.plugin_dialogs.front()?.notice(&self.keymap)
    }

    /// Tells the user that a command is running already, and how to cancel it.
    pub(crate) fn fail_busy(&mut self) {
        let how = self
            .keymap
            .label(AppAction::Interrupt)
            .map_or_else(String::new, |key| format!(": {key} cancels it"));
        self.fail(&format!("a command is already running{how}"));
    }
}

/// `text` with each `/name` word that names a skill as `skill:name`.
fn show_skills(text: &str, is_skill: impl Fn(&str) -> bool) -> String {
    text.split_inclusive(char::is_whitespace)
        .map(|piece| {
            let word = piece.trim_end();
            match word.strip_prefix('/').filter(|name| is_skill(name)) {
                Some(name) => piece.replacen(word, &format!("skill:{name}"), 1),
                None => piece.to_owned(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use velox_engine::ModelRef;
    use velox_protocol::{Modality, Model};

    use super::*;

    fn command(name: &str, kind: CommandKind) -> CommandInfo {
        CommandInfo {
            name: name.to_owned(),
            description: String::new(),
            kind,
            completes: false,
        }
    }

    fn app() -> App {
        let model = Model {
            id: "m".to_owned(),
            name: "M".to_owned(),
            context_window: 1000,
            max_output: 100,
            input: vec![Modality::Text],
            thinking_levels: Vec::new(),
            cost: None,
        };
        let selection = Selection {
            model: ModelRef {
                provider: "p".to_owned(),
                model: "m".to_owned(),
            },
            level: ThinkingLevel::Off,
        };
        let footer = Footer::new(Path::new("/w"), None, &selection, Some(&model));
        let commands = vec![
            command("review", CommandKind::Skill),
            command("echo", CommandKind::Plugin),
        ];
        App::new(
            Keymap::default(),
            Roots::new(Path::new("/w"), None),
            footer,
            commands,
            Vec::new(),
        )
    }

    #[test]
    fn a_skill_shows_as_skill_and_its_name_whether_typed_or_expanded() {
        let app = app();
        let expanded = "<skill name=\"review\" location=\"/s/SKILL.md\">\nReferences are \
                        relative to /s.\n\nBody\n</skill>\n\nsrc/lib.rs";

        assert_eq!(
            app.as_typed("/review src/lib.rs"),
            "skill:review src/lib.rs"
        );
        assert_eq!(app.as_typed("/review"), "skill:review");
        assert_eq!(app.as_typed(expanded), "skill:review src/lib.rs");
        assert_eq!(
            app.as_typed(&expanded.replace("\n\nsrc/lib.rs", "")),
            "skill:review"
        );
    }

    #[test]
    fn a_skill_named_further_on_shows_where_it_was_typed() {
        let app = app();
        let expanded = "<skill name=\"gone\" location=\"/s/SKILL.md\">\nReferences are \
                        relative to /s.\n\nBody\n</skill>\n\nfix it /gone\nthen /review";

        assert_eq!(
            app.as_typed("fix it /review\nthen /echo"),
            "fix it skill:review\nthen /echo"
        );
        assert_eq!(app.as_typed(expanded), "fix it skill:gone\nthen /review");
    }

    #[test]
    fn anything_else_shows_as_typed() {
        let app = app();

        for text in [
            "/echo x",
            "/echo /review",
            "/usr/bin/env",
            "hello",
            "/nothing",
        ] {
            assert_eq!(app.as_typed(text), text);
        }
    }

    fn slash_typed() -> App {
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = app();
        app.on_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE), 80);
        assert!(app.completion.is_some(), "a slash offers the command names");
        app
    }

    #[test]
    fn clearing_the_draft_takes_its_completion_away() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let mut app = slash_typed();
        app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL), 80);

        assert_eq!(app.editor.text(), "");
        assert!(app.completion.is_none(), "nothing is typed to complete");
    }

    #[test]
    fn a_steer_that_comes_back_takes_the_completion_of_what_it_is_put_before_away() {
        let mut app = slash_typed();
        app.return_steers(vec![TextWithImages::new("wait".to_owned())]);

        assert_eq!(app.editor.text(), "wait\n\n/");
        assert!(
            app.completion.is_none(),
            "the draft no longer starts a command"
        );
    }
}
