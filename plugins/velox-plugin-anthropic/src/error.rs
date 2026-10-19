//! Classifying what went wrong into the Core's error kinds.

use std::time::Duration;

use serde::Deserialize;
use velox_sdk::{ProviderError, ProviderErrorKind};

/// How much of an error body is kept in an error message when it is not the API's own.
const ERROR_BODY_LIMIT: usize = 500;

/// The `error` object of an HTTP error body and of an `error` stream event.
#[derive(Debug, Deserialize)]
pub(crate) struct WireError {
    #[serde(rename = "type")]
    kind: Option<String>,
    message: Option<String>,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: WireError,
}

/// The failure of a request the API answered with `status` and `body`.
pub(crate) fn http_error(status: u16, body: &str, retry_after: Option<Duration>) -> ProviderError {
    let wire = match serde_json::from_str::<ErrorBody>(body) {
        Ok(body) => body.error,
        Err(_) => WireError {
            kind: None,
            message: Some(body.chars().take(ERROR_BODY_LIMIT).collect()),
        },
    };
    let message = format!("HTTP {status}: {}", wire.message.as_deref().unwrap_or(""));
    let error = classify(wire.kind.as_deref(), Some(status), message);
    match retry_after {
        Some(delay) => error.with_retry_after(delay),
        None => error,
    }
}

/// The failure an `error` event reported in the middle of a stream.
pub(crate) fn stream_error(wire: &WireError) -> ProviderError {
    let message = wire
        .message
        .clone()
        .unwrap_or_else(|| "the stream reported an error".to_owned());
    classify(wire.kind.as_deref(), None, message)
}

/// The kind comes from the API's error type, and from the HTTP status when the type is missing
/// or unfamiliar.
fn classify(error_type: Option<&str>, status: Option<u16>, message: String) -> ProviderError {
    use ProviderErrorKind::{Auth, ContextOverflow, InvalidRequest, Other, Overloaded, RateLimit};
    let kind = match (error_type, status) {
        (Some("authentication_error" | "permission_error"), _) | (_, Some(401 | 403)) => Auth,
        (Some("rate_limit_error"), _) | (_, Some(429)) => RateLimit,
        (Some("overloaded_error"), _) | (_, Some(503 | 529)) => Overloaded,
        (Some("request_too_large"), _) | (_, Some(413)) => ContextOverflow,
        (Some("invalid_request_error"), _) | (_, Some(400 | 422))
            if overflows_context(&message) =>
        {
            ContextOverflow
        }
        (Some("api_error" | "timeout_error"), _) | (_, Some(408 | 500 | 502 | 504)) => {
            let mut error = ProviderError::new(Other, message);
            error.retryable = true;
            return error;
        }
        _ => InvalidRequest,
    };
    ProviderError::new(kind, message)
}

/// Whether a 400 says the prompt does not fit the model's context window.
fn overflows_context(message: &str) -> bool {
    let lower = message.to_lowercase();
    [
        "prompt is too long",
        "exceed context limit",
        "context window",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classified(status: u16, error_type: &str, message: &str) -> (ProviderErrorKind, bool) {
        let body = format!(
            r#"{{"type":"error","error":{{"type":"{error_type}","message":"{message}"}}}}"#
        );
        let error = http_error(status, &body, None);
        (error.kind, error.retryable)
    }

    #[test]
    fn the_api_error_types_map_to_kinds() {
        use ProviderErrorKind::{
            Auth, ContextOverflow, InvalidRequest, Other, Overloaded, RateLimit,
        };
        let cases = [
            (401, "authentication_error", Auth, false),
            (403, "permission_error", Auth, false),
            (429, "rate_limit_error", RateLimit, true),
            (529, "overloaded_error", Overloaded, true),
            (500, "api_error", Other, true),
            (404, "not_found_error", InvalidRequest, false),
            (413, "request_too_large", ContextOverflow, false),
            (400, "invalid_request_error", InvalidRequest, false),
        ];
        for (status, error_type, kind, retryable) in cases {
            assert_eq!(
                classified(status, error_type, "boom"),
                (kind, retryable),
                "{error_type}"
            );
        }
    }

    #[test]
    fn a_prompt_that_does_not_fit_is_a_context_overflow() {
        let overflow = classified(
            400,
            "invalid_request_error",
            "prompt is too long: 250000 tokens > 200000 maximum",
        );

        assert_eq!(overflow, (ProviderErrorKind::ContextOverflow, false));
    }

    #[test]
    fn a_body_that_is_not_the_api_s_falls_back_to_the_status() {
        let error = http_error(502, "<html>bad gateway</html>", None);

        assert_eq!(error.kind, ProviderErrorKind::Other);
        assert!(error.retryable);
        assert_eq!(error.message, "HTTP 502: <html>bad gateway</html>");
    }

    #[test]
    fn retry_after_is_kept() {
        let error = http_error(429, "{}", Some(Duration::from_secs(7)));

        assert_eq!(error.retry_after, Some(Duration::from_secs(7)));
    }
}
