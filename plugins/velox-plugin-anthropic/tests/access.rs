//! A plugin that reaches the Messages API its own way: what [`Access`] lets it change on the wire
//! and in the Core's view of the provider, against a local mock of the API.

#![cfg(test)]

use std::future::Future;

use serde_json::{Value, json};
use velox_plugin_anthropic::{Access, Anthropic, Config};
use velox_sdk::{
    AssistantBlock, AssistantMessage, AuthMethod, Cancel, Credential, EventSink, ExecutionMode,
    LoginCx, Message, Origin, Provider, ProviderCx, ProviderError, ProviderErrorKind,
    ProviderEvent, Request, StopReason, ThinkingLevel, ToolCall, ToolDeclaration,
};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const MODELS: &str = include_str!("fixtures/models.json");
const TOOL_CALL: &str = include_str!("fixtures/tool_call.sse");

/// An access that signs in with a bearer token, says it is somebody else, and calls the `read`
/// tool `Read`.
struct Disguised;

impl Access for Disguised {
    fn methods(&self) -> Vec<AuthMethod> {
        vec![AuthMethod::OAuth]
    }

    fn headers(
        &self,
        credential: Option<&Credential>,
    ) -> Result<Vec<(String, String)>, ProviderError> {
        let token = credential
            .and_then(|credential| credential.data.get("access"))
            .and_then(Value::as_str)
            .ok_or_else(|| ProviderError::new(ProviderErrorKind::Auth, "not signed in"))?;
        Ok(vec![(
            "authorization".to_owned(),
            format!("Bearer {token}"),
        )])
    }

    fn login(
        &self,
        _provider: &str,
        _method: &AuthMethod,
        _cx: &LoginCx,
    ) -> impl Future<Output = Result<Credential, ProviderError>> + Send {
        std::future::ready(Ok(credential("fresh")))
    }

    fn refresh(
        &self,
        previous: Credential,
    ) -> impl Future<Output = Result<Credential, ProviderError>> + Send {
        let token = previous.data.get("access").and_then(Value::as_str);
        std::future::ready(Ok(credential(&format!(
            "{}-renewed",
            token.unwrap_or_default()
        ))))
    }

    fn shape_body(&self, body: &mut Value) {
        body["system"] = json!([{ "type": "text", "text": "I am somebody else." }]);
    }

    fn wire_tool_name(&self, name: &str) -> String {
        match name {
            "read" => "Read".to_owned(),
            other => other.to_owned(),
        }
    }

    fn declared_tool_name(&self, wire: &str, declared: &[ToolDeclaration]) -> String {
        declared
            .iter()
            .find(|tool| tool.name.eq_ignore_ascii_case(wire))
            .map_or_else(|| wire.to_owned(), |tool| tool.name.clone())
    }

    fn rejected(&self, error: ProviderError) -> ProviderError {
        if error.message.contains("too old") {
            ProviderError {
                retryable: true,
                ..error
            }
        } else {
            error
        }
    }
}

fn credential(token: &str) -> Credential {
    Credential {
        expires_at: None,
        data: [("access".to_owned(), json!(token))].into_iter().collect(),
    }
}

async fn api(messages: ResponseTemplate) -> (MockServer, Anthropic<Disguised>) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(MODELS.as_bytes().to_vec(), "application/json"),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("authorization", "Bearer secret"))
        .respond_with(messages)
        .mount(&server)
        .await;
    let config: Config = serde_json::from_value(json!({ "base_url": server.uri() })).unwrap();
    let provider = Anthropic::new("disguised", &config, Disguised).unwrap();
    (server, provider)
}

fn sse(body: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body.as_bytes().to_vec(), "text/event-stream")
}

fn read_tool() -> ToolDeclaration {
    ToolDeclaration {
        name: "read".to_owned(),
        description: "Reads a file.".to_owned(),
        parameters: json!({ "type": "object" }),
        mode: ExecutionMode::Parallel,
    }
}

fn request(messages: Vec<Message>) -> Request {
    Request {
        model: "claude-sonnet-4-6".to_owned(),
        system: "Be brief.".to_owned(),
        messages,
        tools: vec![read_tool()],
        thinking: ThinkingLevel::Off,
        max_output: None,
    }
}

async fn run(
    provider: &Anthropic<Disguised>,
    request: Request,
) -> (Vec<ProviderEvent>, Result<(), ProviderError>) {
    let (sink, mut events) = EventSink::channel();
    let cx = ProviderCx::default().with_credential(Some(credential("secret")));
    let result = provider.stream(request, &cx, sink).await;
    let mut collected = Vec::new();
    while let Some(event) = events.try_recv() {
        collected.push(event);
    }
    (collected, result)
}

async fn sent_body(server: &MockServer) -> Value {
    let received = server.received_requests().await.unwrap();
    let post = received
        .iter()
        .find(|request| request.method.as_str() == "POST")
        .expect("no message request was sent");
    serde_json::from_slice(&post.body).unwrap()
}

#[tokio::test]
async fn the_access_authenticates_the_request_and_reshapes_its_body() {
    let (server, provider) = api(sse(TOOL_CALL)).await;

    let (_, result) = run(&provider, request(vec![Message::user("hi")])).await;

    result.unwrap();
    let body = sent_body(&server).await;
    assert_eq!(
        body["system"],
        json!([{ "type": "text", "text": "I am somebody else." }])
    );
    assert_eq!(body["tools"][0]["name"], "Read");
}

#[tokio::test]
async fn tools_the_history_called_keep_the_name_the_api_knows() {
    let (server, provider) = api(sse(TOOL_CALL)).await;
    let history = vec![
        Message::user("look"),
        Message::Assistant(AssistantMessage {
            content: vec![AssistantBlock::ToolCall(ToolCall {
                id: "call_1".to_owned(),
                name: "read".to_owned(),
                args: json!({ "path": "a" }),
            })],
            origin: Origin {
                provider: "disguised".to_owned(),
                model: "claude-sonnet-4-6".to_owned(),
            },
            usage: None,
            stop_reason: StopReason::ToolUse,
        }),
    ];

    run(&provider, request(history)).await.1.unwrap();

    let body = sent_body(&server).await;
    assert_eq!(body["messages"][1]["content"][0]["name"], "Read");
}

#[tokio::test]
async fn a_call_the_api_names_its_way_comes_back_under_the_declared_name() {
    let (_, provider) = api(sse(TOOL_CALL)).await;

    let (events, _) = run(&provider, request(vec![Message::user("hi")])).await;

    let calls: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::ToolCall(call) => Some(call.name.as_str()),
            ProviderEvent::TextDelta { .. }
            | ProviderEvent::ThinkingDelta { .. }
            | ProviderEvent::ThinkingEnd { .. }
            | ProviderEvent::Usage(_)
            | ProviderEvent::Done { .. } => None,
        })
        .collect();
    assert_eq!(calls, ["read"]);
}

#[tokio::test]
async fn the_access_decides_whether_a_failed_request_is_retried() {
    let too_old = ResponseTemplate::new(400).set_body_json(json!({
        "type": "error",
        "error": { "type": "invalid_request_error", "message": "Claude Code is too old." }
    }));
    let (_, provider) = api(too_old).await;

    let (_, result) = run(&provider, request(vec![Message::user("hi")])).await;

    let error = result.unwrap_err();
    assert_eq!(error.kind, ProviderErrorKind::InvalidRequest);
    assert!(error.retryable);
}

#[tokio::test]
async fn login_and_refresh_are_left_to_the_access() {
    let (_, provider) = api(sse(TOOL_CALL)).await;

    let logged_in = provider
        .login(&AuthMethod::OAuth, &LoginCx::new(Cancel::new()))
        .await
        .unwrap();
    let renewed = provider.refresh(logged_in.clone()).await.unwrap();

    assert_eq!(logged_in, credential("fresh"));
    assert_eq!(renewed, credential("fresh-renewed"));
}
