//! Keenable's keyless search, `POST /v1/search/public`, and fetch, `POST /v1/fetch/public`, both
//! named by `X-Keenable-Title`. Keenable counts its keyless limits per endpoint, so search and
//! fetch cool down apart.

use std::sync::Arc;
use std::time::Duration;

use reqwest::{StatusCode, Url};
use serde::Deserialize;
use serde_json::json;
use velox_sdk::{BoxFuture, PluginError};

use crate::chain::Route;
use crate::hosted::{PageCopy, Reading};
use crate::limits::{MAX_RESULTS, SNIPPET_CHARS, TEXT_CAP};
use crate::search::hit::{self, Hit};
use crate::service::{Answer, Caller, Failure};
use crate::vendor::endpoint;

const SEARCH_PATH: &str = "/v1/search/public";
const FETCH_PATH: &str = "/v1/fetch/public";

/// The header that names the app calling a keyless endpoint, which Keenable requires.
const TITLE: (&str, &str) = ("x-keenable-title", "velox");

#[derive(Clone)]
pub(crate) struct Keenable {
    caller: Arc<Caller>,
    search: Url,
    fetch: Url,
}

impl Keenable {
    /// Keenable at `base`.
    pub(crate) fn new(caller: Arc<Caller>, base: &str) -> Result<Self, PluginError> {
        Ok(Self {
            caller,
            search: endpoint(base, SEARCH_PATH)?,
            fetch: endpoint(base, FETCH_PATH)?,
        })
    }

    async fn search(&self, query: &str) -> Result<Vec<Hit>, Failure> {
        let request = json!({
            "query": query,
            "max_results": MAX_RESULTS,
            "snippet_max_length": SNIPPET_CHARS,
        });
        let answer = self.caller.post(&self.search, &[TITLE], &request).await?;
        if answer.status == StatusCode::TOO_MANY_REQUESTS {
            let problem = answer.json::<Problem>().unwrap_or_default();
            return Err(Failure::rate_limited(problem.block_end(&answer)));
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

    /// The indexed copy of the page at `url`, or a live read of it when that copy has next to
    /// nothing in it.
    async fn read(&self, url: &Url) -> Result<Option<Reading>, Failure> {
        let reading = match self.fetch(url, Retrieval::Indexed).await? {
            Some(Reading::Copy(copy)) if !copy.is_complete() => {
                self.fetch(url, Retrieval::Live).await?
            }
            reading => reading,
        };
        Ok(reading.and_then(Reading::complete))
    }

    async fn fetch(&self, url: &Url, retrieval: Retrieval) -> Result<Option<Reading>, Failure> {
        // As much of the page as is ever kept, rather than Keenable's default of 50,000
        // characters: the whole page is stored for `read` to page through.
        let content = json!({ "max_chars": TEXT_CAP });
        let request = match retrieval {
            Retrieval::Indexed => json!({ "urls": [url.as_str()], "content": content }),
            Retrieval::Live => json!({
                "urls": [url.as_str()],
                "content": content,
                "retrieval": { "max_age_hours": 0 },
            }),
        };
        let answer = self.caller.post(&self.fetch, &[TITLE], &request).await?;
        if answer.is_challenge() {
            return Err(Failure::rate_limited(None));
        }
        if !answer.status.is_success() {
            let problem = answer.json::<Problem>().unwrap_or_default();
            return problem.reading(answer.status, &answer);
        }
        let Pages { results } = answer.json()?;
        match results.into_iter().next() {
            Some(Page {
                error: Some(problem),
                ..
            }) => {
                let status = problem
                    .status
                    .and_then(|status| StatusCode::from_u16(status).ok())
                    .unwrap_or(answer.status);
                problem.reading(status, &answer)
            }
            Some(Page {
                content: Some(content),
                title,
                truncated,
                ..
            }) => Ok(Some(Reading::Copy(PageCopy::new(
                title.as_deref(),
                content,
                truncated,
            )))),
            Some(Page { .. }) | None => Err(Failure::unreadable()),
        }
    }
}

impl Route<str, Vec<Hit>> for Keenable {
    fn name(&self) -> &'static str {
        "keenable"
    }

    fn attempt<'a>(&'a self, query: &'a str) -> BoxFuture<'a, Result<Option<Vec<Hit>>, Failure>> {
        Box::pin(async move { self.search(query).await.map(hit::found) })
    }
}

impl Route<Url, Reading> for Keenable {
    fn name(&self) -> &'static str {
        "keenable reader"
    }

    fn attempt<'a>(&'a self, url: &'a Url) -> BoxFuture<'a, Result<Option<Reading>, Failure>> {
        Box::pin(self.read(url))
    }
}

/// Where Keenable takes a page from.
#[derive(Clone, Copy)]
enum Retrieval {
    /// Its indexed copy, or the page itself when it has none.
    Indexed,
    /// The page itself, now.
    Live,
}

/// The part of a search answer that is read. Anything else, such as a generated answer, is not.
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

/// A fetch's answer: one entry for the one URL asked for.
#[derive(Deserialize)]
struct Pages {
    results: Vec<Page>,
}

/// The page, or why there is none.
#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    truncated: bool,
    #[serde(default)]
    error: Option<Problem>,
}

/// An error as Keenable sends one, for a whole call or for the page of a fetch.
#[derive(Deserialize, Default)]
struct Problem {
    /// The HTTP status of a page's error. A whole call's is the status of the answer.
    #[serde(default)]
    status: Option<u16>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    retry_after_seconds: Option<u64>,
    /// The rate limit that was hit, on a 429 from one of Keenable's own limits.
    #[serde(default)]
    limit: Option<Limit>,
}

#[derive(Deserialize)]
struct Limit {
    resets_at: jiff::Timestamp,
}

impl Problem {
    /// What the problem means for a read: the page is gone, Keenable could not get it, or
    /// Keenable itself failed.
    fn reading(&self, status: StatusCode, answer: &Answer) -> Result<Option<Reading>, Failure> {
        match self.code.as_deref() {
            Some("page_not_found") => Ok(Some(Reading::Gone(StatusCode::NOT_FOUND))),
            // The page or its site refused Keenable, which says nothing about the next page.
            Some(code) if is_about_the_page(code) => Ok(None),
            _ if status == StatusCode::TOO_MANY_REQUESTS => {
                Err(Failure::rate_limited(self.block_end(answer)))
            }
            _ if status.is_server_error() => Err(Failure::down()),
            _ => Err(Failure::refused()),
        }
    }

    /// When the block Keenable put on us ends: the latest of what `Retry-After`, the error and
    /// the `resets_at` of the limit say. An hourly limit goes on answering 429 until
    /// `resets_at`.
    fn block_end(&self, answer: &Answer) -> Option<Duration> {
        let resets_at = self.limit.as_ref().and_then(|limit| {
            let left = limit.resets_at.duration_since(jiff::Timestamp::now());
            Duration::try_from(left).ok()
        });
        let stated = self.retry_after_seconds.map(Duration::from_secs);
        answer.retry_after().max(stated).max(resets_at)
    }
}

/// Whether an error `code` is about the page fetched, not about Keenable or its caller.
fn is_about_the_page(code: &str) -> bool {
    code.starts_with("target_")
        || matches!(
            code,
            "content_not_extracted" | "public_domain_requires_api_key" | "private_url_not_allowed"
        )
}
