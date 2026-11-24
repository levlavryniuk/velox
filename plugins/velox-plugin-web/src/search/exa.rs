//! Exa's keyless MCP search, `web_search_exa`. Keyless Exa serves only direct IPv4 connections,
//! so its caller looks up A records alone.

use std::sync::Arc;

use reqwest::{StatusCode, Url};
use serde_json::json;
use velox_sdk::BoxFuture;

use crate::limits::MAX_RESULTS;
use crate::mcp::{self, ToolReply};
use crate::search::chain::Backend;
use crate::search::hit::{self, Hit};
use crate::service::{Caller, Failure};

pub(crate) const PATH: &str = "/mcp";

/// The `_meta` flag of a result that is Exa's free rate limit, which comes as HTTP 200.
const RATE_LIMITED: &str = "ai.exa/rateLimited";

/// What Exa says when the search found nothing.
const NO_RESULTS: &str = "No search results found";

pub(crate) struct Exa {
    caller: Arc<Caller>,
    endpoint: Url,
}

impl Exa {
    /// `caller` must connect over IPv4 only.
    pub(crate) fn new(caller: Arc<Caller>, endpoint: Url) -> Self {
        Self { caller, endpoint }
    }

    async fn ask(&self, query: &str) -> Result<Vec<Hit>, Failure> {
        let arguments = json!({ "query": query, "numResults": MAX_RESULTS });
        let answer = mcp::call(&self.caller, &self.endpoint, "web_search_exa", arguments).await?;
        // Exa refuses a keyless call over IPv6 or through a proxy: not a rate limit, and not
        // something the next search changes soon.
        if answer.status == StatusCode::FORBIDDEN {
            return Err(Failure::down());
        }
        let reply = ToolReply::of(&answer.success()?)?;
        if reply.flags(RATE_LIMITED) {
            return Err(Failure::rate_limited(None));
        }
        if reply.is_error() {
            return Err(Failure::refused());
        }
        let text = reply.text().ok_or_else(Failure::unreadable)?;
        let hits = blocks(text);
        if hits.is_empty() && !text.contains(NO_RESULTS) {
            return Err(Failure::unreadable());
        }
        Ok(hit::first(hits))
    }
}

impl Backend for Exa {
    fn name(&self) -> &'static str {
        "exa"
    }

    fn search<'a>(&'a self, query: &'a str) -> BoxFuture<'a, Result<Vec<Hit>, Failure>> {
        Box::pin(self.ask(query))
    }
}

/// The results in Exa's text, each a block that starts with a `Title:` line:
///
/// ```text
/// Title: …
/// URL: …
/// Published: …
/// Author: …
/// Highlights:
/// …
/// ```
fn blocks(text: &str) -> Vec<Hit> {
    let mut starts: Vec<usize> = text
        .match_indices("Title: ")
        .map(|(at, _)| at)
        .filter(|&at| at == 0 || text.get(..at).is_some_and(|before| before.ends_with('\n')))
        .collect();
    starts.push(text.len());
    starts
        .windows(2)
        .filter_map(|bounds| match bounds {
            [start, end] => block(text.get(*start..*end)?),
            _ => None,
        })
        .collect()
}

fn block(block: &str) -> Option<Hit> {
    let field = |name: &str| {
        block
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .unwrap_or_default()
    };
    let body = block
        .split_once("\nHighlights:")
        .or_else(|| block.split_once("\nText: "))
        .map_or("", |(_, body)| body);
    let body = body.trim_end().trim_end_matches("---");
    Hit::new(field("Title: "), field("URL: ").trim(), body)
}
