//! Answering a questionnaire in the interactive Front-end: tabs, option rows, the "Type
//! something." row, multi-select, notes, previews, the height cap, the Submit review and
//! declining, played as keys on a virtual terminal while a plugin waits for the answer.

use std::cell::RefCell;
use std::path::Path;
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use serde_json::{Value, json};
use velox_protocol::{Answer, QuestionAnswer, QuestionnaireAnswer};
use velox_terminal_ui::{Keymap, Options, Size};
use velox_test_fakes::{FakeProviderHandle, tool_results};

use super::harness;
use crate::common::{
    self, SIZE, Shot, Step, Type, Wait, ctrl, enter, key, options, play, play_on, quit,
};

/// A question as the plugin sends it: `options` are `(label, description)`.
fn question(header: &str, text: &str, options: &[(&str, &str)], multi_select: bool) -> Value {
    let options: Vec<Value> = options
        .iter()
        .map(|(label, description)| json!({ "label": label, "description": description }))
        .collect();
    json!({ "question": text, "header": header, "options": options, "multi_select": multi_select })
}

fn database() -> Value {
    question(
        "Database",
        "Which database should we use?",
        &[
            (
                "Postgres (Recommended)",
                "Relational, and the team knows it.",
            ),
            ("SQLite", "One file, no server."),
        ],
        false,
    )
}

fn features() -> Value {
    question(
        "Features",
        "Which features should be enabled?",
        &[
            ("Auth", "Login and sessions."),
            ("Billing", "Stripe checkout and invoices."),
            ("Audit log", "Who changed what."),
        ],
        true,
    )
}

fn deploy() -> Value {
    question(
        "Deploy",
        "Where should it deploy?",
        &[("Fly", "Close to the users."), ("Render", "Simple to run.")],
        false,
    )
}

/// Database, Features and Deploy, in that order.
fn three_questions() -> Vec<Value> {
    vec![database(), features(), deploy()]
}

/// The arguments of the fake `ask` tool that put `questions` to the user.
fn ask(questions: Vec<Value>) -> Value {
    json!({ "dialog": { "kind": "questionnaire", "questions": Value::Array(questions) } })
}

/// Types "go", and waits for the questions to be on show.
fn asked() -> Vec<Step> {
    vec![Type("go"), enter(), Wait(400)]
}

fn shift_tab() -> Step {
    Step::Input(Event::Key(KeyEvent::new(
        KeyCode::BackTab,
        KeyModifiers::SHIFT,
    )))
}

fn digit(digit: char) -> Step {
    key(KeyCode::Char(digit))
}

/// Declines the questions that are on show, so that the scenario can quit.
fn decline() -> [Step; 3] {
    [key(KeyCode::Esc), key(KeyCode::Esc), Wait(250)]
}

/// Plays the model: it asks `calls` with the `ask` tool at once, then says "ok". What the tool
/// answered goes into `answers`, one entry per call.
async fn asking(
    provider: &mut FakeProviderHandle,
    calls: &[Value],
    answers: &RefCell<Vec<String>>,
) {
    let request = provider.next_request().await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    for (index, args) in calls.iter().enumerate() {
        request.tool_call(&format!("c{index}"), "ask", args.clone());
    }
    request.finish_tool_use();
    let request = provider.next_request().await.unwrap();
    answers.borrow_mut().extend(
        tool_results(&request.request().messages)
            .into_iter()
            .map(|(_, _, text)| text),
    );
    request.text("ok");
    request.finish();
}

/// Plays `steps` while the model asks `questions`; what the plugin was told and the pictures.
async fn answer(questions: Vec<Value>, steps: Vec<Step>) -> (Vec<String>, common::Pictures) {
    answer_with(options(), questions, steps).await
}

/// [`answer`], with the Front-end started with `options`.
async fn answer_with(
    options: Options,
    questions: Vec<Value>,
    steps: Vec<Step>,
) -> (Vec<String>, common::Pictures) {
    answer_on(SIZE, options, questions, steps).await
}

/// [`answer_with`], on a terminal of `size`.
async fn answer_on(
    size: Size,
    options: Options,
    questions: Vec<Value>,
    steps: Vec<Step>,
) -> (Vec<String>, common::Pictures) {
    let mut harness = harness().await;
    let answers = RefCell::new(Vec::new());
    let mut all = asked();
    all.extend(steps);
    all.extend(quit());
    let calls = [ask(questions)];
    let (_, pictures) = play_on(size, &mut harness, options, all, async |provider| {
        asking(provider, &calls, &answers).await;
    })
    .await;
    (answers.into_inner(), pictures)
}

/// The line of `picture` that holds the tab strip: the one with Submit on it, or the cut tabs.
fn tab_strip(picture: &str) -> &str {
    picture
        .lines()
        .find(|line| line.contains("Submit") || line.contains('›'))
        .unwrap_or_else(|| panic!("no tab strip: {picture}"))
}

/// What the `ask` tool says when the user submitted `answers`, one per question.
fn submitted(answers: Vec<QuestionAnswer>) -> String {
    sent(QuestionnaireAnswer {
        answers,
        note: None,
    })
}

/// What the `ask` tool says when the user submitted `answer`.
fn sent(answer: QuestionnaireAnswer) -> String {
    format!("answered {:?}", Answer::Questionnaire(answer))
}

fn chosen(labels: &[&str]) -> QuestionAnswer {
    QuestionAnswer {
        selected: labels.iter().map(|label| (*label).to_owned()).collect(),
        ..QuestionAnswer::default()
    }
}

fn typed(text: &str) -> QuestionAnswer {
    QuestionAnswer {
        typed: Some(text.to_owned()),
        ..QuestionAnswer::default()
    }
}

fn blank() -> QuestionAnswer {
    QuestionAnswer::default()
}

/// `answer`, with the note `note` on it.
fn noted(answer: QuestionAnswer, note: &str) -> QuestionAnswer {
    QuestionAnswer {
        note: Some(note.to_owned()),
        ..answer
    }
}

#[tokio::test]
async fn digits_answer_and_advance_and_enter_on_the_submit_tab_sends_the_answers() {
    let (answers, pictures) = answer(
        three_questions(),
        vec![
            Shot("first question"),
            digit('1'),
            Shot("second question"),
            digit('1'),
            digit('3'),
            enter(),
            digit('2'),
            Shot("review"),
            enter(),
            Wait(250),
        ],
    )
    .await;

    insta::assert_snapshot!(
        "a_questionnaire_single_select",
        pictures.of("first question")
    );
    insta::assert_snapshot!(
        "a_questionnaire_multi_select",
        pictures.of("second question")
    );
    insta::assert_snapshot!("a_questionnaire_review", pictures.of("review"));
    assert_eq!(
        answers,
        [submitted(vec![
            chosen(&["Postgres (Recommended)"]),
            chosen(&["Auth", "Audit log"]),
            chosen(&["Render"]),
        ])]
    );
}

#[tokio::test]
async fn enter_answers_with_the_row_under_the_cursor_and_the_arrows_move_it_round() {
    let (answers, _) = answer(
        three_questions(),
        vec![
            key(KeyCode::Down),
            enter(),
            key(KeyCode::Up),
            key(KeyCode::Up),
            enter(),
            ctrl('n'),
            enter(),
            enter(),
            Wait(250),
        ],
    )
    .await;

    // Up from the first row wraps to "Type something.", and up again to the last option.
    assert_eq!(
        answers,
        [submitted(vec![
            chosen(&["SQLite"]),
            chosen(&["Audit log"]),
            chosen(&["Render"]),
        ])]
    );
}

#[tokio::test]
async fn tabs_switch_questions_wrapping_through_submit_and_mark_the_answered_ones() {
    let (answers, pictures) = answer(
        three_questions(),
        vec![
            key(KeyCode::Tab),
            key(KeyCode::Right),
            Shot("deploy"),
            digit('1'),
            Shot("submit"),
            key(KeyCode::Tab),
            Shot("wrapped"),
            shift_tab(),
            key(KeyCode::Left),
            Shot("back"),
            enter(),
            Shot("answered again"),
        ]
        .into_iter()
        .chain(decline())
        .collect(),
    )
    .await;

    assert!(
        pictures.of("deploy").contains("Where should it deploy?"),
        "{}",
        pictures.of("deploy")
    );
    let submit = pictures.of("submit");
    assert!(submit.contains("Deploy ✓"), "{submit}");
    assert!(
        submit.contains("Database and Features go back unanswered."),
        "{submit}"
    );
    assert!(
        pictures
            .of("wrapped")
            .contains("Which database should we use?"),
        "{}",
        pictures.of("wrapped")
    );
    assert!(
        pictures.of("back").contains("Where should it deploy?"),
        "{}",
        pictures.of("back")
    );
    let again = pictures.of("answered again");
    assert!(again.contains("Review your answers"), "{again}");
    assert_eq!(answers, ["cancelled"]);
}

#[tokio::test]
async fn a_multi_select_ticks_with_space_and_digits_and_enter_finishes() {
    let (answers, pictures) = answer(
        vec![features(), deploy()],
        vec![
            key(KeyCode::Char(' ')),
            digit('2'),
            digit('1'),
            Shot("ticked"),
            enter(),
            enter(),
            enter(),
            Wait(250),
        ],
    )
    .await;

    let ticked = pictures.of("ticked");
    assert!(ticked.contains("[ ] Auth"), "{ticked}");
    assert!(ticked.contains("[x] Billing"), "{ticked}");
    assert!(ticked.contains("space tick"), "{ticked}");
    assert_eq!(
        answers,
        [submitted(vec![chosen(&["Billing"]), chosen(&["Fly"])])]
    );
}

#[tokio::test]
async fn enter_on_a_multi_select_with_nothing_ticked_ticks_the_row_under_the_cursor() {
    let (answers, _) = answer(
        vec![features(), deploy()],
        vec![
            key(KeyCode::Down),
            enter(),
            key(KeyCode::Tab),
            enter(),
            Wait(250),
        ],
    )
    .await;

    assert_eq!(answers, [submitted(vec![chosen(&["Billing"]), blank()])]);
}

#[tokio::test]
async fn the_type_something_row_is_the_editor_while_the_cursor_is_on_it() {
    let (answers, pictures) = answer(
        three_questions(),
        vec![
            Shot("placeholder"),
            digit('3'),
            Shot("writing"),
            digit('1'),
            key(KeyCode::Char('n')),
            key(KeyCode::Char(' ')),
            Type("SQL"),
            Shot("typed"),
            key(KeyCode::Up),
            Shot("left the row"),
            key(KeyCode::Down),
            enter(),
            Wait(100),
            Shot("answered"),
        ]
        .into_iter()
        .chain(decline())
        .collect(),
    )
    .await;

    assert!(
        pictures.of("placeholder").contains("3. Type something."),
        "{}",
        pictures.of("placeholder")
    );
    let writing = pictures.of("writing");
    assert!(writing.contains("enter answer"), "{writing}");
    assert!(
        pictures.of("typed").contains("3. 1n SQL"),
        "{}",
        pictures.of("typed")
    );
    let left = pictures.of("left the row");
    assert!(
        left.contains("▸ 2. SQLite") && left.contains("1n SQL"),
        "{left}"
    );
    assert!(
        pictures
            .of("answered")
            .contains("Which features should be enabled?"),
        "{}",
        pictures.of("answered")
    );
    assert_eq!(answers, ["cancelled"]);
}

#[tokio::test]
async fn a_blank_enter_in_the_type_something_row_does_nothing() {
    let (answers, pictures) = answer(
        three_questions(),
        [
            digit('3'),
            Type("   "),
            enter(),
            Wait(100),
            Shot("still here"),
        ]
        .into_iter()
        .chain(decline())
        .collect(),
    )
    .await;

    let still = pictures.of("still here");
    assert!(still.contains("Which database should we use?"), "{still}");
    assert_eq!(answers, ["cancelled"]);
}

#[tokio::test]
async fn on_a_single_select_question_typing_and_choosing_replace_each_other() {
    let (answers, pictures) = answer(
        vec![database(), deploy()],
        vec![
            digit('1'),
            shift_tab(),
            digit('3'),
            Type("MySQL"),
            key(KeyCode::Tab),
            digit('3'),
            Type("Hetzner"),
            key(KeyCode::Up),
            digit('2'),
            Shot("review"),
            enter(),
            Wait(250),
        ],
    )
    .await;

    let review = pictures.of("review");
    assert!(review.contains("typed: MySQL"), "{review}");
    assert_eq!(
        answers,
        [submitted(vec![typed("MySQL"), chosen(&["Render"])])]
    );
}

#[tokio::test]
async fn attaching_an_image_does_nothing_while_a_text_box_has_the_keys() {
    let options = Options {
        clipboard: common::clipboard([common::Read {
            image: Some(1),
            hangs: false,
        }]),
        ..options()
    };
    let (answers, pictures) = answer_with(
        options,
        vec![database(), deploy()],
        vec![
            digit('3'),
            Type("MySQL"),
            ctrl('v'),
            Wait(150),
            Shot("typing"),
            key(KeyCode::Tab),
            digit('1'),
            enter(),
            Wait(250),
            Shot("after"),
        ],
    )
    .await;

    assert!(pictures.of("typing").contains("MySQL"));
    assert!(
        !pictures.of("after").contains("[image"),
        "{}",
        pictures.of("after")
    );
    assert_eq!(answers, [submitted(vec![typed("MySQL"), chosen(&["Fly"])])]);
}

#[tokio::test]
async fn a_rebound_choose_key_answers_with_the_text_being_written_and_submits() {
    let keybinds = "[questionnaire]\nchoose = \"ctrl+s\"\n";
    let options = Options {
        keymap: Keymap::parse(keybinds, Path::new("keybinds.toml")).unwrap(),
        ..options()
    };
    let (answers, pictures) = answer_with(
        options,
        vec![database(), deploy()],
        vec![
            digit('3'),
            Type("MySQL"),
            ctrl('s'),
            Shot("deploy"),
            digit('1'),
            ctrl('s'),
            Wait(250),
        ],
    )
    .await;

    assert!(
        pictures.of("deploy").contains("ctrl+s choose"),
        "{}",
        pictures.of("deploy")
    );
    assert_eq!(answers, [submitted(vec![typed("MySQL"), chosen(&["Fly"])])]);
}

#[tokio::test]
async fn a_multi_select_counts_typed_text_beside_the_ticks() {
    let (answers, pictures) = answer(
        vec![features(), deploy()],
        vec![
            digit('1'),
            digit('4'),
            Type("rate limits"),
            key(KeyCode::Up),
            Shot("ticked by typing"),
            key(KeyCode::Down),
            enter(),
            key(KeyCode::Tab),
            enter(),
            Wait(250),
        ],
    )
    .await;

    let ticked = pictures.of("ticked by typing");
    assert!(ticked.contains("[x] rate limits"), "{ticked}");
    assert_eq!(
        answers,
        [submitted(vec![
            QuestionAnswer {
                typed: Some("rate limits".to_owned()),
                ..chosen(&["Auth"])
            },
            blank(),
        ])]
    );
}

#[tokio::test]
async fn a_single_question_has_no_tabs_and_submits_on_answer() {
    let (answers, pictures) =
        answer(vec![deploy()], vec![Shot("asking"), digit('2'), Wait(250)]).await;

    let asking = pictures.of("asking");
    assert!(!asking.contains("Submit"), "{asking}");
    assert!(!asking.contains("tab next"), "{asking}");
    assert_eq!(answers, [submitted(vec![chosen(&["Render"])])]);
}

#[tokio::test]
async fn declining_takes_the_cancel_key_twice_in_a_row() {
    let (answers, pictures) = answer(
        three_questions(),
        vec![
            key(KeyCode::Esc),
            Shot("armed"),
            key(KeyCode::Down),
            Shot("disarmed"),
            key(KeyCode::Esc),
            key(KeyCode::Esc),
            Wait(250),
            Shot("declined"),
        ],
    )
    .await;

    let armed = pictures.of("armed");
    assert!(
        armed.contains("Press Esc again to decline the questions"),
        "{armed}"
    );
    assert!(armed.contains("Which database"), "still open: {armed}");
    let disarmed = pictures.of("disarmed");
    assert!(!disarmed.contains("again to decline"), "{disarmed}");
    assert!(
        disarmed.contains("▸ 2. SQLite"),
        "the key did its job: {disarmed}"
    );
    assert_eq!(answers, ["cancelled"]);
    assert!(
        !pictures.of("declined").contains("Which database"),
        "{}",
        pictures.of("declined")
    );
}

#[tokio::test]
async fn the_cancel_key_arms_decline_while_writing_and_a_typed_key_disarms_it() {
    let (answers, pictures) = answer(
        three_questions(),
        vec![
            digit('3'),
            key(KeyCode::Esc),
            Shot("armed"),
            key(KeyCode::Char('x')),
            Shot("typed"),
            enter(),
            Wait(100),
            key(KeyCode::Esc),
            key(KeyCode::Esc),
            Wait(250),
        ],
    )
    .await;

    assert!(
        pictures.of("armed").contains("again to decline"),
        "{}",
        pictures.of("armed")
    );
    let typed = pictures.of("typed");
    assert!(
        !typed.contains("again to decline") && typed.contains("3. x"),
        "{typed}"
    );
    assert_eq!(answers, ["cancelled"]);
}

#[tokio::test]
async fn ctrl_u_and_ctrl_d_scroll_the_conversation_behind_the_questions() {
    let mut harness = harness().await;
    let answers = RefCell::new(Vec::new());
    let mut steps = asked();
    steps.extend([
        Shot("latest"),
        ctrl('u'),
        Shot("up"),
        ctrl('d'),
        Shot("back"),
        digit('3'),
        ctrl('u'),
        Shot("up while writing"),
    ]);
    steps.extend(decline());
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, async |provider| {
        let request = provider.next_request().await.unwrap();
        let lines: Vec<String> = (1..=40).map(|n| format!("line {n:02}\n")).collect();
        request.text(&lines.join("\n"));
        request.tool_call("c0", "ask", ask(vec![database(), deploy()]));
        request.finish_tool_use();
        let request = provider.next_request().await.unwrap();
        answers.borrow_mut().extend(
            tool_results(&request.request().messages)
                .into_iter()
                .map(|(_, _, text)| text),
        );
        request.text("ok");
        request.finish();
    })
    .await;

    // Away from the latest, the conversation offers to jump back to it.
    let scrolled = |shot: &str| pictures.of(shot).contains("Jump to latest");
    assert!(!scrolled("latest"), "{}", pictures.of("latest"));
    assert!(scrolled("up"), "{}", pictures.of("up"));
    assert!(
        pictures.of("up").contains("Which database"),
        "the questions stay"
    );
    assert!(!scrolled("back"), "{}", pictures.of("back"));
    assert!(
        scrolled("up while writing"),
        "{}",
        pictures.of("up while writing")
    );
}

#[tokio::test]
async fn a_tab_strip_that_does_not_fit_shows_the_current_tab_and_cuts_long_headers() {
    let long = |header: &str| {
        question(
            header,
            &format!("About {header}?"),
            &[("Yes", "Do it."), ("No", "Leave it.")],
            false,
        )
    };
    let (_, pictures) = answer(
        vec![
            long("Authentication"),
            long("数据库选择数据库选择"),
            long("Deployment target"),
            long("Observability"),
        ],
        [
            key(KeyCode::Tab),
            Shot("second"),
            key(KeyCode::Tab),
            Shot("third"),
        ]
        .into_iter()
        .chain(decline())
        .collect(),
    )
    .await;

    let second = tab_strip(pictures.of("second"));
    assert!(
        second.contains("数据库选择数据…"),
        "cut to 16 columns: {second}"
    );
    assert!(second.contains('›'), "more to the right: {second}");
    let third = tab_strip(pictures.of("third"));
    assert!(third.contains("Deployment targ…"), "{third}");
    assert!(third.contains('‹') && third.contains('›'), "{third}");
    assert!(!third.contains("Authentication"), "{third}");
}

#[tokio::test]
async fn a_second_questionnaire_waits_its_turn_with_the_queue_note_beside_the_tabs() {
    let mut harness = harness().await;
    let answers = RefCell::new(Vec::new());
    let mut steps = asked();
    steps.extend([
        Shot("first of two"),
        digit('1'),
        digit('1'),
        enter(),
        Wait(150),
        Shot("second of two"),
        digit('2'),
        Wait(250),
    ]);
    steps.extend(quit());
    let calls = [ask(vec![database(), deploy()]), ask(vec![deploy()])];

    let (_, pictures) = play(&mut harness, options(), steps, async |provider| {
        asking(provider, &calls, &answers).await;
    })
    .await;

    let strip = tab_strip(pictures.of("first of two"));
    assert!(strip.contains("dialog 1 of 2"), "{strip}");
    assert_eq!(
        answers.into_inner(),
        [
            submitted(vec![chosen(&["Postgres (Recommended)"]), chosen(&["Fly"])]),
            submitted(vec![chosen(&["Render"])]),
        ]
    );
}

/// `question` with `previews` on its options, in order.
fn with_previews(mut question: Value, previews: &[&str]) -> Value {
    for (index, preview) in previews.iter().enumerate() {
        question["options"][index]["preview"] = json!(preview);
    }
    question
}

/// A single-select question whose options have previews; the last is too long for any box.
fn layout() -> Value {
    let long: Vec<String> = (1..=30).map(|n| format!("section {n:02}")).collect();
    with_previews(
        question(
            "Layout",
            "Which layout should the settings page use?",
            &[
                ("Sidebar (Recommended)", "Sections in a left column."),
                ("Tabs", "Sections as tabs along the top."),
                ("Single page", "Everything on one scrolling page."),
            ],
            false,
        ),
        &[
            "```\n+---------+-----------------+\n| General | Name  [_______] |\n| Theme   | Email [_______] |\n+---------+-----------------+\n```",
            "**Tabs** along the top:\n\n- General\n- Theme",
            &format!("```\n{}\n```", long.join("\n")),
        ],
    )
}

const WIDE: Size = Size {
    width: 120,
    height: 30,
};

const NARROW: Size = Size {
    width: 80,
    height: 30,
};

/// The rows of `picture` from the tab strip down, which is the questionnaire and the footer.
fn dialog(picture: &str) -> String {
    let lines: Vec<&str> = picture.lines().collect();
    let strip = lines
        .iter()
        .position(|line| line.contains("Submit"))
        .unwrap_or_else(|| panic!("no tab strip: {picture}"));
    lines[strip..].join("\n")
}

#[tokio::test]
async fn a_note_is_kept_on_enter_and_on_esc_answers_nothing_and_goes_with_the_answers() {
    let (answers, pictures) = answer(
        vec![database(), deploy()],
        vec![
            key(KeyCode::Char('n')),
            Type("keep it small"),
            Shot("writing"),
            enter(),
            Shot("saved"),
            digit('1'),
            key(KeyCode::Char('n')),
            Type("ask ops"),
            key(KeyCode::Esc),
            Shot("saved with esc"),
            key(KeyCode::Tab),
            key(KeyCode::Char('n')),
            Shot("on all"),
            Type("ship by Friday"),
            enter(),
            Shot("review"),
            enter(),
            Wait(250),
        ],
    )
    .await;

    let writing = pictures.of("writing");
    assert!(writing.contains("── note on Database ──"), "{writing}");
    assert!(writing.contains("keep it small"), "{writing}");
    assert!(writing.contains("enter save"), "{writing}");
    let saved = pictures.of("saved");
    assert!(saved.contains("note: keep it small"), "{saved}");
    assert!(
        !saved.contains("Database ✓"),
        "a note is no answer: {saved}"
    );
    let with_esc = pictures.of("saved with esc");
    assert!(with_esc.contains("note: ask ops"), "{with_esc}");
    assert!(!with_esc.contains("again to decline"), "{with_esc}");
    assert!(
        pictures
            .of("on all")
            .contains("── note on all questions ──"),
        "{}",
        pictures.of("on all")
    );
    insta::assert_snapshot!(
        "a_questionnaire_review_with_notes",
        dialog(pictures.of("review"))
    );
    assert_eq!(
        answers,
        [sent(QuestionnaireAnswer {
            answers: vec![
                noted(chosen(&["Postgres (Recommended)"]), "keep it small"),
                noted(blank(), "ask ops"),
            ],
            note: Some("ship by Friday".to_owned()),
        })]
    );
}

#[tokio::test]
async fn emptying_a_note_removes_it() {
    let (answers, pictures) = answer(
        vec![deploy()],
        vec![
            key(KeyCode::Char('n')),
            Type("x"),
            enter(),
            key(KeyCode::Char('n')),
            key(KeyCode::Backspace),
            enter(),
            Shot("removed"),
            digit('1'),
            Wait(250),
        ],
    )
    .await;

    let removed = pictures.of("removed");
    assert!(!removed.contains("note:"), "{removed}");
    assert_eq!(answers, [submitted(vec![chosen(&["Fly"])])]);
}

#[tokio::test]
async fn a_rebound_note_key_opens_the_note_and_the_hint_names_it() {
    let keybinds = "[questionnaire]\nnote = \"ctrl+o\"\n";
    let options = Options {
        keymap: Keymap::parse(keybinds, Path::new("keybinds.toml")).unwrap(),
        ..options()
    };
    let (answers, pictures) = answer_with(
        options,
        vec![deploy()],
        vec![
            Shot("asking"),
            key(KeyCode::Char('n')),
            Shot("n does nothing"),
            ctrl('o'),
            Type("later"),
            enter(),
            digit('2'),
            Wait(250),
        ],
    )
    .await;

    let asking = pictures.of("asking");
    assert!(asking.contains("ctrl+o note"), "{asking}");
    assert!(
        !pictures.of("n does nothing").contains("note on"),
        "{}",
        pictures.of("n does nothing")
    );
    assert_eq!(
        answers,
        [submitted(vec![noted(chosen(&["Render"]), "later")])]
    );
}

#[tokio::test]
async fn a_preview_sits_beside_the_options_on_a_wide_terminal_and_goes_on_type_something() {
    let (_, pictures) = answer_on(
        WIDE,
        options(),
        vec![layout(), deploy()],
        [
            Shot("first"),
            key(KeyCode::Down),
            key(KeyCode::Down),
            Shot("cut"),
            key(KeyCode::Down),
            Shot("writing"),
        ]
        .into_iter()
        .chain(decline())
        .collect(),
    )
    .await;

    insta::assert_snapshot!("a_preview_beside_the_options", dialog(pictures.of("first")));
    let cut = dialog(pictures.of("cut"));
    assert!(cut.contains("section 01"), "{cut}");
    assert!(cut.contains("more lines ───┘"), "{cut}");
    let writing = dialog(pictures.of("writing"));
    assert!(!writing.contains('┌'), "{writing}");
}

#[tokio::test]
async fn a_preview_stacks_under_the_options_on_a_narrow_terminal_and_is_cut_to_fit() {
    let (_, pictures) = answer_on(
        NARROW,
        options(),
        vec![layout(), deploy()],
        [
            Shot("first"),
            key(KeyCode::Down),
            key(KeyCode::Down),
            Shot("cut"),
        ]
        .into_iter()
        .chain(decline())
        .collect(),
    )
    .await;

    insta::assert_snapshot!("a_preview_under_the_options", dialog(pictures.of("first")));
    insta::assert_snapshot!("a_preview_cut_to_fit", dialog(pictures.of("cut")));
}

#[tokio::test]
async fn on_a_short_terminal_the_rows_scroll_between_the_question_and_the_keys() {
    let short = Size {
        width: 56,
        height: 16,
    };
    let (answers, pictures) = answer_on(
        short,
        options(),
        vec![features(), deploy()],
        vec![
            Shot("top"),
            key(KeyCode::Down),
            key(KeyCode::Down),
            key(KeyCode::Down),
            Shot("bottom"),
            key(KeyCode::Up),
            digit('2'),
            enter(),
            key(KeyCode::Tab),
            enter(),
            Wait(250),
        ],
    )
    .await;

    insta::assert_snapshot!("a_questionnaire_scrolled_to_the_top", pictures.of("top"));
    insta::assert_snapshot!(
        "a_questionnaire_scrolled_to_the_bottom",
        pictures.of("bottom")
    );
    assert_eq!(answers, [submitted(vec![chosen(&["Billing"]), blank()])]);
}
