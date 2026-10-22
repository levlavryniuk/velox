//! `/login` and `/logout` in the interactive Front-end: provider and method pickers, what a
//! provider shows and asks while the user signs in, and what is left on screen after.

#![cfg(test)]

mod common;

use crossterm::event::KeyCode;
use velox_protocol::Credential;
use velox_test_fakes::{AUTH_URL, Harness, IDP, LOGIN_ID, credential_for, login_plugin};

use common::{Key, Shot, Type, Wait, command, enter, options, play, quit, silent};

async fn harness() -> Harness {
    Harness::with_plugins(vec![(LOGIN_ID, login_plugin())]).await
}

#[tokio::test]
async fn an_oauth_login_shows_the_page_opens_it_and_asks_for_the_code() {
    let mut harness = harness().await;
    let mut steps = command("/login");
    steps.extend([
        Shot("providers"),
        enter(),
        Wait(100),
        Shot("methods"),
        enter(),
        Wait(300),
    ]);
    steps.extend([Shot("code"), Type("abc"), enter(), Wait(300), Shot("done")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    insta::assert_snapshot!("login_providers", pictures.of("providers"));
    insta::assert_snapshot!("login_methods", pictures.of("methods"));
    insta::assert_snapshot!("login_code", pictures.of("code"));
    insta::assert_snapshot!("login_done", pictures.of("done"));
    assert_eq!(pictures.of("browser"), AUTH_URL);
    assert_eq!(
        harness.stored_credential_of(IDP),
        Some(credential_for("abc"))
    );
}

#[tokio::test]
async fn an_api_key_is_typed_as_dots_and_stored() {
    let mut harness = harness().await;
    let mut steps = command("/login");
    steps.extend([enter(), Wait(100), Key(KeyCode::Down), enter(), Wait(300)]);
    steps.extend([
        Type("sk-secret"),
        Shot("typing"),
        enter(),
        Wait(300),
        Shot("done"),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    let typing = pictures.of("typing");
    insta::assert_snapshot!("login_secret", typing);
    assert!(!typing.contains("sk-secret"), "{typing}");
    assert!(
        pictures.of("done").contains("Logged in to idp"),
        "{}",
        pictures.of("done")
    );
    assert_eq!(
        harness.stored_credential_of(IDP),
        Some(Credential::api_key("sk-secret"))
    );
}

#[tokio::test]
async fn escape_in_a_prompt_gives_up_the_login() {
    let mut harness = harness().await;
    let mut steps = command("/login");
    steps.extend([
        enter(),
        Wait(100),
        enter(),
        Wait(300),
        Key(KeyCode::Esc),
        Wait(300),
        Shot("gave_up"),
    ]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    let gave_up = pictures.of("gave_up");
    assert!(gave_up.contains("Login cancelled"), "{gave_up}");
    assert!(!gave_up.contains("Code from the page"), "{gave_up}");
    assert_eq!(harness.stored_credential_of(IDP), None);
}

#[tokio::test]
async fn logout_offers_the_providers_with_a_credential_and_forgets_the_one_chosen() {
    let mut harness = harness().await;
    let mut steps = command("/logout");
    steps.extend([Shot("nobody")]);
    steps.extend(command("/login"));
    steps.extend([
        enter(),
        Wait(100),
        Key(KeyCode::Down),
        enter(),
        Wait(300),
        Type("sk-1"),
        enter(),
        Wait(300),
    ]);
    steps.extend(command("/logout"));
    steps.extend([Shot("providers"), enter(), Wait(200), Shot("done")]);
    steps.extend(quit());

    let (_, pictures) = play(&mut harness, options(), steps, silent).await;

    assert!(
        pictures
            .of("nobody")
            .contains("you are not logged in to any provider"),
        "{}",
        pictures.of("nobody")
    );
    insta::assert_snapshot!("logout_providers", pictures.of("providers"));
    assert!(
        pictures.of("done").contains("Logged out of idp"),
        "{}",
        pictures.of("done")
    );
    assert_eq!(harness.stored_credential_of(IDP), None);
}
