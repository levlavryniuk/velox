//! How a line of the stdio transport reads and writes, and how errors travel in it.

#![cfg(test)]

use std::time::Duration;

use serde_json::{Value, json};
use velox_protocol::{
    Frame, PROTOCOL_VERSION, PluginError, ProviderError, ProviderErrorKind, RpcError, is_compatible,
};

fn round_trip(frame: &Frame) -> Frame {
    Frame::parse(&frame.to_line()).unwrap()
}

#[test]
fn a_request_is_a_line_with_an_id_and_a_method() {
    let frame = Frame::Request {
        id: 7,
        method: "call_tool".to_owned(),
        params: json!({ "tool": "read" }),
    };

    let line = frame.to_line();

    assert!(!line.contains('\n'));
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap(),
        json!({ "jsonrpc": "2.0", "id": 7, "method": "call_tool", "params": { "tool": "read" } })
    );
    assert_eq!(round_trip(&frame), frame);
}

#[test]
fn a_notification_has_no_id() {
    let frame = Frame::Notification {
        method: "cancel".to_owned(),
        params: json!({ "id": 7 }),
    };

    assert!(
        !serde_json::from_str::<Value>(&frame.to_line())
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("id")
    );
    assert_eq!(round_trip(&frame), frame);
}

#[test]
fn a_null_result_is_a_success_not_a_missing_field() {
    let frame = Frame::parse(r#"{"jsonrpc":"2.0","id":1,"result":null}"#).unwrap();

    assert_eq!(
        frame,
        Frame::Response {
            id: 1,
            outcome: Ok(Value::Null)
        }
    );
    assert_eq!(round_trip(&frame), frame);
}

#[test]
fn an_error_response_carries_its_code_and_data() {
    let frame = Frame::Response {
        id: 2,
        outcome: Err(RpcError {
            code: -32000,
            message: "boom".to_owned(),
            data: Some(json!({ "why": "because" })),
        }),
    };

    assert_eq!(round_trip(&frame), frame);
}

#[test]
fn missing_params_read_as_null() {
    let frame = Frame::parse(r#"{"jsonrpc":"2.0","id":3,"method":"system_prompt"}"#).unwrap();

    assert_eq!(
        frame,
        Frame::Request {
            id: 3,
            method: "system_prompt".to_owned(),
            params: Value::Null
        }
    );
}

#[test]
fn lines_that_are_not_json_rpc_are_refused() {
    for line in [
        "not json",
        "[]",
        r#"{"jsonrpc":"1.0","id":1,"method":"x"}"#,
        r#"{"jsonrpc":"2.0","id":"a","method":"x"}"#,
        r#"{"jsonrpc":"2.0","id":1}"#,
        r#"{"jsonrpc":"2.0"}"#,
    ] {
        assert!(Frame::parse(line).is_err(), "{line}");
    }
}

#[test]
fn a_provider_error_survives_the_rpc_error() {
    let error = ProviderError::new(ProviderErrorKind::RateLimit, "slow down")
        .with_retry_after(Duration::from_secs(2));

    let back = RpcError::from_provider(&error).into_provider_error();

    assert_eq!(back, error);
}

#[test]
fn a_plugin_error_survives_the_rpc_error() {
    let error = PluginError::new("bad config");

    assert_eq!(RpcError::from_plugin(&error).into_plugin_error(), error);
}

#[test]
fn the_config_schema_of_a_refused_handshake_survives_the_rpc_error() {
    let error = PluginError::new("invalid config: missing field `providers`")
        .with_config_schema(serde_json::json!({"type": "object", "required": ["providers"]}));

    assert_eq!(RpcError::from_plugin(&error).into_plugin_error(), error);
}

#[test]
fn an_rpc_error_without_our_data_still_reads_as_an_error_with_its_message() {
    let foreign = RpcError::method_not_found("ui/select");

    assert_eq!(foreign.code, -32601);
    assert!(foreign.message.contains("ui/select"));
    let as_provider = foreign.clone().into_provider_error();
    assert_eq!(as_provider.kind, ProviderErrorKind::Other);
    assert_eq!(as_provider.message, foreign.message);
    assert_eq!(foreign.clone().into_plugin_error().message, foreign.message);
}

#[test]
fn only_the_major_version_has_to_match() {
    assert!(is_compatible(PROTOCOL_VERSION));
    assert!(is_compatible("7.9"));
    assert!(!is_compatible("6.3"));
    assert!(!is_compatible("1.9"));
    assert!(!is_compatible("8.0"));
    assert!(!is_compatible("0.1"));
    assert!(!is_compatible("one"));
    assert!(!is_compatible(""));
}
