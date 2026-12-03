//! Tools: what a plugin declares, what the model calls, what comes back.

use base64::{Engine, engine::general_purpose::STANDARD};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::message::Usage;
use crate::ui::DialogKind;

/// A tool a plugin offers the model, as declared in the handshake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ToolDeclaration {
    /// The name the model calls it by; unique across all loaded plugins.
    pub name: String,
    /// What the tool does and when to use it, written for the model.
    pub description: String,
    /// JSON Schema of the arguments object. The Core validates a call against it before the
    /// plugin sees the call.
    pub parameters: serde_json::Value,
    /// How the Core schedules a call relative to the others in the same assistant message.
    #[serde(default)]
    pub mode: ExecutionMode,
    /// The kinds of dialog a call may open: a tool that needs someone to answer. The Core leaves
    /// the tool out of a turn's tool list unless the Front-end draws every one of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asks: Vec<DialogKind>,
}

/// How a tool's calls are scheduled within one assistant message.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    /// Consecutive parallel calls form a group that runs concurrently.
    #[default]
    Parallel,
    /// The call is a barrier: it runs alone, after everything before it has finished.
    Sequential,
}

/// A tool call the model made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ToolCall {
    /// The provider's id for the call; the result refers back to it.
    pub id: String,
    /// The name of the tool being called, as declared by its plugin.
    pub name: String,
    /// The arguments, as the model produced them. A provider that cannot parse the model's
    /// arguments as JSON passes the raw text as a JSON string, which fails validation like any
    /// other malformed call.
    pub args: serde_json::Value,
}

/// A piece of tool output the model reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    /// Plain text, passed to the model as written.
    Text {
        /// The text, which the Core never trims or rewrites.
        text: String,
    },
    /// A PNG image the model reads and the Front-end may render.
    Image(Image),
}

impl ContentBlock {
    /// A text block.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    /// A PNG image block.
    #[must_use]
    pub fn image(data: impl Into<Vec<u8>>) -> Self {
        Self::Image(Image { data: data.into() })
    }
}

/// A PNG image, encoded as Base64 when it crosses the plugin seam.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Image {
    /// The PNG bytes. JSON uses a Base64 string rather than an array of bytes.
    #[serde(with = "base64_data")]
    #[schemars(with = "String")]
    pub data: Vec<u8>,
}

impl Image {
    /// The image media type, for a provider or terminal graphics protocol.
    #[must_use]
    pub const fn media_type(&self) -> &'static str {
        "image/png"
    }

    /// The bytes as Base64, for an API that takes an inline image.
    #[must_use]
    pub fn base64(&self) -> String {
        STANDARD.encode(&self.data)
    }
}

mod base64_data {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S>(data: &[u8], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&STANDARD.encode(data))
    }

    pub(super) fn deserialize<'de, D>(deserializer: D) -> Result<Vec<u8>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let encoded = String::deserialize(deserializer)?;
        STANDARD.decode(encoded).map_err(serde::de::Error::custom)
    }
}

/// What a tool produced: progress while it runs, or the success value when it ends.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ToolOutput {
    /// What the model reads.
    pub content: Vec<ContentBlock>,
    /// Structured data for renderers and plugins; never sent to the model.
    #[serde(default)]
    pub details: serde_json::Value,
    /// What the models the call used cost, for a tool that calls one; counted in the session's
    /// spend when the call ends, never in its context, and never sent to the model. Since 6.3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
}

impl ToolOutput {
    /// An output of one text block and no details.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![ContentBlock::text(text)],
            ..Self::default()
        }
    }

    /// Sets the structured details that renderers and plugins see; the model never does.
    #[must_use]
    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = details;
        self
    }

    /// Sets what the models the call used cost; the model never sees it.
    #[must_use]
    pub fn with_usage(mut self, usage: Usage) -> Self {
        self.usage = Some(usage);
        self
    }
}

/// The final result of a tool call, success or failure, as the model gets it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ToolResult {
    /// What the model reads.
    pub content: Vec<ContentBlock>,
    /// Structured data for renderers and plugins; never sent to the model.
    #[serde(default)]
    pub details: serde_json::Value,
    /// What the models the call used cost, for a tool that calls one, failed or not; counted in
    /// the session's spend, never in its context, and never sent to the model. Since 6.3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    /// Whether the call failed. The content then says why.
    pub is_error: bool,
}

impl ToolResult {
    /// A successful result.
    #[must_use]
    pub fn success(output: ToolOutput) -> Self {
        Self {
            content: output.content,
            details: output.details,
            usage: output.usage,
            is_error: false,
        }
    }

    /// A failed result whose content is `message`.
    #[must_use]
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            content: vec![ContentBlock::text(message)],
            details: serde_json::Value::Null,
            usage: None,
            is_error: true,
        }
    }

    /// The text blocks of the content, joined with newlines.
    #[must_use]
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                ContentBlock::Image(_) => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_is_base64_on_the_plugin_wire() {
        let image = ContentBlock::image([0x89, b'P', b'N', b'G']);

        let wire = serde_json::to_value(&image).unwrap();

        assert_eq!(
            wire,
            serde_json::json!({"type": "image", "data": "iVBORw=="})
        );
        assert_eq!(serde_json::from_value::<ContentBlock>(wire).unwrap(), image);
    }

    #[test]
    fn a_tool_names_the_dialog_kinds_it_asks_and_asks_none_unless_it_says() {
        let declared = serde_json::json!({
            "name": "deploy",
            "description": "Deploys.",
            "parameters": { "type": "object" },
            "asks": ["confirm", "select"],
        });

        let tool: ToolDeclaration = serde_json::from_value(declared.clone()).unwrap();

        assert_eq!(tool.asks, [DialogKind::Confirm, DialogKind::Select]);
        let mut written = serde_json::to_value(&tool).unwrap();
        assert_eq!(written["asks"], declared["asks"]);
        written.as_object_mut().unwrap().remove("asks");
        let silent: ToolDeclaration = serde_json::from_value(written).unwrap();
        assert_eq!(silent.asks, []);
        assert!(serde_json::to_value(&silent).unwrap().get("asks").is_none());
    }

    #[test]
    fn a_kind_the_protocol_does_not_know_is_refused() {
        let declared = serde_json::json!({
            "name": "show",
            "description": "Shows.",
            "parameters": { "type": "object" },
            "asks": ["hologram"],
        });

        let error = serde_json::from_value::<ToolDeclaration>(declared).unwrap_err();

        assert!(error.to_string().contains("hologram"), "{error}");
    }
}
