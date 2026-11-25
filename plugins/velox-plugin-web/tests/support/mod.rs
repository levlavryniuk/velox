//! What the tests of both tools share: the part of the Core the plugin sees, names that resolve
//! to whatever a test needs, and the vendors' ways of answering.
//!
//! The live tests take only `host` and `mcp`, by path: the rest would be dead code there.

mod host;
mod mcp;

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use velox_plugin_web::Resolver;
use velox_sdk::{BoxFuture, DisplayRequest, Plugin};

pub(crate) use crate::support::host::{Host, initialize, session};
pub(crate) use crate::support::mcp::{mcp, mcp_text};

impl Host {
    pub(crate) fn without_files(session_file: &Path) -> Arc<Self> {
        Self::new(Some(session_file), vec!["web"])
    }
}

/// Answers the names it was given, and nothing else.
#[derive(Default, Clone)]
pub(crate) struct Names(HashMap<&'static str, Vec<IpAddr>>);

impl Names {
    pub(crate) fn with(mut self, host: &'static str, addresses: &[&str]) -> Self {
        self.0
            .insert(host, addresses.iter().map(|a| a.parse().unwrap()).collect());
        self
    }
}

impl Resolver for Names {
    fn resolve<'a>(&'a self, host: &'a str) -> BoxFuture<'a, std::io::Result<Vec<IpAddr>>> {
        Box::pin(async move {
            self.0
                .get(host)
                .cloned()
                .ok_or_else(|| std::io::Error::other(format!("no such host: {host}")))
        })
    }
}

/// The config that lets the plugin reach servers on loopback.
pub(crate) fn loopback() -> Value {
    json!({ "allow_private": ["127.0.0.1"] })
}

/// Moves the clock the plugin goes by on by `by`, as if that much time had passed, and lets it
/// run on in real time again.
pub(crate) async fn later(by: std::time::Duration) {
    tokio::time::pause();
    tokio::time::advance(by).await;
    tokio::time::resume();
}

/// Fails when `text` names one of the vendors.
pub(crate) fn names_no_vendor(text: &str) {
    let text = text.to_lowercase();
    let mut words = text.split(|c: char| !c.is_alphanumeric());
    assert!(
        !words.any(|word| ["keenable", "exa", "parallel"].contains(&word)),
        "a vendor is named: {text}"
    );
}

/// What the card shows for `request`, line by line, or `None` when it leaves it to the
/// front-end.
pub(crate) async fn lines(
    plugin: &Arc<dyn Plugin>,
    request: DisplayRequest,
) -> Option<Vec<String>> {
    let answers = plugin.display(vec![request]).await;
    answers.into_iter().next().unwrap().map(|lines| {
        lines
            .into_iter()
            .map(|line| {
                line.spans
                    .into_iter()
                    .map(|span| span.text)
                    .collect::<String>()
            })
            .collect()
    })
}
