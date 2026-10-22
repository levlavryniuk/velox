//! Classifying what went wrong into the Core's error kinds.

use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use velox_sdk::{ProviderError, ProviderErrorKind};

/// How much of an error body is kept in an error message when it is not the service's own.
const ERROR_BODY_LIMIT: usize = 500;

/// What a service says about a failure, in an HTTP error body, an `error` stream event or a
/// `response.failed` one. The public API and the Codex backend differ in which fields they
/// fill; all are optional.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct WireError {
    /// What kind of failure: `rate_limit_exceeded`, `context_length_exceeded`, ...
    code: Option<String>,
    /// The Codex backend puts the kind here, in a field the API uses for a coarser one.
    #[serde(rename = "type")]
    error_type: Option<String>,
    message: Option<String>,
    /// When a plan's usage limit resets, in Unix seconds.
    resets_at: Option<u64>,
    plan_type: Option<String>,
}

impl WireError {
    /// The error in an HTTP body: `{"error": {..}}` from the API, `{"detail": ".."}` from the
    /// Codex backend, or text that is neither.
    fn from_body(body: &str) -> Self {
        let Ok(value) = serde_json::from_str::<Value>(body) else {
            return Self::message_only(body.chars().take(ERROR_BODY_LIMIT).collect());
        };
        if let Some(error) = value.get("error") {
            if let Some(message) = error.as_str() {
                return Self::message_only(message.to_owned());
            }
            if let Ok(wire) = serde_json::from_value(error.clone()) {
                return wire;
            }
        }
        match value.get("detail").and_then(Value::as_str) {
            Some(detail) => Self::message_only(detail.to_owned()),
            None => Self::message_only(body.chars().take(ERROR_BODY_LIMIT).collect()),
        }
    }

    fn message_only(message: String) -> Self {
        Self {
            message: Some(message),
            ..Self::default()
        }
    }
}

/// The failure of a request the service answered with `status` and `body`.
pub(crate) fn http_error(status: u16, body: &str, retry_after: Option<Duration>) -> ProviderError {
    let wire = WireError::from_body(body);
    let message = format!("HTTP {status}: {}", describe(&wire));
    let error = classify(&wire, Some(status), message);
    match retry_after {
        Some(delay) => error.with_retry_after(delay),
        None => error,
    }
}

/// The failure an `error` or `response.failed` event reported in the middle of a stream.
pub(crate) fn stream_error(wire: &WireError) -> ProviderError {
    classify(wire, None, describe(wire))
}

/// What to tell the user: the service's message, plus when a usage limit lifts.
fn describe(wire: &WireError) -> String {
    let message = wire
        .message
        .as_deref()
        .unwrap_or("the service reported an error");
    let plan = wire
        .plan_type
        .as_deref()
        .map(|plan| format!(" ({plan} plan)"))
        .unwrap_or_default();
    match wire.resets_at {
        Some(at) => format!("{message}{plan}; resets at Unix time {at}"),
        None => format!("{message}{plan}"),
    }
}

/// The kind comes from the service's error code, and from the HTTP status when the code is
/// missing or unfamiliar.
fn classify(wire: &WireError, status: Option<u16>, message: String) -> ProviderError {
    use ProviderErrorKind::{Auth, ContextOverflow, InvalidRequest, Other, Overloaded, RateLimit};
    let code = wire.code.as_deref().or(wire.error_type.as_deref());
    let (kind, retryable) = match (code, status) {
        // A spent plan or quota stays spent however often the request is retried.
        (Some("usage_limit_reached" | "usage_not_included" | "insufficient_quota"), _) => {
            (RateLimit, false)
        }
        (Some("rate_limit_exceeded"), _) | (_, Some(429)) => (RateLimit, true),
        (Some("context_length_exceeded"), _) | (_, Some(413)) => (ContextOverflow, false),
        (Some("invalid_api_key" | "invalid_authentication"), _) | (_, Some(401 | 403)) => {
            (Auth, false)
        }
        (Some("server_is_overloaded" | "slow_down"), _) | (_, Some(503)) => (Overloaded, true),
        (Some("server_error"), _) | (_, Some(408 | 500 | 502 | 504)) => (Other, true),
        (_, Some(400)) if overflows_context(&message) => (ContextOverflow, false),
        _ => (InvalidRequest, false),
    };
    let mut error = ProviderError::new(kind, message);
    error.retryable = retryable;
    error
}

/// Whether a 400 says the prompt does not fit the model's context window.
fn overflows_context(message: &str) -> bool {
    let lower = message.to_lowercase();
    ["context window", "maximum context length", "context length"]
        .iter()
        .any(|needle| lower.contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classified(status: u16, body: &str) -> (ProviderErrorKind, bool) {
        let error = http_error(status, body, None);
        (error.kind, error.retryable)
    }

    #[test]
    fn statuses_and_codes_map_to_kinds() {
        use ProviderErrorKind::{
            Auth, ContextOverflow, InvalidRequest, Other, Overloaded, RateLimit,
        };
        let cases = [
            (
                401,
                r#"{"error":{"code":"invalid_api_key","message":"bad key"}}"#,
                Auth,
                false,
            ),
            (403, r#"{"detail":"forbidden"}"#, Auth, false),
            (
                429,
                r#"{"error":{"code":"rate_limit_exceeded","message":"slow"}}"#,
                RateLimit,
                true,
            ),
            (
                429,
                r#"{"error":{"code":"insufficient_quota","message":"paid up"}}"#,
                RateLimit,
                false,
            ),
            (
                429,
                r#"{"error":{"type":"usage_limit_reached","message":"limit","plan_type":"plus","resets_at":1900000000}}"#,
                RateLimit,
                false,
            ),
            (
                400,
                r#"{"error":{"code":"context_length_exceeded","message":"too long"}}"#,
                ContextOverflow,
                false,
            ),
            (413, "{}", ContextOverflow, false),
            (503, "{}", Overloaded, true),
            (
                500,
                r#"{"error":{"code":"server_error","message":"oops"}}"#,
                Other,
                true,
            ),
            (502, "<html>bad gateway</html>", Other, true),
            (
                404,
                r#"{"error":{"message":"no such model"}}"#,
                InvalidRequest,
                false,
            ),
        ];
        for (status, body, kind, retryable) in cases {
            assert_eq!(
                classified(status, body),
                (kind, retryable),
                "{status} {body}"
            );
        }
    }

    #[test]
    fn a_prompt_that_does_not_fit_is_a_context_overflow_whatever_the_code() {
        let overflow = classified(
            400,
            r#"{"error":{"message":"Your input exceeds the context window of this model."}}"#,
        );

        assert_eq!(overflow, (ProviderErrorKind::ContextOverflow, false));
    }

    #[test]
    fn a_usage_limit_says_which_plan_and_when_it_resets() {
        let body = r#"{"error":{"type":"usage_limit_reached","message":"The usage limit has been reached","plan_type":"plus","resets_at":1900000000}}"#;

        let error = http_error(429, body, None);

        assert_eq!(
            error.message,
            "HTTP 429: The usage limit has been reached (plus plan); resets at Unix time 1900000000"
        );
    }

    #[test]
    fn a_body_that_is_not_json_is_kept_as_text() {
        let error = http_error(502, "<html>bad gateway</html>", None);

        assert_eq!(error.message, "HTTP 502: <html>bad gateway</html>");
    }

    #[test]
    fn retry_after_is_kept() {
        let error = http_error(429, "{}", Some(Duration::from_secs(7)));

        assert_eq!(error.retry_after, Some(Duration::from_secs(7)));
    }

    #[test]
    fn a_failure_in_the_stream_is_classified_by_its_code_alone() {
        let wire = WireError {
            code: Some("rate_limit_exceeded".to_owned()),
            message: Some("slow down".to_owned()),
            ..WireError::default()
        };

        let error = stream_error(&wire);

        assert_eq!(
            (error.kind, error.retryable),
            (ProviderErrorKind::RateLimit, true)
        );
        assert_eq!(error.message, "slow down");
    }
}
