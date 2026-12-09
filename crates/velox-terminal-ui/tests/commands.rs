//! Slash commands and `@` paths in the interactive Front-end: completion, the pickers, switching
//! sessions and reloading, against a real Core and a virtual terminal.

#![cfg(test)]

mod common;

use std::cell::RefCell;
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use tokio::sync::mpsc;
use velox_protocol::Message;
use velox_terminal_ui::{Keymap, Options, Theme, pick_session_with};
use velox_test_fakes::{
    CALLS_ID, Emulator, FakeProviderHandle, Harness, calls_plugin, collect, commands_plugin,
};

use common::{
    Keys, SIZE, Shot, Step, Type, Wait, calm, command, enter, key, options, play, quit, silent,
};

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
        key(KeyCode::Tab),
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
async fn a_slash_further_on_offers_the_skills_and_enter_sends_the_message_with_one_attached() {
    let mut harness = Harness::new().await;
    let mut steps = vec![Type("explain plugins /ve"), Shot("offered")];
    steps.extend([key(KeyCode::Tab), Type("too /v"), Shot("partial")]);
    steps.extend([enter(), Wait(300), Shot("sent")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, answer_all).await;

    let offered: Vec<_> = pictures
        .of("offered")
        .lines()
        .filter(|row| row.starts_with(" /"))
        .collect();
    assert_eq!(offered.len(), 1, "only the skill: {offered:?}");
    assert!(
        pictures.of("partial").contains("\n /velox"),
        "still offered"
    );
    assert!(
        pictures
            .of("sent")
            .contains("> explain plugins skill:velox too /v"),
        "enter sent it as typed: {}",
        pictures.of("sent")
    );
    let requests = harness.provider.recorded().await;
    let sent = requests
        .first()
        .and_then(|request| request.messages.last())
        .and_then(Message::user_text)
        .unwrap_or_default();
    assert!(sent.starts_with("<skill name=\"velox\""), "{sent}");
    assert!(sent.ends_with("explain plugins /velox too /v"), "{sent}");
}

#[tokio::test]
async fn escape_closes_the_candidates_without_aborting_anything() {
    let mut harness = Harness::new().await;
    let mut steps = vec![Type("/mo"), key(KeyCode::Esc), Shot("closed")];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    let closed = pictures.of("closed");
    assert!(!closed.contains("next message's model"), "{closed}");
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
        key(KeyCode::Down),
        key(KeyCode::Tab),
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
        key(KeyCode::Esc),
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
    steps.extend([key(KeyCode::Esc), Wait(300)]);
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
async fn model_opens_a_picker_with_details_and_choosing_one_stages_it_in_one_step() {
    let mut harness = Harness::new().await;
    let mut steps = command("/model");
    steps.extend([
        Shot("models"),
        key(KeyCode::Down),
        Shot("second"),
        enter(),
        Wait(100),
        Shot("staged"),
    ]);
    steps.extend(command("/thinking"));
    steps.extend([
        key(KeyCode::Down),
        key(KeyCode::Down),
        Shot("levels"),
        enter(),
        Wait(100),
        Shot("staged with a level"),
    ]);
    steps.extend(command("hello"));
    steps.extend([Wait(300), Shot("after the message")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, answer_all).await;

    insta::assert_snapshot!("the_model_picker", pictures.of("models"));
    insta::assert_snapshot!("the_detail_pane_follows_the_cursor", pictures.of("second"));
    insta::assert_snapshot!("a_chosen_model_is_staged_not_used", pictures.of("staged"));
    insta::assert_snapshot!(
        "the_level_picker_is_for_the_staged_model",
        pictures.of("levels")
    );
    insta::assert_snapshot!(
        "a_staged_level_shows_beside_the_model_in_use",
        pictures.of("staged with a level")
    );
    insta::assert_snapshot!(
        "the_message_took_the_staged_selection_with_it",
        pictures.of("after the message")
    );
    let requests = harness.provider.recorded().await;
    let request = requests.last().unwrap();
    assert_eq!(
        (request.model.as_str(), request.thinking),
        ("fake-2", velox_protocol::ThinkingLevel::High)
    );
}

#[tokio::test]
async fn the_level_picker_starts_from_the_level_staged() {
    let mut harness = Harness::new().await;
    let mut steps = command("/model");
    steps.extend([key(KeyCode::Down), enter(), Wait(100)]);
    steps.extend(command("/thinking"));
    steps.extend([key(KeyCode::Down), key(KeyCode::Down), enter(), Wait(100)]);
    steps.extend(command("/thinking"));
    steps.extend([Shot("levels"), key(KeyCode::Esc)]);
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
        key(KeyCode::Esc),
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
    assert_eq!(harness.core().model().unwrap().id, "fake-1");
}

#[tokio::test]
async fn thinking_is_a_select_for_a_model_that_reasons_and_a_notice_for_one_that_does_not() {
    let mut harness = Harness::new().await;
    let mut steps = command("/thinking");
    steps.push(Shot("plain model"));
    steps.extend(command("/model"));
    steps.extend([key(KeyCode::Down), enter(), Wait(100)]);
    steps.extend(command("/thinking"));
    steps.extend([key(KeyCode::Down), Shot("select"), enter(), Shot("chosen")]);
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
async fn a_session_open_in_another_process_is_marked_in_the_picker_and_resumed_as_a_copy() {
    let mut harness = Harness::new().await;
    converse_then_start_over(&mut harness).await;
    let earlier = harness.core().sessions().await.unwrap().remove(0);
    let _held_elsewhere = harness.session_store().open(&earlier.id).unwrap();
    let mut steps = command("/resume");
    steps.extend([Shot("sessions"), enter(), Wait(200), Shot("resumed")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert!(
        pictures
            .of("sessions")
            .contains("in use elsewhere, resumes as a copy"),
        "{}",
        pictures.of("sessions")
    );
    let resumed = pictures.of("resumed");
    assert!(resumed.contains("first answer"), "{resumed}");
    assert!(
        resumed
            .replace('\n', " ")
            .contains("open in another velox process"),
        "{resumed}"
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
    let mut steps = vec![common::ctrl('c')];
    steps.extend(command("/reload"));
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
        key(KeyCode::Esc),
        Shot("armed"),
        key(KeyCode::Esc),
        Shot("picker"),
    ]);
    steps.extend([key(KeyCode::Esc)]);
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
        key(KeyCode::Esc),
        Type("draft"),
        key(KeyCode::Esc),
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
    steps.extend([enter(), Shot("amending"), key(KeyCode::Esc), Shot("left")]);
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

    let keymap = Keymap::default();

    let picking = pick_session_with(
        &sessions,
        SIZE,
        Keys::new(receiver),
        terminal.clone(),
        &keymap,
        Theme::default(),
    );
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

    let picked = pick_session_with(
        &sessions,
        SIZE,
        Keys::new(receiver),
        Emulator::new(10, 40),
        &Keymap::default(),
        Theme::default(),
    )
    .await;

    assert_eq!(picked.unwrap(), None);
}

/// What the session picker of `-r` returns for `keys` pressed, with the keymap `keybinds`
/// describes, and the hint it showed.
async fn picking_with(keybinds: &str, keys: Vec<Event>) -> (Option<String>, String) {
    let mut harness = Harness::new().await;
    converse_then_start_over(&mut harness).await;
    let sessions = harness
        .session_store()
        .list_sessions(std::path::Path::new("/work/project"))
        .unwrap();
    let keymap = Keymap::parse(keybinds, std::path::Path::new("keybinds.toml")).unwrap();
    let (sender, receiver) = mpsc::unbounded_channel();
    let terminal = Emulator::new(SIZE.height, SIZE.width);
    let shown = RefCell::new(String::new());

    let picking = pick_session_with(
        &sessions,
        SIZE,
        Keys::new(receiver),
        terminal.clone(),
        &keymap,
        Theme::default(),
    );
    let typing = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        *shown.borrow_mut() = calm(&terminal.transcript());
        for event in keys {
            sender.send(event).unwrap();
        }
    };
    let (picked, ()) = tokio::join!(picking, typing);

    let picked = picked.unwrap().map(|id| {
        let position = sessions.iter().position(|session| session.id == id);
        format!("session {}", position.unwrap())
    });
    (picked, shown.into_inner())
}

fn pressed(code: KeyCode, modifiers: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, modifiers))
}

#[tokio::test]
async fn the_session_picker_of_r_follows_a_rebound_key_and_names_it() {
    let keys = vec![
        pressed(KeyCode::Enter, KeyModifiers::NONE),
        pressed(KeyCode::Char('j'), KeyModifiers::CONTROL),
    ];

    let (picked, shown) = picking_with("[picker]\nchoose = \"ctrl+j\"\n", keys).await;

    assert_eq!(picked.as_deref(), Some("session 0"));
    assert!(shown.contains("ctrl+j choose"), "{shown}");
}

#[tokio::test]
async fn the_session_picker_of_r_does_not_give_up_on_a_key_that_is_turned_off() {
    let keys = vec![
        pressed(KeyCode::Esc, KeyModifiers::NONE),
        pressed(KeyCode::Enter, KeyModifiers::NONE),
    ];

    let (picked, shown) = picking_with("[dialog]\ncancel = []\n", keys).await;

    assert_eq!(
        picked.as_deref(),
        Some("session 0"),
        "escape did not give up"
    );
    assert!(!shown.contains("cancel"), "{shown}");
}

#[tokio::test]
async fn the_session_picker_of_r_ignores_the_release_of_a_key() {
    let release = KeyEvent::new_with_kind(
        KeyCode::Esc,
        KeyModifiers::NONE,
        crossterm::event::KeyEventKind::Release,
    );
    let keys = vec![
        Event::Key(release),
        pressed(KeyCode::Enter, KeyModifiers::NONE),
    ];

    let (picked, _) = picking_with("", keys).await;

    assert_eq!(picked.as_deref(), Some("session 0"));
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

/// Options for a working directory holding `files`.
fn options_in(root: &tempfile::TempDir, files: &[&str]) -> Options {
    for file in files {
        let path = root.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        if !file.ends_with('/') {
            std::fs::write(path, "").unwrap();
        }
    }
    Options {
        cwd: root.path().to_path_buf(),
        ..options()
    }
}

#[tokio::test]
async fn typing_the_exact_name_of_a_directory_offers_it_first_and_tab_takes_it() {
    let root = tempfile::tempdir().unwrap();
    let options = options_in(
        &root,
        &[
            "Wallpapers/Aether/sky.png",
            "Games/Blizzard Entertainment/Hearthstone/Player-prev.log",
            "notes/wallpapers.txt",
        ],
    );
    let mut harness = Harness::new().await;
    let mut steps = vec![
        Type("look at @Wallpapers"),
        Wait(400),
        Shot("offered"),
        key(KeyCode::Tab),
        Shot("taken"),
        Wait(400),
        Shot("inside"),
    ];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options, steps, silent).await;

    let offered = pictures.of("offered");
    let first = offered.lines().find(|row| row.starts_with(" @"));
    assert_eq!(first, Some(" @Wallpapers/"), "{offered}");
    assert!(!offered.contains("Hearthstone"), "{offered}");
    assert!(
        pictures.of("taken").contains("look at @Wallpapers/"),
        "{}",
        pictures.of("taken")
    );
    assert!(
        pictures.of("inside").contains("@Wallpapers/Aether/"),
        "the directory's entries are offered next: {}",
        pictures.of("inside")
    );
}

#[tokio::test]
async fn a_name_that_matches_nothing_offers_nothing() {
    let root = tempfile::tempdir().unwrap();
    let options = options_in(&root, &["Games/Blizzard Entertainment/Hearthstone/a.log"]);
    let mut harness = Harness::new().await;
    let mut steps = vec![Type("@Aether"), Wait(400), Shot("none")];
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options, steps, silent).await;

    assert!(
        !pictures.of("none").contains("Hearthstone"),
        "{}",
        pictures.of("none")
    );
}
