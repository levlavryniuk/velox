//! Slash commands in the interactive Front-end: completion, the pickers, switching sessions and
//! reloading, against a real Core and a virtual terminal.

#![cfg(test)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use futures_util::stream::Stream;
use tokio::sync::mpsc;
use velox_test_fakes::{
    CALLS_ID, Emulator, FakeProviderHandle, Harness, calls_plugin, collect, commands_plugin,
};
use velox_tui::{Options, Size, Terminal, pick_session_with, run_with};

const SIZE: Size = Size {
    width: 56,
    height: 22,
};

/// A keyboard that yields what a test sends it.
struct Keys {
    receiver: mpsc::UnboundedReceiver<Event>,
}

impl Terminal for Keys {
    fn page(&mut self, _text: &str) -> impl Future<Output = io::Result<()>> {
        std::future::ready(Ok(()))
    }
}

impl Stream for Keys {
    type Item = io::Result<Event>;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.get_mut()
            .receiver
            .poll_recv(cx)
            .map(|next| next.map(Ok))
    }
}

/// One thing a scenario does.
enum Step {
    Key(KeyCode),
    Ctrl(char),
    /// Pastes `text`, which is how a test types.
    Type(&'static str),
    Wait(u64),
    /// Takes a picture of everything on the terminal, under `name`.
    Shot(&'static str),
}

use Step::{Ctrl, Key, Shot, Type, Wait};

fn enter() -> Step {
    Key(KeyCode::Enter)
}

/// Types a command and submits it.
fn command(text: &'static str) -> Vec<Step> {
    vec![Type(text), enter(), Wait(150)]
}

fn quit() -> Vec<Step> {
    vec![Ctrl('c'), Ctrl('c')]
}

/// What a scenario saw.
struct Pictures(Vec<(&'static str, String)>);

impl Pictures {
    fn of(&self, name: &str) -> &str {
        let Some((_, picture)) = self.0.iter().find(|(shot, _)| *shot == name) else {
            panic!("no picture called {name}");
        };
        picture
    }
}

/// `text` with the spinner's frames, which depend on timing, all written as `*`.
fn calm(text: &str) -> String {
    text.chars()
        .map(|c| {
            if ('\u{2800}'..='\u{28ff}').contains(&c) {
                '*'
            } else {
                c
            }
        })
        .collect()
}

fn options() -> Options {
    Options {
        cwd: PathBuf::from("/work/project"),
        home: None,
        history: Vec::new(),
        displays: HashMap::new(),
        config_path: None,
    }
}

/// Plays `steps` on the harness Core's Front-end while `script` plays the model. A scenario ends
/// by quitting.
async fn play(
    harness: &mut Harness,
    options: Options,
    steps: Vec<Step>,
    script: impl AsyncFnOnce(&mut FakeProviderHandle),
) -> (Emulator, Pictures) {
    let terminal = Emulator::new(SIZE.height, SIZE.width);
    let pictures = RefCell::new(Vec::new());
    let (core, provider) = harness.parts();
    let (sender, receiver) = mpsc::unbounded_channel();
    let typing = async {
        for step in steps {
            match step {
                Key(pressed) => {
                    sender
                        .send(Event::Key(KeyEvent::new(pressed, KeyModifiers::NONE)))
                        .unwrap();
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }
                Ctrl(c) => {
                    let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
                    sender.send(Event::Key(key)).unwrap();
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }
                Type(text) => {
                    sender.send(Event::Paste(text.to_owned())).unwrap();
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }
                Wait(millis) => tokio::time::sleep(Duration::from_millis(millis)).await,
                Shot(name) => pictures
                    .borrow_mut()
                    .push((name, calm(&terminal.transcript()))),
            }
        }
    };
    let playing = script(provider);
    let running = async {
        let (result, (), ()) = tokio::join!(
            run_with(core, options, SIZE, Keys { receiver }, terminal.clone()),
            typing,
            playing,
        );
        result.unwrap();
    };
    // A scenario that forgets to quit would wait for a key for ever.
    if tokio::time::timeout(Duration::from_secs(20), running)
        .await
        .is_err()
    {
        panic!(
            "the scenario did not end; the terminal shows:\n{}",
            terminal.transcript()
        );
    }
    (terminal, Pictures(pictures.into_inner()))
}

/// A script for scenarios in which the model is never asked anything.
async fn silent(_provider: &mut FakeProviderHandle) {}

/// Answers each of the next requests with "ok".
async fn answer_all(provider: &mut FakeProviderHandle) {
    while let Ok(Some(request)) =
        tokio::time::timeout(Duration::from_secs(3), provider.next_request()).await
    {
        request.text("ok");
        request.finish();
    }
}

#[tokio::test]
async fn a_slash_lists_the_commands_and_typing_narrows_them_until_tab_takes_one() {
    let (plugin, _) = commands_plugin("cmds");
    let mut harness = Harness::with_plugins(vec![("cmds", plugin)]).await;
    let mut steps = vec![Type("/"), Shot("all")];
    steps.extend([
        Type("re"),
        Shot("narrowed"),
        Key(KeyCode::Tab),
        Shot("taken"),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    insta::assert_snapshot!("every_command", pictures.of("all"));
    insta::assert_snapshot!("narrowed_by_typing", pictures.of("narrowed"));
    assert!(
        pictures.of("taken").contains("/resume"),
        "{}",
        pictures.of("taken")
    );
    assert!(!pictures.of("taken").contains("/reload"), "the list closed");
}

#[tokio::test]
async fn escape_closes_the_candidates_without_aborting_anything() {
    let mut harness = Harness::new().await;
    let mut steps = vec![Type("/mo"), Key(KeyCode::Esc), Shot("closed")];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    let closed = pictures.of("closed");
    assert!(!closed.contains("Switch the model"), "{closed}");
    assert!(closed.contains("/mo"), "the text stays: {closed}");
}

#[tokio::test]
async fn enter_on_half_a_name_takes_the_candidate_instead_of_sending_it_to_the_model() {
    let mut harness = Harness::new().await;
    let mut steps = vec![Type("/res"), enter(), Wait(100), Shot("filled")];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert!(
        pictures.of("filled").contains("/resume"),
        "{}",
        pictures.of("filled")
    );
    assert_eq!(harness.provider.recorded().await.len(), 0);
}

#[tokio::test]
async fn a_plugin_completes_arguments_once_typing_pauses() {
    let (plugin, _) = commands_plugin("cmds");
    let mut harness = Harness::with_plugins(vec![("cmds", plugin)]).await;
    let mut steps = vec![
        Type("/echo a"),
        Shot("before the pause"),
        Wait(400),
        Shot("offered"),
        Type("b"),
        Shot("typed on"),
        Wait(400),
        Shot("offered again"),
        Key(KeyCode::Down),
        Key(KeyCode::Tab),
        Shot("taken"),
    ];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert!(!pictures.of("before the pause").contains("a-a"));
    insta::assert_snapshot!("arguments_offered_by_the_plugin", pictures.of("offered"));
    assert!(
        pictures.of("typed on").contains("a-a"),
        "the last answer stays up while the plugin is asked again: {}",
        pictures.of("typed on")
    );
    assert!(
        pictures.of("offered again").contains("ab-a"),
        "{}",
        pictures.of("offered again")
    );
    assert!(
        pictures.of("taken").contains("/echo ab-b"),
        "{}",
        pictures.of("taken")
    );
}

#[tokio::test]
async fn a_plugin_command_runs_and_a_failure_is_shown_as_an_error() {
    let (plugin, log) = commands_plugin("cmds");
    let mut harness = Harness::with_plugins(vec![("cmds", plugin)]).await;
    let mut steps = command("/echo hello there");
    steps.extend(command("/fail"));
    steps.push(Shot("after"));
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert_eq!(log.entries(), ["cmds echo hello there"]);
    let after = pictures.of("after");
    assert!(after.contains("error: /fail: it broke"), "{after}");
    assert!(
        !after.contains("> /echo"),
        "a command is not a message: {after}"
    );
    assert_eq!(
        harness.provider.recorded().await.len(),
        0,
        "the model heard nothing"
    );
}

#[tokio::test]
async fn escape_cancels_a_command_that_is_running() {
    let (plugin, log) = commands_plugin("cmds");
    let mut harness = Harness::with_plugins(vec![("cmds", plugin)]).await;
    let mut steps = command("/hang");
    steps.extend([
        Shot("running"),
        Key(KeyCode::Esc),
        Wait(200),
        Shot("cancelled"),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert!(
        pictures.of("running").contains("Running /hang"),
        "{}",
        pictures.of("running")
    );
    assert!(pictures.of("cancelled").contains("error: /hang: cancelled"));
    assert_eq!(log.entries(), ["cmds hang cancelled"]);
}

#[tokio::test]
async fn a_command_runs_while_the_agent_is_working() {
    let (plugin, log) = commands_plugin("cmds");
    let mut harness = Harness::with_plugins(vec![("cmds", plugin)]).await;
    let mut steps = vec![Type("go"), enter(), Wait(100)];
    steps.extend(command("/echo mid-run"));
    steps.push(Shot("working"));
    steps.extend([Key(KeyCode::Esc), Wait(300)]);
    steps.extend(quit());
    let script = async |provider: &mut FakeProviderHandle| {
        let request = provider.next_request().await.unwrap();
        request.text("thinking about it");
        tokio::time::sleep(Duration::from_millis(1200)).await;
    };

    let (_, pictures) = play(&mut harness, options(), steps, script).await;

    assert_eq!(log.entries(), ["cmds echo mid-run"]);
    let working = pictures.of("working");
    assert!(
        working.contains("Working…"),
        "the run was not disturbed: {working}"
    );
    assert!(
        !working.contains("↳ /echo"),
        "a command is not a steer: {working}"
    );
}

#[tokio::test]
async fn model_opens_a_picker_with_details_then_asks_for_the_level() {
    let mut harness = Harness::new().await;
    let mut steps = command("/model");
    steps.extend([
        Shot("models"),
        Key(KeyCode::Down),
        Shot("second"),
        enter(),
        Shot("levels"),
        Key(KeyCode::Down),
        Key(KeyCode::Down),
        enter(),
        Shot("switched"),
    ]);
    steps.extend(command("hello"));
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, answer_all).await;

    insta::assert_snapshot!("the_model_picker", pictures.of("models"));
    insta::assert_snapshot!("the_detail_pane_follows_the_cursor", pictures.of("second"));
    insta::assert_snapshot!("the_level_picker", pictures.of("levels"));
    insta::assert_snapshot!("after_switching_model_and_level", pictures.of("switched"));
    let requests = harness.provider.recorded().await;
    let request = requests.last().unwrap();
    assert_eq!(
        (request.model.as_str(), request.thinking),
        ("fake-2", velox_protocol::ThinkingLevel::High)
    );
}

#[tokio::test]
async fn the_level_picker_starts_from_the_level_in_use() {
    let mut harness = Harness::new().await;
    harness
        .core()
        .set_model(
            &"fake/fake-2".parse().unwrap(),
            Some(velox_protocol::ThinkingLevel::High),
        )
        .await
        .unwrap();
    let mut steps = command("/model");
    steps.extend([enter(), Shot("levels"), Key(KeyCode::Esc)]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert!(
        pictures.of("levels").contains("▸ high"),
        "{}",
        pictures.of("levels")
    );
}

#[tokio::test]
async fn typing_filters_the_models_and_escape_leaves_the_model_as_it_was() {
    let mut harness = Harness::new().await;
    let mut steps = command("/model");
    steps.extend([
        Type("2"),
        Shot("filtered"),
        Key(KeyCode::Esc),
        Shot("closed"),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    let filtered = pictures.of("filtered");
    assert!(
        filtered.contains("1 of 2") && filtered.contains("fake-2"),
        "{filtered}"
    );
    assert!(filtered.contains("▸ fake/fake-2"), "{filtered}");
    assert!(
        !pictures.of("closed").contains("Model"),
        "{}",
        pictures.of("closed")
    );
    assert_eq!(harness.core().model().id, "fake-1");
}

#[tokio::test]
async fn thinking_is_a_select_for_a_model_that_reasons_and_a_notice_for_one_that_does_not() {
    let mut harness = Harness::new().await;
    let mut steps = command("/thinking");
    steps.push(Shot("plain model"));
    steps.extend(command("/model"));
    steps.extend([Key(KeyCode::Down), enter(), enter(), Wait(100)]);
    steps.extend(command("/thinking"));
    steps.extend([Key(KeyCode::Down), Shot("select"), enter(), Shot("chosen")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert!(
        pictures
            .of("plain model")
            .contains("Fake 1 has no thinking levels to choose from"),
        "{}",
        pictures.of("plain model")
    );
    insta::assert_snapshot!("the_thinking_picker", pictures.of("select"));
    assert!(
        pictures.of("chosen").contains("fake/fake-2 (low)"),
        "{}",
        pictures.of("chosen")
    );
}

/// Runs "first question" to the end in the harness's own session, then starts a new one.
async fn converse_then_start_over(harness: &mut Harness) {
    let events = harness.submit("first question").unwrap();
    let request = harness.provider.next_request().await.unwrap();
    request.text("first answer");
    request.finish();
    collect(events).await;
    harness.core().new_session().await.unwrap();
}

#[tokio::test]
async fn resume_lists_the_earlier_sessions_and_replaces_the_conversation_with_the_one_chosen() {
    let mut harness = Harness::new().await;
    converse_then_start_over(&mut harness).await;
    let mut steps = command("second question");
    steps.extend(command("/resume"));
    steps.extend([Shot("sessions"), enter(), Wait(300), Shot("resumed")]);
    steps.extend(quit());

    let (terminal, pictures) = play(&mut harness, options(), steps, answer_all).await;

    insta::assert_snapshot!("the_session_picker", pictures.of("sessions"));
    let resumed = pictures.of("resumed");
    assert!(resumed.contains("first answer"), "{resumed}");
    assert!(
        !resumed.contains("second question"),
        "the screen was replaced: {resumed}"
    );
    assert_eq!(
        terminal.scrollback_text().matches("first answer").count(),
        0,
        "once, on screen"
    );
}

#[tokio::test]
async fn a_session_open_in_another_process_is_marked_in_the_picker_and_refused() {
    let mut harness = Harness::new().await;
    converse_then_start_over(&mut harness).await;
    let earlier = harness.core().sessions().await.unwrap().remove(0);
    let _held_elsewhere = harness.session_store().open(&earlier.id).unwrap();
    let mut steps = command("/resume");
    steps.extend([Shot("sessions"), enter(), Wait(200), Shot("refused")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert!(
        pictures.of("sessions").contains("in use elsewhere"),
        "{}",
        pictures.of("sessions")
    );
    assert!(
        pictures.of("refused").contains("error:"),
        "{}",
        pictures.of("refused")
    );
    assert!(
        pictures
            .of("refused")
            .replace('\n', " ")
            .contains("open in another velox process"),
        "{}",
        pictures.of("refused")
    );
}

#[tokio::test]
async fn new_clears_the_screen_and_starts_with_nothing_said() {
    let mut harness = Harness::new().await;
    let mut steps = command("hello");
    steps.extend([Wait(300), Shot("talked")]);
    steps.extend(command("/new"));
    steps.push(Shot("fresh"));
    steps.extend(quit());

    let (terminal, pictures) = play(&mut harness, options(), steps, answer_all).await;

    assert!(
        pictures.of("talked").contains("ok"),
        "{}",
        pictures.of("talked")
    );
    let fresh = pictures.of("fresh");
    assert!(!fresh.contains("hello") && !fresh.contains("ok"), "{fresh}");
    assert_eq!(terminal.scrollback_text(), "");
    assert_eq!(harness.core().history().await, []);
}

#[tokio::test]
async fn resume_says_so_when_there_is_nothing_to_resume() {
    let mut harness = Harness::new().await;
    let mut steps = command("/resume");
    steps.push(Shot("nothing"));
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert!(
        pictures
            .of("nothing")
            .contains("there is no earlier session in this directory"),
        "{}",
        pictures.of("nothing")
    );
}

#[tokio::test]
async fn reload_loads_the_config_again_and_a_broken_file_keeps_the_old_one() {
    let (plugin, _) = commands_plugin("cmds");
    let mut harness = Harness::with_plugins(vec![("cmds", plugin)]).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let with_options = || Options {
        config_path: Some(path.clone()),
        ..options()
    };
    std::fs::write(
        &path,
        "model = \"fake/fake-1\"\n[[plugin]]\nid = \"fake\"\n",
    )
    .unwrap();
    let mut steps = command("/reload");
    steps.extend([Shot("reloaded"), Type("/ec"), Shot("completing")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, with_options(), steps, silent).await;

    assert!(
        pictures.of("reloaded").contains("Reloaded"),
        "{}",
        pictures.of("reloaded")
    );
    assert!(
        !pictures.of("completing").contains("/echo"),
        "the plugin the new config leaves out is gone: {}",
        pictures.of("completing")
    );

    std::fs::write(&path, "model = [").unwrap();
    let mut steps = command("/reload");
    steps.push(Shot("broken"));
    steps.extend(quit());
    let (_, pictures) = play(&mut harness, with_options(), steps, silent).await;
    assert!(
        pictures
            .of("broken")
            .contains("not reloaded, the old config is kept"),
        "{}",
        pictures.of("broken")
    );
}

#[tokio::test]
async fn reload_without_a_config_file_says_so() {
    let mut harness = Harness::new().await;
    let mut steps = command("/reload");
    steps.push(Shot("shown"));
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert!(
        pictures
            .of("shown")
            .contains("there is no config file to reload")
    );
}

/// Answers the requests with "answer 1", "answer 2" and so on.
async fn answer_numbered(provider: &mut FakeProviderHandle) {
    let mut count = 0;
    while let Ok(Some(request)) =
        tokio::time::timeout(Duration::from_secs(3), provider.next_request()).await
    {
        count += 1;
        request.text(&format!("answer {count}"));
        request.finish();
    }
}

/// Two exchanges, then `/amend` and its picker with the newest message under the cursor.
fn two_questions_then_amend() -> Vec<Step> {
    let mut steps = command("first question");
    steps.extend(command("second question"));
    steps.extend(command("/amend"));
    steps
}

#[tokio::test]
async fn amend_lists_the_messages_newest_first_and_replays_what_is_kept_before_the_edit() {
    let mut harness = Harness::new().await;
    let mut steps = two_questions_then_amend();
    steps.extend([
        Shot("picker"),
        enter(),
        Shot("amending"),
        Type(" again"),
        enter(),
        Wait(300),
        Shot("replayed"),
    ]);
    steps.extend(quit());

    let (terminal, pictures) = play(&mut harness, options(), steps, answer_numbered).await;

    insta::assert_snapshot!("the_amend_picker", pictures.of("picker"));
    insta::assert_snapshot!("amending_a_message", pictures.of("amending"));
    insta::assert_snapshot!("after_amending_replays_the_rest", pictures.of("replayed"));
    assert_eq!(
        terminal.scrollback_text().matches("first question").count(),
        0,
        "the screen was replaced, not added to"
    );
    let requests = harness.provider.recorded().await;
    let sent = &requests.last().unwrap().messages;
    assert_eq!(
        (sent.len(), sent.last()),
        (
            3,
            Some(&velox_protocol::Message::user("second question again"))
        )
    );
}

#[tokio::test]
async fn escape_twice_on_an_empty_editor_opens_the_amend_picker() {
    let mut harness = Harness::new().await;
    let mut steps = command("first question");
    steps.extend([
        Key(KeyCode::Esc),
        Shot("armed"),
        Key(KeyCode::Esc),
        Shot("picker"),
    ]);
    steps.extend([Key(KeyCode::Esc)]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, answer_numbered).await;

    assert!(
        pictures.of("armed").contains("Press Esc again to amend"),
        "{}",
        pictures.of("armed")
    );
    let picker = pictures.of("picker");
    assert!(
        picker.contains("Amend a message") && picker.contains("first question"),
        "{picker}"
    );
}

#[tokio::test]
async fn one_escape_or_escapes_with_text_in_the_editor_open_nothing() {
    let mut harness = Harness::new().await;
    let mut steps = command("first question");
    steps.extend([
        Key(KeyCode::Esc),
        Type("draft"),
        Key(KeyCode::Esc),
        Shot("typed"),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, answer_numbered).await;

    let typed = pictures.of("typed");
    assert!(
        !typed.contains("Amend a message") && !typed.contains("Press Esc again"),
        "{typed}"
    );
    assert!(typed.contains("draft"), "{typed}");
}

#[tokio::test]
async fn escape_leaves_amending_with_nothing_changed() {
    let mut harness = Harness::new().await;
    let mut steps = two_questions_then_amend();
    steps.extend([enter(), Shot("amending"), Key(KeyCode::Esc), Shot("left")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, answer_numbered).await;

    assert!(pictures.of("amending").contains("amending message 2"));
    assert!(
        !pictures.of("left").contains("amending message"),
        "{}",
        pictures.of("left")
    );
    assert!(
        pictures.of("left").contains("answer 2"),
        "the conversation is as it was: {}",
        pictures.of("left")
    );
    assert_eq!(harness.core().history().await.len(), 4);
}

#[tokio::test]
async fn amending_in_the_middle_of_a_run_aborts_it_and_runs_again_from_the_edit() {
    let mut harness = Harness::new().await;
    let mut steps = vec![Type("go"), enter(), Wait(200)];
    steps.extend(command("/amend"));
    steps.extend([
        Shot("picker"),
        enter(),
        Type(" better"),
        enter(),
        Wait(400),
        Shot("amended"),
    ]);
    steps.extend(quit());
    let script = async |provider: &mut FakeProviderHandle| {
        provider
            .next_request()
            .await
            .unwrap()
            .text("half an answer");
        let second = provider.next_request().await.unwrap();
        second.text("a better answer");
        second.finish();
    };

    let (_, pictures) = play(&mut harness, options(), steps, script).await;

    assert!(
        pictures.of("picker").contains("Amend a message"),
        "/amend runs while the agent works: {}",
        pictures.of("picker")
    );
    let amended = pictures.of("amended");
    assert!(
        amended.contains("go better") && amended.contains("a better answer"),
        "{amended}"
    );
    assert!(
        !amended.contains("half an answer") && !amended.contains("Aborted"),
        "the aborted run left no trace: {amended}"
    );
    let requests = harness.provider.recorded().await;
    assert_eq!(
        requests.last().unwrap().messages,
        [velox_protocol::Message::user("go better")]
    );
}

#[tokio::test]
async fn amend_says_so_when_there_is_nothing_to_amend() {
    let mut harness = Harness::new().await;
    let mut steps = command("/amend");
    steps.push(Shot("nothing"));
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert!(
        pictures
            .of("nothing")
            .contains("there is no message to amend yet"),
        "{}",
        pictures.of("nothing")
    );
}

#[tokio::test]
async fn quit_leaves_velox() {
    let mut harness = Harness::new().await;

    // Without `/quit` this would wait for a keystroke for ever.
    let steps = command("/quit");
    let (_, _) = tokio::time::timeout(
        Duration::from_secs(5),
        play(&mut harness, options(), steps, silent),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn the_session_picker_of_r_returns_the_chosen_id_before_any_core_exists() {
    let mut harness = Harness::new().await;
    converse_then_start_over(&mut harness).await;
    let sessions = harness
        .session_store()
        .list_sessions(std::path::Path::new("/work/project"))
        .unwrap();
    let (sender, receiver) = mpsc::unbounded_channel();
    let terminal = Emulator::new(SIZE.height, SIZE.width);
    let shown = RefCell::new(String::new());

    let picking = pick_session_with(&sessions, SIZE, Keys { receiver }, terminal.clone());
    let typing = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        *shown.borrow_mut() = calm(&terminal.transcript());
        sender
            .send(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )))
            .unwrap();
    };
    let (picked, ()) = tokio::join!(picking, typing);

    insta::assert_snapshot!("the_r_picker", shown.borrow().as_str());
    assert_eq!(picked.unwrap(), Some(sessions[0].id.clone()));
    assert_eq!(terminal.transcript(), "", "the picker leaves no trace");
}

#[tokio::test]
async fn giving_up_on_the_session_picker_chooses_nothing() {
    let mut harness = Harness::new().await;
    converse_then_start_over(&mut harness).await;
    let sessions = harness
        .session_store()
        .list_sessions(std::path::Path::new("/work/project"))
        .unwrap();
    let (sender, receiver) = mpsc::unbounded_channel();
    sender
        .send(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)))
        .unwrap();

    let picked = pick_session_with(&sessions, SIZE, Keys { receiver }, Emulator::new(10, 40)).await;

    assert_eq!(picked.unwrap(), None);
}

#[tokio::test]
async fn a_run_a_plugin_starts_is_shown_like_one_the_user_started() {
    let mut harness = Harness::with_plugins(vec![(CALLS_ID, calls_plugin())]).await;
    let mut steps = command("/say what is up");
    steps.extend([Wait(300), Shot("answered")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, answer_all).await;

    let shown = pictures.of("answered");
    assert!(
        shown.contains("what is up"),
        "the message the plugin sent: {shown}"
    );
    assert!(shown.contains("ok"), "the model's answer: {shown}");
}
