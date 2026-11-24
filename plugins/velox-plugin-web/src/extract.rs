//! What the plugin takes out of a page or a PDF: Markdown for the one, text for the other.
//!
//! Both parse untrusted input and take real CPU, so they run on a blocking thread. They are
//! the only code that knows the libraries behind them.

use dom_query::Document;
use dom_smoothie::{Config, Readability, TextMode};
use pdf_oxide::PdfDocument;
use reqwest::Url;

use crate::challenge;
use crate::error::ReadError;
use crate::limits::MIN_HTML_CHARS;

/// Elements that carry no text a reader would want, when a whole page is turned into Markdown.
const NOT_TEXT: &[&str] = &[
    "head", "script", "style", "noscript", "template", "svg", "iframe",
];

/// Separates two pages in what a PDF extractor returns.
const FORM_FEED: char = '\u{c}';

/// The readable Markdown of the HTML page found at `page`, or why there is none: a bot check
/// was served, or the page has next to no text.
pub(crate) async fn markdown(html: String, page: Url) -> Result<String, ReadError> {
    on_a_blocking_thread("page", move || readable(&html, &page)).await?
}

/// The text of a PDF, page after page, or why there is none: it cannot be parsed, or it is a
/// scan.
pub(crate) async fn pdf_text(bytes: Vec<u8>) -> Result<String, ReadError> {
    on_a_blocking_thread("PDF", move || text_layer(bytes)).await?
}

async fn on_a_blocking_thread<T: Send + 'static>(
    what: &'static str,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ReadError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| ReadError::Unreadable {
            what,
            cause: "the extractor failed on it".to_owned(),
        })
}

fn readable(html: &str, page: &Url) -> Result<String, ReadError> {
    let article = Article::of(html, page);
    if article.is_substantial() {
        Ok(article.into_markdown())
    } else if challenge::in_html(html) {
        Err(ReadError::Challenge)
    } else {
        Err(ReadError::Incomplete)
    }
}

/// The Markdown of a page, and the title it goes under.
struct Article {
    title: String,
    markdown: String,
}

impl Article {
    /// The main content of the page when there is enough of it to be told apart from the rest.
    /// Otherwise the whole page, which holds the main content and more: a thin page that
    /// Readability cannot make sense of is still read, and left to the floor to judge.
    fn of(html: &str, page: &Url) -> Self {
        Self::main_content(html, page)
            .filter(Self::is_substantial)
            .unwrap_or_else(|| Self::whole_page(html))
    }

    /// What a reader would call the article: the page without its navigation, sidebars and
    /// footers. `None` when the page has no part that stands out as one.
    fn main_content(html: &str, page: &Url) -> Option<Self> {
        let config = Config {
            text_mode: TextMode::Markdown,
            ..Config::default()
        };
        let article = Readability::new(html, Some(page.as_str()), Some(config))
            .ok()?
            .parse()
            .ok()?;
        Some(Self {
            title: article.title,
            markdown: article.text_content.to_string(),
        })
    }

    fn whole_page(html: &str) -> Self {
        let document = Document::from(html);
        Self {
            title: document.select("title").text().trim().to_owned(),
            markdown: document.md(Some(NOT_TEXT)).to_string(),
        }
    }

    fn length(&self) -> usize {
        self.markdown.trim().chars().count()
    }

    fn is_substantial(&self) -> bool {
        self.length() >= MIN_HTML_CHARS
    }

    /// The Markdown under its title, unless the page already has it as a heading.
    fn into_markdown(self) -> String {
        under_title(&self.title, self.markdown)
    }
}

/// `markdown` under the heading `title`, unless it has that heading already or `title` is empty.
pub(crate) fn under_title(title: &str, markdown: String) -> String {
    let heading = format!("# {title}");
    if title.is_empty() || markdown.lines().any(|line| line == heading) {
        markdown
    } else {
        format!("{heading}\n\n{markdown}")
    }
}

fn text_layer(bytes: Vec<u8>) -> Result<String, ReadError> {
    let unreadable = |error: pdf_oxide::Error| ReadError::Unreadable {
        what: "PDF",
        cause: error.to_string(),
    };
    let text = PdfDocument::from_bytes(bytes)
        .and_then(|document| document.extract_all_text())
        .map_err(unreadable)?;
    if text.trim().is_empty() {
        return Err(ReadError::NoTextLayer);
    }
    Ok(text.replace(FORM_FEED, "\n\n"))
}
