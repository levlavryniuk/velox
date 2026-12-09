//! One model request over HTTP, answered in server-sent events.
//!
//! A provider builds the request and says what the service's events mean, with a [`Decoder`].
//! This module sends the request, reads the answer, and turns whatever goes wrong on the way
//! into a [`ProviderError`]: a status that is not a success, a connection that fails or stalls,
//! an answer cut short, a cancelled call.
//!
//! It is behind the `http` feature, which brings `reqwest` without a TLS backend. A plugin
//! depends on `reqwest` itself to build its requests, and chooses the backend there.

use std::future::Future;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::{Client, ClientBuilder, RequestBuilder, Response};
use velox_plugin::{EventSink, ProviderCx};
use velox_protocol::{PluginError, ProviderError, ProviderErrorKind};

use crate::sse::SseParser;

/// How long a service may send nothing before a request is given up as stalled, unless the
/// plugin's config says otherwise.
pub const DEFAULT_STALL_TIMEOUT: Duration = Duration::from_secs(300);

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// How much of an error body [`excerpt`] keeps.
const ERROR_BODY_LIMIT: usize = 500;

/// What the events of one answer mean: a provider's half of [`stream`].
pub trait Decoder {
    /// Handles the data of one event, pushing what it stands for into `sink`; `Ok(true)` once
    /// the answer is complete, which ends the stream.
    ///
    /// # Errors
    ///
    /// Fails when the event cannot be read, or reports a failure of the request.
    fn handle(&mut self, data: &str, sink: &EventSink) -> Result<bool, ProviderError>;

    /// The connection closed before [`handle`](Self::handle) said the answer was complete:
    /// whether it is complete all the same. The default, that it is not, makes [`stream`] fail
    /// with a network error; a decoder that says it is has pushed its `Done`.
    fn end_of_stream(&mut self, sink: &EventSink) -> bool {
        let _ = sink;
        false
    }
}

/// A client from `builder` that gives a connection 30 seconds to open, and gives up a request
/// whose answer sends nothing for `stall_timeout`.
///
/// # Errors
///
/// Fails when the client cannot be built, which is when its TLS backend cannot start.
pub fn client(builder: ClientBuilder, stall_timeout: Duration) -> Result<Client, PluginError> {
    builder
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(stall_timeout)
        .build()
        .map_err(|error| PluginError::new(format!("cannot start the HTTP client: {error}")))
}

/// Sends `call` and answers the response when its status is a success.
///
/// # Errors
///
/// A request that fails on the way is a network error. For any other status, the error is what
/// `http_error` makes of the status, the whole body and the seconds its `Retry-After` header
/// names.
pub async fn send(
    call: RequestBuilder,
    http_error: impl FnOnce(u16, &str, Option<Duration>) -> ProviderError,
) -> Result<Response, ProviderError> {
    let response = call.send().await.map_err(|error| network_error(&error))?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse().ok())
        .map(Duration::from_secs);
    let body = response.text().await.unwrap_or_default();
    Err(http_error(status.as_u16(), &body, retry_after))
}

/// [`send`]s `call` and hands the data of each server-sent event of the answer to `decoder`,
/// until it says the answer is complete.
///
/// # Errors
///
/// Fails as [`send`] does, when `decoder` does, when the connection fails or stalls, when an
/// event is longer than [`MAX_SSE_BYTES`](crate::MAX_SSE_BYTES), and with a network error when
/// the answer ends before it is complete.
pub async fn stream(
    call: RequestBuilder,
    http_error: impl FnOnce(u16, &str, Option<Duration>) -> ProviderError,
    decoder: &mut impl Decoder,
    sink: &EventSink,
) -> Result<(), ProviderError> {
    let response = send(call, http_error).await?;
    let mut parser = SseParser::default();
    let mut bytes = response.bytes_stream();
    while let Some(chunk) = bytes.next().await {
        let chunk = chunk.map_err(|error| network_error(&error))?;
        if decoded(decoder, parser.push(&chunk)?, sink)? {
            return Ok(());
        }
    }
    if decoded(decoder, parser.finish()?, sink)? || decoder.end_of_stream(sink) {
        return Ok(());
    }
    Err(ProviderError::new(
        ProviderErrorKind::Network,
        "the stream ended before the response completed",
    ))
}

/// What `work` answers, unless the call `cx` belongs to is cancelled first.
///
/// # Errors
///
/// Fails as `work` does, and with an error of kind `Cancelled` once the call is cancelled.
pub async fn or_cancelled<T>(
    cx: &ProviderCx,
    work: impl Future<Output = Result<T, ProviderError>>,
) -> Result<T, ProviderError> {
    tokio::select! {
        () = cx.cancel().cancelled() => {
            Err(ProviderError::new(ProviderErrorKind::Cancelled, "cancelled"))
        }
        result = work => result,
    }
}

/// The start of an error body that is not the service's own, short enough for an error message.
#[must_use]
pub fn excerpt(body: &str) -> String {
    body.chars().take(ERROR_BODY_LIMIT).collect()
}

/// Hands each of `payloads` to `decoder`; `true` once it says the answer is complete.
fn decoded(
    decoder: &mut impl Decoder,
    payloads: Vec<String>,
    sink: &EventSink,
) -> Result<bool, ProviderError> {
    for payload in payloads {
        if decoder.handle(&payload, sink)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A request that failed on the way. One that timed out once connected got nothing for the
/// stall timeout, which reqwest's own message does not say.
fn network_error(error: &reqwest::Error) -> ProviderError {
    let message = if error.is_timeout() && !error.is_connect() {
        format!("{error}: the stream stalled, sending nothing for too long")
    } else {
        error.to_string()
    };
    ProviderError::new(ProviderErrorKind::Network, message)
}

#[cfg(test)]
mod tests {
    use velox_plugin::Cancel;
    use velox_protocol::{ProviderEvent, StopReason};
    use wiremock::matchers::any;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    /// Pushes each event's data as text, and is complete at `done`. At the end of a stream it
    /// is complete only when `lenient`.
    struct Echo {
        lenient: bool,
    }

    impl Decoder for Echo {
        fn handle(&mut self, data: &str, sink: &EventSink) -> Result<bool, ProviderError> {
            match data {
                "done" => Ok(true),
                "bad" => Err(ProviderError::new(ProviderErrorKind::Other, "bad event")),
                text => {
                    sink.push(ProviderEvent::TextDelta {
                        text: text.to_owned(),
                    });
                    Ok(false)
                }
            }
        }

        fn end_of_stream(&mut self, sink: &EventSink) -> bool {
            if self.lenient {
                sink.push(ProviderEvent::Done {
                    stop_reason: StopReason::Stop,
                });
            }
            self.lenient
        }
    }

    fn http_error(status: u16, body: &str, retry_after: Option<Duration>) -> ProviderError {
        let error = ProviderError::new(ProviderErrorKind::Other, format!("{status}: {body}"));
        match retry_after {
            Some(delay) => error.with_retry_after(delay),
            None => error,
        }
    }

    async fn serving(response: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(response)
            .mount(&server)
            .await;
        server
    }

    fn sse(body: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_raw(body.to_owned(), "text/event-stream")
    }

    fn call(url: &str, stall_timeout: Duration) -> RequestBuilder {
        client(Client::builder(), stall_timeout).unwrap().get(url)
    }

    /// The text pushed and how the stream ended, for a server that answers `response`.
    async fn streamed(
        response: ResponseTemplate,
        lenient: bool,
    ) -> (Vec<ProviderEvent>, Result<(), ProviderError>) {
        let server = serving(response).await;
        let (sink, mut events) = EventSink::channel();
        let result = stream(
            call(&server.uri(), DEFAULT_STALL_TIMEOUT),
            http_error,
            &mut Echo { lenient },
            &sink,
        )
        .await;
        drop(sink);
        let mut pushed = Vec::new();
        while let Some(event) = events.recv().await {
            pushed.push(event);
        }
        (pushed, result)
    }

    fn text(text: &str) -> ProviderEvent {
        ProviderEvent::TextDelta {
            text: text.to_owned(),
        }
    }

    #[tokio::test]
    async fn events_reach_the_decoder_until_it_says_the_answer_is_complete() {
        let body = "data: one\n\ndata: two\n\ndata: done\n\ndata: late\n\n";

        let (pushed, result) = streamed(sse(body), false).await;

        assert_eq!(result, Ok(()));
        assert_eq!(pushed, [text("one"), text("two")]);
    }

    #[tokio::test]
    async fn an_answer_that_ends_early_is_a_retryable_network_error() {
        let (pushed, result) = streamed(sse("data: half\n\n"), false).await;

        let error = result.unwrap_err();
        assert_eq!(error.kind, ProviderErrorKind::Network);
        assert!(error.retryable);
        assert_eq!(pushed, [text("half")]);
    }

    #[tokio::test]
    async fn an_answer_that_ends_early_is_complete_when_the_decoder_says_so() {
        let (pushed, result) = streamed(sse("data: all\n\n"), true).await;

        assert_eq!(result, Ok(()));
        let done = ProviderEvent::Done {
            stop_reason: StopReason::Stop,
        };
        assert_eq!(pushed, [text("all"), done]);
    }

    #[tokio::test]
    async fn an_event_without_its_blank_line_is_still_handled_at_the_end() {
        let (pushed, result) = streamed(sse("data: one\n\ndata: done"), false).await;

        assert_eq!(result, Ok(()));
        assert_eq!(pushed, [text("one")]);
    }

    #[tokio::test]
    async fn the_decoder_s_error_ends_the_stream() {
        let (pushed, result) = streamed(sse("data: one\n\ndata: bad\n\ndata: two\n\n"), true).await;

        assert_eq!(result.unwrap_err().message, "bad event");
        assert_eq!(pushed, [text("one")]);
    }

    #[tokio::test]
    async fn a_failed_status_goes_to_the_classifier_with_the_whole_body_and_retry_after() {
        let long = "x".repeat(2 * ERROR_BODY_LIMIT);
        let response = ResponseTemplate::new(429)
            .set_body_string(long.clone())
            .insert_header("retry-after", " 7 ");

        let (pushed, result) = streamed(response, true).await;

        let error = result.unwrap_err();
        assert_eq!(error.message, format!("429: {long}"));
        assert_eq!(error.retry_after, Some(Duration::from_secs(7)));
        assert_eq!(pushed, []);
    }

    #[tokio::test]
    async fn a_retry_after_that_is_not_seconds_is_left_out() {
        let response = ResponseTemplate::new(503)
            .insert_header("retry-after", "Wed, 21 Oct 2026 07:28:00 GMT");
        let server = serving(response).await;

        let error = send(call(&server.uri(), DEFAULT_STALL_TIMEOUT), http_error)
            .await
            .unwrap_err();

        assert_eq!(error.retry_after, None);
    }

    #[tokio::test]
    async fn a_successful_answer_is_handed_back_whole() {
        let server = serving(ResponseTemplate::new(200).set_body_string("listing")).await;

        let response = send(call(&server.uri(), DEFAULT_STALL_TIMEOUT), http_error)
            .await
            .unwrap();

        assert_eq!(response.text().await.unwrap(), "listing");
    }

    #[tokio::test]
    async fn a_server_nobody_listens_on_is_a_retryable_network_error() {
        // Bind and drop a listener to get a local port nothing listens on.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = format!("http://127.0.0.1:{port}");

        let error = send(call(&url, DEFAULT_STALL_TIMEOUT), http_error)
            .await
            .unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::Network);
        assert!(error.retryable);
    }

    #[tokio::test]
    async fn an_answer_that_sends_nothing_fails_once_the_stall_timeout_passes() {
        let silent = sse("data: done\n\n").set_delay(Duration::from_secs(60));
        let server = serving(silent).await;
        let (sink, _events) = EventSink::channel();
        let call = call(&server.uri(), Duration::from_secs(1));

        let result = tokio::time::timeout(
            Duration::from_secs(10),
            stream(call, http_error, &mut Echo { lenient: true }, &sink),
        )
        .await
        .expect("the stream outlived its stall timeout");

        let error = result.unwrap_err();
        assert_eq!(error.kind, ProviderErrorKind::Network);
        assert!(error.message.contains("stalled"), "{}", error.message);
    }

    #[tokio::test]
    async fn a_cancelled_call_stops_and_work_that_finishes_first_answers() {
        let cancel = Cancel::new();
        let cx = ProviderCx::new(cancel.clone());

        assert_eq!(or_cancelled(&cx, async { Ok(1) }).await, Ok(1));

        cancel.cancel();
        let error = or_cancelled(&cx, std::future::pending::<Result<(), ProviderError>>())
            .await
            .unwrap_err();
        assert_eq!(error.kind, ProviderErrorKind::Cancelled);
    }

    #[test]
    fn an_excerpt_is_the_start_of_the_body_cut_between_characters() {
        assert_eq!(excerpt("short"), "short");
        assert_eq!(excerpt(&"é".repeat(600)), "é".repeat(ERROR_BODY_LIMIT));
    }
}
