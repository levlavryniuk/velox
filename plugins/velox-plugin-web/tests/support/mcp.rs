//! Replies of an MCP server, as Exa and Parallel send them.

use serde_json::{Value, json};
use wiremock::ResponseTemplate;

/// An MCP reply carrying `result`, as an event stream.
pub(crate) fn mcp(result: &Value) -> ResponseTemplate {
    let message = json!({ "jsonrpc": "2.0", "id": 1, "result": result });
    ResponseTemplate::new(200).set_body_raw(
        format!("event: message\ndata: {message}\n\n"),
        "text/event-stream",
    )
}

/// The result of an MCP tool call that gave `text`.
pub(crate) fn mcp_text(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }] })
}
