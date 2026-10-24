//! Signing in with a ChatGPT account: OAuth with PKCE against OpenAI's sign-in service, as
//! the Codex CLI does it, with the public client id the Codex CLI registered.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use velox_sdk::{LoginCx, ProviderError, ProviderErrorKind};

use crate::callback::Callback;
use crate::config::Endpoints;
use crate::credential::Subscription;

const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const SCOPE: &str = "openid profile email offline_access api.connectors.read api.connectors.invoke";
/// OpenAI's registered Codex public client identifies its requests this way.
pub(crate) const ORIGINATOR: &str = "codex_cli_rs";
/// The claim of a token that holds the ChatGPT account's details.
const AUTH_CLAIM: &str = "https://api.openai.com/auth";
const INSTRUCTIONS: &str = "Sign in with your ChatGPT account. With no browser on this machine, \
open the link on another and paste the address it ends up at.";
/// How many random bytes the PKCE verifier and the state are made of.
const RANDOM_BYTES: usize = 32;

/// The sign-in service.
pub(crate) struct OAuth {
    client: reqwest::Client,
    /// The service's base URL, without a trailing slash.
    issuer: String,
    callback_port: u16,
}

impl OAuth {
    pub(crate) fn new(client: reqwest::Client, endpoints: &Endpoints) -> Self {
        Self {
            client,
            issuer: endpoints.auth.clone(),
            callback_port: endpoints.callback_port,
        }
    }

    /// Signs the user in: shows the sign-in page, waits for the browser to come back with a
    /// code (or for the user to paste where it went), and trades the code for tokens.
    pub(crate) async fn login(&self, cx: &LoginCx) -> Result<Subscription, ProviderError> {
        let pkce = Pkce::generate()?;
        let state = random_token()?;
        let (callback, port) = callback(self.callback_port).await;
        let redirect_uri = format!("http://127.0.0.1:{port}{}", Callback::PATH);

        let url = self.authorize_url(&pkce, &state, &redirect_uri);
        cx.show_auth_url(url, Some(INSTRUCTIONS.to_owned())).await?;
        let code = authorization_code(cx, callback, &state).await?;

        cx.show_progress("Signing in").await?;
        self.tokens(
            TokenEncoding::Form,
            &[
                ("grant_type", "authorization_code"),
                ("client_id", CLIENT_ID),
                ("code", &code),
                ("code_verifier", &pkce.verifier),
                ("redirect_uri", &redirect_uri),
            ],
        )
        .await?
        .into_subscription(None)
    }

    /// Renews `current`. The service rotates the refresh token, so the answer must be stored in
    /// its place.
    pub(crate) async fn refresh(
        &self,
        current: &Subscription,
    ) -> Result<Subscription, ProviderError> {
        self.tokens(
            TokenEncoding::Json,
            &[
                ("grant_type", "refresh_token"),
                ("client_id", CLIENT_ID),
                ("refresh_token", &current.refresh_token),
                ("refresh_reason", "proactive_expiry"),
            ],
        )
        .await?
        .into_subscription(Some(current))
    }

    fn authorize_url(&self, pkce: &Pkce, state: &str, redirect_uri: &str) -> String {
        let params = [
            ("response_type", "code"),
            ("client_id", CLIENT_ID),
            ("redirect_uri", redirect_uri),
            ("scope", SCOPE),
            ("code_challenge", &pkce.challenge),
            ("code_challenge_method", "S256"),
            ("state", state),
            ("id_token_add_organizations", "true"),
            ("codex_cli_simplified_flow", "true"),
            ("originator", ORIGINATOR),
        ];
        // The issuer was validated as a URL when the config was read.
        let base = format!("{}/oauth/authorize", self.issuer);
        reqwest::Url::parse_with_params(&base, params).map_or(base, |url| url.to_string())
    }

    /// Sends `form` to `POST /oauth/token` using the encoding this grant requires.
    async fn tokens(
        &self,
        encoding: TokenEncoding,
        form: &[(&str, &str)],
    ) -> Result<Tokens, ProviderError> {
        let request = self.client.post(format!("{}/oauth/token", self.issuer));
        let request = match encoding {
            TokenEncoding::Form => request.form(form),
            TokenEncoding::Json => request.json(&form.iter().copied().collect::<BTreeMap<_, _>>()),
        };
        let response = request
            .send()
            .await
            .map_err(|error| ProviderError::new(ProviderErrorKind::Network, error.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(token_error(status.as_u16(), &body));
        }
        response.json().await.map_err(|error| {
            ProviderError::new(
                ProviderErrorKind::Other,
                format!("malformed token response: {error}"),
            )
        })
    }
}

/// The token endpoint uses form data for the code exchange and JSON for ChatGPT refreshes.
#[derive(Clone, Copy)]
enum TokenEncoding {
    Form,
    Json,
}

/// Starts the local callback listener. OpenAI registers the fallback only for its default port.
async fn callback(port: u16) -> (Option<Callback>, u16) {
    if let Some(callback) = Callback::bind(port).await {
        let port = callback.port();
        return (Some(callback), port);
    }
    if let Some(fallback) = fallback_port(port) {
        return (Callback::bind(fallback).await, fallback);
    }
    (None, port)
}

const fn fallback_port(port: u16) -> Option<u16> {
    if port == crate::config::DEFAULT_CALLBACK_PORT {
        Some(crate::config::FALLBACK_CALLBACK_PORT)
    } else {
        None
    }
}

/// What the browser, or the user, brings back. Whichever comes first wins; a dismissed prompt
/// or a cancelled login ends the sign-in.
async fn authorization_code(
    cx: &LoginCx,
    callback: Option<Callback>,
    state: &str,
) -> Result<String, ProviderError> {
    let browser = async {
        match &callback {
            Some(callback) => callback.wait_for_code(state).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        code = browser => code,
        pasted = cx.text("Or paste the address the browser ended up at") => {
            pasted_code(&pasted?, state)
        }
    }
}

/// The code in what the user pasted: the address the browser ended at, its query alone, or the
/// bare code.
pub(crate) fn pasted_code(pasted: &str, state: &str) -> Result<String, ProviderError> {
    let pasted = pasted.trim();
    let query = pasted.split_once('?').map_or(pasted, |(_, query)| query);
    let parsed = reqwest::Url::parse(&format!("http://localhost/?{query}")).ok();
    let param = |name: &str| {
        parsed.as_ref().and_then(|url| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        })
    };
    let invalid = |message: &str| ProviderError::new(ProviderErrorKind::InvalidRequest, message);
    match (param("code"), param("state")) {
        (Some(_), Some(found)) if found != state => {
            Err(invalid("the pasted address belongs to another sign-in"))
        }
        (Some(code), _) => Ok(code),
        (None, _) if pasted.is_empty() => Err(invalid("nothing was pasted")),
        (None, _) if pasted.contains(['=', '/']) => {
            Err(invalid("the pasted address holds no code"))
        }
        (None, _) => Ok(pasted.to_owned()),
    }
}

/// A PKCE pair: the verifier stays here, its hash goes to the sign-in page.
struct Pkce {
    verifier: String,
    challenge: String,
}

impl Pkce {
    fn generate() -> Result<Self, ProviderError> {
        let verifier = random_token()?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Ok(Self {
            verifier,
            challenge,
        })
    }
}

/// An unguessable URL-safe string.
fn random_token() -> Result<String, ProviderError> {
    let mut bytes = [0_u8; RANDOM_BYTES];
    getrandom::fill(&mut bytes).map_err(|error| {
        ProviderError::new(
            ProviderErrorKind::Other,
            format!("no source of randomness: {error}"),
        )
    })?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// The answer of the token endpoint.
#[derive(Debug, Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
    /// Seconds the access token lasts.
    expires_in: Option<u64>,
}

impl Tokens {
    /// The login these tokens make. A renewal may leave out what did not change, which
    /// `previous` fills in.
    fn into_subscription(
        self,
        previous: Option<&Subscription>,
    ) -> Result<Subscription, ProviderError> {
        let auth = |message: &str| ProviderError::new(ProviderErrorKind::Auth, message);
        let account_id = account_id(&self.access_token)
            .or_else(|| self.id_token.as_deref().and_then(account_id))
            .or_else(|| previous.map(|previous| previous.account_id.clone()))
            .ok_or_else(|| {
                auth("the sign-in carries no ChatGPT account; is this a ChatGPT login?")
            })?;
        let refresh_token = self
            .refresh_token
            .or_else(|| previous.map(|previous| previous.refresh_token.clone()))
            .ok_or_else(|| auth("the sign-in gave no refresh token"))?;
        Ok(Subscription {
            access_token: self.access_token,
            refresh_token,
            account_id,
            expires_at: self.expires_in.map(|seconds| unix_now() + seconds),
        })
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
}

/// The ChatGPT account a token belongs to, from its claims. The token is not verified: the
/// backend does that, and all this does with the id is send it back.
fn account_id(jwt: &str) -> Option<String> {
    let payload = jwt.split('.').nth(1)?;
    let claims: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?)
            .ok()?;
    claims
        .get(AUTH_CLAIM)?
        .get("chatgpt_account_id")?
        .as_str()
        .map(str::to_owned)
}

/// Why the token endpoint refused: a request it rejects means the login is no good (a spent
/// refresh token, say), so the user has to sign in again.
fn token_error(status: u16, body: &str) -> ProviderError {
    #[derive(Deserialize)]
    struct Body {
        error: Option<Value>,
        error_description: Option<String>,
    }
    let detail = serde_json::from_str::<Body>(body).ok().map(|body| {
        let error = match body.error {
            Some(Value::String(error)) => error,
            Some(other) => other.to_string(),
            None => String::new(),
        };
        match body.error_description {
            Some(description) => format!("{error}: {description}"),
            None => error,
        }
    });
    let detail = detail
        .filter(|detail| !detail.is_empty())
        .unwrap_or_else(|| body.chars().take(500).collect());
    let message = format!("sign-in service answered HTTP {status}: {detail}");
    match status {
        400 | 401 | 403 => ProviderError::new(
            ProviderErrorKind::Auth,
            format!("{message}; sign in again with /login"),
        ),
        429 => ProviderError::new(ProviderErrorKind::RateLimit, message),
        500..=599 => ProviderError::new(ProviderErrorKind::Overloaded, message),
        _ => ProviderError::new(ProviderErrorKind::Other, message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jwt(claims: &Value) -> String {
        let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
        format!(
            "{}.{}.signature",
            part(&serde_json::json!({"alg": "none"})),
            part(claims)
        )
    }

    #[test]
    fn the_account_id_is_read_from_the_auth_claim() {
        let token = jwt(&serde_json::json!({
            "https://api.openai.com/auth": {"chatgpt_account_id": "acct-1", "chatgpt_plan_type": "plus"}
        }));

        assert_eq!(account_id(&token), Some("acct-1".to_owned()));
    }

    #[test]
    fn a_token_without_the_claim_or_not_a_jwt_has_no_account_id() {
        assert_eq!(account_id(&jwt(&serde_json::json!({"sub": "x"}))), None);
        assert_eq!(account_id("not-a-jwt"), None);
        assert_eq!(account_id("a.!!!.c"), None);
    }

    #[test]
    fn the_registered_callback_port_falls_back_to_openais_other_registered_port() {
        assert_eq!(
            fallback_port(crate::config::DEFAULT_CALLBACK_PORT),
            Some(crate::config::FALLBACK_CALLBACK_PORT)
        );
        assert_eq!(fallback_port(0), None);
    }

    #[test]
    fn a_pasted_address_a_query_or_a_bare_code_all_give_the_code() {
        for pasted in [
            "http://127.0.0.1:1455/auth/callback?code=abc&state=s1",
            " code=abc&state=s1 ",
            "abc",
        ] {
            assert_eq!(pasted_code(pasted, "s1").unwrap(), "abc", "{pasted}");
        }
    }

    #[test]
    fn a_pasted_address_from_another_sign_in_is_refused() {
        let error = pasted_code(
            "http://127.0.0.1:1455/auth/callback?code=abc&state=other",
            "s1",
        )
        .unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::InvalidRequest);
    }

    #[test]
    fn a_pasted_address_without_a_code_and_nothing_at_all_are_refused() {
        for pasted in [
            "http://127.0.0.1:1455/auth/callback?error=access_denied",
            "",
            "  ",
        ] {
            let error = pasted_code(pasted, "s1").unwrap_err();

            assert_eq!(error.kind, ProviderErrorKind::InvalidRequest, "{pasted:?}");
        }
    }

    #[test]
    fn a_refused_token_request_asks_the_user_to_sign_in_again() {
        let error = token_error(
            400,
            r#"{"error":"invalid_grant","error_description":"refresh token reused"}"#,
        );

        assert_eq!(error.kind, ProviderErrorKind::Auth);
        assert_eq!(
            error.message,
            "sign-in service answered HTTP 400: invalid_grant: refresh token reused; sign in again with /login"
        );
    }

    #[test]
    fn a_failing_sign_in_service_is_worth_retrying() {
        let error = token_error(503, "unavailable");

        assert_eq!(
            (error.kind, error.retryable),
            (ProviderErrorKind::Overloaded, true)
        );
    }
}
