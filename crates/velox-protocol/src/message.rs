//! Provider-neutral conversation messages.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::cost::Cost;
use crate::tool::{ContentBlock, Image, ToolCall, ToolResult};

/// One message of the conversation, as sent to and received from providers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Message {
    /// What the user wrote: text, with each image they attached right after the first
    /// `[image N]` token in the text that stands for it.
    User {
        /// The text and image blocks, in order.
        content: Vec<ContentBlock>,
    },
    /// What the model answered.
    Assistant(AssistantMessage),
    /// Something a plugin left for the model rather than the user, taken at a boundary of a run.
    /// Providers send it as a user-role message that says who it is from.
    AgentNotice {
        /// The id of the plugin that left it.
        plugin: String,
        /// What it told the model.
        text: String,
    },
    /// What a tool call returned.
    ToolResult {
        /// The id of the call this answers.
        call_id: String,
        /// What the tool returned, success or failure.
        #[serde(flatten)]
        result: ToolResult,
    },
}

impl Message {
    /// A user message of `message`'s text and the images its tokens stand for.
    #[must_use]
    pub fn user(message: impl Into<TextWithImages>) -> Self {
        Self::User {
            content: message.into().to_blocks(),
        }
    }

    /// The text of a user message, its `[image N]` tokens included; `None` for any other.
    #[must_use]
    pub fn user_text(&self) -> Option<String> {
        self.user_message().map(|message| message.text)
    }

    /// A user message as its author wrote it, with its images; `None` for any other.
    #[must_use]
    pub fn user_message(&self) -> Option<TextWithImages> {
        match self {
            Self::User { content } => Some(TextWithImages::from_blocks(content)),
            Self::Assistant(_) | Self::AgentNotice { .. } | Self::ToolResult { .. } => None,
        }
    }
}

/// Text in which each `[image N]` token stands for the image numbered `N`: a user message as the
/// user writes it, before it becomes content blocks and after it is turned back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextWithImages {
    /// The text, tokens included.
    pub text: String,
    /// The images, by the number their token gives them.
    pub images: BTreeMap<u32, Image>,
}

impl TextWithImages {
    /// `text`, with no images.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            images: BTreeMap::new(),
        }
    }

    /// The same, with `image` as image `number`.
    #[must_use]
    pub fn with_image(mut self, number: u32, image: Image) -> Self {
        self.images.insert(number, image);
        self
    }

    /// Whether there is neither text nor an image.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.images.is_empty()
    }

    /// The same, without the images whose token is no longer in the text.
    #[must_use]
    pub fn without_orphans(mut self) -> Self {
        let written: BTreeSet<u32> = tokens(&self.text).map(|(_, number)| number).collect();
        self.images.retain(|number, _| written.contains(number));
        self
    }

    /// The same with every image, and every token that has one, numbered `by` higher. A token
    /// with no image is text and stays as it is.
    #[must_use]
    pub fn shifted(self, by: u32) -> Self {
        let mut text = String::new();
        let mut cut = 0;
        for (end, number) in tokens(&self.text) {
            if !self.images.contains_key(&number) {
                continue;
            }
            let start = self
                .text
                .get(..end)
                .and_then(|before| before.rfind(TOKEN_START))
                .unwrap_or(end);
            text.push_str(slice(&self.text, cut, start));
            text.push_str(&token(number.saturating_add(by)));
            cut = end;
        }
        text.push_str(slice(&self.text, cut, self.text.len()));
        Self {
            text,
            images: self
                .images
                .into_iter()
                .map(|(number, image)| (number.saturating_add(by), image))
                .collect(),
        }
    }

    /// The text of `self`, `separator` and then `next`, with the images of both. Those of `next`
    /// are renumbered after every number `self` uses, so no two share one.
    #[must_use]
    pub fn followed_by(mut self, separator: &str, next: Self) -> Self {
        let next = next.shifted(self.next_number().saturating_sub(1));
        self.text.push_str(separator);
        self.text.push_str(&next.text);
        self.images.extend(next.images);
        self
    }

    /// The content blocks of a user message: the text, cut after the first token of each image,
    /// with the image put there. A token with no image stays text, and an image with no token
    /// is left out. Text without images is a single block, even when it is empty.
    #[must_use]
    pub fn to_blocks(&self) -> Vec<ContentBlock> {
        let mut blocks = Vec::new();
        let mut placed = BTreeSet::new();
        let mut cut = 0;
        for (end, number) in tokens(&self.text) {
            let Some(image) = self.images.get(&number) else {
                continue;
            };
            if !placed.insert(number) {
                continue;
            }
            blocks.push(ContentBlock::text(slice(&self.text, cut, end)));
            blocks.push(ContentBlock::Image(image.clone()));
            cut = end;
        }
        let rest = slice(&self.text, cut, self.text.len());
        if !rest.is_empty() || blocks.is_empty() {
            blocks.push(ContentBlock::text(rest));
        }
        blocks
    }

    /// The text and images of a user message's `blocks`: the text blocks joined, and each image
    /// under the number of the token right before it. An image that no token comes right before
    /// gets the next number after every one in use, and its token is added to the text.
    #[must_use]
    pub fn from_blocks(blocks: &[ContentBlock]) -> Self {
        let mut written = Self::default();
        for block in blocks {
            match block {
                ContentBlock::Text { text } => written.text.push_str(text),
                ContentBlock::Image(image) => {
                    let number = written.trailing_token().unwrap_or_else(|| {
                        let fresh = written.next_number();
                        written.text.push_str(&token(fresh));
                        fresh
                    });
                    written.images.insert(number, image.clone());
                }
            }
        }
        written
    }

    /// The number of the token the text ends with, unless it already has an image.
    fn trailing_token(&self) -> Option<u32> {
        let (end, number) = tokens(&self.text).last()?;
        (end == self.text.len() && !self.images.contains_key(&number)).then_some(number)
    }

    /// The number after every one the text or the images use.
    fn next_number(&self) -> u32 {
        let in_text = tokens(&self.text).map(|(_, number)| number);
        let in_images = self.images.keys().copied();
        in_text
            .chain(in_images)
            .max()
            .map_or(1, |last| last.saturating_add(1))
    }
}

impl From<&str> for TextWithImages {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

impl From<String> for TextWithImages {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

const TOKEN_START: &str = "[image ";

/// The token that stands for image `number`.
fn token(number: u32) -> String {
    format!("{TOKEN_START}{number}]")
}

/// The `[image N]` tokens in `text`, in order: where each ends, and its number.
fn tokens(text: &str) -> impl Iterator<Item = (usize, u32)> + '_ {
    text.match_indices(TOKEN_START)
        .filter_map(|(start, opening)| {
            let digits_start = start + opening.len();
            let (digits, _) = text.get(digits_start..)?.split_once(']')?;
            if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            Some((digits_start + digits.len() + 1, digits.parse().ok()?))
        })
}

/// The text from byte `start` to byte `end`, which [`tokens`] put on character boundaries.
fn slice(text: &str, start: usize, end: usize) -> &str {
    text.get(start..end).unwrap_or_default()
}

/// A complete assistant message, assembled by the Core from provider events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AssistantMessage {
    /// The content blocks, in the order the model produced them.
    pub content: Vec<AssistantBlock>,
    /// The provider and model that produced it.
    pub origin: Origin,
    /// Token counts reported for the request, when the provider reported any.
    pub usage: Option<Usage>,
    /// Why the model stopped.
    pub stop_reason: StopReason,
}

impl AssistantMessage {
    /// The concatenated text blocks, leaving out thinking.
    #[must_use]
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|block| match block {
                AssistantBlock::Text { text } => Some(text.as_str()),
                AssistantBlock::Thinking { .. } | AssistantBlock::ToolCall(_) => None,
            })
            .collect()
    }

    /// The tool calls, in the order the model made them.
    pub fn tool_calls(&self) -> impl Iterator<Item = &ToolCall> {
        self.content.iter().filter_map(|block| match block {
            AssistantBlock::ToolCall(call) => Some(call),
            AssistantBlock::Text { .. } | AssistantBlock::Thinking { .. } => None,
        })
    }
}

/// One block of an assistant message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AssistantBlock {
    /// Answer text.
    Text {
        /// The text.
        text: String,
    },
    /// Reasoning the model exposed.
    Thinking {
        /// The reasoning text; empty for a redacted block.
        text: String,
        /// What the provider that produced the block needs back to accept it in a later request
        /// (Anthropic's signature, a redacted payload). Opaque to everyone else.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider_data: Option<serde_json::Value>,
    },
    /// A call to one of the tools.
    ToolCall(ToolCall),
}

/// The provider and model an assistant message came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Origin {
    /// Provider id.
    pub provider: String,
    /// Model id, as the provider knows it.
    pub model: String,
}

/// Why a model stopped producing output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// The model finished its answer.
    Stop,
    /// The model hit its output limit.
    Length,
    /// The model wants to call tools.
    ToolUse,
    /// The request failed part-way. Only the Core sets it, on the partial message it keeps;
    /// a provider ends a failed stream with a `ProviderError` instead.
    Error,
    /// The user (or a plugin) aborted the run while the message was streaming. Only the Core
    /// sets it, on the partial message it keeps.
    Aborted,
}

/// Token counts for one request, and what they cost.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Usage {
    /// Input tokens that were not read from or written to the cache.
    pub input: u64,
    /// Output tokens, reasoning included.
    pub output: u64,
    /// Input tokens read from the cache.
    #[serde(default)]
    pub cache_read: u64,
    /// Input tokens written to the cache, with the default retention.
    #[serde(default)]
    pub cache_write: u64,
    /// Input tokens written to the cache with the one-hour retention; counted apart from
    /// `cache_write`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_1h: Option<u64>,
    /// The part of `output` spent on reasoning, when the provider says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
    /// What the request cost; the provider fills it from the model's rates, and leaves it empty
    /// when the model has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<Cost>,
}

impl Usage {
    /// Every token the model read, cached or not.
    #[must_use]
    pub fn total_input(&self) -> u64 {
        self.input + self.cache_read + self.cache_write + self.cache_write_1h.unwrap_or(0)
    }
}
