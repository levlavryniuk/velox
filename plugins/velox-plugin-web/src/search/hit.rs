//! One search result, as every backend's answer is made to look.

use reqwest::Url;
use serde::{Deserialize, Serialize};

use crate::limits::{MAX_RESULTS, SNIPPET_CHARS};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Hit {
    pub(crate) title: String,
    pub(crate) url: String,
    pub(crate) snippet: String,
}

impl Hit {
    /// A result for the page at `url`, or `None` when that is not an `http(s)` URL. Whitespace
    /// is folded and the snippet cut to about [`SNIPPET_CHARS`].
    pub(crate) fn new(title: &str, url: &str, snippet: &str) -> Option<Self> {
        let url = Url::parse(url.trim()).ok()?;
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        let title = folded(title);
        Some(Self {
            title: if title.is_empty() {
                url.to_string()
            } else {
                title
            },
            url: url.to_string(),
            snippet: shortened(&folded(snippet)),
        })
    }
}

/// The first [`MAX_RESULTS`] of `hits`, without a page twice.
pub(crate) fn first(hits: impl IntoIterator<Item = Hit>) -> Vec<Hit> {
    let mut kept: Vec<Hit> = Vec::new();
    for hit in hits {
        if kept.len() == MAX_RESULTS {
            break;
        }
        if !kept.iter().any(|other| other.url == hit.url) {
            kept.push(hit);
        }
    }
    kept
}

/// `hits` as a backend's answer: no results is no answer.
pub(crate) fn found(hits: Vec<Hit>) -> Option<Vec<Hit>> {
    (!hits.is_empty()).then_some(hits)
}

fn folded(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `text` cut to [`SNIPPET_CHARS`] characters, at the last space before when there is one.
fn shortened(text: &str) -> String {
    let Some((cut, _)) = text.char_indices().nth(SNIPPET_CHARS) else {
        return text.to_owned();
    };
    let head = text.get(..cut).unwrap_or_default();
    let head = head.rsplit_once(' ').map_or(head, |(words, _)| words);
    format!("{}…", head.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_snippet_is_cut_at_a_space_within_the_limit() {
        let long = "word ".repeat(100);

        let hit = Hit::new("t", "https://example.com/", &long).unwrap();

        assert!(
            hit.snippet.chars().count() <= SNIPPET_CHARS + 1,
            "{}",
            hit.snippet
        );
        assert!(hit.snippet.ends_with("word…"), "{}", hit.snippet);
    }

    #[test]
    fn a_long_snippet_with_no_space_is_cut_mid_word() {
        let hit = Hit::new("t", "https://example.com/", &"é".repeat(400)).unwrap();

        assert_eq!(hit.snippet.chars().count(), SNIPPET_CHARS + 1);
    }
}
