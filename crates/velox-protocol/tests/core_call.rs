//! The wire shape of the calls a plugin makes to the Core.

#![cfg(test)]

use serde_json::json;
use velox_protocol::{CoreRequest, Delivery, InputSource};

#[test]
fn a_call_is_tagged_by_name_with_its_arguments_beside_the_tag() {
    let request = CoreRequest::SendMessage {
        text: "go".to_owned(),
        delivery: Delivery::NextRun,
        source: InputSource::Command,
    };

    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        json!({ "call": "send_message", "text": "go", "delivery": "next_run", "source": "command" })
    );
    assert_eq!(
        serde_json::to_value(CoreRequest::Messages).unwrap(),
        json!({ "call": "messages" })
    );
}

#[test]
fn a_message_without_a_source_comes_from_a_plugin() {
    let request: CoreRequest = serde_json::from_value(
        json!({ "call": "send_message", "text": "go", "delivery": "steer" }),
    )
    .unwrap();

    assert_eq!(
        request,
        CoreRequest::SendMessage {
            text: "go".to_owned(),
            delivery: Delivery::Steer,
            source: InputSource::Plugin,
        }
    );
}

#[test]
fn a_model_without_a_level_keeps_the_level_in_use() {
    let request: CoreRequest =
        serde_json::from_value(json!({ "call": "set_model", "provider": "p", "model": "m" }))
            .unwrap();

    assert_eq!(
        request,
        CoreRequest::SetModel {
            provider: "p".to_owned(),
            model: "m".to_owned(),
            thinking: None,
        }
    );
}
