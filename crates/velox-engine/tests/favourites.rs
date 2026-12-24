//! Favourite models: marked and unmarked through the Core, which is the only writer of the config
//! file they live in, and which never damages the file it writes to.

#![cfg(test)]

use std::os::unix::fs::PermissionsExt;

use velox_engine::{Config, FavouriteError, ModelRef};
use velox_protocol::ThinkingLevel;
use velox_test_fakes::Harness;

fn model(text: &str) -> ModelRef {
    text.parse().unwrap()
}

fn marked(harness: &Harness) -> Vec<String> {
    harness
        .core()
        .favourites()
        .iter()
        .map(|favourite| favourite.model.to_string())
        .collect()
}

fn saved(harness: &Harness) -> Vec<(String, Option<ThinkingLevel>)> {
    Config::load(&harness.config_path())
        .unwrap()
        .favourites
        .into_iter()
        .map(|favourite| (favourite.model.to_string(), favourite.thinking))
        .collect()
}

fn config(harness: &Harness) -> String {
    std::fs::read_to_string(harness.config_path()).unwrap()
}

/// What a user does to the file by hand while velox runs.
fn edit_by_hand(harness: &Harness, change: impl FnOnce(String) -> String) {
    std::fs::write(harness.config_path(), change(config(harness))).unwrap();
}

#[tokio::test]
async fn a_marked_model_is_a_favourite_at_once_and_in_the_file() {
    let harness = Harness::new().await;
    assert_eq!(harness.core().favourites(), []);

    harness
        .core()
        .mark_favourite(&model("fake/fake-2"))
        .await
        .unwrap();
    harness
        .core()
        .mark_favourite(&model("fake/fake-1"))
        .await
        .unwrap();

    assert_eq!(marked(&harness), ["fake/fake-2", "fake/fake-1"]);
    assert_eq!(
        saved(&harness),
        [
            ("fake/fake-2".to_owned(), None),
            ("fake/fake-1".to_owned(), None)
        ]
    );
}

#[tokio::test]
async fn marking_a_favourite_again_leaves_it_where_it_is() {
    let harness = Harness::new().await;
    let core = harness.core();
    core.mark_favourite(&model("fake/fake-1")).await.unwrap();
    core.mark_favourite(&model("fake/fake-2")).await.unwrap();

    core.mark_favourite(&model("fake/fake-1")).await.unwrap();

    assert_eq!(marked(&harness), ["fake/fake-1", "fake/fake-2"]);
}

#[tokio::test]
async fn an_unmarked_model_is_gone_with_its_level_and_marking_it_again_puts_it_last() {
    let harness = Harness::new().await;
    let core = harness.core();
    core.mark_favourite(&model("fake/fake-1")).await.unwrap();
    core.mark_favourite(&model("fake/fake-2")).await.unwrap();
    core.set_favourite_thinking(&model("fake/fake-1"), ThinkingLevel::High)
        .await
        .unwrap();

    core.unmark_favourite(&model("fake/fake-1")).await.unwrap();
    assert_eq!(marked(&harness), ["fake/fake-2"]);
    core.mark_favourite(&model("fake/fake-1")).await.unwrap();

    assert_eq!(
        saved(&harness),
        [
            ("fake/fake-2".to_owned(), None),
            ("fake/fake-1".to_owned(), None)
        ]
    );
}

#[tokio::test]
async fn a_level_is_saved_as_asked_for_and_only_for_a_favourite() {
    let harness = Harness::new().await;
    let core = harness.core();
    core.mark_favourite(&model("fake/fake-1")).await.unwrap();

    // Not what fake-1 could run at: the level that was asked for is the one that is kept.
    core.set_favourite_thinking(&model("fake/fake-1"), ThinkingLevel::Xhigh)
        .await
        .unwrap();
    core.set_favourite_thinking(&model("fake/fake-2"), ThinkingLevel::Low)
        .await
        .unwrap();

    assert_eq!(
        saved(&harness),
        [("fake/fake-1".to_owned(), Some(ThinkingLevel::Xhigh))]
    );
    assert_eq!(core.favourites()[0].thinking, Some(ThinkingLevel::Xhigh));
}

#[tokio::test]
async fn a_favourite_the_catalog_does_not_offer_is_kept() {
    let harness = Harness::new().await;

    harness
        .core()
        .mark_favourite(&model("gone/for-now"))
        .await
        .unwrap();

    assert_eq!(marked(&harness), ["gone/for-now"]);
    assert!(
        harness
            .core()
            .models()
            .iter()
            .all(|choice| choice.reference != model("gone/for-now"))
    );
}

#[tokio::test]
async fn what_the_user_wrote_in_the_file_survives_a_change() {
    let harness = Harness::new().await;
    edit_by_hand(&harness, |source| {
        format!(
            "# mine\n{source}\n[[favourite]]\nmodel = \"fake/fake-2\" # keep\nthinking = \"low\"\n"
        )
    });

    harness
        .core()
        .mark_favourite(&model("fake/fake-1"))
        .await
        .unwrap();

    let written = config(&harness);
    assert!(written.starts_with("# mine\n"), "{written}");
    assert!(
        written.contains("model = \"fake/fake-2\" # keep"),
        "{written}"
    );
    assert!(written.contains("retry"), "{written}");
}

#[tokio::test]
async fn a_change_made_by_hand_meanwhile_is_not_overwritten_and_is_taken_up() {
    let harness = Harness::new().await;
    harness
        .core()
        .mark_favourite(&model("fake/fake-1"))
        .await
        .unwrap();
    edit_by_hand(&harness, |source| {
        format!("{source}\n[[favourite]]\nmodel = \"other/model\"\nthinking = \"medium\"\n")
    });

    harness
        .core()
        .mark_favourite(&model("fake/fake-2"))
        .await
        .unwrap();

    assert_eq!(
        saved(&harness),
        [
            ("fake/fake-1".to_owned(), None),
            ("other/model".to_owned(), Some(ThinkingLevel::Medium)),
            ("fake/fake-2".to_owned(), None),
        ]
    );
    assert_eq!(
        marked(&harness),
        ["fake/fake-1", "other/model", "fake/fake-2"]
    );
}

#[tokio::test]
async fn changes_made_at_once_all_land() {
    let harness = Harness::new().await;
    let core = harness.core();
    let models: Vec<ModelRef> = (0..12).map(|n| model(&format!("p/m{n}"))).collect();

    let results =
        futures_util::future::join_all(models.iter().map(|m| core.mark_favourite(m))).await;

    assert!(results.iter().all(Result::is_ok));
    let mut saved: Vec<String> = saved(&harness)
        .into_iter()
        .map(|(model, _)| model)
        .collect();
    saved.sort();
    let mut expected: Vec<String> = models.iter().map(ToString::to_string).collect();
    expected.sort();
    assert_eq!(saved, expected);
}

#[tokio::test]
async fn a_file_that_does_not_parse_is_left_as_it_is() {
    let harness = Harness::new().await;
    harness
        .core()
        .mark_favourite(&model("fake/fake-1"))
        .await
        .unwrap();
    edit_by_hand(&harness, |source| format!("{source}\nmodel = = oops\n"));
    let before = config(&harness);

    let error = harness
        .core()
        .mark_favourite(&model("fake/fake-2"))
        .await
        .unwrap_err();

    assert!(matches!(error, FavouriteError::Config(_)), "{error}");
    assert_eq!(config(&harness), before);
    assert_eq!(marked(&harness), ["fake/fake-1"], "membership is unchanged");
}

#[tokio::test]
async fn a_file_with_an_unknown_field_is_left_as_it_is() {
    let harness = Harness::new().await;
    edit_by_hand(&harness, |source| {
        format!("{source}\n[[favourite]]\nmodel = \"a/b\"\nlevel = \"low\"\n")
    });
    let before = config(&harness);

    let result = harness.core().unmark_favourite(&model("a/b")).await;

    assert!(result.is_err());
    assert_eq!(config(&harness), before);
}

#[tokio::test]
async fn unmarking_a_model_listed_twice_takes_both_entries_off() {
    let harness = Harness::new().await;
    edit_by_hand(&harness, |source| {
        let favourite = "\n[[favourite]]\nmodel = \"a/b\"\n";
        format!("{source}{favourite}{favourite}")
    });

    harness
        .core()
        .unmark_favourite(&model("a/b"))
        .await
        .unwrap();

    assert_eq!(marked(&harness), Vec::<String>::new());
}

#[tokio::test]
async fn a_failed_save_changes_nothing() {
    let harness = Harness::new().await;
    harness
        .core()
        .mark_favourite(&model("fake/fake-1"))
        .await
        .unwrap();
    let directory = harness.config_path().parent().unwrap().to_owned();
    let before = config(&harness);
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o500)).unwrap();

    let result = harness.core().mark_favourite(&model("fake/fake-2")).await;

    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(result, Err(FavouriteError::Config(_))));
    assert_eq!(config(&harness), before);
    assert_eq!(marked(&harness), ["fake/fake-1"]);
}

#[tokio::test]
async fn a_reload_takes_up_what_was_changed_in_the_file() {
    let harness = Harness::new().await;
    edit_by_hand(&harness, |source| {
        format!("thinking = \"low\"\n{source}\n[[favourite]]\nmodel = \"fake/fake-2\"\n")
    });
    assert_eq!(harness.core().default_thinking(), ThinkingLevel::Off);

    let config = Config::load(&harness.config_path()).unwrap();
    harness.core().reload(config).await.unwrap();

    assert_eq!(marked(&harness), ["fake/fake-2"]);
    assert_eq!(harness.core().default_thinking(), ThinkingLevel::Low);
}

#[tokio::test]
async fn a_core_started_without_a_config_file_has_nowhere_to_save() {
    let (core, _provider) = velox_test_fakes::start_core("", "", Vec::new()).await;

    let result = core.mark_favourite(&model("fake/fake-1")).await;

    assert!(matches!(result, Err(FavouriteError::NoConfigFile)));
    assert_eq!(core.favourites(), []);
}
