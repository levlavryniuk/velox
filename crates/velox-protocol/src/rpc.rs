//! JSON-RPC 2.0 framing: what one line of the stdio transport holds.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::handshake::PluginError;
use crate::provider::{ProviderError, ProviderErrorKind};

/// One message on the transport: a line of JSON that is a request, a notification or a response.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// Asks the other side to do something and answer with a [`Frame::Response`] of the same id.
    Request {
        /// Correlates the response; unique among the sender's requests in flight.
        id: u64,
        /// What to do; see [`method`](crate::method).
        method: String,
        /// The arguments; `null` when the method takes none.
        params: Value,
    },
    /// Tells the other side something. Never answered.
    Notification {
        /// What happened; see [`method`](crate::method).
        method: String,
        /// The details; `null` when there are none.
        params: Value,
    },
    /// The answer to the request with the same id.
    Response {
        /// The id of the request being answered.
        id: u64,
        /// The result, or why the request failed.
        outcome: Result<Value, RpcError>,
    },
}

/// A line that is not a JSON-RPC 2.0 message as velox uses them.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not a JSON-RPC 2.0 message: {0}")]
pub struct FrameError(String);

impl Frame {
    /// A request carrying `params`.
    ///
    /// # Errors
    ///
    /// Returns the serializer's error when `params` cannot be represented as JSON.
    pub fn request(
        id: u64,
        method: &str,
        params: &impl Serialize,
    ) -> Result<Self, serde_json::Error> {
        Ok(Self::Request {
            id,
            method: method.to_owned(),
            params: serde_json::to_value(params)?,
        })
    }

    /// A notification carrying `params`.
    ///
    /// # Errors
    ///
    /// Returns the serializer's error when `params` cannot be represented as JSON.
    pub fn notification(method: &str, params: &impl Serialize) -> Result<Self, serde_json::Error> {
        Ok(Self::Notification {
            method: method.to_owned(),
            params: serde_json::to_value(params)?,
        })
    }

    /// The frame as one line, without the trailing newline.
    #[must_use]
    pub fn to_line(&self) -> String {
        let message = match self {
            Self::Request { id, method, params } => {
                json!({ "jsonrpc": VERSION, "id": id, "method": method, "params": params })
            }
            Self::Notification { method, params } => {
                json!({ "jsonrpc": VERSION, "method": method, "params": params })
            }
            Self::Response {
                id,
                outcome: Ok(result),
            } => json!({ "jsonrpc": VERSION, "id": id, "result": result }),
            Self::Response {
                id,
                outcome: Err(error),
            } => json!({ "jsonrpc": VERSION, "id": id, "error": error }),
        };
        message.to_string()
    }

    /// Reads one line.
    ///
    /// # Errors
    ///
    /// Returns [`FrameError`] when the line is not JSON, is not a JSON-RPC 2.0 object, or has
    /// an id that is not a non-negative integer.
    pub fn parse(line: &str) -> Result<Self, FrameError> {
        let Value::Object(mut fields) =
            serde_json::from_str(line).map_err(|error| FrameError::new(error.to_string()))?
        else {
            return Err(FrameError::new("expected a JSON object"));
        };
        if fields.get("jsonrpc") != Some(&Value::from(VERSION)) {
            return Err(FrameError::new("`jsonrpc` must be \"2.0\""));
        }
        let id = take_id(&mut fields)?;
        let params = fields.remove("params").unwrap_or(Value::Null);
        if let Some(method) = fields.remove("method") {
            let Value::String(method) = method else {
                return Err(FrameError::new("`method` must be a string"));
            };
            return Ok(match id {
                Some(id) => Self::Request { id, method, params },
                None => Self::Notification { method, params },
            });
        }
        let id = id.ok_or_else(|| FrameError::new("a response needs an `id`"))?;
        let outcome = match (fields.remove("result"), fields.remove("error")) {
            (Some(result), None) => Ok(result),
            (None, Some(error)) => Err(serde_json::from_value(error)
                .map_err(|error| FrameError::new(error.to_string()))?),
            _ => {
                return Err(FrameError::new(
                    "a message without `method` has exactly one of `result` and `error`",
                ));
            }
        };
        Ok(Self::Response { id, outcome })
    }
}

fn take_id(fields: &mut Map<String, Value>) -> Result<Option<u64>, FrameError> {
    fields
        .remove("id")
        .map(|id| {
            id.as_u64()
                .ok_or_else(|| FrameError::new("`id` must be a non-negative integer"))
        })
        .transpose()
}

impl FrameError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

const VERSION: &str = "2.0";

/// The `error` of a failed response.
///
/// A [`ProviderError`] or [`PluginError`] travels as the `data` of an `RpcError` with the code
/// [`RpcError::APPLICATION`], and reads back as itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RpcError {
    /// What kind of failure; see the associated constants.
    pub code: i64,
    /// Human-readable detail.
    pub message: String,
    /// The structured error, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    /// The code of an error velox defines (a [`ProviderError`] or [`PluginError`]).
    pub const APPLICATION: i64 = -32000;
    /// The code for a method the receiver does not have.
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// The code for params that do not fit the method.
    pub const INVALID_PARAMS: i64 = -32602;
    /// The code for a failure inside the receiver.
    pub const INTERNAL: i64 = -32603;

    fn plain(code: i64, message: String) -> Self {
        Self {
            code,
            message,
            data: None,
        }
    }

    /// The receiver has no method called `method`.
    #[must_use]
    pub fn method_not_found(method: &str) -> Self {
        Self::plain(Self::METHOD_NOT_FOUND, format!("unknown method `{method}`"))
    }

    /// The params of a request do not fit its method.
    #[must_use]
    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::plain(Self::INVALID_PARAMS, message.into())
    }

    /// The receiver failed in a way that is not the caller's doing.
    #[must_use]
    pub fn internal(message: impl Into<String>) -> Self {
        Self::plain(Self::INTERNAL, message.into())
    }

    /// A [`ProviderError`] as the error of a response.
    #[must_use]
    pub fn from_provider(error: &ProviderError) -> Self {
        Self::application(&error.message, error)
    }

    /// A [`PluginError`] as the error of a response.
    #[must_use]
    pub fn from_plugin(error: &PluginError) -> Self {
        Self::application(&error.message, error)
    }

    fn application(message: &str, data: &impl Serialize) -> Self {
        Self {
            code: Self::APPLICATION,
            message: message.to_owned(),
            data: serde_json::to_value(data).ok(),
        }
    }

    /// The [`ProviderError`] this carries; an error from anywhere else becomes
    /// [`ProviderErrorKind::Other`] with this error's message.
    #[must_use]
    pub fn into_provider_error(self) -> ProviderError {
        let Self { message, data, .. } = self;
        data.and_then(|data| serde_json::from_value(data).ok())
            .unwrap_or_else(|| ProviderError::new(ProviderErrorKind::Other, message))
    }

    /// The [`PluginError`] this carries; an error from anywhere else becomes a `PluginError` with
    /// this error's message.
    #[must_use]
    pub fn into_plugin_error(self) -> PluginError {
        let Self { message, data, .. } = self;
        data.and_then(|data| serde_json::from_value(data).ok())
            .unwrap_or_else(|| PluginError::new(message))
    }
}
