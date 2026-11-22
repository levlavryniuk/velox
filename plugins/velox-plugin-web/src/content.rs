//! What the plugin does with each kind of content, decided from the headers alone.

use encoding_rs::Encoding;
use reqwest::header::{CONTENT_TYPE, HeaderMap};

use crate::error::ReadError;

/// How many bytes at the start of a page are searched for the charset it declares.
const CHARSET_SNIFF_BYTES: usize = 1024;

/// What the plugin makes of a body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A page to turn into readable Markdown.
    Html,
    /// Text to hand back as it was served.
    RawText,
    /// A document to take the text of.
    Pdf,
    /// A picture to store for `read`.
    Image,
}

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

    /// What to do with a body of this type.
    pub(crate) fn kind(&self) -> Result<Kind, ReadError> {
        let media_type = self.media_type.as_str();
        if self.is_html() {
            Ok(Kind::Html)
        } else if media_type == "application/pdf" {
            Ok(Kind::Pdf)
        } else if media_type.starts_with("image/") {
            Ok(Kind::Image)
        } else if is_raw_text(media_type) {
            Ok(Kind::RawText)
        } else {
            let shown = if media_type.is_empty() {
                "none declared"
            } else {
                media_type
            };
            Err(ReadError::UnsupportedType(shown.to_owned()))
        }
    }

    pub(crate) fn media_type(&self) -> &str {
        &self.media_type
    }

    fn is_html(&self) -> bool {
        matches!(
            self.media_type.as_str(),
            "text/html" | "application/xhtml+xml"
        )
    }

    /// Decodes `body` as the charset the server declared, or a page's own markup does, UTF-8
    /// when there is none or it is not known.
    pub(crate) fn decode(&self, body: &[u8]) -> String {
        let declared = self
            .charset
            .clone()
            .or_else(|| self.is_html().then(|| meta_charset(body)).flatten());
        let encoding = declared
            .and_then(|label| Encoding::for_label(label.as_bytes()))
            .unwrap_or(encoding_rs::UTF_8);
        encoding.decode(body).0.into_owned()
    }
}

/// `text/*` other than HTML, JSON, XML, and the feed and `+json`/`+xml` types built on them.
fn is_raw_text(media_type: &str) -> bool {
    media_type.starts_with("text/")
        || matches!(media_type, "application/json" | "application/xml")
        || media_type.ends_with("+json")
        || media_type.ends_with("+xml")
}

/// The charset a page names near its start, in `<meta charset=...>` or in the `content` of a
/// `<meta http-equiv="Content-Type">`.
fn meta_charset(body: &[u8]) -> Option<String> {
    let start = body.get(..CHARSET_SNIFF_BYTES).unwrap_or(body);
    let head = String::from_utf8_lossy(start).to_ascii_lowercase();
    let (_, after) = head.split_once("charset")?;
    let label: String = after
        .trim_start()
        .strip_prefix('=')?
        .trim_start_matches([' ', '"', '\''])
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
        .collect();
    (!label.is_empty()).then_some(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_names_its_charset_in_its_markup() {
        assert_eq!(
            meta_charset(b"<meta charset=\"windows-1251\">").as_deref(),
            Some("windows-1251")
        );
        assert_eq!(
            meta_charset(
                b"<META HTTP-EQUIV='Content-Type' CONTENT='text/html; charset=ISO-8859-2'>"
            )
            .as_deref(),
            Some("iso-8859-2")
        );
        assert_eq!(meta_charset(b"<p>no charset here</p>"), None);
    }
}
