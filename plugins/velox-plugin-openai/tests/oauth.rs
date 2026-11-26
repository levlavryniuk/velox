//! Signing in with a ChatGPT account, against a mock of OpenAI's sign-in service, through the
//! Core as the Front-end drives it, in-process and as a subprocess. The browser is played by the
//! test, which visits the address the login shows.

#![cfg(test)]

use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use velox_engine::{AuthError, Cancel, Ui, UiEvent};
use velox_plugin_openai::plugin;
use velox_sdk::{
    AuthMethod, Credential, DialogKind, InitializeParams, LoginNotice, PROTOCOL_VERSION, Plugin,
    ProviderErrorKind,
};
use velox_test_fakes::{Harness, Respond, ScriptedUi, Shown, Transport};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";

fn jwt(claims: &Value) -> String {
    let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
    format!("{}.{}.sig", part(&json!({"alg": "none"})), part(claims))
}

/// An access token that names the ChatGPT account `account`.
fn access_token(account: &str) -> String {
    jwt(&json!({"https://api.openai.com/auth": {"chatgpt_account_id": account}}))
}

/// A sign-in service that answers every token request with `response`.
async fn sign_in_service(response: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(response)
        .mount(&server)
        .await;
    server
}

fn tokens(account: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "access_token": access_token(account),
        "refresh_token": "refresh-2",
        "id_token": jwt(&json!({})),
        "expires_in": 3600,
    }))
}

/// The one token request the service received, decoded using its declared encoding.
async fn token_request(service: &MockServer) -> HashMap<String, String> {
    let received = service.received_requests().await.unwrap();
    assert_eq!(
        received.len(),
        1,
        "expected one token request: {received:?}"
    );
    let request = &received[0];
    let content_type = request
        .headers
        .get("content-type")
        .and_then(|value| value.to_str().ok());
    if content_type.is_some_and(|value| value.starts_with("application/json")) {
        serde_json::from_slice(&request.body).unwrap()
    } else {
        let url = reqwest::Url::parse(&format!(
            "http://x/?{}",
            String::from_utf8_lossy(&request.body)
        ))
        .unwrap();
        url.query_pairs()
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect()
    }
}

async fn token_content_type(service: &MockServer) -> String {
    let received = service.received_requests().await.unwrap();
    assert_eq!(
        received.len(),
        1,
        "expected one token request: {received:?}"
    );
    received[0]
        .headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap()
        .to_owned()
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn config(service: &MockServer, callback_port: u16) -> String {
    format!(
        "[plugin.config]\nauth_url = \"{}\"\ncallback_port = {callback_port}\n",
        service.uri()
    )
}

async fn harness(transport: Transport, service: &MockServer, callback_port: u16) -> Harness {
    let plugin = transport.load(plugin(), env!("CARGO_BIN_EXE_velox-plugin-openai"));
    Harness::with_configured_plugins(vec![("openai", &config(service, callback_port), plugin)])
        .await
}

/// The query of the page the login sent the user to.
fn sign_in_page(shown: &[Shown]) -> HashMap<String, String> {
    let url = shown
        .iter()
        .find_map(|shown| match shown {
            Shown::Login {
                notice: LoginNotice::AuthUrl { url, .. },
                ..
            } => Some(url.clone()),
            Shown::Login { .. }
            | Shown::Notify { .. }
            | Shown::Status { .. }
            | Shown::Widget { .. } => None,
        })
        .expect("the login showed no sign-in page");
    page_query(&url)
}

fn page_query(url: &str) -> HashMap<String, String> {
    let url = reqwest::Url::parse(url).unwrap();
    assert_eq!(url.path(), "/oauth/authorize");
    url.query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect()
}

async fn log_in(harness: &Harness, ui: &mut ScriptedUi) -> Result<(), AuthError> {
    let cancel = Cancel::new();
    ui.serve(harness.core().login("openai", &AuthMethod::OAuth, &cancel))
        .await
}

/// Visits `target` as a browser does, and answers the status.
async fn visit(target: &str) -> u16 {
    reqwest::get(target).await.unwrap().status().as_u16()
}

/// What the browser would do with the sign-in page: come back to the redirect address.
fn redirect(page: &HashMap<String, String>, extra: &str) -> String {
    format!("{}?{extra}", page["redirect_uri"])
}

/// Plays the browser for a login: once it shows the sign-in page, visits the redirect address
/// with each query that `visits` gives for the page's state, and checks the status of the answer.
/// The prompt for a pasted address stays open, unanswered, meanwhile. Never finishes.
async fn browser(mut ui: Ui, visits: impl Fn(&str) -> Vec<(String, u16)>) {
    let mut open_prompts = Vec::new();
    loop {
        match ui.next().await {
            UiEvent::Login {
                notice: LoginNotice::AuthUrl { url, .. },
                ..
            } => {
                let page = page_query(&url);
                for (query, status) in visits(&page["state"]) {
                    assert_eq!(visit(&redirect(&page, &query)).await, status, "{query}");
                }
            }
            UiEvent::Ask(prompt) => open_prompts.push(prompt),
            UiEvent::Login { .. }
            | UiEvent::Notify { .. }
            | UiEvent::Status { .. }
            | UiEvent::Widget { .. }
            | UiEvent::Unshown { .. } => {}
        }
    }
}

fn failed_with(result: Result<(), AuthError>) -> ProviderErrorKind {
    match result {
        Err(AuthError::Failed(cause)) => cause.kind,
        other => panic!("expected the login to fail, got {other:?}"),
    }
}

velox_test_fakes::over_both_transports! {
    async fn the_browser_coming_back_completes_the_login(transport) {
        let service = sign_in_service(tokens("acct-7")).await;
        let harness = harness(transport, &service, 0).await;
        let ui = harness.core().take_ui(&DialogKind::ALL).unwrap();
        let cancel = Cancel::new();
        let login = harness.core().login("openai", &AuthMethod::OAuth, &cancel);
        let browser = browser(ui, |state| vec![
            ("code=evil&state=someone-else".to_owned(), 404),
            (format!("code=the-code&state={state}"), 200),
        ]);
        tokio::select! {
            result = login => result.unwrap(),
            () = browser => unreachable!("the browser never finishes"),
        }

        let stored = harness.stored_credential_of("openai").unwrap();
        assert_eq!(stored.data["access_token"], json!(access_token("acct-7")));
        assert_eq!(stored.data["refresh_token"], json!("refresh-2"));
        assert_eq!(stored.data["account_id"], json!("acct-7"));
        let lasts = stored.expires_at.unwrap().abs_diff(unix_now() + 3600);
        assert!(lasts < 60, "expires_at is off by {lasts}s");
        let form = token_request(&service).await;
        assert!(token_content_type(&service).await.starts_with("application/x-www-form-urlencoded"));
        assert_eq!(form["code"], "the-code");
        assert_eq!(form["grant_type"], "authorization_code");
        assert_eq!(form["client_id"], CLIENT_ID);
        assert!(form["redirect_uri"].starts_with("http://127.0.0.1:"), "{form:?}");
        assert!(harness.core().models().iter().any(|choice| choice.reference.model == "gpt-6.1-sol"));
    }

    async fn the_sign_in_page_is_asked_for_with_a_pkce_challenge_of_the_verifier_sent_back(transport) {
        let service = sign_in_service(tokens("acct-7")).await;
        let harness = harness(transport, &service, 0).await;
        let mut ui = harness.script_ui([Respond::Input("pasted-code".to_owned())]);

        log_in(&harness, &mut ui).await.unwrap();

        let page = sign_in_page(ui.shown());
        assert_eq!(page["response_type"], "code");
        assert_eq!(page["client_id"], CLIENT_ID);
        assert_eq!(page["code_challenge_method"], "S256");
        assert!(page["scope"].split(' ').any(|scope| scope == "offline_access"), "{page:?}");
        assert!(page["scope"].split(' ').any(|scope| scope == "api.connectors.read"), "{page:?}");
        assert_eq!(page["originator"], "codex_cli_rs");
        let form = token_request(&service).await;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes()));
        assert_eq!(page["code_challenge"], challenge);
        assert_eq!(form["redirect_uri"], page["redirect_uri"]);
    }

    async fn a_pasted_code_completes_the_login_too(transport) {
        let service = sign_in_service(tokens("acct-7")).await;
        let harness = harness(transport, &service, 0).await;
        let mut ui = harness.script_ui([Respond::Input("pasted-code".to_owned())]);

        log_in(&harness, &mut ui).await.unwrap();

        assert_eq!(token_request(&service).await["code"], "pasted-code");
        assert!(harness.stored_credential_of("openai").is_some());
    }

    async fn a_busy_callback_port_leaves_the_user_to_paste_the_address(transport) {
        let service = sign_in_service(tokens("acct-7")).await;
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = busy.local_addr().unwrap().port();
        let harness = harness(transport, &service, port).await;
        let mut ui = harness.script_ui([Respond::Input("pasted-code".to_owned())]);

        log_in(&harness, &mut ui).await.unwrap();

        let page = sign_in_page(ui.shown());
        assert_eq!(page["redirect_uri"], format!("http://127.0.0.1:{port}/auth/callback"));
        assert_eq!(token_request(&service).await["code"], "pasted-code");
    }

    async fn an_address_pasted_from_another_sign_in_is_refused(transport) {
        let service = sign_in_service(tokens("acct-7")).await;
        let harness = harness(transport, &service, 0).await;
        let pasted = "http://127.0.0.1:1455/auth/callback?code=x&state=someone-else";
        let mut ui = harness.script_ui([Respond::Input(pasted.to_owned())]);

        let result = log_in(&harness, &mut ui).await;

        assert_eq!(failed_with(result), ProviderErrorKind::InvalidRequest);
        assert!(service.received_requests().await.unwrap().is_empty());
        assert_eq!(harness.stored_credential_of("openai"), None);
    }

    async fn a_user_who_dismisses_the_prompt_ends_the_login(transport) {
        let service = sign_in_service(tokens("acct-7")).await;
        let harness = harness(transport, &service, 0).await;
        let mut ui = harness.script_ui([Respond::Cancel]);

        let result = log_in(&harness, &mut ui).await;

        assert_eq!(failed_with(result), ProviderErrorKind::Cancelled);
        assert_eq!(harness.stored_credential_of("openai"), None);
    }

    async fn the_sign_in_page_refusing_ends_the_login(transport) {
        let service = sign_in_service(tokens("acct-7")).await;
        let harness = harness(transport, &service, 0).await;
        let ui = harness.core().take_ui(&DialogKind::ALL).unwrap();
        let cancel = Cancel::new();
        let login = harness.core().login("openai", &AuthMethod::OAuth, &cancel);
        let browser = browser(ui, |state| vec![(format!("error=access_denied&state={state}"), 400)]);

        let result = tokio::select! {
            result = login => result,
            () = browser => unreachable!("the browser never finishes"),
        };

        assert_eq!(failed_with(result), ProviderErrorKind::Auth);
        assert_eq!(harness.stored_credential_of("openai"), None);
    }

    async fn a_refused_code_exchange_fails_the_login(transport) {
        let refusal = ResponseTemplate::new(400).set_body_json(json!({"error": "invalid_grant", "error_description": "code expired"}));
        let service = sign_in_service(refusal).await;
        let harness = harness(transport, &service, 0).await;
        let mut ui = harness.script_ui([Respond::Input("old-code".to_owned())]);

        let result = log_in(&harness, &mut ui).await;

        let AuthError::Failed(cause) = result.unwrap_err() else { panic!("expected a failed login") };
        assert_eq!(cause.kind, ProviderErrorKind::Auth);
        assert!(cause.message.contains("code expired"), "{}", cause.message);
        assert_eq!(harness.stored_credential_of("openai"), None);
    }

    async fn tokens_that_belong_to_no_chatgpt_account_fail_the_login(transport) {
        let service = sign_in_service(tokens_without_an_account()).await;
        let harness = harness(transport, &service, 0).await;
        let mut ui = harness.script_ui([Respond::Input("code".to_owned())]);

        let result = log_in(&harness, &mut ui).await;

        assert_eq!(failed_with(result), ProviderErrorKind::Auth);
        assert_eq!(harness.stored_credential_of("openai"), None);
    }

    async fn an_api_key_login_stores_the_key(transport) {
        let service = sign_in_service(tokens("acct-7")).await;
        let harness = harness(transport, &service, 0).await;
        let mut ui = harness.script_ui([Respond::Secret(" sk-123 ".to_owned())]);
        let cancel = Cancel::new();
        let method = AuthMethod::ApiKey { env_vars: vec!["OPENAI_API_KEY".to_owned()] };

        ui.serve(harness.core().login("openai", &method, &cancel)).await.unwrap();

        assert_eq!(harness.stored_credential_of("openai"), Some(Credential::api_key("sk-123")));
    }

    async fn refreshing_trades_the_refresh_token_for_new_tokens(transport) {
        let service = sign_in_service(tokens("acct-7")).await;
        let plugin = initialized(transport, &service).await;

        let renewed = plugin.refresh("openai", subscription()).await.unwrap();

        let form = token_request(&service).await;
        assert!(token_content_type(&service).await.starts_with("application/json"));
        assert_eq!(form["grant_type"], "refresh_token");
        assert_eq!(form["refresh_token"], "refresh-1");
        assert_eq!(form["client_id"], CLIENT_ID);
        assert_eq!(form["refresh_reason"], "proactive_expiry");
        assert_eq!(renewed.data["access_token"], json!(access_token("acct-7")));
        // The service rotates the refresh token, so the new one has to be what is stored.
        assert_eq!(renewed.data["refresh_token"], json!("refresh-2"));
        assert!(renewed.expires_at.unwrap() > unix_now());
    }

    async fn a_refresh_that_leaves_out_what_did_not_change_keeps_it(transport) {
        let bare = ResponseTemplate::new(200).set_body_json(json!({"access_token": "opaque", "expires_in": 60}));
        let service = sign_in_service(bare).await;
        let plugin = initialized(transport, &service).await;

        let renewed = plugin.refresh("openai", subscription()).await.unwrap();

        assert_eq!(renewed.data["access_token"], json!("opaque"));
        assert_eq!(renewed.data["refresh_token"], json!("refresh-1"));
        assert_eq!(renewed.data["account_id"], json!("acct-1"));
    }

    async fn a_refresh_the_service_refuses_asks_the_user_to_sign_in_again(transport) {
        let refusal = ResponseTemplate::new(400).set_body_json(json!({"error": "invalid_grant"}));
        let service = sign_in_service(refusal).await;
        let plugin = initialized(transport, &service).await;

        let error = plugin.refresh("openai", subscription()).await.unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::Auth);
        assert!(error.message.contains("/login"), "{}", error.message);
    }

    async fn an_api_key_cannot_be_refreshed(transport) {
        let service = sign_in_service(tokens("acct-7")).await;
        let plugin = initialized(transport, &service).await;

        let error = plugin.refresh("openai", Credential::api_key("sk-1")).await.unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::Auth);
        assert!(service.received_requests().await.unwrap().is_empty());
    }
}

fn tokens_without_an_account() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "access_token": jwt(&json!({"sub": "someone"})),
        "refresh_token": "refresh-2",
        "expires_in": 3600,
    }))
}

fn subscription() -> Credential {
    Credential {
        expires_at: Some(1),
        data: serde_json::Map::from_iter([
            ("access_token".to_owned(), json!("access-1")),
            ("refresh_token".to_owned(), json!("refresh-1")),
            ("account_id".to_owned(), json!("acct-1")),
        ]),
    }
}

async fn initialized(transport: Transport, service: &MockServer) -> Arc<dyn Plugin> {
    let plugin = transport.load(plugin(), env!("CARGO_BIN_EXE_velox-plugin-openai"));
    plugin
        .initialize(InitializeParams {
            protocol: PROTOCOL_VERSION.to_owned(),
            config: json!({"auth_url": service.uri()}),
        })
        .await
        .unwrap();
    plugin
}
