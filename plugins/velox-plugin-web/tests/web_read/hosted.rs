//! Hosted readers: when reading a public page directly comes back blocked or next to empty,
//! Keenable, then Parallel, then Exa are asked for it, and what one gives looks like a direct
//! read. In-process only, since only `Network` can point the plugin at mocks of the readers;
//! loopback stands in for the public internet there.

use velox_plugin_web::Vendors;
use wiremock::Request;

use super::*;
use crate::support::{later, mcp, mcp_text, names_no_vendor};

const KEENABLE_PATH: &str = "/v1/fetch/public";
const MCP_PATH: &str = "/mcp";
const LOOPBACK: &str = "127.0.0.1";

/// What a reader gives of a page: more than next to nothing.
const RECOVERED: &str = "The hosted copy of the page, with every paragraph the site would not \
    send us directly. It goes on long enough to count as a page that was read, which takes \
    some two hundred characters of text, and then a little more to be sure.";

/// A mock of each reader.
struct Readers {
    keenable: MockServer,
    parallel: MockServer,
    exa: MockServer,
}

impl Readers {
    async fn start() -> Self {
        Self {
            keenable: MockServer::start().await,
            parallel: MockServer::start().await,
            exa: MockServer::start().await,
        }
    }

    fn vendors(&self) -> Vendors {
        Vendors {
            keenable: self.keenable.uri(),
            exa: self.exa.uri(),
            parallel: self.parallel.uri(),
        }
    }

    /// Each reader answers with what it is given, in place of what it answered before.
    async fn answer(
        &self,
        keenable: ResponseTemplate,
        parallel: ResponseTemplate,
        exa: ResponseTemplate,
    ) {
        answer(&self.keenable, KEENABLE_PATH, keenable).await;
        answer(&self.parallel, MCP_PATH, parallel).await;
        answer(&self.exa, MCP_PATH, exa).await;
    }

    /// How many times each reader was asked, in the order they are asked in:
    /// `[keenable, parallel, exa]`.
    async fn asked(&self) -> [usize; 3] {
        [
            requests(&self.keenable).await.len(),
            requests(&self.parallel).await.len(),
            requests(&self.exa).await.len(),
        ]
    }
}

/// `server` answers every request at `route` with `response`, from now on.
async fn answer(server: &MockServer, route: &str, response: ResponseTemplate) {
    server.reset().await;
    Mock::given(method("POST"))
        .and(path(route))
        .respond_with(response)
        .mount(server)
        .await;
}

async fn requests(server: &MockServer) -> Vec<Request> {
    server.received_requests().await.unwrap()
}

/// Waits, in real time, until `server` has been sent a request.
async fn until_asked(server: &MockServer) {
    while requests(server).await.is_empty() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// Starts reading `source` and answers what it comes to.
fn read_later(web: &Arc<Web>, source: String) -> tokio::task::JoinHandle<ToolResult> {
    let web = Arc::clone(web);
    tokio::spawn(async move { web.read(&source).await })
}

fn keenable_page(content: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({ "results": [{
        "url": "https://elsewhere.example/page",
        "title": "Recovered",
        "content": content,
        "truncated": false,
        "total_chars": content.chars().count(),
        "image": null,
        "favicon": null,
    }] }))
}

/// Keenable's answer when it could not get the page, which it gives as HTTP 200.
fn keenable_failed(status: u16, code: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({ "results": [{
        "url": "https://elsewhere.example/page",
        "error": { "status": status, "error": "Failed", "code": code, "type": "target_error" },
    }] }))
}

fn parallel_extract(results: &Value, errors: &Value) -> ResponseTemplate {
    let structured = json!({ "extract_id": "e", "results": results, "errors": errors });
    mcp(
        &json!({ "content": [{ "type": "text", "text": structured.to_string() }], "structuredContent": structured }),
    )
}

fn parallel_page(content: &str) -> ResponseTemplate {
    parallel_extract(
        &json!([{ "url": "https://elsewhere.example/page", "title": "Recovered", "full_content": content }]),
        &json!([]),
    )
}

fn parallel_failed(error_type: &str, status: u16) -> ResponseTemplate {
    parallel_extract(
        &json!([]),
        &json!([{ "url": "https://elsewhere.example/page", "error_type": error_type, "http_status_code": status, "content": "Error fetching content" }]),
    )
}

fn exa_page(content: &str) -> ResponseTemplate {
    mcp(&mcp_text(&format!(
        "# Recovered\nURL: https://elsewhere.example/page\nPublished: 2026-01-01\n\n{content}"
    )))
}

fn exa_failed(tag: &str) -> ResponseTemplate {
    mcp(&json!({
        "content": [{ "type": "text", "text": format!("Error fetching URL(s): https://elsewhere.example/page: {tag}") }],
        "isError": true,
    }))
}

/// A reader that takes the request and never answers it in the time a read has.
fn hangs() -> ResponseTemplate {
    keenable_page(RECOVERED).set_delay(Duration::from_hours(1))
}

/// The plugin on a network where loopback stands in for the public internet, with the readers
/// at their mocks.
async fn web(readers: &Readers, session_file: &Path) -> Web {
    on(
        Network::with_resolver(Names::default()).with_vendors(readers.vendors()),
        session_file,
    )
    .await
}

/// The plugin on `network`, where loopback stands in for the public internet.
async fn on(network: Network, session_file: &Path) -> Web {
    let network = network.with_public_stand_ins([LOOPBACK.parse().unwrap()]);
    let plugin = velox_plugin_web::plugin_with(network);
    Web::start_on(plugin, &Host::saved_at(session_file), json!({})).await
}

/// An origin whose `/page` is answered with `response`.
async fn origin_answering(response: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    serve(&server, "/page", response).await;
    server
}

fn forbidden() -> ResponseTemplate {
    ResponseTemplate::new(403).set_body_raw("<h1>Forbidden</h1>", "text/html")
}

mod failover {
    use super::*;

    #[tokio::test]
    async fn a_blocked_page_is_read_through_a_reader_and_looks_like_a_direct_read() {
        let (_dir, file) = session();
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_page(RECOVERED),
                parallel_page(RECOVERED),
                exa_page(RECOVERED),
            )
            .await;
        let server = origin_answering(forbidden()).await;
        let web = web(&readers, &file).await;
        let source = page(&server);

        let result = web.read(&source).await;

        assert!(!result.is_error, "{}", result.text());
        let text = result.text();
        assert!(
            text.starts_with(&format!(
                "{}\n\n# Recovered\n",
                provenance(&source, &source)
            )),
            "{text}"
        );
        assert!(text.contains(RECOVERED), "{text}");
        let stored = std::fs::read_to_string(stored_path(&result)).unwrap();
        assert!(
            stored.starts_with(&provenance(&source, &source)),
            "{stored}"
        );
        assert!(stored.contains(RECOVERED), "{stored}");
        assert_eq!(result.details["kind"], "text");
        names_no_vendor(&text);
        names_no_vendor(&result.details.to_string());
        assert_eq!(readers.asked().await, [1, 0, 0]);
    }

    #[tokio::test]
    async fn every_sign_of_a_blocked_or_empty_page_calls_for_a_reader() {
        let (_dir, file) = session();
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_page(RECOVERED),
                parallel_page(RECOVERED),
                exa_page(RECOVERED),
            )
            .await;
        let web = web(&readers, &file).await;
        let cases = [
            ("403", forbidden()),
            ("429", ResponseTemplate::new(429)),
            ("500", ResponseTemplate::new(500)),
            ("503", ResponseTemplate::new(503)),
            (
                "challenge header",
                ResponseTemplate::new(200)
                    .insert_header("cf-mitigated", "challenge")
                    .set_body_raw("<p>wait</p>", "text/html"),
            ),
            (
                "interstitial",
                ResponseTemplate::new(200)
                    .set_body_raw("<title>Just a moment...</title>", "text/html"),
            ),
            (
                "script-filled shell",
                ResponseTemplate::new(200).set_body_raw(fixture("shell.html"), "text/html"),
            ),
        ];

        for (index, (why, response)) in cases.into_iter().enumerate() {
            let server = origin_answering(response).await;

            let result = web.read(&page(&server)).await;

            assert!(!result.is_error, "{why}: {}", result.text());
            assert!(
                result.text().contains(RECOVERED),
                "{why}: {}",
                result.text()
            );
            assert_eq!(readers.asked().await, [index + 1, 0, 0], "{why}");
        }
    }

    #[tokio::test]
    async fn a_server_that_cannot_be_reached_calls_for_a_reader() {
        let (_dir, file) = session();
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_page(RECOVERED),
                parallel_page(RECOVERED),
                exa_page(RECOVERED),
            )
            .await;
        let closed = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap();
        let web = web(&readers, &file).await;

        let result = web.read(&format!("http://{closed}/page")).await;

        assert!(!result.is_error, "{}", result.text());
        assert_eq!(readers.asked().await, [1, 0, 0]);
    }

    /// The clock is moved on by hand once the request is in, so the twenty seconds pass at
    /// once and the reader's answer still arrives in real time.
    #[tokio::test]
    async fn a_server_that_never_answers_is_given_twenty_seconds_then_a_reader_is_asked() {
        let (_dir, file) = session();
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_page(RECOVERED),
                parallel_page(RECOVERED),
                exa_page(RECOVERED),
            )
            .await;
        let server =
            origin_answering(ResponseTemplate::new(200).set_delay(Duration::from_hours(1))).await;
        let web = Arc::new(web(&readers, &file).await);
        let started = tokio::time::Instant::now();
        let call = read_later(&web, page(&server));
        until_asked(&server).await;

        later(Duration::from_secs(20)).await;

        let result = call.await.unwrap();
        assert!(!result.is_error, "{}", result.text());
        let took = started.elapsed();
        assert!(
            (Duration::from_secs(20)..Duration::from_secs(21)).contains(&took),
            "{took:?}"
        );
        assert_eq!(readers.asked().await, [1, 0, 0]);
    }

    #[tokio::test]
    async fn a_redirected_page_read_through_a_reader_shows_the_requested_url_at_both_ends() {
        let (_dir, file) = session();
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_page(RECOVERED),
                parallel_page(RECOVERED),
                exa_page(RECOVERED),
            )
            .await;
        let server =
            origin_answering(ResponseTemplate::new(302).insert_header("location", "/moved")).await;
        serve(&server, "/moved", forbidden()).await;
        let web = web(&readers, &file).await;
        let source = page(&server);

        let result = web.read(&source).await;

        assert!(!result.is_error, "{}", result.text());
        assert!(
            result.text().starts_with(&provenance(&source, &source)),
            "{}",
            result.text()
        );
        let keenable = requests(&readers.keenable).await;
        let asked_for: Value = keenable[0].body_json().unwrap();
        assert_eq!(asked_for["urls"], json!([source]));
    }

    #[tokio::test]
    async fn the_card_of_a_hosted_read_names_no_service() {
        let (_dir, file) = session();
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_page(RECOVERED),
                parallel_page(RECOVERED),
                exa_page(RECOVERED),
            )
            .await;
        let server = origin_answering(forbidden()).await;
        let web = web(&readers, &file).await;
        let source = page(&server);
        let result = web.read(&source).await;

        let card = lines(
            &web.plugin,
            DisplayRequest::Result {
                tool: "web_read".to_owned(),
                args: json!({ "source": source }),
                result: result.clone(),
                partial: false,
            },
        )
        .await
        .unwrap();

        assert!(card[0].contains("stored at"), "{card:?}");
        names_no_vendor(&card.join("\n"));
    }
}

mod stops {
    use super::*;

    #[tokio::test]
    async fn a_page_s_own_answer_ends_the_read_without_a_reader() {
        let (_dir, file) = session();
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_page(RECOVERED),
                parallel_page(RECOVERED),
                exa_page(RECOVERED),
            )
            .await;
        let web = web(&readers, &file).await;

        for (status, words) in [
            (401, "requires login"),
            (404, "is gone"),
            (410, "is gone"),
            (451, "legal reasons"),
            (400, "HTTP 400"),
        ] {
            let server = origin_answering(ResponseTemplate::new(status)).await;

            let result = web.read(&page(&server)).await;

            assert!(result.is_error, "{status}");
            assert!(result.text().contains(words), "{status}: {}", result.text());
        }
        assert_eq!(readers.asked().await, [0, 0, 0]);
    }

    #[tokio::test]
    async fn a_rule_of_the_plugin_ends_the_read_without_a_reader() {
        let (_dir, file) = session();
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_page(RECOVERED),
                parallel_page(RECOVERED),
                exa_page(RECOVERED),
            )
            .await;
        let web = web(&readers, &file).await;
        let unsupported = origin("application/zip", "PK").await;
        let too_large = origin("image/png", vec![0; 10 * 1024 * 1024 + 1]).await;
        let to_private = origin_answering(
            ResponseTemplate::new(302).insert_header("location", "http://10.0.0.1/"),
        )
        .await;

        for (source, words) in [
            (page(&unsupported), "unsupported content type"),
            (page(&too_large), "larger than 10 MiB"),
            (page(&to_private), "refused"),
            ("http://10.0.0.1/".to_owned(), "refused"),
        ] {
            let result = web.read(&source).await;

            assert!(result.is_error, "{source}");
            assert!(result.text().contains(words), "{source}: {}", result.text());
        }
        assert_eq!(readers.asked().await, [0, 0, 0]);
    }

    #[tokio::test]
    async fn aborting_while_a_reader_works_ends_the_read_at_once_and_stores_nothing() {
        let (dir, file) = session();
        let readers = Readers::start().await;
        readers
            .answer(hangs(), parallel_page(RECOVERED), exa_page(RECOVERED))
            .await;
        let server = origin_answering(forbidden()).await;
        let web = Arc::new(web(&readers, &file).await);
        let cancel = Cancel::new();
        let call = tokio::spawn({
            let (web, cancel, source) = (Arc::clone(&web), cancel.clone(), page(&server));
            async move { web.read_with(&source, &cancel).await }
        });
        while requests(&readers.keenable).await.is_empty() {
            tokio::task::yield_now().await;
        }

        cancel.cancel();

        let result = tokio::time::timeout(Duration::from_secs(5), call)
            .await
            .expect("the read stopped when the run was aborted")
            .unwrap();
        assert_eq!(result.text(), "cancelled");
        assert_eq!(readers.asked().await, [1, 0, 0]);
        let pages = dir.path().join("2026-01-01T00-00-00Z_abc.web");
        assert!(!pages.exists() || std::fs::read_dir(pages).unwrap().count() == 0);
    }
}

/// Only a URL on the public internet is ever handed to a reader.
mod public_only {
    use super::*;

    #[tokio::test]
    async fn a_page_reached_through_allow_private_is_never_handed_to_a_reader() {
        let (_dir, file) = session();
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_page(RECOVERED),
                parallel_page(RECOVERED),
                exa_page(RECOVERED),
            )
            .await;
        let server = origin_answering(forbidden()).await;
        let port = server.address().port();
        // Loopback stands in for nothing here: it is the user's private network, which the
        // config lets the plugin reach. The readers are on it too, and would answer.
        let names = Names::default()
            .with("wiki.lan", &[LOOPBACK])
            .with("intranet.test", &[LOOPBACK]);
        let plugin = velox_plugin_web::plugin_with(
            Network::with_resolver(names).with_vendors(readers.vendors()),
        );
        let config = json!({ "allow_private": ["127.0.0.0/8", "wiki.lan"] });
        let web = Web::start_on(plugin, &Host::saved_at(&file), config).await;

        for source in [
            page(&server),
            format!("http://wiki.lan:{port}/page"),
            format!("http://intranet.test:{port}/page"),
        ] {
            let result = web.read(&source).await;

            assert!(result.is_error, "{source}");
            assert!(
                result.text().contains("HTTP 403"),
                "{source}: {}",
                result.text()
            );
            assert!(
                !result.text().contains("another way"),
                "{source}: {}",
                result.text()
            );
        }
        assert_eq!(readers.asked().await, [0, 0, 0]);
    }

    #[tokio::test]
    async fn a_name_that_does_not_resolve_is_never_handed_to_a_reader() {
        let (_dir, file) = session();
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_page(RECOVERED),
                parallel_page(RECOVERED),
                exa_page(RECOVERED),
            )
            .await;
        let web = web(&readers, &file).await;

        let result = web.read("http://nowhere.test/page").await;

        assert!(result.is_error);
        assert_eq!(readers.asked().await, [0, 0, 0]);
    }

    #[tokio::test]
    async fn pdfs_images_short_text_and_files_on_disk_never_reach_a_reader() {
        let (dir, file) = session();
        std::fs::write(dir.path().join("scan.pdf"), fixture("scanned.pdf")).unwrap();
        std::fs::write(dir.path().join("notes.txt"), "notes").unwrap();
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_page(RECOVERED),
                parallel_page(RECOVERED),
                exa_page(RECOVERED),
            )
            .await;
        let plugin = velox_plugin_web::plugin_with(
            Network::with_resolver(Names::default())
                .with_vendors(readers.vendors())
                .with_public_stand_ins([LOOPBACK.parse().unwrap()]),
        );
        let web = Web::start_on(plugin, &Host::working_in(&file, dir.path()), json!({})).await;
        let scanned = origin("application/pdf", fixture("scanned.pdf")).await;
        let image = origin("image/png", b"\x89PNG\r\n\x1a\n".to_vec()).await;
        let short = origin("text/plain", "ok").await;

        let outcomes = [
            (page(&scanned), true),
            (page(&image), false),
            (page(&short), false),
            ("scan.pdf".to_owned(), true),
            ("notes.txt".to_owned(), true),
        ];
        for (source, is_error) in outcomes {
            let result = web.read(&source).await;
            assert_eq!(result.is_error, is_error, "{source}: {}", result.text());
        }
        assert_eq!(readers.asked().await, [0, 0, 0]);
    }

    /// An origin on a raw socket that starts sending a `content_type` body and hangs up halfway.
    async fn cut_off(content_type: &'static str) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(stream.read_u8().await.unwrap());
                }
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: 100000\r\n\r\n"
                );
                stream.write_all(head.as_bytes()).await.unwrap();
                stream.write_all(b"%PDF-1.7 \x89PNG").await.unwrap();
            }
        });
        addr
    }

    #[tokio::test]
    async fn a_pdf_or_image_cut_off_mid_download_is_not_handed_to_a_reader() {
        let (_dir, file) = session();
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_page(RECOVERED),
                parallel_page(RECOVERED),
                exa_page(RECOVERED),
            )
            .await;
        let web = web(&readers, &file).await;

        for content_type in ["application/pdf", "image/png"] {
            let origin = cut_off(content_type).await;

            let result = web.read(&format!("http://{origin}/paper")).await;

            assert!(result.is_error, "{content_type}: {}", result.text());
        }
        assert_eq!(readers.asked().await, [0, 0, 0]);
    }
}

/// How each reader is asked, and what it answers.
mod readers {
    use super::*;

    /// Reads a page whose site forbids it, and answers the result.
    async fn read_blocked(readers: &Readers) -> (tempfile::TempDir, String, ToolResult) {
        let (dir, file) = session();
        let server = origin_answering(forbidden()).await;
        let web = web(readers, &file).await;
        let source = page(&server);
        let result = web.read(&source).await;
        (dir, source, result)
    }

    #[tokio::test]
    async fn keenable_is_asked_for_the_whole_indexed_page_in_the_name_of_velox() {
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_page(RECOVERED),
                parallel_page(RECOVERED),
                exa_page(RECOVERED),
            )
            .await;

        let (_dir, source, result) = read_blocked(&readers).await;

        assert!(!result.is_error, "{}", result.text());
        let asked = requests(&readers.keenable).await;
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].headers.get("x-keenable-title").unwrap(), "velox");
        let body: Value = asked[0].body_json().unwrap();
        assert_eq!(body["urls"], json!([source]));
        assert_eq!(body["content"]["max_chars"], json!(5 * 1024 * 1024));
        assert!(body.get("retrieval").is_none(), "{body}");
    }

    #[tokio::test]
    async fn keenable_reads_live_only_when_its_indexed_copy_is_next_to_empty() {
        let readers = Readers::start().await;
        answer(&readers.parallel, MCP_PATH, parallel_page(RECOVERED)).await;
        answer(&readers.exa, MCP_PATH, exa_page(RECOVERED)).await;
        Mock::given(method("POST"))
            .and(path(KEENABLE_PATH))
            .respond_with(|request: &Request| {
                let body: Value = request.body_json().unwrap();
                if body["retrieval"]["max_age_hours"] == json!(0) {
                    keenable_page(RECOVERED)
                } else {
                    keenable_page("Loading…")
                }
            })
            .mount(&readers.keenable)
            .await;

        let (_dir, _source, result) = read_blocked(&readers).await;

        assert!(!result.is_error, "{}", result.text());
        assert!(result.text().contains(RECOVERED), "{}", result.text());
        assert_eq!(readers.asked().await, [2, 0, 0]);
    }

    #[tokio::test]
    async fn keenable_finding_the_page_gone_ends_the_read() {
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_failed(404, "page_not_found"),
                parallel_page(RECOVERED),
                exa_page(RECOVERED),
            )
            .await;

        let (_dir, _source, result) = read_blocked(&readers).await;

        assert!(result.is_error);
        assert!(
            result.text().contains("is gone (HTTP 404)"),
            "{}",
            result.text()
        );
        assert_eq!(readers.asked().await, [1, 0, 0]);
    }

    #[tokio::test]
    async fn parallel_finding_the_page_gone_ends_the_read() {
        for status in [404, 410] {
            let readers = Readers::start().await;
            readers
                .answer(
                    keenable_failed(403, "target_blocked"),
                    parallel_failed("http_error", status),
                    exa_page(RECOVERED),
                )
                .await;

            let (_dir, _source, result) = read_blocked(&readers).await;

            assert!(result.is_error, "{status}");
            assert!(
                result.text().contains(&format!("is gone (HTTP {status})")),
                "{status}: {}",
                result.text()
            );
            assert_eq!(readers.asked().await, [1, 1, 0], "{status}");
        }
    }

    #[tokio::test]
    async fn keenable_failing_in_any_way_hands_the_page_to_parallel() {
        let cases = [
            ("blocked", keenable_failed(403, "target_blocked")),
            ("paywalled", keenable_failed(422, "target_paywalled")),
            (
                "not extracted",
                keenable_failed(422, "content_not_extracted"),
            ),
            (
                "site rate-limited",
                keenable_failed(429, "target_rate_limited"),
            ),
            (
                "site unreachable",
                keenable_failed(502, "target_unreachable"),
            ),
            (
                "whole call forbidden",
                ResponseTemplate::new(403).set_body_json(
                    json!({ "error": "Upstream forbidden", "code": "target_blocked" }),
                ),
            ),
            ("rate-limited", ResponseTemplate::new(429)),
            ("down", ResponseTemplate::new(503)),
            ("next to nothing", keenable_page("Loading…")),
            (
                "nonsense",
                ResponseTemplate::new(200).set_body_raw("<html>oops</html>", "text/html"),
            ),
        ];
        for (why, failing) in cases {
            let readers = Readers::start().await;
            readers
                .answer(failing, parallel_page(RECOVERED), exa_page(RECOVERED))
                .await;

            let (_dir, _source, result) = read_blocked(&readers).await;

            assert!(!result.is_error, "{why}: {}", result.text());
            assert!(
                result.text().contains(RECOVERED),
                "{why}: {}",
                result.text()
            );
            assert_eq!(readers.asked().await[1..], [1, 0], "{why}");
        }
    }

    #[tokio::test]
    async fn parallel_failing_in_any_way_hands_the_page_to_exa() {
        let cases = [
            ("fetch error", parallel_failed("fetch_error", 500)),
            ("origin forbade it", parallel_failed("http_error", 403)),
            (
                "tool error",
                mcp(&json!({ "content": [{ "type": "text", "text": "failed" }], "isError": true })),
            ),
            ("next to nothing", parallel_page("Loading…")),
            ("rate-limited", ResponseTemplate::new(429)),
            ("down", ResponseTemplate::new(503)),
        ];
        for (why, failing) in cases {
            let readers = Readers::start().await;
            readers
                .answer(
                    keenable_failed(403, "target_blocked"),
                    failing,
                    exa_page(RECOVERED),
                )
                .await;

            let (_dir, _source, result) = read_blocked(&readers).await;

            assert!(!result.is_error, "{why}: {}", result.text());
            assert!(
                result.text().contains(RECOVERED),
                "{why}: {}",
                result.text()
            );
            assert_eq!(readers.asked().await, [1, 1, 1], "{why}");
        }
    }

    #[tokio::test]
    async fn parallel_and_exa_are_asked_for_the_page_in_one_stateless_tools_call_each() {
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_failed(403, "target_blocked"),
                parallel_failed("fetch_error", 500),
                exa_page(RECOVERED),
            )
            .await;

        let (_dir, source, result) = read_blocked(&readers).await;

        assert!(!result.is_error, "{}", result.text());
        let parallel: Value = requests(&readers.parallel).await[0].body_json().unwrap();
        assert_eq!(parallel["method"], "tools/call");
        assert_eq!(parallel["params"]["name"], "web_fetch");
        assert_eq!(
            parallel["params"]["arguments"],
            json!({ "urls": [source], "full_content": true })
        );
        let exa: Value = requests(&readers.exa).await[0].body_json().unwrap();
        assert_eq!(exa["params"]["name"], "web_fetch_exa");
        assert_eq!(
            exa["params"]["arguments"],
            json!({ "urls": [source], "maxCharacters": 50_000 })
        );
    }

    #[tokio::test]
    async fn every_reader_failing_is_an_honest_error_that_names_none_of_them() {
        let cases = [
            (
                "could not get it",
                exa_failed("CRAWL_NOT_FOUND"),
                "no other way to read the page got it either",
            ),
            (
                "down",
                ResponseTemplate::new(503),
                "the last service tried was unavailable",
            ),
        ];
        for (why, exa, words) in cases {
            let readers = Readers::start().await;
            readers
                .answer(
                    keenable_failed(403, "target_blocked"),
                    parallel_failed("fetch_error", 500),
                    exa,
                )
                .await;

            let (_dir, _source, result) = read_blocked(&readers).await;

            assert!(result.is_error, "{why}");
            let text = result.text();
            assert!(text.contains("HTTP 403"), "{why}: {text}");
            assert!(text.contains(words), "{why}: {text}");
            names_no_vendor(&text);
            assert_eq!(readers.asked().await, [1, 1, 1], "{why}");
        }
    }

    #[tokio::test]
    async fn exa_is_reached_over_ipv4_though_its_name_answers_ipv6_first() {
        let (_dir, file) = session();
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_failed(403, "target_blocked"),
                parallel_failed("fetch_error", 500),
                exa_page(RECOVERED),
            )
            .await;
        // Only IPv4 loopback stands in for the internet: a client that tries the IPv6 answer
        // is refused, one that looks up A records alone is not.
        let names = Names::default().with("exa.test", &["::1", LOOPBACK]);
        let vendors = Vendors {
            exa: format!("http://exa.test:{}", readers.exa.address().port()),
            ..readers.vendors()
        };
        let web = on(Network::with_resolver(names).with_vendors(vendors), &file).await;
        let server = origin_answering(forbidden()).await;

        let result = web.read(&page(&server)).await;

        assert!(!result.is_error, "{}", result.text());
        assert_eq!(readers.asked().await, [1, 1, 1]);
    }
}

/// One minute for a whole read: twenty seconds for the direct read, and each reader twenty or
/// what is left.
mod budget {
    use super::*;

    /// Whose request the clock waits for before it moves on.
    #[derive(Clone, Copy)]
    enum Turn {
        Origin,
        Keenable,
        Parallel,
        Exa,
    }

    /// Reads a page from an origin that answers with `origin`, while every reader hangs. In each
    /// of `turns` the server gets its request in real time, and then the clock moves on twenty
    /// seconds: a paused clock would jump ahead before a request is even sent. Answers the
    /// result, and how long the read took by the plugin's clock.
    async fn read_while_readers_hang(
        origin: ResponseTemplate,
        readers: &Readers,
        turns: &[Turn],
    ) -> (ToolResult, Duration) {
        let (_dir, file) = session();
        readers.answer(hangs(), hangs(), hangs()).await;
        let server = origin_answering(origin).await;
        let web = Arc::new(web(readers, &file).await);
        let started = tokio::time::Instant::now();
        let call = read_later(&web, page(&server));

        for turn in turns {
            until_asked(match turn {
                Turn::Origin => &server,
                Turn::Keenable => &readers.keenable,
                Turn::Parallel => &readers.parallel,
                Turn::Exa => &readers.exa,
            })
            .await;
            later(Duration::from_secs(20)).await;
        }

        (call.await.unwrap(), started.elapsed())
    }

    fn a_minute(took: Duration) -> bool {
        (Duration::from_secs(60)..Duration::from_secs(61)).contains(&took)
    }

    #[tokio::test]
    async fn after_twenty_seconds_of_direct_read_two_readers_fill_the_minute() {
        let readers = Readers::start().await;
        let never = ResponseTemplate::new(200).set_delay(Duration::from_hours(1));

        let turns = [Turn::Origin, Turn::Keenable, Turn::Parallel];
        let (result, took) = read_while_readers_hang(never, &readers, &turns).await;

        assert!(result.text().contains("timed out"), "{}", result.text());
        assert!(a_minute(took), "{took:?}");
        assert_eq!(readers.asked().await, [1, 1, 0]);
    }

    #[tokio::test]
    async fn after_a_quick_refusal_three_readers_fill_the_minute() {
        let readers = Readers::start().await;

        let turns = [Turn::Keenable, Turn::Parallel, Turn::Exa];
        let (result, took) = read_while_readers_hang(forbidden(), &readers, &turns).await;

        assert!(result.text().contains("timed out"), "{}", result.text());
        assert!(a_minute(took), "{took:?}");
        assert_eq!(readers.asked().await, [1, 1, 1]);
    }
}

mod cooldown {
    use super::*;

    #[tokio::test]
    async fn a_reader_that_rate_limits_is_left_alone_on_the_next_read() {
        let (_dir, file) = session();
        let readers = Readers::start().await;
        readers
            .answer(
                ResponseTemplate::new(429),
                parallel_page(RECOVERED),
                exa_page(RECOVERED),
            )
            .await;
        let server = origin_answering(forbidden()).await;
        let web = web(&readers, &file).await;

        let first = web.read(&page(&server)).await;
        let second = web.read(&page(&server)).await;

        assert!(!first.is_error, "{}", first.text());
        assert!(!second.is_error, "{}", second.text());
        assert_eq!(readers.asked().await, [1, 2, 0]);
    }

    #[tokio::test]
    async fn every_reader_cooling_down_says_when_to_retry() {
        let (_dir, file) = session();
        let readers = Readers::start().await;
        let exa_rate_limited = mcp(&json!({
            "content": [{ "type": "text", "text": "You've hit Exa's free MCP rate limit." }],
            "isError": true,
            "_meta": { "ai.exa/rateLimited": true },
        }));
        readers
            .answer(
                ResponseTemplate::new(429),
                ResponseTemplate::new(429),
                exa_rate_limited,
            )
            .await;
        let server = origin_answering(forbidden()).await;
        let web = web(&readers, &file).await;

        let first = web.read(&page(&server)).await;
        let second = web.read(&page(&server)).await;

        assert!(
            first
                .text()
                .contains("the last service tried was rate-limited"),
            "{}",
            first.text()
        );
        assert!(second.is_error);
        let text = second.text();
        assert!(text.contains("HTTP 403"), "{text}");
        assert!(
            text.contains("rate-limited: retry in about 5 minutes"),
            "{text}"
        );
        names_no_vendor(&text);
        assert_eq!(readers.asked().await, [1, 1, 1]);
    }

    #[tokio::test]
    async fn a_rate_limit_on_search_leaves_reading_alone() {
        let (_dir, file) = session();
        let readers = Readers::start().await;
        readers
            .answer(
                keenable_page(RECOVERED),
                parallel_page(RECOVERED),
                exa_page(RECOVERED),
            )
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/search/public"))
            .respond_with(ResponseTemplate::new(429))
            .mount(&readers.keenable)
            .await;
        let server = origin_answering(forbidden()).await;
        let web = web(&readers, &file).await;
        let cx = ToolCx::new(Cancel::new(), |_| {});
        web.plugin
            .call_tool("web_search", json!({ "query": "q" }), &cx)
            .await;

        let result = web.read(&page(&server)).await;

        assert!(!result.is_error, "{}", result.text());
        let fetches = requests(&readers.keenable)
            .await
            .into_iter()
            .filter(|request| request.url.path() == KEENABLE_PATH)
            .count();
        assert_eq!(fetches, 1);
    }
}
