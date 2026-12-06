//! The plugin through the wire `Plugin` trait, against a local mock of the endpoint, in-process
//! and as a subprocess.

#![cfg(test)]

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use velox_plugin_openai_compat::plugin;
use velox_sdk::{
    AssistantBlock, AssistantMessage, AuthMethod, Cancel, Credential, EventSink, ExecutionMode,
    Image, InitializeParams, Message, Origin, PROTOCOL_VERSION, Plugin, ProviderCx, ProviderError,
    ProviderErrorKind, ProviderEvent, Request, StopReason, TextWithImages, ThinkingLevel, ToolCall,
    ToolDeclaration, ToolOutput, ToolResult, Usage,
};
use velox_test_fakes::Transport;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Endpoint {
    server: MockServer,
    plugin: Arc<dyn Plugin>,
}

fn load(transport: Transport) -> Arc<dyn Plugin> {
    transport.load(plugin(), env!("CARGO_BIN_EXE_velox-plugin-openai-compat"))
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

async fn endpoint(transport: Transport, response: ResponseTemplate) -> Endpoint {
    endpoint_with(transport, response, json!({})).await
}

/// An endpoint whose provider config also holds the keys of `extra`.
async fn endpoint_with(transport: Transport, response: ResponseTemplate, extra: Value) -> Endpoint {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(response)
        .mount(&server)
        .await;
    let mut provider = json!({
        "id": "local",
        "base_url": format!("{}/v1", server.uri()),
        "models": ["llama3.2"],
    });
    provider
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let plugin = initialize(transport, json!({ "providers": [provider] }))
        .await
        .unwrap();
    Endpoint { server, plugin }
}

fn sse(body: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body.as_bytes().to_vec(), "text/event-stream")
}

fn request() -> Request {
    Request {
        model: "llama3.2".to_owned(),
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
        .stream("local", request, &ProviderCx::default(), sink)
        .await;
    let mut collected = Vec::new();
    while let Some(event) = events.try_recv() {
        collected.push(event);
    }
    (collected, result)
}

fn text(text: &str) -> ProviderEvent {
    ProviderEvent::TextDelta {
        text: text.to_owned(),
    }
}

fn done(stop_reason: StopReason) -> ProviderEvent {
    ProviderEvent::Done { stop_reason }
}

velox_test_fakes::over_both_transports! {
    async fn streams_text_usage_and_done(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;

        let (events, result) = stream(&endpoint).await;

        result.unwrap();
        assert_eq!(
            events,
            [
                text("Hel"),
                text("lo"),
                ProviderEvent::Usage(Usage {
                    input: 9,
                    output: 2,
                    ..Usage::default()
                }),
                done(StopReason::Stop),
            ]
        );
    }

    async fn the_request_body_is_stable(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;
        let assistant = AssistantMessage {
            content: vec![
                AssistantBlock::Thinking {
                    text: "pondering".to_owned(),
                    provider_data: None,
                },
                AssistantBlock::Text {
                    text: "Hello!".to_owned(),
                },
            ],
            origin: Origin {
                provider: "local".to_owned(),
                model: "llama3.2".to_owned(),
            },
            usage: None,
            stop_reason: StopReason::Stop,
        };

        let request = Request {
            system: "You are terse.".to_owned(),
            messages: vec![
                Message::user("hi"),
                Message::Assistant(assistant),
                Message::user(
                    TextWithImages::new("again with [image 1] and [image 2] in order")
                        .with_image(1, Image { data: b"one".to_vec() })
                        .with_image(2, Image { data: b"two".to_vec() }),
                ),
            ],
            thinking: ThinkingLevel::High,
            max_output: Some(256),
            ..request()
        };
        stream_request(&endpoint, request).await.1.unwrap();

        let received = endpoint.server.received_requests().await.unwrap();
        let [received] = received.as_slice() else {
            panic!("expected one request, got {}", received.len());
        };
        let body: Value = serde_json::from_slice(&received.body).unwrap();
        insta::assert_json_snapshot!("the_request_body_is_stable", body);
    }

    async fn an_empty_answer_left_by_a_failed_request_is_not_replayed(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;
        let failed = AssistantMessage {
            content: Vec::new(),
            origin: Origin {
                provider: "local".to_owned(),
                model: "llama3.2".to_owned(),
            },
            usage: None,
            stop_reason: StopReason::Error,
        };
        let request = Request {
            messages: vec![
                Message::user("hi"),
                Message::Assistant(failed),
                Message::user("again"),
            ],
            ..request()
        };

        stream_request(&endpoint, request).await.1.unwrap();

        let received = endpoint.server.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&received[0].body).unwrap();
        let roles: Vec<_> = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|message| message["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["user", "user"]);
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

        stream_request(&endpoint, request).await.1.unwrap();

        let received = endpoint.server.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&received[0].body).unwrap();
        assert_eq!(
            body["messages"][1],
            json!({
                "role": "user",
                "content": r#"<agent-notice from="peers">src/lib.rs changed</agent-notice>"#,
            })
        );
    }

    async fn requests_are_keyless(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;

        stream(&endpoint).await.1.unwrap();

        let received = endpoint.server.received_requests().await.unwrap();
        assert!(
            received
                .iter()
                .all(|r| !r.headers.contains_key("authorization"))
        );
    }

    async fn reasoning_text_becomes_thinking_deltas(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/reasoning.sse"))).await;

        let (events, result) = stream(&endpoint).await;

        result.unwrap();
        let thinking = |text: &str| ProviderEvent::ThinkingDelta {
            text: text.to_owned(),
        };
        assert_eq!(
            events,
            [
                thinking("Let me "),
                thinking("think."),
                text("42"),
                done(StopReason::Stop)
            ]
        );
    }

    async fn a_length_finish_is_reported(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/length.sse"))).await;

        let (events, result) = stream(&endpoint).await;

        result.unwrap();
        assert_eq!(events, [text("cut"), done(StopReason::Length)]);
    }

    async fn a_stream_closed_after_the_finish_reason_still_completes(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/no_done.sse"))).await;

        let (events, result) = stream(&endpoint).await;

        result.unwrap();
        assert_eq!(events, [text("ok"), done(StopReason::Stop)]);
    }

    async fn a_stream_cut_short_is_a_retryable_network_error(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/truncated.sse"))).await;

        let (events, result) = stream(&endpoint).await;

        let error = result.unwrap_err();
        assert_eq!(error.kind, ProviderErrorKind::Network);
        assert!(error.retryable);
        assert_eq!(events, [text("half an ans")]);
    }

    async fn an_error_object_mid_stream_fails_the_call(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/mid_stream_error.sse"))).await;

        let (events, result) = stream(&endpoint).await;

        let error = result.unwrap_err();
        assert_eq!(error.kind, ProviderErrorKind::Other);
        assert_eq!(error.message, "upstream exploded");
        assert_eq!(events, [text("start")]);
    }

    async fn http_failures_are_classified(transport) {
        let overflow =
            json!({"error": {"message": "This model's maximum context length is 8192 tokens"}});
        let cases = [
            (401, ProviderErrorKind::Auth, false),
            (429, ProviderErrorKind::RateLimit, true),
            (503, ProviderErrorKind::Overloaded, true),
            (500, ProviderErrorKind::Other, true),
            (404, ProviderErrorKind::InvalidRequest, false),
        ];
        for (status, kind, retryable) in cases {
            let endpoint = endpoint(transport, ResponseTemplate::new(status).set_body_string("nope")).await;
            let error = stream(&endpoint).await.1.unwrap_err();
            assert_eq!(
                (error.kind, error.retryable),
                (kind, retryable),
                "HTTP {status}"
            );
            assert_eq!(error.message, format!("HTTP {status}: nope"));
        }

        let endpoint = endpoint(transport, ResponseTemplate::new(400).set_body_json(overflow)).await;
        let error = stream(&endpoint).await.1.unwrap_err();
        assert_eq!(error.kind, ProviderErrorKind::ContextOverflow);
        assert!(!error.retryable);
    }

    async fn retry_after_is_passed_on(transport) {
        let response = ResponseTemplate::new(429).insert_header("retry-after", "7");
        let endpoint = endpoint(transport, response).await;

        let error = stream(&endpoint).await.1.unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::RateLimit);
        assert_eq!(error.retry_after, Some(Duration::from_secs(7)));
    }

    async fn an_unreachable_endpoint_is_a_retryable_network_error(transport) {
        // Bind and drop a listener to get a local port nothing listens on.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let plugin = initialize(transport, json!({
            "providers": [{
                "id": "local",
                "base_url": format!("http://127.0.0.1:{port}/v1"),
                "models": ["llama3.2"],
            }]
        }))
        .await
        .unwrap();
        let (sink, _events) = EventSink::channel();

        let error = plugin
            .stream("local", request(), &ProviderCx::default(), sink)
            .await
            .unwrap_err();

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
        let cx = ProviderCx::new(cancel.clone());
        let (sink, _events) = EventSink::channel();

        let call = endpoint.plugin.stream("local", request(), &cx, sink);
        let canceller = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            cancel.cancel();
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(call, canceller)
        })
        .await
        .unwrap();

        assert_eq!(result.unwrap_err().kind, ProviderErrorKind::Cancelled);
    }

    async fn the_api_key_is_sent_as_a_bearer_token(transport) {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(header("authorization", "Bearer sk-1"))
            .respond_with(sse(include_str!("fixtures/text.sse")))
            .mount(&server)
            .await;
        let plugin = initialize(transport, json!({
            "providers": [{
                "id": "local",
                "base_url": format!("{}/v1", server.uri()),
                "requires_api_key": true,
                "models": ["llama3.2"],
            }]
        }))
        .await
        .unwrap();
        let cx = ProviderCx::default().with_credential(Some(Credential::api_key("sk-1")));
        let (sink, _events) = EventSink::channel();

        plugin.stream("local", request(), &cx, sink).await.unwrap();
    }

    async fn the_handshake_lists_providers_and_their_models(transport) {
        let plugin = load(transport);
        let manifest = plugin
            .initialize(InitializeParams {
                protocol: PROTOCOL_VERSION.to_owned(),
                config: json!({
                    "providers": [
                        {"id": "a", "base_url": "http://localhost:1/v1", "models": ["m1"]},
                        {"id": "b", "base_url": "http://localhost:2/v1", "requires_api_key": true, "models": [
                            {"id": "big", "name": "Big", "context_window": 1_000_000, "max_output": 64_000}
                        ]},
                    ]
                }),
            })
            .await
            .unwrap();

        assert_eq!(manifest.id, "openai-compat");
        let schema = manifest.config_schema.unwrap();
        assert!(schema["properties"]["providers"].is_object(), "{schema}");
        let ids: Vec<_> = manifest.providers.iter().map(|provider| provider.id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
        let auth: Vec<_> = manifest.providers.iter().map(|provider| provider.auth.clone()).collect();
        let api_key = AuthMethod::ApiKey { env_vars: Vec::new() };
        assert_eq!(auth, [vec![], vec![api_key]]);
        let cx = ProviderCx::default();
        let m1 = plugin.models("a", &cx).await.unwrap();
        assert_eq!((m1[0].id.as_str(), m1[0].name.as_str()), ("m1", "m1"));
        let big = plugin.models("b", &cx).await.unwrap();
        assert_eq!(
            (
                big[0].name.as_str(),
                big[0].context_window,
                big[0].max_output
            ),
            ("Big", 1_000_000, 64_000)
        );
    }

    async fn the_endpoint_is_asked_for_its_models_when_the_config_names_none(transport) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header("authorization", "Bearer sk-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {"id": "plain"},
                    {
                        "id": "vendor/seer",
                        "name": "Vendor: Seer",
                        "context_length": 200_000,
                        "architecture": {"input_modalities": ["text", "image"]},
                        "top_provider": {"max_completion_tokens": 8_192}
                    },
                    {"id": "vendor/tiny", "context_length": 4_096, "top_provider": {"max_completion_tokens": null}}
                ]
            })))
            .mount(&server)
            .await;
        let plugin = initialize(transport, json!({
            "providers": [{
                "id": "router",
                "base_url": format!("{}/v1/", server.uri()),
                "requires_api_key": true,
            }]
        }))
        .await
        .unwrap();
        let cx = ProviderCx::default().with_credential(Some(Credential::api_key("sk-1")));

        let models = plugin.models("router", &cx).await.unwrap();

        let summary: Vec<_> = models
            .iter()
            .map(|model| {
                (
                    model.id.as_str(),
                    model.name.as_str(),
                    model.context_window,
                    model.max_output,
                    model.input.len(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("plain", "plain", 128_000, 16_384, 1),
                ("vendor/seer", "Vendor: Seer", 200_000, 8_192, 2),
                ("vendor/tiny", "vendor/tiny", 4_096, 4_096, 1),
            ]
        );
    }

    async fn one_odd_model_does_not_fail_the_listing(transport) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {"id": "numbers", "pricing": {"prompt": 0.000_002_5, "completion": 0.000_01}},
                    {"id": "half-priced", "pricing": {"prompt": "0.000001"}},
                    {"id": "fractional", "context_length": 8192.5, "pricing": {"prompt": "x", "completion": "y"}},
                    {"name": "no id"},
                    {"id": "last"}
                ]
            })))
            .mount(&server)
            .await;
        let plugin = initialize(transport, json!({
            "providers": [{"id": "odd", "base_url": format!("{}/v1", server.uri())}]
        }))
        .await
        .unwrap();

        let models = plugin.models("odd", &ProviderCx::default()).await.unwrap();

        let summary: Vec<_> = models
            .iter()
            .map(|model| {
                let rates = model.cost.as_ref().map(|cost| (cost.rates.input, cost.rates.output));
                (model.id.as_str(), model.context_window, rates)
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("numbers", 128_000, Some((2.5, 10.0))),
                ("half-priced", 128_000, None),
                ("fractional", 128_000, None),
                ("last", 128_000, None),
            ]
        );
    }

    async fn discovered_openrouter_prices_list_and_price_streamed_usage(transport) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {
                        "id": "openai/gpt-4o",
                        "pricing": {
                            "prompt": "0.0000025",
                            "completion": "0.00001",
                            "input_cache_read": "0.00000125"
                        }
                    },
                    {
                        "id": "openrouter/auto",
                        "pricing": {"prompt": "-1", "completion": "-1"}
                    }
                ]
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(sse(concat!(
                "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":20,",
                "\"prompt_tokens_details\":{\"cached_tokens\":4}}}\n\n",
                "data: [DONE]\n\n"
            )))
            .mount(&server)
            .await;
        let plugin = initialize(transport, json!({
            "providers": [{"id": "router", "base_url": format!("{}/v1", server.uri())}]
        }))
        .await
        .unwrap();

        let models = plugin.models("router", &ProviderCx::default()).await.unwrap();
        let gpt4o = models.iter().find(|model| model.id == "openai/gpt-4o").unwrap();
        let rates = &gpt4o.cost.as_ref().unwrap().rates;
        assert_eq!((rates.input, rates.output, rates.cache_read), (2.5, 10.0, 1.25));
        assert_eq!(
            models.iter().find(|model| model.id == "openrouter/auto").unwrap().cost,
            None
        );

        let (sink, mut events) = EventSink::channel();
        plugin
            .stream(
                "router",
                Request { model: "openai/gpt-4o".to_owned(), ..request() },
                &ProviderCx::default(),
                sink,
            )
            .await
            .unwrap();
        let events: Vec<_> = std::iter::from_fn(|| events.try_recv()).collect();
        let usage = events.into_iter().find_map(|event| {
            if let ProviderEvent::Usage(usage) = event {
                Some(usage)
            } else {
                None
            }
        });
        let usage = usage.expect("stream must report usage");
        assert_eq!((usage.input, usage.output, usage.cache_read), (6, 20, 4));
        let cost = usage.cost.expect("discovered rates must price usage");
        assert!((cost.input - 15e-6).abs() < 1e-12, "{}", cost.input);
        assert!((cost.output - 0.0002).abs() < 1e-12, "{}", cost.output);
        assert!((cost.cache_read - 5e-6).abs() < 1e-12, "{}", cost.cache_read);
    }

    async fn models_the_config_names_are_not_replaced_by_the_endpoints(transport) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;
        let plugin = initialize(transport, json!({
            "providers": [{
                "id": "local",
                "base_url": format!("{}/v1", server.uri()),
                "models": ["mine"],
            }]
        }))
        .await
        .unwrap();

        let models = plugin.models("local", &ProviderCx::default()).await.unwrap();

        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "mine");
    }

    async fn an_endpoint_that_cannot_list_its_models_says_why(transport) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(401).set_body_json(json!({
                "error": {"message": "no key"}
            })))
            .mount(&server)
            .await;
        let plugin = initialize(transport, json!({
            "providers": [{"id": "router", "base_url": format!("{}/v1", server.uri())}]
        }))
        .await
        .unwrap();

        let error = plugin.models("router", &ProviderCx::default()).await.unwrap_err();

        assert_eq!(error.kind, ProviderErrorKind::Auth);
        assert!(error.message.contains("no key"), "{}", error.message);
    }

    async fn invalid_config_fails_the_handshake(transport) {
        let provider = |extra: Value| {
            let mut provider = json!({"id": "a", "base_url": "http://localhost:1/v1", "models": ["m"]});
            provider
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            json!({"providers": [provider]})
        };
        let cases = [
            (json!({}), "missing field `providers`"),
            (
                json!({"providers": [], "extra": 1}),
                "unknown field `extra`",
            ),
            (provider(json!({"typo": 1})), "unknown field `typo`"),
            (
                provider(json!({"base_url": "not a url"})),
                "invalid base_url `not a url`",
            ),
            (provider(json!({"id": "a/b"})), "no `/`"),
            (provider(json!({"stall_timeout_secs": 0})), "nonzero"),
        ];
        for (config, expected) in cases {
            let error = initialize(transport, config.clone()).await.err().unwrap();
            assert!(error.contains(expected), "{config}: {error}");
        }
    }

    async fn tool_call_fragments_are_assembled_into_whole_calls_in_index_order(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/tool_calls.sse"))).await;

        let (events, result) = stream(&endpoint).await;

        result.unwrap();
        assert_eq!(
            events,
            [
                tool_call("call_a", "read", json!({ "path": "a.txt" })),
                tool_call("call_b", "write", json!({ "path": "b", "content": "x" })),
                done(StopReason::ToolUse),
            ]
        );
    }

    async fn a_tool_call_finished_with_stop_is_still_tool_use_and_gets_an_id(transport) {
        let endpoint = endpoint(transport, sse(include_str!(
            "fixtures/tool_call_finished_with_stop.sse"
        )))
        .await;

        let (events, result) = stream(&endpoint).await;

        result.unwrap();
        assert_eq!(
            events,
            [
                tool_call("call_0", "read", json!({ "path": "a.txt" })),
                done(StopReason::ToolUse),
            ]
        );
    }

    async fn arguments_that_are_not_json_are_passed_on_as_a_string(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/tool_call_bad_arguments.sse"))).await;

        let (events, result) = stream(&endpoint).await;

        result.unwrap();
        assert_eq!(
            events,
            [
                tool_call("call_x", "read", json!("{\"path\": \"a.tx")),
                done(StopReason::Length),
            ]
        );
    }

    async fn the_request_body_carries_tools_calls_and_results(transport) {
        let endpoint = endpoint(transport, sse(include_str!("fixtures/text.sse"))).await;
        let call = ToolCall {
            id: "call_a".to_owned(),
            name: "read".to_owned(),
            args: json!({ "path": "a.txt" }),
        };
        let assistant = AssistantMessage {
            content: vec![AssistantBlock::ToolCall(call)],
            origin: Origin {
                provider: "local".to_owned(),
                model: "llama3.2".to_owned(),
            },
            usage: None,
            stop_reason: StopReason::ToolUse,
        };
        let request = Request {
            messages: vec![
                Message::user("read a.txt"),
                Message::Assistant(assistant),
                Message::ToolResult {
                    call_id: "call_a".to_owned(),
                    result: ToolResult::success(ToolOutput::text("contents")),
                },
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
            ..request()
        };
        stream_request(&endpoint, request).await.1.unwrap();

        let received = endpoint.server.received_requests().await.unwrap();
        let [received] = received.as_slice() else {
            panic!("expected one request, got {}", received.len());
        };
        let body: Value = serde_json::from_slice(&received.body).unwrap();
        insta::assert_json_snapshot!("the_request_body_carries_tools_calls_and_results", body);
    }
}

fn tool_call(id: &str, name: &str, args: Value) -> ProviderEvent {
    ProviderEvent::ToolCall(ToolCall {
        id: id.to_owned(),
        name: name.to_owned(),
        args,
    })
}
