//! HTML pages: the readable Markdown of a page, and the pages that have none.

use super::*;

/// A page read from an origin that served it, and the stored copy of what came back.
struct Read {
    /// Where the origin is: the base of the links in the page.
    base: String,
    result: ToolResult,
    /// Holds the stored page for as long as the test looks at it.
    _session: tempfile::TempDir,
}

impl Read {
    /// The whole stored file, which holds everything the reply cut short.
    fn stored(&self) -> String {
        std::fs::read_to_string(stored_path(&self.result)).unwrap()
    }

    /// Checks that each of `keeps` is in the stored page and none of `drops` is. A `{base}` in
    /// what is kept stands for the origin the page was read from.
    fn assert_keeps_and_drops(&self, keeps: &[&str], drops: &[&str]) {
        let stored = self.stored();
        for kept in keeps {
            let kept = kept.replace("{base}", &self.base);
            assert!(stored.contains(&kept), "lost {kept:?} from:\n{stored}");
        }
        for dropped in drops {
            assert!(!stored.contains(dropped), "kept {dropped:?} in:\n{stored}");
        }
    }
}

async fn read_served(transport: Transport, content_type: &str, body: Vec<u8>) -> Read {
    let (dir, file) = session();
    let server = origin(content_type, body).await;
    let web = Web::start(transport, &Host::saved_at(&file), loopback()).await;
    let result = web.read(&page(&server)).await;
    assert!(!result.is_error, "{}", result.text());
    Read {
        base: server.uri(),
        result,
        _session: dir,
    }
}

async fn read_fixture(transport: Transport, name: &str) -> Read {
    read_served(transport, "text/html; charset=utf-8", fixture(name)).await
}

/// What reading a page answered with `response` says, which is an error.
async fn refusal(transport: Transport, response: ResponseTemplate) -> String {
    let (_dir, file) = session();
    let server = MockServer::start().await;
    serve(&server, "/page", response).await;
    let web = Web::start(transport, &Host::saved_at(&file), loopback()).await;
    let result = web.read(&page(&server)).await;
    assert!(result.is_error, "{}", result.text());
    result.text()
}

over_both_transports! {
    async fn an_article_keeps_its_content_and_drops_what_surrounds_it(transport) {
        let read = read_fixture(transport, "article.html").await;

        read.assert_keeps_and_drops(
            &[
                "# Why we moved our build cache to the edge",
                "## The problem with one big cache",
                "the median restore time in Frankfurt was **41 seconds**, while in Virginia it was *6 seconds*.",
                "> If your cache is slower than your compiler, you do not have a cache.",
                "- Chunks are keyed by the hash of their contents, so identical files are stored once.",
                "[the cache design document]({base}/docs/cache-design)",
                "[fennel-eng/cache-bench](https://github.com/fennel-eng/cache-bench)",
                "Total CI minutes fell by 48 percent",
            ],
            &[
                "Accept all cookies",
                "Careers",
                "Subscribe to updates",
                "Related posts",
                "Hunting flaky tests",
                "Join 12,000 engineers",
                "Terms of service",
            ],
        );
    }

    async fn a_docs_page_keeps_its_text_and_drops_the_sidebar_and_bars(transport) {
        let read = read_fixture(transport, "docs.html").await;

        read.assert_keeps_and_drops(
            &[
                "## Site settings",
                "Quill reads its settings from a file named `quill.toml`",
                "**Note:** when `base_url` ends without a trailing slash",
                "### Incremental builds",
                "[command line reference]({base}/docs/reference/cli)",
            ],
            &[
                "Migrating from v1",
                "Deploying",
                "Sign in",
                "Search the docs",
                "Released under the MIT license",
            ],
        );
    }

    async fn tables_stay_tables(transport) {
        let read = read_fixture(transport, "table.html").await;

        read.assert_keeps_and_drops(
            &[
                "| Engine | Reads per second | Writes per second | Disk size |",
                "| Alder | 1,420,000 | 212,000 | 1.9 GB |",
                "| Dogwood | 610,000 | 402,000 | 3.1 GB |",
                "| Engine | p50 | p99 |",
                "| Dogwood | 12 | 95 |",
                "[our data page](https://example.org/datum/spring-2026.csv)",
            ],
            &["Advertise", "Newsletter", "reader supported"],
        );
    }

    async fn code_blocks_keep_their_indentation_and_their_angle_brackets(transport) {
        let read = read_fixture(transport, "code.html").await;

        read.assert_keeps_and_drops(
            &[
                "```\n#[derive(Debug, Deserialize)]\n#[serde(deny_unknown_fields)]\nstruct Config {\n    name: String,\n    retries: Option<u32>,\n    paths: Vec<PathBuf>,\n}\n```",
                "fn load(path: &Path) -> Result<Config, LoadError> {\n    let text = fs::read_to_string(path).map_err(LoadError::Read)?;",
                "Marking it `deny_unknown_fields` makes a misspelled key an error",
                "[example repository](https://github.com/rustacean-notes/config-example)",
            ],
            &["Archive", "compiled by machine"],
        );
    }

    async fn a_thread_keeps_its_posts_and_drops_the_forum_around_them(transport) {
        let read = read_fixture(transport, "listing.html").await;

        read.assert_keeps_and_drops(
            &[
                "A mirror is not a backup, I know.",
                "Use restic to an object storage bucket.",
                "A backup you have never restored is a hope, not a backup.",
                "put a calendar reminder in for the quarterly restore test",
            ],
            &["Sponsored", "Get 20% off", "Hardware", "Log in", "Guidelines"],
        );
    }

    async fn a_page_in_a_charset_the_server_declares_is_decoded(transport) {
        let read = read_served(
            transport,
            "text/html; charset=windows-1251",
            fixture("charset.html"),
        )
        .await;

        read.assert_keeps_and_drops(
            &[
                "# Как мы ускорили сборку проекта вдвое",
                "## Что мы измерили",
                "ночные сбои из-за таймаутов исчезли совсем",
            ],
            &["Подписаться на рассылку", "Политика конфиденциальности"],
        );
    }

    async fn a_page_in_a_charset_only_its_markup_declares_is_decoded(transport) {
        let read = read_served(transport, "text/html", fixture("charset.html")).await;

        read.assert_keeps_and_drops(&["ночные сбои из-за таймаутов исчезли совсем"], &["\u{fffd}"]);
    }

    async fn an_xhtml_page_is_read_like_an_html_one(transport) {
        let read = read_served(transport, "application/xhtml+xml", fixture("article.html")).await;

        read.assert_keeps_and_drops(&["## The problem with one big cache"], &["Accept all cookies"]);
    }

    async fn a_short_page_that_has_enough_text_is_read_whole(transport) {
        let paragraph = "A short page is still a page. ".repeat(10);
        let html = format!("<html><head><title>Notice</title></head><body><p>{paragraph}</p></body></html>");

        let read = read_served(transport, "text/html", html.into_bytes()).await;

        read.assert_keeps_and_drops(&["# Notice", "A short page is still a page."], &[]);
    }

    async fn an_article_that_talks_about_bot_checks_is_still_an_article(transport) {
        let paragraph = "Some sites answer a robot with a page that says Just a moment... \
            and then asks it to verify you are human. This post explains why. ".repeat(4);
        let html = format!("<html><head><title>On bot checks</title></head><body><article><p>{paragraph}</p></article></body></html>");

        let read = read_served(transport, "text/html", html.into_bytes()).await;

        read.assert_keeps_and_drops(&["explains why"], &[]);
    }

    async fn a_page_a_script_fills_in_is_reported_as_incomplete(transport) {
        let (_dir, file) = session();
        let server = origin("text/html", fixture("shell.html")).await;
        let web = Web::start(transport, &Host::saved_at(&file), loopback()).await;

        let result = web.read(&page(&server)).await;

        assert!(result.is_error);
        assert!(result.text().contains("almost no text"), "{}", result.text());
        assert!(result.text().contains("JavaScript"), "{}", result.text());
        assert!(!file.with_extension("web").exists(), "an empty page was stored");
    }

    async fn an_interstitial_is_reported_as_a_bot_check(transport) {
        let html = "<html><head><title>Just a moment...</title></head><body>\
            <h1>example.com</h1><p>Verify you are human by completing the action below.</p>\
            <script src=\"/cdn-cgi/challenge-platform/h/b/orchestrate/chl_page/v1\"></script>\
            </body></html>";

        let said = refusal(
            transport,
            ResponseTemplate::new(200).set_body_raw(html, "text/html"),
        )
        .await;

        assert!(said.contains("bot check"), "{said}");
        assert!(said.contains("blocked"), "{said}");
    }

    async fn a_challenge_header_is_a_bot_check_whatever_the_status(transport) {
        for status in [200, 403, 503] {
            let said = refusal(
                transport,
                ResponseTemplate::new(status)
                    .insert_header("cf-mitigated", "challenge")
                    .set_body_raw("<p>nothing to see</p>", "text/html"),
            )
            .await;

            assert!(said.contains("bot check"), "{status}: {said}");
        }
    }

    async fn short_text_and_json_are_returned_as_they_are(transport) {
        for (content_type, body) in [("text/plain", "ok"), ("application/json", "{\"ok\":true}")] {
            let read = read_served(transport, content_type, body.as_bytes().to_vec()).await;

            assert_eq!(head_of(&read.result.text()), [body], "{content_type}");
        }
    }
}
