//! Commands through the Front-end seam: what a user can type, and what the Core does about it.

#![cfg(test)]

use velox_engine::{Builtin, Cancel, CommandError, CommandKind};
use velox_protocol::Completion;
use velox_test_fakes::{
    Harness, collect, commands_plugin, describe_all, plugin_taking_a_reserved_name,
};

fn names(harness: &Harness) -> Vec<String> {
    harness
        .core()
        .commands()
        .into_iter()
        .map(|command| command.name)
        .collect()
}

#[tokio::test]
async fn the_reserved_commands_come_first_then_the_plugins_in_config_order() {
    let (first, _) = commands_plugin("first");
    let harness = Harness::with_plugins(vec![("first", first)]).await;

    let commands = harness.core().commands();

    let kinds: Vec<_> = commands.iter().map(|command| command.kind).collect();
    assert_eq!(
        names(&harness),
        [
            "model", "thinking", "new", "resume", "amend", "reload", "keymap", "theme", "login",
            "logout", "quit", "echo", "fail", "hang", "dawdle", "velox"
        ]
    );
    assert_eq!(
        kinds[..11],
        [
            CommandKind::Reserved(Builtin::Model),
            CommandKind::Reserved(Builtin::Thinking),
            CommandKind::Reserved(Builtin::New),
            CommandKind::Reserved(Builtin::Resume),
            CommandKind::Reserved(Builtin::Amend),
            CommandKind::Reserved(Builtin::Reload),
            CommandKind::Reserved(Builtin::Keymap),
            CommandKind::Reserved(Builtin::Theme),
            CommandKind::Reserved(Builtin::Login),
            CommandKind::Reserved(Builtin::Logout),
            CommandKind::Reserved(Builtin::Quit),
        ]
    );
    assert_eq!(kinds[11..15], [CommandKind::Plugin; 4]);
    assert_eq!(kinds[15], CommandKind::Skill);
    let echo = &commands[11];
    assert_eq!(echo.description, "Repeats its arguments");
    assert!(echo.completes && !commands[12].completes);
}

#[tokio::test]
async fn a_plugin_command_runs_with_its_arguments() {
    let (plugin, log) = commands_plugin("cmds");
    let harness = Harness::with_plugins(vec![("cmds", plugin)]).await;

    harness
        .core()
        .run_command("echo", "hello there", &Cancel::new())
        .await
        .unwrap();

    assert_eq!(log.entries(), ["cmds echo hello there"]);
}

#[tokio::test]
async fn a_command_runs_while_a_run_is_in_progress() {
    let (plugin, log) = commands_plugin("cmds");
    let mut harness = Harness::with_plugins(vec![("cmds", plugin)]).await;
    let events = harness.submit("go").unwrap();
    let pending = harness.provider.next_request().await.unwrap();

    harness
        .core()
        .run_command("echo", "now", &Cancel::new())
        .await
        .unwrap();
    pending.finish();

    assert_eq!(log.entries(), ["cmds echo now"]);
    assert_eq!(
        describe_all(&collect(events).await),
        ["run_start", "user", "assistant", "run_end completed"]
    );
}

#[tokio::test]
async fn a_failing_command_says_which_command_and_why() {
    let (plugin, _) = commands_plugin("cmds");
    let harness = Harness::with_plugins(vec![("cmds", plugin)]).await;

    let error = harness
        .core()
        .run_command("fail", "", &Cancel::new())
        .await
        .unwrap_err();

    assert_eq!(error.to_string(), "/fail: it broke");
}

#[tokio::test]
async fn only_plugin_commands_run_through_the_core() {
    let harness = Harness::new().await;

    for name in ["nope", "model"] {
        let error = harness
            .core()
            .run_command(name, "", &Cancel::new())
            .await
            .unwrap_err();
        assert_eq!(
            error,
            CommandError::Unknown {
                name: name.to_owned()
            }
        );
    }
}

#[tokio::test]
async fn a_command_is_told_to_stop_when_cancelled() {
    let (plugin, log) = commands_plugin("cmds");
    let harness = Harness::with_plugins(vec![("cmds", plugin)]).await;
    let cancel = Cancel::new();

    let running = harness.core().run_command("hang", "", &cancel);
    let cancelling = async {
        tokio::task::yield_now().await;
        cancel.cancel();
    };
    let (outcome, ()) = tokio::join!(running, cancelling);

    assert_eq!(outcome.unwrap_err().to_string(), "/hang: cancelled");
    assert_eq!(log.entries(), ["cmds hang cancelled"]);
}

#[tokio::test]
async fn a_plugin_taking_a_reserved_name_loses_that_command_and_the_user_is_told() {
    let (good, _) = commands_plugin("cmds");
    let harness = Harness::with_plugins(vec![
        ("greedy", plugin_taking_a_reserved_name("greedy")),
        ("cmds", good),
    ])
    .await;

    assert_eq!(
        harness.core().warnings(),
        [
            "plugin `greedy`: command `model` dropped, velox reserves the name",
            "plugin `greedy`: command `keymap` dropped, velox reserves the name"
        ]
    );
    for reserved in ["model", "keymap"] {
        assert_eq!(
            names(&harness)
                .iter()
                .filter(|name| *name == reserved)
                .count(),
            1,
            "only the reserved {reserved}"
        );
    }
    assert!(
        names(&harness).contains(&"echo".to_owned()),
        "the rest loads"
    );
}

#[tokio::test]
async fn the_first_plugin_in_config_order_keeps_a_contested_name() {
    let (first, first_log) = commands_plugin("first");
    let (second, second_log) = commands_plugin("second");
    let harness = Harness::with_plugins(vec![("first", first), ("second", second)]).await;

    harness
        .core()
        .run_command("echo", "x", &Cancel::new())
        .await
        .unwrap();

    assert_eq!(first_log.entries(), ["first echo x"]);
    assert_eq!(second_log.entries(), Vec::<String>::new());
    assert_eq!(
        harness.core().warnings(),
        [
            "plugin `second`: command `echo` dropped, plugin `first` already contributes it",
            "plugin `second`: command `fail` dropped, plugin `first` already contributes it",
            "plugin `second`: command `hang` dropped, plugin `first` already contributes it",
            "plugin `second`: command `dawdle` dropped, plugin `first` already contributes it",
        ]
    );
}

#[tokio::test]
async fn arguments_are_completed_by_the_plugin_that_offers_to() {
    let (plugin, _) = commands_plugin("cmds");
    let harness = Harness::with_plugins(vec![("cmds", plugin)]).await;
    let core = harness.core();

    assert_eq!(
        core.complete("echo", "ab", &Cancel::new()).await,
        [
            Completion::new("ab-a").described("the first"),
            Completion::new("ab-b")
        ]
    );
    assert_eq!(
        core.complete("fail", "ab", &Cancel::new()).await,
        [],
        "a command that does not complete is not asked"
    );
    assert_eq!(core.complete("nope", "ab", &Cancel::new()).await, []);
}

#[tokio::test(start_paused = true)]
async fn a_plugin_that_takes_too_long_to_complete_offers_nothing() {
    let (plugin, _) = commands_plugin("cmds");
    let harness = Harness::with_plugins(vec![("cmds", plugin)]).await;

    let offered = harness.core().complete("dawdle", "x", &Cancel::new()).await;

    assert_eq!(offered, []);
}
