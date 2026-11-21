//! What the plugin does with each kind of content, decided from the headers alone.

use encoding_rs::Encoding;
use reqwest::header::{CONTENT_TYPE, HeaderMap};

use crate::error::ReadError;

/// A `Content-Type`: the media type, lowercased, and the charset it declares.
pub(crate) struct ContentType {
    media_type: String,
    charset: Option<String>,
}

impl ContentType {
    pub(crate) fn of(headers: &HeaderMap) -> Self {
        let value = headers
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        let mut parts = value.split(';');
        let media_type = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
        let charset = parts.find_map(|parameter| {
            let (name, value) = parameter.split_once('=')?;
            name.trim()
                .eq_ignore_ascii_case("charset")
                .then(|| value.trim().trim_matches('"').to_owned())
        });
        Self {
            media_type,
            charset,
        }
    }

    /// Whether the body is text to hand back as it was served: `text/*` other than HTML, JSON,
    /// XML, and the feed and `+json`/`+xml` types built on them.
    pub(crate) fn require_raw_text(&self) -> Result<(), ReadError> {
        let media_type = self.media_type.as_str();
        let html = matches!(media_type, "text/html" | "application/xhtml+xml");
        let text = media_type.starts_with("text/")
            || matches!(media_type, "application/json" | "application/xml")
            || media_type.ends_with("+json")
            || media_type.ends_with("+xml");
        if text && !html {
            Ok(())
        } else {
            let shown = if media_type.is_empty() {
                "none declared"
            } else {
                media_type
            };
            Err(ReadError::UnsupportedType(shown.to_owned()))
        }
    }

    /// Decodes `body` as the charset the server declared, UTF-8 when it declared none or one
    /// that is not known.
    pub(crate) fn decode(&self, body: &[u8]) -> String {
        let encoding = self
            .charset
            .as_deref()
            .and_then(|label| Encoding::for_label(label.as_bytes()))
            .unwrap_or(encoding_rs::UTF_8);
        encoding.decode(body).0.into_owned()
    }
}
