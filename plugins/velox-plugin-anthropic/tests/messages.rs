//! The plugin through the wire `Plugin` trait, against a local mock of the Messages API, in-process
//! and as a subprocess.
//!
//! The streams are written out in the format the API documents, not captured, so they hold what
//! the decoder is documented to handle rather than what a live response looked like on the day.
//! The `#[ignore]`d live test in `live.rs` is the check against the real thing.

#![cfg(test)]

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use velox_plugin_anthropic::plugin;
use velox_sdk::ThinkingLevel::{High, Low, Medium, Minimal, Off, Xhigh};
use velox_sdk::{
    AssistantBlock, AssistantMessage, AuthMethod, Cancel, Credential, EventSink, ExecutionMode,
    Image, InitializeParams, Message, Modality, Origin, PROTOCOL_VERSION, Plugin, ProviderCx,
    ProviderError, ProviderErrorKind, ProviderEvent, Request, StopReason, TextWithImages,
    ThinkingLevel, ToolCall, ToolDeclaration, ToolOutput, ToolResult, Usage,
};
use velox_test_fakes::Transport;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const MODELS: &str = include_str!("fixtures/models.json");

struct Endpoint {
    server: MockServer,
    plugin: Arc<dyn Plugin>,
}

fn load(transport: Transport) -> Arc<dyn Plugin> {
    transport.load(plugin(), env!("CARGO_BIN_EXE_velox-plugin-anthropic"))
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

fn models_response() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(MODELS.as_bytes().to_vec(), "application/json")
}

async fn endpoint_with(
    transport: Transport,
    response: ResponseTemplate,
    config: Value,
) -> Endpoint {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(models_response())
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(response)
        .mount(&server)
        .await;
    let mut config = config;
    config["base_url"] = json!(server.uri());
    let plugin = initialize(transport, config).await.unwrap();
    Endpoint { server, plugin }
}

async fn endpoint(transport: Transport, response: ResponseTemplate) -> Endpoint {
    endpoint_with(transport, response, json!({})).await
}

fn sse(body: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body.as_bytes().to_vec(), "text/event-stream")
}

fn cx() -> ProviderCx {
    ProviderCx::default().with_credential(Some(Credential::api_key("sk-ant-test")))
}

fn request() -> Request {
    Request {
        model: "claude-sonnet-4-6".to_owned(),
        system: String::new(),
        messages: vec![Message::user("hi")],
        tools: Vec::new(),
        thinking: ThinkingLevel::Off,
        max_output: None,
    }
}

async fn stream(endpoint: &Endpoint) -> (Vec<ProviderEvent>, Result<(), ProviderError>) {
    stream_request(endpoint, request()).await
}

async fn stream_request(
    endpoint: &Endpoint,
    request: Request,
) -> (Vec<ProviderEvent>, Result<(), ProviderError>) {
    let (sink, mut events) = EventSink::channel();
    let result = endpoint
        .plugin
        .stream("anthropic", request, &cx(), sink)
        .await;
    let mut collected = Vec::new();
    while let Some(event) = events.try_recv() {
        collected.push(event);
    }
    (collected, result)
}

/// The body of the one message request the endpoint received.
async fn sent_body(endpoint: &Endpoint) -> Value {
    let received = endpoint.server.received_requests().await.unwrap();
    let mut posts = received.iter().filter(|r| r.method.as_str() == "POST");
    let (Some(post), None) = (posts.next(), posts.next()) else {
        panic!("expected exactly one message request, got {received:?}");
    };
    serde_json::from_slice(&post.body).unwrap()
}

fn text(text: &str) -> ProviderEvent {
    ProviderEvent::TextDelta {
        text: text.to_owned(),
    }
}

fn done(stop_reason: StopReason) -> ProviderEvent {
    ProviderEvent::Done { stop_reason }
}

/// The events with the cost of every usage report left out, to compare token counts alone.
fn without_cost(events: Vec<ProviderEvent>) -> Vec<ProviderEvent> {
    events
        .into_iter()
        .map(|event| {
            if let ProviderEvent::Usage(usage) = event {
                ProviderEvent::Usage(Usage {
                    cost: None,
                    ..usage
                })
            } else {
                event
            }
        })
        .collect()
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

velox_test_fakes::over_both_transports! {
    async fn streams_text_usage_and_done(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;

        let (events, result) = stream(&endpoint).await;

        result.unwrap();
        let usage = |input, output| ProviderEvent::Usage(Usage { input, output, ..Usage::default() });
        assert_eq!(
            without_cost(events),
            [usage(25, 1), text("Hel"), text("lo"), usage(25, 12), done(StopReason::Stop)]
        );
    }

    async fn usage_is_priced_from_the_built_in_table(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;

        let (events, _) = stream(&endpoint).await;

        // Sonnet 4.6: $3 per million input tokens, $15 per million output.
        let cost = last_usage(&events).cost.unwrap();
        close(cost.input, 25.0 * 3.0 / 1e6);
        close(cost.output, 12.0 * 15.0 / 1e6);
    }

    async fn configured_prices_replace_the_built_in_ones(transport) {
        let config = json!({
            "prices": { "claude-sonnet-4-6": { "rates": { "input": 1_000_000.0, "output": 0.0 } } }
        });
        let endpoint = endpoint_with(transport, sse(include_str!("fixtures/text.sse")), config).await;

        let (events, _) = stream(&endpoint).await;

        close(last_usage(&events).cost.unwrap().input, 25.0);
    }

    async fn thinking_signatures_tool_calls_and_cache_usage_come_through(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/thinking_and_tools.sse"))).await;

        let (events, result) = stream(&endpoint).await;

        result.unwrap();
        let thinking = |text: &str| ProviderEvent::ThinkingDelta { text: text.to_owned() };
        let thinking_end = |data: Value| ProviderEvent::ThinkingEnd { provider_data: Some(data) };
        let usage = |output| ProviderEvent::Usage(Usage {
            input: 100,
            output,
            cache_read: 3000,
            cache_write: 150,
            cache_write_1h: Some(50),
            ..Usage::default()
        });
        assert_eq!(
            without_cost(events),
            [
                usage(1),
                thinking("Let me "),
                thinking("look."),
                thinking_end(json!({"type": "signature", "signature": "EuYBQ2xhdWRl"})),
                thinking_end(json!({"type": "redacted", "data": "cmVkYWN0ZWQ="})),
                text("Reading both."),
                tool_call("toolu_01A", "read", json!({"path": "a.txt"})),
                tool_call("toolu_01B", "status", json!({})),
                usage(80),
                done(StopReason::ToolUse),
            ]
        );
    }

    async fn the_request_asks_for_a_stream_with_the_key_and_version(transport) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/v1/models"))
            .and(header("x-api-key", "sk-ant-test"))
            .and(header("anthropic-version", "2023-06-01"))
            .respond_with(models_response())
            .expect(1)
            .mount(&server).await;
        Mock::given(method("POST")).and(path("/v1/messages"))
            .and(header("x-api-key", "sk-ant-test"))
            .and(header("anthropic-version", "2023-06-01"))
            .and(header("accept", "text/event-stream"))
            .respond_with(sse(include_str!("fixtures/text.sse")))
            .expect(1)
            .mount(&server).await;
        let plugin = initialize(transport, json!({"base_url": server.uri()})).await.unwrap();
        let (sink, _events) = EventSink::channel();

        plugin.stream("anthropic", request(), &cx(), sink).await.unwrap();
    }

    async fn the_catalog_is_fetched_once_and_only_when_needed(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;

        stream(&endpoint).await.1.unwrap();
        stream(&endpoint).await.1.unwrap();

        let received = endpoint.server.received_requests().await.unwrap();
        let methods: Vec<_> = received.iter().map(|r| r.method.as_str()).collect();
        assert_eq!(methods, ["GET", "POST", "POST"]);
    }

    async fn the_request_body_is_stable(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;
        let signed = AssistantBlock::Thinking {
            text: "pondering".to_owned(),
            provider_data: Some(json!({"type": "signature", "signature": "EuYB"})),
        };
        let redacted = AssistantBlock::Thinking {
            text: String::new(),
            provider_data: Some(json!({"type": "redacted", "data": "cmVk"})),
        };
        let ours = assistant("anthropic", "claude-sonnet-4-6", vec![
            signed,
            redacted,
            AssistantBlock::Text { text: "Reading both.".to_owned() },
            AssistantBlock::ToolCall(ToolCall { id: "toolu_01A".to_owned(), name: "read".to_owned(), args: json!({"path": "a.txt"}) }),
            AssistantBlock::ToolCall(ToolCall { id: "toolu_01B".to_owned(), name: "read".to_owned(), args: json!("{\"path\": \"b.t") }),
        ]);
        let theirs = assistant("openai", "gpt-5", vec![
            AssistantBlock::Thinking { text: "their reasoning".to_owned(), provider_data: Some(json!({"opaque": 1})) },
            AssistantBlock::Text { text: "Sure.".to_owned() },
            AssistantBlock::ToolCall(ToolCall { id: "call|9.x".to_owned(), name: "read".to_owned(), args: json!({"path": "c.txt"}) }),
        ]);
        let result = |id: &str, body: &str| Message::ToolResult {
            call_id: id.to_owned(),
            result: ToolResult::success(ToolOutput::text(body)),
        };
        let request = Request {
            system: "You are terse.".to_owned(),
            messages: vec![
                Message::user("hi"),
                theirs,
                result("call|9.x", "c"),
                Message::user(
                TextWithImages::new("compare [image 1] with [image 2], then the others")
                    .with_image(1, Image { data: b"one".to_vec() })
                    .with_image(2, Image { data: b"two".to_vec() }),
            ),
                ours,
                result("toolu_01A", "a"),
                Message::ToolResult {
                    call_id: "toolu_01B".to_owned(),
                    result: ToolResult::error("bad arguments"),
                },
                Message::user("carry on"),
            ],
            tools: vec![ToolDeclaration {
                name: "read".to_owned(),
                description: "Read a file.".to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": { "path": { "type": "string" } },
                    "required": ["path"],
                }),
                mode: ExecutionMode::Parallel,
                asks: Vec::new(),
            }],
            thinking: ThinkingLevel::High,
            ..request()
        };

        stream_request(&endpoint, request).await.1.unwrap();

        insta::assert_json_snapshot!("the_request_body_is_stable", sent_body(&endpoint).await);
    }

    async fn an_agent_notice_is_sent_as_user_text_in_the_same_message_as_its_neighbours(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;
        let request = Request {
            messages: vec![
                Message::user("hi"),
                Message::AgentNotice { plugin: "peers".to_owned(), text: "src/lib.rs changed".to_owned() },
            ],
            ..request()
        };

        stream_request(&endpoint, request).await.1.unwrap();

        assert_eq!(
            sent_body(&endpoint).await["messages"],
            json!([{ "role": "user", "content": [
                { "type": "text", "text": "hi" },
                { "type": "text", "text": r#"<agent-notice from="peers">src/lib.rs changed</agent-notice>"# },
            ]}])
        );
    }

    async fn an_empty_answer_left_by_a_failed_request_is_not_replayed(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;
        let failed = assistant("anthropic", "claude-sonnet-4-6", Vec::new());
        let request = Request {
            messages: vec![Message::user("hi"), failed, Message::user("again")],
            ..request()
        };

        stream_request(&endpoint, request).await.1.unwrap();

        let body = sent_body(&endpoint).await;
        assert_eq!(
            body["messages"],
            json!([{ "role": "user", "content": [
                { "type": "text", "text": "hi" },
                { "type": "text", "text": "again" },
            ]}])
        );
    }

    async fn adaptive_models_get_an_effort_and_budgeted_models_a_budget(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;
        let adaptive = Request { thinking: ThinkingLevel::Xhigh, ..request() };
        let budgeted = Request {
            model: "claude-opus-4-5-20251101".to_owned(),
            thinking: ThinkingLevel::Medium,
            max_output: Some(4096),
            ..request()
        };
        let off = Request { thinking: ThinkingLevel::Off, ..request() };
        let unlisted = Request { model: "claude-future-1".to_owned(), thinking: ThinkingLevel::High, ..request() };
        let mut bodies = Vec::new();

        for request in [adaptive, budgeted, off, unlisted] {
            stream_request(&endpoint, request).await.1.unwrap();
        }
        let received = endpoint.server.received_requests().await.unwrap();
        for post in received.iter().filter(|r| r.method.as_str() == "POST") {
            let body: Value = serde_json::from_slice(&post.body).unwrap();
            bodies.push((body["max_tokens"].clone(), body["thinking"].clone(), body["output_config"].clone()));
        }

        assert_eq!(bodies, [
            // Sonnet 4.6 has no `xhigh`, so the top level is `max`; no limit asked for means the
            // model's 64000 cut to 32000.
            (json!(32000), json!({"type": "adaptive"}), json!({"effort": "max"})),
            // Medium is 8192 tokens, cut to leave 1024 of the 4096 for the answer.
            (json!(4096), json!({"type": "enabled", "budget_tokens": 3072}), Value::Null),
            (json!(32000), json!({"type": "disabled"}), Value::Null),
            // The API does not list this model, so nothing is known about its thinking.
            (json!(8192), Value::Null, Value::Null),
        ]);
    }

    async fn cache_retention_decides_the_cache_control_field(transport) {
        for (retention, expected) in [
            ("short", json!({"type": "ephemeral"})),
            ("long", json!({"type": "ephemeral", "ttl": "1h"})),
            ("none", Value::Null),
        ] {
            let endpoint = endpoint_with(
                transport,
                sse(include_str!("fixtures/text.sse")),
                json!({"cache_retention": retention}),
            ).await;

            stream(&endpoint).await.1.unwrap();

            assert_eq!(sent_body(&endpoint).await["cache_control"], expected, "{retention}");
        }
    }

    async fn the_models_come_from_the_api_with_what_it_says_they_can_do(transport) {
        let endpoint = endpoint(transport, sse("")).await;

        let models = endpoint.plugin.models("anthropic", &cx()).await.unwrap();

        // The retired model is left out.
        let summary: Vec<_> = models.iter().map(|m| (m.id.as_str(), m.name.as_str(), m.context_window, m.max_output)).collect();
        assert_eq!(summary, [
            ("claude-opus-5-5", "Claude Opus 5.5", 1_000_000, 128_000),
            ("claude-sonnet-4-6", "Claude Sonnet 4.6", 200_000, 64_000),
            ("claude-opus-4-5-20251101", "Claude Opus 4.5", 200_000, 64_000),
            ("claude-text-only-1", "Claude Text Only", 200_000, 8192),
        ]);
        let levels: Vec<_> = models.iter().map(|m| m.thinking_levels.clone()).collect();
        assert_eq!(levels, [
            // Always on, and the top level is `xhigh`.
            vec![Low, Medium, High, Xhigh],
            vec![Off, Low, Medium, High, Xhigh],
            vec![Off, Minimal, Low, Medium, High, Xhigh],
            vec![],
        ]);
        let images: Vec<_> = models.iter().map(|m| m.input.contains(&Modality::Image)).collect();
        assert_eq!(images, [true, true, true, false]);
        let priced: Vec<_> = models.iter().map(|m| m.cost.as_ref().map(|c| c.rates.input)).collect();
        assert_eq!(priced, [Some(4.0), Some(3.0), Some(5.0), None]);
    }

    async fn the_models_list_is_read_page_by_page(transport) {
        let server = MockServer::start().await;
        let page = |ids: &[&str], has_more: bool| {
            let data: Vec<_> = ids.iter().map(|id| json!({"id": id, "display_name": id, "capabilities": null})).collect();
            ResponseTemplate::new(200).set_body_json(json!({
                "data": data, "has_more": has_more, "last_id": ids.last(),
            }))
        };
        Mock::given(method("GET")).and(path("/v1/models")).and(query_param("after_id", "b"))
            .respond_with(page(&["c"], false)).mount(&server).await;
        Mock::given(method("GET")).and(path("/v1/models"))
            .respond_with(page(&["a", "b"], true)).mount(&server).await;
        let plugin = initialize(transport, json!({"base_url": server.uri()})).await.unwrap();

        let models = plugin.models("anthropic", &cx()).await.unwrap();

        let ids: Vec<_> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c"]);
    }

    async fn a_length_stop_is_reported(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/length.sse"))).await;

        let (events, result) = stream(&endpoint).await;

        result.unwrap();
        assert_eq!(without_cost(events).last(), Some(&done(StopReason::Length)));
    }

    async fn a_refusal_fails_the_call_visibly(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/refusal.sse"))).await;

        let error = stream(&endpoint).await.1.unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::Other);
        assert!(error.message.contains("refusal"), "{}", error.message);
    }

    async fn a_stream_cut_short_is_a_retryable_network_error(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/truncated.sse"))).await;

        let (events, result) = stream(&endpoint).await;

        let error = result.unwrap_err();
        assert_eq!(error.kind, ProviderErrorKind::Network);
        assert!(error.retryable);
        assert!(events.contains(&text("half an ans")));
    }

    async fn an_error_event_mid_stream_fails_the_call(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/mid_stream_error.sse"))).await;

        let (events, result) = stream(&endpoint).await;

        let error = result.unwrap_err();
        assert_eq!(error.kind, ProviderErrorKind::Overloaded);
        assert_eq!(error.message, "Overloaded");
        assert!(events.contains(&text("start")));
    }

    async fn http_failures_are_classified_with_the_message_and_retry_after(transport) {
        let body = json!({"type": "error", "error": {"type": "rate_limit_error", "message": "slow down"}});
        let response = ResponseTemplate::new(429).set_body_json(body).insert_header("retry-after", "7");
        let endpoint = endpoint(transport, response).await;

        let error = stream(&endpoint).await.1.unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::RateLimit);
        assert!(error.retryable);
        assert_eq!(error.retry_after, Some(Duration::from_secs(7)));
        assert_eq!(error.message, "HTTP 429: slow down");
    }

    async fn a_request_without_an_api_key_is_an_auth_error(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;
        let (sink, _events) = EventSink::channel();

        let error = endpoint.plugin.stream("anthropic", request(), &ProviderCx::default(), sink).await.unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::Auth);
    }

    async fn an_unreachable_api_is_a_retryable_network_error(transport) {
        // Bind and drop a listener to get a local port nothing listens on.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let plugin = initialize(transport, json!({"base_url": format!("http://127.0.0.1:{port}")})).await.unwrap();
        let (sink, _events) = EventSink::channel();

        let error = plugin.stream("anthropic", request(), &cx(), sink).await.unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::Network);
        assert!(error.retryable);
    }

    async fn a_stream_that_sends_nothing_fails_once_the_stall_timeout_passes(transport) {
        let silent = sse(include_str!("fixtures/text.sse")).set_delay(Duration::from_secs(60));
        let endpoint = endpoint_with(transport, silent, json!({ "stall_timeout_secs": 1 })).await;

        let (_, result) = tokio::time::timeout(Duration::from_secs(10), stream(&endpoint))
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
        let cx = ProviderCx::new(cancel.clone()).with_credential(Some(Credential::api_key("k")));
        let (sink, _events) = EventSink::channel();

        let call = endpoint.plugin.stream("anthropic", request(), &cx, sink);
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

    async fn the_handshake_declares_one_api_key_provider(transport) {
        let plugin = load(transport);

        let manifest = plugin
            .initialize(InitializeParams { protocol: PROTOCOL_VERSION.to_owned(), config: json!({}) })
            .await
            .unwrap();

        assert_eq!(manifest.id, "anthropic");
        let schema = manifest.config_schema.unwrap();
        assert!(schema["properties"]["cache_retention"].is_object(), "{schema}");
        let providers: Vec<_> = manifest.providers.iter().map(|p| (p.id.as_str(), p.auth.clone())).collect();
        let api_key = AuthMethod::ApiKey { env_vars: vec!["ANTHROPIC_API_KEY".to_owned()] };
        assert_eq!(providers, [("anthropic", vec![api_key])]);
    }

    async fn invalid_config_fails_the_handshake(transport) {
        let cases = [
            (json!({"typo": 1}), "unknown field `typo`"),
            (json!({"base_url": "not a url"}), "invalid base_url `not a url`"),
            (json!({"cache_retention": "forever"}), "unknown variant `forever`"),
            (json!({"prices": {"claude-x": {}}}), "missing field `rates`"),
            (json!({"stall_timeout_secs": 0}), "nonzero"),
        ];
        for (config, expected) in cases {
            let error = initialize(transport, config.clone()).await.err().unwrap();
            assert!(error.contains(expected), "{config}: {error}");
        }
    }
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

fn tool_call(id: &str, name: &str, args: Value) -> ProviderEvent {
    ProviderEvent::ToolCall(ToolCall {
        id: id.to_owned(),
        name: name.to_owned(),
        args,
    })
}
