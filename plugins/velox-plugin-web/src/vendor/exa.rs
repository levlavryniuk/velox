//! Exa's keyless MCP tools: `web_search_exa` for search and `web_fetch_exa` for reading. Keyless
//! Exa serves only direct IPv4 connections, so its caller looks up A records alone.

use std::sync::Arc;

use reqwest::{StatusCode, Url};
use serde_json::{Value, json};
use velox_sdk::{BoxFuture, PluginError};

use crate::chain::Route;
use crate::hosted::{PageCopy, Reading};
use crate::limits::MAX_RESULTS;
use crate::mcp::{self, ToolReply};
use crate::search::hit::{self, Hit};
use crate::service::{Caller, Failure};
use crate::vendor::endpoint;

const PATH: &str = "/mcp";

/// The `_meta` flag of a result that is Exa's free rate limit, which its MCP server documents as
/// coming with HTTP 200. The hosted server has been seen to answer HTTP 429 with `Retry-After`
/// instead, which is read like any vendor's 429.
const RATE_LIMITED: &str = "ai.exa/rateLimited";

/// What Exa says when the search found nothing.
const NO_RESULTS: &str = "No search results found";

/// How much of a page Exa is asked for. Its default is 3,000 characters.
const MAX_CHARACTERS: usize = 50_000;

/// The title Exa gives a page that has none.
const NO_TITLE: &str = "(no title)";

#[derive(Clone)]
pub(crate) struct Exa {
    caller: Arc<Caller>,
    endpoint: Url,
}

impl Exa {
    /// Exa at `base`. `caller` must connect over IPv4 only.
    pub(crate) fn new(caller: Arc<Caller>, base: &str) -> Result<Self, PluginError> {
        Ok(Self {
            caller,
            endpoint: endpoint(base, PATH)?,
        })
    }

    /// Calls Exa's tool `name`, and answers its reply unless Exa itself failed.
    async fn call(&self, name: &str, arguments: Value) -> Result<ToolReply, Failure> {
        let answer = mcp::call(&self.caller, &self.endpoint, name, arguments).await?;
        // Exa refuses a keyless call over IPv6 or through a proxy: not a rate limit, and not
        // something the next call changes soon.
        if answer.status == StatusCode::FORBIDDEN {
            return Err(Failure::down());
        }
        let reply = ToolReply::of(&answer.success()?)?;
        if reply.flags(RATE_LIMITED) {
            return Err(Failure::rate_limited(None));
        }
        Ok(reply)
    }

    async fn search(&self, query: &str) -> Result<Vec<Hit>, Failure> {
        let arguments = json!({ "query": query, "numResults": MAX_RESULTS });
        let reply = self.call("web_search_exa", arguments).await?;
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

    async fn read(&self, url: &Url) -> Result<Option<Reading>, Failure> {
        let arguments = json!({ "urls": [url.as_str()], "maxCharacters": MAX_CHARACTERS });
        let reply = self.call("web_fetch_exa", arguments).await?;
        // A tool error is a `CRAWL_*` failure to get the page. Even `CRAWL_NOT_FOUND` is no
        // proof the page is gone: Exa's copy does not always match the URL asked for.
        if reply.is_error() {
            return Ok(None);
        }
        let text = reply.text().ok_or_else(Failure::unreadable)?;
        Ok(copy(text).map(Reading::Copy).and_then(Reading::complete))
    }
}

impl Route<str, Vec<Hit>> for Exa {
    fn name(&self) -> &'static str {
        "exa"
    }

    fn attempt<'a>(&'a self, query: &'a str) -> BoxFuture<'a, Result<Option<Vec<Hit>>, Failure>> {
        Box::pin(async move { self.search(query).await.map(hit::found) })
    }
}

impl Route<Url, Reading> for Exa {
    fn name(&self) -> &'static str {
        "exa reader"
    }

    fn attempt<'a>(&'a self, url: &'a Url) -> BoxFuture<'a, Result<Option<Reading>, Failure>> {
        Box::pin(self.read(url))
    }
}

/// The results in Exa's search text, each a block that starts with a `Title:` line:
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

/// The page in Exa's fetch text, which is a heading, lines about the page, a blank line and
/// the page's text. `None` when the text is something else, such as Exa saying it found no
/// content.
///
/// ```text
/// # Title
/// URL: …
/// Published: …
/// Author: …
///
/// …
/// ```
fn copy(text: &str) -> Option<PageCopy> {
    let (head, body) = text.split_once("\n\n").unwrap_or((text, ""));
    let title = head.lines().next()?.strip_prefix("# ")?.trim();
    let title = (title != NO_TITLE).then_some(title);
    Some(PageCopy::new(title, body.to_owned(), false))
}
