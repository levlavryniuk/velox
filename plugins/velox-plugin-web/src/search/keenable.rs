//! Keenable's keyless search: `POST /v1/search/public`, named by `X-Keenable-Title`.

use std::sync::Arc;
use std::time::Duration;

use reqwest::{StatusCode, Url};
use serde::Deserialize;
use serde_json::json;
use velox_sdk::BoxFuture;

use crate::limits::{MAX_RESULTS, SNIPPET_CHARS};
use crate::search::chain::Backend;
use crate::search::hit::{self, Hit};
use crate::service::{Answer, Caller, Failure};

pub(crate) const PATH: &str = "/v1/search/public";

/// The part of an answer that is read. Anything else, such as a generated answer, is not.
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
    snippet: Option<String>,
}

/// The body of a 429 from one of Keenable's own limits.
#[derive(Deserialize)]
struct RateLimit {
    limit: Limit,
}

#[derive(Deserialize)]
struct Limit {
    resets_at: jiff::Timestamp,
}

pub(crate) struct Keenable {
    caller: Arc<Caller>,
    endpoint: Url,
}

impl Keenable {
    pub(crate) fn new(caller: Arc<Caller>, endpoint: Url) -> Self {
        Self { caller, endpoint }
    }

    async fn ask(&self, query: &str) -> Result<Vec<Hit>, Failure> {
        let request = json!({
            "query": query,
            "max_results": MAX_RESULTS,
            "snippet_max_length": SNIPPET_CHARS,
        });
        let answer = self
            .caller
            .post(&self.endpoint, &[("x-keenable-title", "velox")], &request)
            .await?;
        if answer.status == StatusCode::TOO_MANY_REQUESTS {
            return Err(Failure::rate_limited(block_end(&answer)));
        }
        let Results { results } = answer.success()?.json()?;
        Ok(hit::first(results.into_iter().filter_map(|entry| {
            Hit::new(
                entry.title.as_deref().unwrap_or_default(),
                entry.url.as_deref()?,
                entry.snippet.as_deref().unwrap_or_default(),
            )
        })))
    }
}

impl Backend for Keenable {
    fn name(&self) -> &'static str {
        "keenable"
    }

    fn search<'a>(&'a self, query: &'a str) -> BoxFuture<'a, Result<Vec<Hit>, Failure>> {
        Box::pin(self.ask(query))
    }
}

/// When the block Keenable put on us ends: the later of `Retry-After` and the `resets_at` of
/// the limit. An hourly limit goes on answering 429 until `resets_at`.
fn block_end(answer: &Answer) -> Option<Duration> {
    let resets_at = answer.json::<RateLimit>().ok().and_then(|body| {
        let left = body.limit.resets_at.duration_since(jiff::Timestamp::now());
        Duration::try_from(left).ok()
    });
    answer.retry_after().max(resets_at)
}
