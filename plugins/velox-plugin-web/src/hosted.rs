//! The hosted readers: vendors that fetch and extract a public page, asked in turn when reading
//! it directly came back blocked or next to empty. The model never learns which one read it.

use std::sync::Arc;

use reqwest::{StatusCode, Url};
use tokio::time::Instant;

use crate::chain::{Chain, Outcome, Route};
use crate::cooldown::Cooldowns;
use crate::error::Fallback;
use crate::extract;
use crate::gate::Gate;
use crate::limits::{MIN_HTML_CHARS, READER_ATTEMPT_TIMEOUT};
use crate::network::{Network, Resolver};
use crate::vendor::Clients;

/// A hosted reader's copy of a page.
pub(crate) struct PageCopy {
    /// Empty when the page has none.
    title: String,
    text: String,
    /// Whether the reader cut the page short.
    truncated: bool,
}

impl PageCopy {
    /// The `text` of a page called `title`, which the reader cut short when `truncated`.
    pub(crate) fn new(title: Option<&str>, text: String, truncated: bool) -> Self {
        Self {
            title: title.unwrap_or_default().trim().to_owned(),
            text,
            truncated,
        }
    }

    /// Whether there is enough of the page to count as read, by the floor a direct read of an
    /// HTML page is held to.
    pub(crate) fn is_complete(&self) -> bool {
        self.text.trim().chars().count() >= MIN_HTML_CHARS
    }

    pub(crate) fn truncated(&self) -> bool {
        self.truncated
    }

    /// The page as Markdown under its title, the way a direct read gives it.
    pub(crate) fn into_markdown(self) -> String {
        extract::under_title(&self.title, self.text)
    }
}

/// What a hosted reader made of a page.
pub(crate) enum Reading {
    Copy(PageCopy),
    /// The page's own server says it is gone, with this status.
    Gone(StatusCode),
}

impl Reading {
    /// This reading, unless it is a copy with next to nothing in it, which is no answer.
    pub(crate) fn complete(self) -> Option<Self> {
        match self {
            Self::Copy(copy) if !copy.is_complete() => None,
            reading @ (Self::Copy(_) | Self::Gone(_)) => Some(reading),
        }
    }
}

/// Why no hosted reader gave a copy of a page.
pub(crate) enum Unread {
    /// The page is not on the public internet, so it is not handed to any.
    NotPublic,
    /// A reader found the page gone, with this status.
    Gone(StatusCode),
    /// No reader could read it.
    Failed(Fallback),
}

pub(crate) struct Readers {
    chain: Chain<Url, Reading>,
    gate: Gate,
    resolver: Arc<dyn Resolver>,
}

impl Readers {
    /// The readers in order: Keenable, then Parallel, then Exa.
    pub(crate) fn new(
        clients: &Clients,
        gate: &Gate,
        network: &Network,
        cooldowns: Arc<Cooldowns>,
    ) -> Self {
        let readers: Vec<Box<dyn Route<Url, Reading>>> = vec![
            Box::new(clients.keenable.clone()),
            Box::new(clients.parallel.clone()),
            Box::new(clients.exa.clone()),
        ];
        Self {
            chain: Chain::new(readers, cooldowns, READER_ATTEMPT_TIMEOUT),
            gate: gate.clone(),
            resolver: Arc::clone(&network.resolver),
        }
    }

    /// A copy of the page at `url` by `deadline`, from the first reader that has one. Only a
    /// URL on the public internet is handed to a reader.
    pub(crate) async fn read(&self, url: &Url, deadline: Instant) -> Result<PageCopy, Unread> {
        let is_public = self.gate.is_public_url(url, &*self.resolver);
        if !tokio::time::timeout_at(deadline, is_public)
            .await
            .unwrap_or(false)
        {
            return Err(Unread::NotPublic);
        }
        match self.chain.run(url, deadline).await {
            Outcome::Found {
                answer: Reading::Copy(copy),
                ..
            } => Ok(copy),
            Outcome::Found {
                answer: Reading::Gone(status),
                ..
            } => Err(Unread::Gone(status)),
            Outcome::Nothing => Err(Unread::Failed(Fallback::Nothing)),
            Outcome::Failed(class) => Err(Unread::Failed(Fallback::Failed(class))),
            Outcome::Cooling(left) => Err(Unread::Failed(Fallback::Cooling(left))),
        }
    }
}
