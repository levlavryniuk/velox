//! Against the real services. Run by hand, never in CI:
//!
//! - API key: set `OPENAI_API_KEY`.
//! - Subscription: set `OPENAI_CHATGPT_CREDENTIAL` to the JSON of a stored ChatGPT login, e.g. the
//!   `openai` entry of velox's `credentials.json`.
//!
//! `cargo test -p velox-plugin-openai --test live -- --ignored`

#![cfg(test)]

use serde_json::json;
use velox_plugin_openai::plugin;
use velox_sdk::{
    Credential, EventSink, InitializeParams, Message, PROTOCOL_VERSION, ProviderCx, ProviderEvent,
    Request, StopReason, ThinkingLevel,
};

fn api_key() -> Credential {
    let key = std::env::var("OPENAI_API_KEY").expect("set OPENAI_API_KEY to run this test");
    Credential::api_key(key)
}

fn subscription() -> Credential {
    let json = std::env::var("OPENAI_CHATGPT_CREDENTIAL")
        .expect("set OPENAI_CHATGPT_CREDENTIAL to run this test");
    serde_json::from_str(&json).expect("OPENAI_CHATGPT_CREDENTIAL is not a credential")
}

/// Asks the cheapest model the credential offers to say hello, and checks that it answers.
async fn a_listed_model_answers(credential: Credential) {
    let plugin = plugin();
    plugin
        .initialize(InitializeParams {
            protocol: PROTOCOL_VERSION.to_owned(),
            config: json!({}),
        })
        .await
        .unwrap();
    let cx = ProviderCx::default().with_credential(Some(credential));

    let models = plugin.models("openai", &cx).await.unwrap();
    let model = models
        .iter()
        .find(|model| model.id.contains("mini"))
        .or(models.first())
        .expect("the plugin offers no models");
    let (sink, mut events) = EventSink::channel();
    let request = Request {
        model: model.id.clone(),
        system: "Answer in one short sentence.".to_owned(),
        messages: vec![Message::user("Say hello.")],
        tools: Vec::new(),
        thinking: model
            .thinking_levels
            .first()
            .copied()
            .unwrap_or(ThinkingLevel::Off),
        max_output: Some(512),
    };
    plugin.stream("openai", request, &cx, sink).await.unwrap();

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

#[tokio::test]
#[ignore = "calls the real API and needs OPENAI_API_KEY"]
async fn an_api_key_gets_an_answer_from_the_api() {
    a_listed_model_answers(api_key()).await;
}

#[tokio::test]
#[ignore = "calls the real Codex backend and needs OPENAI_CHATGPT_CREDENTIAL"]
async fn a_subscription_gets_an_answer_from_the_codex_backend() {
    a_listed_model_answers(subscription()).await;
}
