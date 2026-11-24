//! Parallel's keyless MCP tools on the documented host: `web_search` for search and
//! `web_fetch` for reading.

use std::sync::Arc;

use reqwest::{StatusCode, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use velox_sdk::{BoxFuture, PluginError};

use crate::chain::Route;
use crate::hosted::{PageCopy, Reading};
use crate::mcp::{self, ToolReply};
use crate::search::hit::{self, Hit};
use crate::service::{Caller, Failure};
use crate::vendor::endpoint;

const PATH: &str = "/mcp";

#[derive(Clone)]
pub(crate) struct Parallel {
    caller: Arc<Caller>,
    endpoint: Url,
}

impl Parallel {
    /// Parallel at `base`.
    pub(crate) fn new(caller: Arc<Caller>, base: &str) -> Result<Self, PluginError> {
        Ok(Self {
            caller,
            endpoint: endpoint(base, PATH)?,
        })
    }

    async fn call(&self, name: &str, arguments: Value) -> Result<ToolReply, Failure> {
        let answer = mcp::call(&self.caller, &self.endpoint, name, arguments).await?;
        ToolReply::of(&answer.success()?)
    }

    async fn search(&self, query: &str) -> Result<Vec<Hit>, Failure> {
        // A new session for every request: nothing ties one search to the next.
        let arguments = json!({
            "objective": query,
            "search_queries": [query],
            "session_id": uuid::Uuid::new_v4().to_string(),
        });
        let reply = self.call("web_search", arguments).await?;
        if reply.is_error() {
            return Err(Failure::refused());
        }
        let Results { results } = reply.structured().ok_or_else(Failure::unreadable)?;
        Ok(hit::first(results.into_iter().filter_map(|entry| {
            Hit::new(
                entry.title.as_deref().unwrap_or_default(),
                entry.url.as_deref()?,
                &entry.excerpts.unwrap_or_default().join(" "),
            )
        })))
    }

    async fn read(&self, url: &Url) -> Result<Option<Reading>, Failure> {
        let arguments = json!({ "urls": [url.as_str()], "full_content": true });
        let reply = self.call("web_fetch", arguments).await?;
        if reply.is_error() {
            return Ok(None);
        }
        let Extract { results, errors } = reply.structured().ok_or_else(Failure::unreadable)?;
        if let Some(status) = errors.iter().find_map(ExtractError::gone) {
            return Ok(Some(Reading::Gone(status)));
        }
        let copy = results.into_iter().next().and_then(|page| {
            Some(PageCopy::new(
                page.title.as_deref(),
                page.full_content?,
                false,
            ))
        });
        Ok(copy.map(Reading::Copy).and_then(Reading::complete))
    }
}

impl Route<str, Vec<Hit>> for Parallel {
    fn name(&self) -> &'static str {
        "parallel"
    }

    fn attempt<'a>(&'a self, query: &'a str) -> BoxFuture<'a, Result<Option<Vec<Hit>>, Failure>> {
        Box::pin(async move { self.search(query).await.map(hit::found) })
    }
}

impl Route<Url, Reading> for Parallel {
    fn name(&self) -> &'static str {
        "parallel reader"
    }

    fn attempt<'a>(&'a self, url: &'a Url) -> BoxFuture<'a, Result<Option<Reading>, Failure>> {
        Box::pin(self.read(url))
    }
}

/// The part of a search result that is read.
#[derive(Deserialize)]
struct Results {
    results: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    excerpts: Option<Vec<String>>,
}

/// A fetch's result: the pages read, and why the others were not.
#[derive(Deserialize)]
struct Extract {
    #[serde(default)]
    results: Vec<ExtractedPage>,
    #[serde(default)]
    errors: Vec<ExtractError>,
}

#[derive(Deserialize)]
struct ExtractedPage {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    full_content: Option<String>,
}

#[derive(Deserialize)]
struct ExtractError {
    error_type: String,
    #[serde(default)]
    http_status_code: Option<u16>,
}

impl ExtractError {
    /// The status the page's own server gave, when it says the page is gone.
    fn gone(&self) -> Option<StatusCode> {
        let status = StatusCode::from_u16(self.http_status_code?).ok()?;
        let is_gone = matches!(status, StatusCode::NOT_FOUND | StatusCode::GONE);
        (self.error_type == "http_error" && is_gone).then_some(status)
    }
}
