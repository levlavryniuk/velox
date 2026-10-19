//! Against the real API. Run by hand with `ANTHROPIC_API_KEY` set:
//! `cargo test -p velox-plugin-anthropic --test live -- --ignored`.

#![cfg(test)]

use serde_json::json;
use velox_plugin_anthropic::plugin;
use velox_sdk::{
    Credential, EventSink, InitializeParams, Message, PROTOCOL_VERSION, ProviderCx, ProviderEvent,
    Request, StopReason, ThinkingLevel,
};

fn credential() -> Credential {
    let key = std::env::var("ANTHROPIC_API_KEY").expect("set ANTHROPIC_API_KEY to run this test");
    Credential::api_key(key)
}

#[tokio::test]
#[ignore = "calls the real API and needs ANTHROPIC_API_KEY"]
async fn a_listed_model_answers() {
    let plugin = plugin();
    plugin
        .initialize(InitializeParams {
            protocol: PROTOCOL_VERSION.to_owned(),
            config: json!({}),
        })
        .await
        .unwrap();
    let cx = ProviderCx::default().with_credential(Some(credential()));

    let models = plugin.models("anthropic", &cx).await.unwrap();
    let model = models
        .iter()
        .find(|model| model.id.contains("haiku"))
        .or(models.first())
        .expect("the API lists no models");
    let (sink, mut events) = EventSink::channel();
    let request = Request {
        model: model.id.clone(),
        system: "Answer in one short sentence.".to_owned(),
        messages: vec![Message::user("Say hello.")],
        tools: Vec::new(),
        thinking: ThinkingLevel::Off,
        max_output: Some(256),
    };
    plugin
        .stream("anthropic", request, &cx, sink)
        .await
        .unwrap();

    let mut collected = Vec::new();
    while let Some(event) = events.try_recv() {
        collected.push(event);
    }
    assert!(
        collected
            .iter()
            .any(|event| matches!(event, ProviderEvent::TextDelta { .. })),
        "{collected:?}"
    );
    assert_eq!(
        collected.last(),
        Some(&ProviderEvent::Done {
            stop_reason: StopReason::Stop
        })
    );
}
