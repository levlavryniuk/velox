//! The plugin through the wire `Plugin` trait, against a local mock of the Responses API and
//! of the Codex backend, in-process and as a subprocess.
//!
//! The streams are written out in the format the API documents, not captured, so they hold what
//! the decoder is documented to handle rather than what a live response looked like on the day.
//! The `#[ignore]`d live tests in `live.rs` are the check against the real thing.

#![cfg(test)]

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use velox_plugin_openai::plugin;
use velox_sdk::ThinkingLevel::{High, Low, Medium, Minimal, Off, Xhigh};
use velox_sdk::{
    AssistantBlock, AssistantMessage, AuthMethod, Cancel, Credential, EventSink, ExecutionMode,
    Image, InitializeParams, Message, Modality, Origin, PROTOCOL_VERSION, Plugin, ProviderCx,
    ProviderError, ProviderErrorKind, ProviderEvent, Request, StopReason, TextWithImages,
    ThinkingLevel, ToolCall, ToolDeclaration, ToolOutput, ToolResult, Usage,
};
use velox_test_fakes::Transport;
use wiremock::matchers::{method, path, query_param_contains};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Where the mock serves the public API, relative to its root, and the Codex backend.
const API_PATH: &str = "/responses";
const CODEX_PATH: &str = "/codex/responses";

struct Endpoint {
    server: MockServer,
    plugin: Arc<dyn Plugin>,
}

fn load(transport: Transport) -> Arc<dyn Plugin> {
    transport.load(plugin(), env!("CARGO_BIN_EXE_velox-plugin-openai"))
}

async fn initialize(transport: Transport, config: Value) -> Result<Arc<dyn Plugin>, String> {
    let plugin = load(transport);
    plugin
        .initialize(InitializeParams {
            protocol: PROTOCOL_VERSION.to_owned(),
            config,
        })
        .await
        .map(|_| plugin)
        .map_err(|error| error.message)
}

fn sse(body: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body.as_bytes().to_vec(), "text/event-stream")
}

/// A mock that answers both backends' `responses` path with `response`.
async fn endpoint_with(
    transport: Transport,
    response: ResponseTemplate,
    config: Value,
) -> Endpoint {
    let server = MockServer::start().await;
    for route in [API_PATH, CODEX_PATH] {
        Mock::given(method("POST"))
            .and(path(route))
            .respond_with(response.clone())
            .mount(&server)
            .await;
    }
    let mut config = config;
    config["base_url"] = json!(server.uri());
    config["subscription_url"] = json!(format!("{}/codex", server.uri()));
    let plugin = initialize(transport, config).await.unwrap();
    Endpoint { server, plugin }
}

async fn endpoint(transport: Transport, response: ResponseTemplate) -> Endpoint {
    endpoint_with(transport, response, json!({})).await
}

fn api_key() -> Credential {
    Credential::api_key("sk-test")
}

fn subscription() -> Credential {
    Credential {
        expires_at: None,
        data: Map::from_iter([
            ("access_token".to_owned(), json!("access-1")),
            ("refresh_token".to_owned(), json!("refresh-1")),
            ("account_id".to_owned(), json!("acct-1")),
        ]),
    }
}

fn request() -> Request {
    Request {
        model: "gpt-5.2".to_owned(),
        system: "You are terse.".to_owned(),
        messages: vec![Message::user("hi")],
        tools: Vec::new(),
        thinking: ThinkingLevel::Off,
        max_output: None,
    }
}

async fn stream(
    endpoint: &Endpoint,
    credential: Credential,
) -> (Vec<ProviderEvent>, Result<(), ProviderError>) {
    stream_request(endpoint, request(), credential).await
}

async fn stream_request(
    endpoint: &Endpoint,
    request: Request,
    credential: Credential,
) -> (Vec<ProviderEvent>, Result<(), ProviderError>) {
    let cx = ProviderCx::default().with_credential(Some(credential));
    let (sink, mut events) = EventSink::channel();
    let result = endpoint.plugin.stream("openai", request, &cx, sink).await;
    let mut collected = Vec::new();
    while let Some(event) = events.try_recv() {
        collected.push(event);
    }
    (collected, result)
}

/// The one request the endpoint received.
async fn sent(endpoint: &Endpoint) -> wiremock::Request {
    let mut received = endpoint.server.received_requests().await.unwrap();
    assert_eq!(
        received.len(),
        1,
        "expected exactly one request: {received:?}"
    );
    received.remove(0)
}

async fn sent_body(endpoint: &Endpoint) -> Value {
    serde_json::from_slice(&sent(endpoint).await.body).unwrap()
}

fn header(request: &wiremock::Request, name: &str) -> Option<String> {
    request
        .headers
        .get(name)
        .map(|value| value.to_str().unwrap().to_owned())
}

fn text(text: &str) -> ProviderEvent {
    ProviderEvent::TextDelta {
        text: text.to_owned(),
    }
}

fn done(stop_reason: StopReason) -> ProviderEvent {
    ProviderEvent::Done { stop_reason }
}

fn last_usage(events: &[ProviderEvent]) -> Usage {
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            ProviderEvent::Usage(usage) => Some(*usage),
            ProviderEvent::TextDelta { .. }
            | ProviderEvent::ThinkingDelta { .. }
            | ProviderEvent::ThinkingEnd { .. }
            | ProviderEvent::ToolCall(_)
            | ProviderEvent::Done { .. } => None,
        })
        .unwrap()
}

fn close(left: f64, right: f64) {
    assert!((left - right).abs() < 1e-12, "{left} != {right}");
}

fn assistant(provider: &str, model: &str, content: Vec<AssistantBlock>) -> Message {
    Message::Assistant(AssistantMessage {
        content,
        origin: Origin {
            provider: provider.to_owned(),
            model: model.to_owned(),
        },
        usage: None,
        stop_reason: StopReason::Stop,
    })
}

fn call(id: &str, name: &str, args: Value) -> AssistantBlock {
    AssistantBlock::ToolCall(ToolCall {
        id: id.to_owned(),
        name: name.to_owned(),
        args,
    })
}

fn tool_result(id: &str, body: &str) -> Message {
    Message::ToolResult {
        call_id: id.to_owned(),
        result: ToolResult::success(ToolOutput::text(body)),
    }
}

fn reasoning_item() -> Value {
    json!({
        "id": "rs_1",
        "type": "reasoning",
        "summary": [{"type": "summary_text", "text": "Look at the file."}],
        "encrypted_content": "ENCRYPTED",
    })
}

fn read_tool() -> ToolDeclaration {
    ToolDeclaration {
        name: "read".to_owned(),
        description: "Read a file.".to_owned(),
        parameters: json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"],
        }),
        mode: ExecutionMode::Parallel,
        asks: Vec::new(),
    }
}

/// A conversation that has everything a request has to carry: foreign thinking, this model's own
/// reasoning with a call and its result, an id the API would refuse, a call that never got
/// valid arguments, and a reasoning item that led to nothing.
fn long_conversation() -> Request {
    let ours = assistant(
        "openai",
        "gpt-5.2",
        vec![
            AssistantBlock::Thinking {
                text: "Look at the file.".to_owned(),
                provider_data: Some(reasoning_item()),
            },
            AssistantBlock::Text {
                text: "Reading both.".to_owned(),
            },
            call("call_abc", "read", json!({"path": "a.txt"})),
            call("call_bad", "read", json!("{\"path\": \"b.t")),
        ],
    );
    let theirs = assistant(
        "anthropic",
        "claude-x",
        vec![
            AssistantBlock::Thinking {
                text: "their reasoning".to_owned(),
                provider_data: Some(json!({"signature": "sig"})),
            },
            AssistantBlock::Text {
                text: "Sure.".to_owned(),
            },
            call("toolu|9.x", "read", json!({"path": "c.txt"})),
        ],
    );
    let abandoned = assistant(
        "openai",
        "gpt-5.2",
        vec![AssistantBlock::Thinking {
            text: String::new(),
            provider_data: Some(
                json!({"id": "rs_2", "type": "reasoning", "summary": [], "encrypted_content": "LOST"}),
            ),
        }],
    );
    Request {
        messages: vec![
            Message::user("hi"),
            theirs,
            tool_result("toolu|9.x", "c"),
            Message::user(
                TextWithImages::new("compare [image 1] with [image 2], then the others")
                    .with_image(
                        1,
                        Image {
                            data: b"one".to_vec(),
                        },
                    )
                    .with_image(
                        2,
                        Image {
                            data: b"two".to_vec(),
                        },
                    ),
            ),
            ours,
            tool_result("call_abc", "a"),
            Message::ToolResult {
                call_id: "call_bad".to_owned(),
                result: ToolResult::error("bad arguments"),
            },
            abandoned,
            Message::user("carry on"),
        ],
        tools: vec![read_tool()],
        thinking: High,
        max_output: Some(4096),
        ..request()
    }
}

velox_test_fakes::over_both_transports! {
    async fn streams_text_usage_and_done(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;

        let (events, result) = stream(&endpoint, api_key()).await;

        result.unwrap();
        let usage = last_usage(&events);
        // The API counts cached tokens in the input; velox counts them apart.
        assert_eq!((usage.input, usage.cache_read, usage.output), (600, 400, 12));
        assert_eq!(usage.reasoning, Some(0));
        assert_eq!(events.len(), 4, "{events:?}");
        assert_eq!(events[..2], [text("Hel"), text("lo")]);
        assert_eq!(events[3], done(StopReason::Stop));
    }

    async fn usage_is_priced_from_the_built_in_table_for_an_api_key_only(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;

        let paid = last_usage(&stream(&endpoint, api_key()).await.0).cost.unwrap();
        let included = last_usage(&stream(&endpoint, subscription()).await.0).cost;

        // GPT-5.2: $1.75 per million input tokens, $14 output, $0.175 cached.
        close(paid.input, 600.0 * 1.75 / 1e6);
        close(paid.output, 12.0 * 14.0 / 1e6);
        close(paid.cache_read, 400.0 * 0.175 / 1e6);
        assert_eq!(included, None);
    }

    async fn reasoning_summaries_tool_calls_and_reasoning_tokens_come_through(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/reasoning_and_tool.sse"))).await;

        let (events, result) = stream(&endpoint, api_key()).await;

        result.unwrap();
        let thinking = |text: &str| ProviderEvent::ThinkingDelta { text: text.to_owned() };
        let item = json!({
            "id": "rs_1",
            "type": "reasoning",
            "summary": [
                {"type": "summary_text", "text": "Look at the file."},
                {"type": "summary_text", "text": "Then answer."},
            ],
            "encrypted_content": "ENCRYPTED",
        });
        let usage = last_usage(&events);
        assert_eq!((usage.input, usage.output, usage.reasoning), (50, 300, Some(250)));
        assert_eq!(
            events[..events.len() - 2],
            [
                thinking("Look at "),
                thinking("the file."),
                thinking("\n\n"),
                thinking("Then answer."),
                ProviderEvent::ThinkingEnd { provider_data: Some(item) },
                ProviderEvent::ToolCall(ToolCall {
                    id: "call_abc".to_owned(),
                    name: "read".to_owned(),
                    args: json!({"path": "a.txt"}),
                }),
            ]
        );
        assert_eq!(events.last(), Some(&done(StopReason::ToolUse)));
    }

    async fn an_incomplete_response_stopped_by_the_output_limit_is_a_length_stop(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/incomplete.sse"))).await;

        let (events, result) = stream(&endpoint, api_key()).await;

        result.unwrap();
        assert_eq!(events.first(), Some(&text("Cut of")));
        assert_eq!(events.last(), Some(&done(StopReason::Length)));
    }

    async fn a_response_the_content_filter_cut_off_fails_the_call_visibly(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/content_filter.sse"))).await;

        let error = stream(&endpoint, api_key()).await.1.unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::Other);
        assert!(error.message.contains("content filter"), "{}", error.message);
    }

    async fn a_stream_cut_short_is_a_retryable_network_error(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/truncated.sse"))).await;

        let (events, result) = stream(&endpoint, api_key()).await;

        let error = result.unwrap_err();
        assert_eq!(error.kind, ProviderErrorKind::Network);
        assert!(error.retryable);
        assert_eq!(events, [text("Part")]);
    }

    async fn an_error_event_mid_stream_fails_the_call(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/mid_stream_error.sse"))).await;

        let (events, result) = stream(&endpoint, api_key()).await;

        let error = result.unwrap_err();
        assert_eq!(error.kind, ProviderErrorKind::RateLimit);
        assert_eq!(error.message, "Rate limit reached");
        assert_eq!(events, [text("Part")]);
    }

    async fn a_failed_response_is_classified_by_its_error_code(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/failed.sse"))).await;

        let error = stream(&endpoint, api_key()).await.1.unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::ContextOverflow);
        assert!(!error.retryable);
    }

    async fn http_failures_are_classified_with_the_message_and_retry_after(transport) {
        let body = json!({"error": {"code": "rate_limit_exceeded", "message": "slow down"}});
        let response = ResponseTemplate::new(429).set_body_json(body).insert_header("retry-after", "7");
        let endpoint = endpoint(transport, response).await;

        let error = stream(&endpoint, api_key()).await.1.unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::RateLimit);
        assert!(error.retryable);
        assert_eq!(error.retry_after, Some(Duration::from_secs(7)));
        assert_eq!(error.message, "HTTP 429: slow down");
    }

    async fn a_spent_subscription_is_a_rate_limit_that_retrying_cannot_lift(transport) {
        let body = json!({"error": {
            "type": "usage_limit_reached",
            "message": "The usage limit has been reached",
            "plan_type": "plus",
            "resets_at": 1_900_000_000,
        }});
        let endpoint = endpoint(transport, ResponseTemplate::new(429).set_body_json(body)).await;

        let error = stream(&endpoint, subscription()).await.1.unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::RateLimit);
        assert!(!error.retryable);
        assert!(error.message.contains("plus plan"), "{}", error.message);
    }

    async fn a_rejected_credential_is_an_auth_error(transport) {
        let endpoint = endpoint(transport, ResponseTemplate::new(401).set_body_json(json!({"error": {"message": "bad key"}}))).await;

        let error = stream(&endpoint, api_key()).await.1.unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::Auth);
    }

    async fn a_request_without_a_credential_is_an_auth_error_and_sends_nothing(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;
        let (sink, _events) = EventSink::channel();

        let error = endpoint.plugin.stream("openai", request(), &ProviderCx::default(), sink).await.unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::Auth);
        assert!(endpoint.server.received_requests().await.unwrap().is_empty());
    }

    async fn an_unreachable_service_is_a_retryable_network_error(transport) {
        // Bind and drop a listener to get a local port nothing listens on.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let plugin = initialize(transport, json!({"base_url": format!("http://127.0.0.1:{port}")})).await.unwrap();
        let (sink, _events) = EventSink::channel();
        let cx = ProviderCx::default().with_credential(Some(api_key()));

        let error = plugin.stream("openai", request(), &cx, sink).await.unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::Network);
        assert!(error.retryable);
    }

    async fn a_stream_that_sends_nothing_fails_once_the_stall_timeout_passes(transport) {
        let silent = sse(include_str!("fixtures/text.sse")).set_delay(Duration::from_secs(60));
        let endpoint = endpoint_with(transport, silent, json!({ "stall_timeout_secs": 1 })).await;

        let (_, result) = tokio::time::timeout(Duration::from_secs(10), stream(&endpoint, api_key()))
            .await
            .expect("the stream outlived its stall timeout");

        let error = result.unwrap_err();
        assert_eq!(error.kind, ProviderErrorKind::Network);
        assert!(error.message.contains("stalled"), "{}", error.message);
    }

    async fn cancelling_stops_the_call(transport) {
        let response = sse(include_str!("fixtures/text.sse")).set_delay(Duration::from_secs(30));
        let endpoint = endpoint(transport, response).await;
        let cancel = Cancel::new();
        let cx = ProviderCx::new(cancel.clone()).with_credential(Some(api_key()));
        let (sink, _events) = EventSink::channel();

        let call = endpoint.plugin.stream("openai", request(), &cx, sink);
        let canceller = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            cancel.cancel();
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(call, canceller)
        })
        .await
        .unwrap();

        assert_eq!(result.unwrap_err().kind, ProviderErrorKind::Cancelled);
    }

    async fn an_api_key_goes_to_the_api_as_a_bearer_token(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;

        stream(&endpoint, api_key()).await.1.unwrap();

        let request = sent(&endpoint).await;
        assert_eq!(request.url.path(), API_PATH);
        assert_eq!(header(&request, "authorization").as_deref(), Some("Bearer sk-test"));
        assert_eq!(header(&request, "accept").as_deref(), Some("text/event-stream"));
        assert_eq!(header(&request, "chatgpt-account-id"), None);
    }

    async fn a_subscription_goes_to_the_codex_backend_with_its_account(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;

        stream(&endpoint, subscription()).await.1.unwrap();

        let request = sent(&endpoint).await;
        assert_eq!(request.url.path(), CODEX_PATH);
        assert_eq!(header(&request, "authorization").as_deref(), Some("Bearer access-1"));
        assert_eq!(header(&request, "chatgpt-account-id").as_deref(), Some("acct-1"));
        assert_eq!(header(&request, "originator").as_deref(), Some("codex_cli_rs"));
        assert_eq!(header(&request, "openai-beta").as_deref(), Some("responses=experimental"));
    }

    async fn the_request_body_for_an_api_key_is_stable(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;

        stream_request(&endpoint, long_conversation(), api_key()).await.1.unwrap();

        insta::assert_json_snapshot!("the_request_body_for_an_api_key_is_stable", sent_body(&endpoint).await);
    }

    async fn an_agent_notice_is_sent_as_a_user_message(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;
        let request = Request {
            messages: vec![
                Message::user("hi"),
                Message::AgentNotice { plugin: "peers".to_owned(), text: "src/lib.rs changed".to_owned() },
            ],
            ..request()
        };

        stream_request(&endpoint, request, api_key()).await.1.unwrap();

        assert_eq!(
            sent_body(&endpoint).await["input"][1],
            json!({
                "role": "user",
                "content": [{
                    "type": "input_text",
                    "text": r#"<agent-notice from="peers">src/lib.rs changed</agent-notice>"#,
                }],
            })
        );
    }

    async fn the_request_body_for_a_subscription_is_stable(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;

        stream_request(&endpoint, long_conversation(), subscription()).await.1.unwrap();

        insta::assert_json_snapshot!("the_request_body_for_a_subscription_is_stable", sent_body(&endpoint).await);
    }

    async fn the_reasoning_effort_follows_the_level_and_the_model(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;
        let at = |model: &str, thinking| Request { model: model.to_owned(), thinking, ..request() };
        let requests = [
            at("gpt-5.2", Off),
            at("gpt-5.2", Xhigh),
            at("gpt-5", Minimal),
            at("gpt-4.1", High),
            at("gpt-future", Low),
            at("gpt-future", Off),
        ];

        for request in requests {
            stream_request(&endpoint, request, api_key()).await.1.unwrap();
        }
        let received = endpoint.server.received_requests().await.unwrap();
        let reasoning: Vec<Value> = received
            .iter()
            .map(|post| serde_json::from_slice::<Value>(&post.body).unwrap()["reasoning"].clone())
            .collect();

        assert_eq!(reasoning, [
            json!({"effort": "none"}),
            json!({"effort": "xhigh", "summary": "auto"}),
            json!({"effort": "minimal", "summary": "auto"}),
            // GPT-4.1 does not reason.
            Value::Null,
            // A model velox knows nothing about gets what was asked.
            json!({"effort": "low", "summary": "auto"}),
            json!({"effort": "none"}),
        ]);
    }

    async fn the_output_limit_is_sent_to_the_api_and_never_to_the_codex_backend(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;
        let limited = Request { max_output: Some(512), ..request() };

        stream_request(&endpoint, limited.clone(), api_key()).await.1.unwrap();
        stream_request(&endpoint, limited, subscription()).await.1.unwrap();

        let received = endpoint.server.received_requests().await.unwrap();
        let limits: Vec<Value> = received
            .iter()
            .map(|post| serde_json::from_slice::<Value>(&post.body).unwrap()["max_output_tokens"].clone())
            .collect();
        assert_eq!(limits, [json!(512), Value::Null]);
    }

    async fn the_models_depend_on_how_the_user_is_logged_in(transport) {
        let endpoint = endpoint(transport, sse("")).await;
        let models = |credential| {
            let cx = ProviderCx::default().with_credential(Some(credential));
            let plugin = Arc::clone(&endpoint.plugin);
            async move { plugin.models("openai", &cx).await.unwrap() }
        };

        let paid = models(api_key()).await;
        let included = models(subscription()).await;

        let find = |models: &[velox_sdk::Model], id: &str| models.iter().find(|model| model.id == id).cloned();
        assert!(find(&paid, "gpt-5-mini").is_some());
        assert!(find(&paid, "gpt-6.1-sol").is_some());
        assert!(find(&included, "gpt-5-mini").is_none());
        assert!(find(&included, "gpt-5.3-codex-spark").is_none());
        assert!(find(&included, "gpt-5.1-codex-max").is_none());
        let luna = find(&included, "gpt-6-luna").unwrap();
        assert_eq!(luna.input, [Modality::Text, Modality::Image]);
        assert_eq!(luna.thinking_levels, [Low, Medium, High, Xhigh]);
        let gpt52 = find(&paid, "gpt-5.2").unwrap();
        assert_eq!(gpt52.thinking_levels, [Off, Low, Medium, High, Xhigh]);
        assert!(gpt52.cost.is_some());
        assert!(find(&included, "gpt-5.2").is_none());
        for (id, input, output, cache_read) in [
            ("gpt-6.1-sol", 2.0, 10.0, 0.1),
            ("gpt-6-astra", 10.0, 50.0, 1.0),
            ("gpt-6-sol", 2.0, 10.0, 0.2),
            ("gpt-6-luna", 0.1, 0.5, 0.01),
            ("gpt-5.6-sol", 4.0, 20.0, 0.4),
            ("gpt-5.6-terra", 2.0, 12.0, 0.2),
            ("gpt-5.6-luna", 0.2, 1.2, 0.02),
            ("gpt-5.5", 5.0, 30.0, 0.5),
        ] {
            let rates = &find(&paid, id).unwrap().cost.unwrap().rates;
            close(rates.input, input);
            close(rates.output, output);
            close(rates.cache_read, cache_read);
        }
        assert_eq!(find(&included, "gpt-6-sol").unwrap().cost, None);
        assert_eq!(find(&paid, "gpt-4.1").unwrap().thinking_levels, []);
    }

    async fn configured_models_are_added_and_replace_built_in_ones(transport) {
        let config = json!({"models": [
            { "id": "gpt-9", "context_window": 1_000_000, "max_output": 64_000,
              "thinking_levels": ["low", "high"], "vision": false,
              "cost": { "rates": { "input": 2.0, "output": 8.0 } } },
            { "id": "gpt-5", "name": "My GPT-5", "context_window": 1, "max_output": 1 },
        ]});
        let endpoint = endpoint_with(transport, sse(include_str!("fixtures/text.sse")), config).await;
        let cx = ProviderCx::default().with_credential(Some(api_key()));

        let models = endpoint.plugin.models("openai", &cx).await.unwrap();

        let gpt9 = models.iter().find(|model| model.id == "gpt-9").unwrap();
        assert_eq!((gpt9.name.as_str(), gpt9.context_window), ("gpt-9", 1_000_000));
        assert_eq!(gpt9.input, [Modality::Text]);
        assert_eq!(gpt9.thinking_levels, [Low, High]);
        close(gpt9.cost.as_ref().unwrap().rates.input, 2.0);
        let gpt5: Vec<_> = models.iter().filter(|model| model.id == "gpt-5").collect();
        assert_eq!(gpt5.len(), 1);
        assert_eq!(gpt5[0].name, "My GPT-5");
        // A model the config adds is priced and shaped like any other.
        let request = Request { model: "gpt-9".to_owned(), thinking: High, ..request() };
        let (events, _) = stream_request(&endpoint, request, api_key()).await;
        close(last_usage(&events).cost.unwrap().input, 600.0 * 2.0 / 1e6);
    }

    async fn a_subscription_offers_the_models_the_codex_backend_lists(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;
        Mock::given(method("GET"))
            .and(path("/codex/models"))
            .and(query_param_contains("client_version", "."))
            .and(wiremock::matchers::header("authorization", "Bearer access-1"))
            .and(wiremock::matchers::header("chatgpt-account-id", "acct-1"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                include_str!("fixtures/codex_models.json").as_bytes().to_vec(),
                "application/json",
            ))
            .mount(&endpoint.server)
            .await;
        let cx = ProviderCx::default().with_credential(Some(subscription()));

        let models = endpoint.plugin.models("openai", &cx).await.unwrap();

        let ids: Vec<_> = models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ids, ["gpt-7-nova", "gpt-7-text"]);
        let nova = &models[0];
        assert_eq!(nova.name, "GPT-7 Nova");
        assert_eq!(nova.context_window, 600_000);
        assert_eq!(nova.input, [Modality::Text, Modality::Image]);
        assert_eq!(nova.thinking_levels, [Low, High, Xhigh]);
        assert_eq!(nova.cost, None);
        assert_eq!(models[1].input, [Modality::Text]);
        assert_eq!(models[1].thinking_levels, []);
    }

    async fn a_listed_model_is_requested_the_way_the_backend_describes_it(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;
        Mock::given(method("GET"))
            .and(path("/codex/models"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                include_str!("fixtures/codex_models.json").as_bytes().to_vec(),
                "application/json",
            ))
            .mount(&endpoint.server)
            .await;
        let cx = ProviderCx::default().with_credential(Some(subscription()));
        endpoint.plugin.models("openai", &cx).await.unwrap();

        // `gpt-7-text` does not reason, so no effort is asked of it, whatever the user chose.
        let request = Request { model: "gpt-7-text".to_owned(), thinking: High, ..request() };
        stream_request(&endpoint, request, subscription()).await.1.unwrap();

        let received = endpoint.server.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&received.last().unwrap().body).unwrap();
        assert_eq!(body["model"], "gpt-7-text");
        assert!(body.get("reasoning").is_none(), "{body}");
    }

    async fn a_backend_that_cannot_be_asked_leaves_the_built_in_models(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;
        let cx = ProviderCx::default().with_credential(Some(subscription()));

        // Nothing is mounted at `/codex/models`, so the mock answers 404.
        let models = endpoint.plugin.models("openai", &cx).await.unwrap();

        assert!(models.iter().any(|model| model.id == "gpt-6.1-sol"));
        assert!(models.iter().all(|model| model.id != "gpt-5-mini"));
    }

    async fn an_api_key_never_asks_the_codex_backend(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;
        let cx = ProviderCx::default().with_credential(Some(api_key()));

        endpoint.plugin.models("openai", &cx).await.unwrap();

        assert!(endpoint.server.received_requests().await.unwrap().is_empty());
    }

    async fn the_handshake_declares_one_provider_with_both_ways_to_log_in(transport) {
        let plugin = load(transport);

        let manifest = plugin
            .initialize(InitializeParams { protocol: PROTOCOL_VERSION.to_owned(), config: json!({}) })
            .await
            .unwrap();

        assert_eq!(manifest.id, "openai");
        let schema = manifest.config_schema.unwrap();
        assert!(schema["properties"]["callback_port"].is_object(), "{schema}");
        let providers: Vec<_> = manifest.providers.iter().map(|p| (p.id.as_str(), p.auth.clone())).collect();
        let api_key = AuthMethod::ApiKey { env_vars: vec!["OPENAI_API_KEY".to_owned()] };
        assert_eq!(providers, [("openai", vec![api_key, AuthMethod::OAuth])]);
    }

    async fn invalid_config_fails_the_handshake(transport) {
        let cases = [
            (json!({"typo": 1}), "unknown field `typo`"),
            (json!({"base_url": "not a url"}), "invalid base_url `not a url`"),
            (json!({"subscription_url": "nope"}), "invalid subscription_url `nope`"),
            (json!({"auth_url": "nope"}), "invalid auth_url `nope`"),
            (json!({"callback_port": 70000}), "invalid value"),
            (json!({"stall_timeout_secs": 0}), "nonzero"),
            (json!({"models": [{"id": "x"}]}), "missing field `context_window`"),
        ];
        for (config, expected) in cases {
            let error = initialize(transport, config.clone()).await.err().unwrap();
            assert!(error.contains(expected), "{config}: {error}");
        }
    }
}
