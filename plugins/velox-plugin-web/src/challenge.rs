//! Telling a bot check from a page: what a site in front of the content serves to turn a
//! client it doubts away.

use reqwest::header::HeaderMap;

/// The header Cloudflare sets on an answer that is a challenge.
const MITIGATED: &str = "cf-mitigated";

/// What a challenge page says or loads, lowercased. None of them is a phrase a page gives its
/// reader on purpose, but a page that discusses bot checks can say any of them, so they are
/// only looked for in a page that has next to no text of its own.
const MARKERS: &[&str] = &[
    "just a moment...",
    "attention required! | cloudflare",
    "checking your browser before accessing",
    "enable javascript and cookies to continue",
    "verify you are human",
    "/cdn-cgi/challenge-platform/",
    "cf-browser-verification",
    "captcha-delivery.com",
    "px-captcha",
    "_incapsula_resource",
    "ddos-guard",
];

/// Whether the headers of an answer say it is a challenge.
pub(crate) fn in_headers(headers: &HeaderMap) -> bool {
    headers
        .get(MITIGATED)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("challenge"))
}

/// Whether `html` is a challenge page.
pub(crate) fn in_html(html: &str) -> bool {
    let html = html.to_lowercase();
    MARKERS.iter().any(|marker| html.contains(marker))
}

#[cfg(test)]
mod tests {
    use reqwest::header::HeaderValue;

    use super::*;

    #[test]
    fn cloudflare_says_so_in_a_header() {
        let mut headers = HeaderMap::new();
        headers.insert(MITIGATED, HeaderValue::from_static("challenge"));

        assert!(in_headers(&headers));
        assert!(!in_headers(&HeaderMap::new()));
    }

    #[test]
    fn an_interstitial_is_recognised_whatever_the_case() {
        assert!(in_html("<title>Just a moment...</title>"));
        assert!(in_html(
            "<p>Verify You Are Human by completing the action below.</p>"
        ));
        assert!(!in_html("<h1>Pulse</h1><div id=root></div>"));
    }
}
