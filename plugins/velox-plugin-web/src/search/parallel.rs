//! Parallel's keyless MCP search, `web_search`, on the documented host.

use std::sync::Arc;

use reqwest::Url;
use serde::Deserialize;
use serde_json::json;
use velox_sdk::BoxFuture;

use crate::mcp::{self, ToolReply};
use crate::search::chain::Backend;
use crate::search::hit::{self, Hit};
use crate::service::{Caller, Failure};

pub(crate) const PATH: &str = "/mcp";

/// The part of a result that is read.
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

pub(crate) struct Parallel {
    caller: Arc<Caller>,
    endpoint: Url,
}

impl Parallel {
    pub(crate) fn new(caller: Arc<Caller>, endpoint: Url) -> Self {
        Self { caller, endpoint }
    }

    async fn ask(&self, query: &str) -> Result<Vec<Hit>, Failure> {
        // A new session for every request: nothing ties one search to the next.
        let arguments = json!({
            "objective": query,
            "search_queries": [query],
            "session_id": uuid::Uuid::new_v4().to_string(),
        });
        let answer = mcp::call(&self.caller, &self.endpoint, "web_search", arguments).await?;
        let reply = ToolReply::of(&answer.success()?)?;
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
}

impl Backend for Parallel {
    fn name(&self) -> &'static str {
        "parallel"
    }

    fn search<'a>(&'a self, query: &'a str) -> BoxFuture<'a, Result<Vec<Hit>, Failure>> {
        Box::pin(self.ask(query))
    }
}
