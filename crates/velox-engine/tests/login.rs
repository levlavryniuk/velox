//! Logging in and out: a provider talks to the user through the interaction, in process and over
//! the pipe, and the Core stores what it gets and lists the provider's models again.

#![cfg(test)]

use std::time::Duration;

use velox_engine::{AuthError, Cancel, ProviderLogin};
use velox_protocol::{AuthMethod, Credential, Dialog, LoginNotice, ProviderErrorKind};
use velox_test_fakes::{
    AUTH_URL, Harness, IDP, IDP_MODEL, LOGIN_ID, Respond, ScriptedUi, Shown, Transport,
    credential_for, example_binary, login_plugin,
};

async fn harness(transport: Transport) -> Harness {
    let plugin = transport.load(login_plugin(), example_binary("login-plugin"));
    Harness::with_plugins(vec![(LOGIN_ID, plugin)]).await
}

fn api_key() -> AuthMethod {
    AuthMethod::ApiKey {
        env_vars: vec!["IDP_API_KEY".to_owned()],
    }
}

fn offers_idp_model(harness: &Harness) -> bool {
    harness
        .core()
        .models()
        .iter()
        .any(|choice| choice.reference.provider == IDP && choice.reference.model == IDP_MODEL)
}

async fn log_in(
    harness: &Harness,
    ui: &mut ScriptedUi,
    method: &AuthMethod,
) -> Result<(), AuthError> {
    let cancel = Cancel::new();
    ui.serve(harness.core().login(IDP, method, &cancel)).await
}

velox_test_fakes::over_both_transports! {
    async fn an_oauth_login_round_trips_through_the_interaction(transport) {
        let harness = harness(transport).await;
        let mut ui = harness.script_ui([Respond::Input("abc".to_owned())]);

        log_in(&harness, &mut ui, &AuthMethod::OAuth).await.unwrap();

        assert_eq!(harness.stored_credential_of(IDP), Some(credential_for("abc")));
        assert_eq!(ui.asked().len(), 1);
        assert_eq!(
            ui.asked()[0].dialog,
            Dialog::Input { title: "Code from the page".to_owned(), placeholder: None }
        );
        assert_eq!(
            ui.shown(),
            [
                Shown::Login {
                    plugin: LOGIN_ID.to_owned(),
                    notice: LoginNotice::AuthUrl {
                        url: AUTH_URL.to_owned(),
                        instructions: Some("Sign in and copy the code".to_owned()),
                    },
                },
                Shown::Login {
                    plugin: LOGIN_ID.to_owned(),
                    notice: LoginNotice::Progress { message: "Exchanging the code".to_owned() },
                },
            ]
        );
    }

    async fn an_api_key_login_asks_for_the_key_as_a_secret(transport) {
        let harness = harness(transport).await;
        let mut ui = harness.script_ui([Respond::Secret("  sk-123 ".to_owned())]);

        log_in(&harness, &mut ui, &api_key()).await.unwrap();

        assert_eq!(harness.stored_credential_of(IDP), Some(Credential::api_key("sk-123")));
        assert_eq!(ui.asked()[0].dialog, Dialog::Secret { title: "Enter idp API key".to_owned() });
    }

    async fn the_models_of_a_provider_are_listed_again_after_logging_in_and_out(transport) {
        let harness = harness(transport).await;
        let mut ui = harness.script_ui([Respond::Secret("sk-123".to_owned())]);
        assert!(!offers_idp_model(&harness));

        log_in(&harness, &mut ui, &api_key()).await.unwrap();
        assert!(offers_idp_model(&harness));

        harness.core().logout(IDP).await.unwrap();
        assert!(!offers_idp_model(&harness));
        assert_eq!(harness.stored_credential_of(IDP), None);
    }

    async fn a_user_who_dismisses_a_prompt_ends_the_login_and_nothing_is_stored(transport) {
        let harness = harness(transport).await;
        let mut ui = harness.script_ui([Respond::Cancel]);

        let error = log_in(&harness, &mut ui, &AuthMethod::OAuth).await.unwrap_err();

        assert!(
            matches!(&error, AuthError::Failed(cause) if cause.kind == ProviderErrorKind::Cancelled),
            "{error:?}"
        );
        assert_eq!(harness.stored_credential_of(IDP), None);
    }

    async fn cancelling_a_login_that_waits_for_the_user_ends_it(transport) {
        let harness = harness(transport).await;
        let mut ui = harness
            .script_ui([Respond::Input("never".to_owned())])
            .after(Duration::from_hours(1));
        let cancel = Cancel::new();
        let giving_up = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            giving_up.cancel();
        });

        let result = ui
            .serve(harness.core().login(IDP, &AuthMethod::OAuth, &cancel))
            .await;

        assert!(
            matches!(&result, Err(AuthError::Failed(cause)) if cause.kind == ProviderErrorKind::Cancelled),
            "{result:?}"
        );
        assert_eq!(harness.stored_credential_of(IDP), None);
    }

    async fn logins_lists_the_providers_that_can_be_logged_in_to(transport) {
        let harness = harness(transport).await;
        let mut ui = harness.script_ui([Respond::Secret("sk-123".to_owned())]);
        let listed = |harness: &Harness| {
            harness
                .core()
                .logins()
                .unwrap()
                .into_iter()
                .find(|login| login.provider == IDP)
        };

        let before = listed(&harness);
        log_in(&harness, &mut ui, &api_key()).await.unwrap();
        let after = listed(&harness);

        let expected = |logged_in| ProviderLogin {
            provider: IDP.to_owned(),
            methods: vec![AuthMethod::OAuth, api_key()],
            logged_in,
        };
        assert_eq!(before, Some(expected(false)));
        assert_eq!(after, Some(expected(true)));
    }

    async fn a_login_the_provider_does_not_offer_is_refused(transport) {
        let harness = harness(transport).await;
        let mut ui = harness.script_ui([]);
        let undeclared = AuthMethod::ApiKey { env_vars: Vec::new() };

        let unknown_method = log_in(&harness, &mut ui, &undeclared).await.unwrap_err();
        let unknown_provider = harness
            .core()
            .login("nobody", &AuthMethod::OAuth, &Cancel::new())
            .await
            .unwrap_err();

        assert!(matches!(unknown_method, AuthError::UnknownMethod { .. }), "{unknown_method:?}");
        assert!(matches!(unknown_provider, AuthError::UnknownProvider { .. }), "{unknown_provider:?}");
    }
}
