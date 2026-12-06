//! Stateless MCP: one JSON-RPC `tools/call` per request, no session kept, the reply read from
//! the `data:` line of the event stream or from plain JSON.

use reqwest::Url;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use velox_sdk::SseParser;

use crate::service::{Answer, Caller, Failure};

/// Calls the tool `name` of the MCP server at `endpoint`, and answers whatever came back.
pub(crate) async fn call(
    caller: &Caller,
    endpoint: &Url,
    name: &str,
    arguments: Value,
) -> Result<Answer, Failure> {
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments },
    });
    caller
        .post(
            endpoint,
            &[("accept", "application/json, text/event-stream")],
            &request,
        )
        .await
}

/// The result of a tool call, as the MCP server sent it.
pub(crate) struct ToolReply(Value);

impl ToolReply {
    /// Finds the JSON-RPC reply in a successful `answer`. A JSON-RPC error is a refusal.
    pub(crate) fn of(answer: &Answer) -> Result<Self, Failure> {
        let mut reply = rpc_reply(&answer.body).ok_or_else(Failure::unreadable)?;
        if reply.get("error").is_some() {
            return Err(Failure::refused());
        }
        match reply.get_mut("result").map(Value::take) {
            Some(result @ Value::Object(_)) => Ok(Self(result)),
            Some(_) | None => Err(Failure::unreadable()),
        }
    }

    /// Whether the tool said its call failed.
    pub(crate) fn is_error(&self) -> bool {
        self.0.get("isError") == Some(&Value::Bool(true))
    }

    /// Whether `_meta` sets the flag `key`.
    pub(crate) fn flags(&self, key: &str) -> bool {
        self.0.get("_meta").and_then(|meta| meta.get(key)) == Some(&Value::Bool(true))
    }

    /// The first non-empty text the tool gave.
    pub(crate) fn text(&self) -> Option<&str> {
        self.0
            .get("content")?
            .as_array()?
            .iter()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|item| item.get("text")?.as_str())
            .find(|text| !text.trim().is_empty())
    }

    /// The structured result as a `T`, or else the text read as one.
    pub(crate) fn structured<T: DeserializeOwned>(&self) -> Option<T> {
        match self
            .0
            .get("structuredContent")
            .filter(|value| !value.is_null())
        {
            Some(structured) => T::deserialize(structured).ok(),
            None => serde_json::from_str(self.text()?).ok(),
        }
    }
}

/// The first JSON-RPC reply in `body`: an event of the stream, or the body itself.
fn rpc_reply(body: &[u8]) -> Option<Value> {
    let mut parser = SseParser::default();
    let events = parser
        .push(body)
        .and_then(|mut events| {
            events.extend(parser.finish()?);
            Ok(events)
        })
        .unwrap_or_default();
    events
        .iter()
        .filter_map(|event| serde_json::from_str::<Value>(event).ok())
        .chain(serde_json::from_slice::<Value>(body).ok())
        .find(|message| message.get("result").is_some() || message.get("error").is_some())
}
