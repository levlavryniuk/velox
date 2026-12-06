//! The local web server the browser is sent back to after signing in.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use velox_sdk::{ProviderError, ProviderErrorKind};

/// The most of a request that is read: the address is all that matters, and it is short.
const MAX_REQUEST: usize = 8192;
/// How long a connection gets to send its request; a browser may open one and say nothing.
const READ_TIMEOUT: Duration = Duration::from_secs(5);
/// How long to wait after `accept` fails, so that an error that does not go away, such as having
/// no file descriptors left, does not spin a core while the user pastes the address instead.
const ACCEPT_RETRY: Duration = Duration::from_millis(250);

const SIGNED_IN: &str =
    "<!doctype html><title>velox</title><p>Signed in. You can close this tab and go back to velox.";
const REFUSED: &str =
    "<!doctype html><title>velox</title><p>Sign-in did not complete. Go back to velox.";

/// A listener on the loopback interface for the sign-in's redirect.
pub(crate) struct Callback {
    listener: TcpListener,
}

/// What a request to the server amounts to.
enum Visit {
    /// The sign-in page sent the browser back with a code.
    Code(String),
    /// The sign-in page sent the browser back with a refusal.
    Refused(String),
    /// Something else, such as a favicon, or a redirect meant for another sign-in.
    Stray(&'static str),
}

impl Callback {
    /// The path the browser is redirected to.
    pub(crate) const PATH: &str = "/auth/callback";

    /// Listens on `port` (`0` for any free port), or answers `None` when something else holds
    /// it, in which case the user has to paste where the browser went.
    pub(crate) async fn bind(port: u16) -> Option<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port)).await.ok()?;
        Some(Self { listener })
    }

    /// The port being listened on.
    pub(crate) fn port(&self) -> u16 {
        self.listener
            .local_addr()
            .map_or(0, |address| address.port())
    }

    /// Serves visits until one brings the code for `state`.
    ///
    /// # Errors
    ///
    /// Fails with kind `Auth` when the sign-in page sends the browser back with a refusal.
    pub(crate) async fn wait_for_code(&self, state: &str) -> Result<String, ProviderError> {
        loop {
            let Ok((mut stream, _)) = self.listener.accept().await else {
                tokio::time::sleep(ACCEPT_RETRY).await;
                continue;
            };
            let target = tokio::time::timeout(READ_TIMEOUT, request_target(&mut stream))
                .await
                .ok()
                .flatten();
            let visit = target.map_or(Visit::Stray("bad request"), |target| visit(&target, state));
            match visit {
                Visit::Code(code) => {
                    respond(&mut stream, 200, SIGNED_IN).await;
                    return Ok(code);
                }
                Visit::Refused(reason) => {
                    respond(&mut stream, 400, REFUSED).await;
                    return Err(ProviderError::new(
                        ProviderErrorKind::Auth,
                        format!("the sign-in was refused: {reason}"),
                    ));
                }
                Visit::Stray(reason) => respond(&mut stream, 404, reason).await,
            }
        }
    }
}

/// The request target of the request line of whatever `stream` sends: `/path?query`.
async fn request_target(stream: &mut TcpStream) -> Option<String> {
    let mut received = Vec::new();
    let mut chunk = [0_u8; 1024];
    while !received.windows(2).any(|pair| pair == b"\r\n") && received.len() < MAX_REQUEST {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            break;
        }
        received.extend_from_slice(chunk.get(..read)?);
    }
    let text = String::from_utf8_lossy(&received);
    let mut words = text.lines().next()?.split_whitespace();
    (words.next()? == "GET").then(|| words.next().map(str::to_owned))?
}

fn visit(target: &str, state: &str) -> Visit {
    let Ok(url) = reqwest::Url::parse("http://localhost").and_then(|base| base.join(target)) else {
        return Visit::Stray("bad request");
    };
    if url.path() != Callback::PATH {
        return Visit::Stray("not found");
    }
    let param = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    if param("state").as_deref() != Some(state) {
        return Visit::Stray("state does not match");
    }
    match (param("code"), param("error")) {
        (Some(code), _) => Visit::Code(code),
        (None, Some(error)) => Visit::Refused(match param("error_description") {
            Some(description) => format!("{error}: {description}"),
            None => error,
        }),
        (None, None) => Visit::Stray("no code"),
    }
}

/// Answers a request and closes the connection. The browser may have gone, or may not be reading;
/// nothing to do then.
async fn respond(stream: &mut TcpStream, status: u16, body: &str) {
    tokio::time::timeout(READ_TIMEOUT, send(stream, status, body))
        .await
        .ok();
}

async fn send(stream: &mut TcpStream, status: u16, body: &str) {
    let reason = if status == 200 { "OK" } else { "Error" };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    if stream.write_all(response.as_bytes()).await.is_ok() {
        stream.shutdown().await.ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_visit_with_the_code_and_the_state_brings_the_code() {
        assert!(matches!(
            visit("/auth/callback?code=abc&state=s1", "s1"),
            Visit::Code(code) if code == "abc"
        ));
    }

    #[test]
    fn a_visit_for_another_sign_in_or_another_path_is_a_stray() {
        for target in [
            "/auth/callback?code=abc&state=other",
            "/auth/callback?code=abc",
            "/favicon.ico",
            "/other?code=abc&state=s1",
            "/auth/callback?state=s1",
        ] {
            assert!(matches!(visit(target, "s1"), Visit::Stray(_)), "{target}");
        }
    }

    #[test]
    fn a_visit_with_a_refusal_says_why() {
        assert!(matches!(
            visit("/auth/callback?error=access_denied&error_description=no&state=s1", "s1"),
            Visit::Refused(reason) if reason == "access_denied: no"
        ));
    }
}
