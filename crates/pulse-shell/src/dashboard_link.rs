//! "Link a dashboard": a person pastes an address, and the shell downloads ONE file, once, with the one HTTPS client of
//! Pulse (`pulse-http`). The person sees the host and the size and says yes before the file is kept; only then the shell hands it
//! to the service (`dashboards.add_link`). The rules of the card, kept here and in the commands of `app.rs`:
//!
//! - The download is the shell's, never the service's, and never the page's (the page has no network at all, the box has none).
//! - One download for one address. A linked dashboard never updates itself: nothing here fetches again. A new version of the
//!   file is a new link and a new yes.
//! - HTTPS only (plain `http://` only in a development build, for the test setup). At most 3 redirects, each one HTTPS.
//! - At most 400000 bytes, the same limit as a file that is picked; the file must look like an HTML page. The page never sees the
//!   file: it gets the host, the size and a name.
//! - The file then runs in the same locked box as every dashboard (no network, read calls only).

use pulse_http::{Client, HttpError};
use pulse_types::dashboards::MAX_DASHBOARD_BYTES;
use std::time::Duration;

/// How long the whole download may take.
const TIMEOUT: Duration = Duration::from_secs(30);

/// What the person is asked about: where the file comes from and how big it is. The file stays in the shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    /// The host that the person sees (after the redirects).
    pub host: String,
    pub bytes: usize,
    /// The name that is offered, from the last part of the address.
    pub name: String,
    pub html: String,
}

/// Why a link did not give a dashboard. `name` is the word that the page maps to a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkFault {
    /// The address does not parse, or holds a name and a password.
    BadAddress,
    /// The address is not `https://`.
    NotHttps,
    /// The server could not be reached, or the answer was cut.
    Unreachable,
    /// More than 3 redirects.
    Redirects,
    /// The server answered with a status other than 200.
    Status(u16),
    /// Over 400000 bytes.
    TooBig,
    /// Not text, or no `<html` or `<!doctype` in the first 2000 characters.
    NotHtml,
}

impl LinkFault {
    pub fn name(&self) -> &'static str {
        match self {
            LinkFault::BadAddress => "bad_address",
            LinkFault::NotHttps => "not_https",
            LinkFault::Unreachable => "unreachable",
            LinkFault::Redirects => "redirects",
            LinkFault::Status(_) => "bad_status",
            LinkFault::TooBig => "too_big",
            LinkFault::NotHtml => "not_html",
        }
    }
}

impl From<HttpError> for LinkFault {
    fn from(e: HttpError) -> Self {
        match e {
            HttpError::NotHttps => LinkFault::NotHttps,
            HttpError::BadAddress => LinkFault::BadAddress,
            HttpError::TooBig => LinkFault::TooBig,
            HttpError::Redirect => LinkFault::Redirects,
            HttpError::Network(_) => LinkFault::Unreachable,
        }
    }
}

/// The client of the shell: HTTPS only. A development build with `PULSE_DEV_ALLOW_HTTP=1` may use `http://` (the test setup's own
/// web server); `pulse-http` ignores the request in a release build.
pub fn client() -> Client {
    Client::new(TIMEOUT, std::env::var("PULSE_DEV_ALLOW_HTTP").is_ok_and(|v| v == "1"))
}

/// A name for the dashboard from an address: the last part of the path without its ending, or the host.
pub fn name_of(url: &str, host: &str) -> String {
    let after = url.split_once("://").map_or(url, |(_, r)| r);
    let path = after.split(['?', '#']).next().unwrap_or("");
    let last = path.split('/').skip(1).filter(|p| !p.is_empty()).last().unwrap_or("");
    let stem = last.rsplit_once('.').map_or(last, |(s, _)| s);
    let name: String = stem.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().chars().take(60).collect();
    if name.is_empty() { host.chars().take(60).collect() } else { name }
}

/// The check of the text: it must look like an HTML page, as the service checks it again (`check_html`).
pub fn looks_like_html(text: &str) -> bool {
    let head: String = text.chars().take(2000).collect::<String>().to_ascii_lowercase();
    !text.contains('\0') && (head.contains("<html") || head.contains("<!doctype"))
}

/// Download one dashboard. The only network call of "link a dashboard".
pub fn fetch(client: &Client, url: &str) -> Result<Fetched, LinkFault> {
    let url = url.trim();
    // Show the person the host that the first address names; the redirects change it, and the person sees the last one.
    pulse_http::scheme_and_host(url)?;
    let (status, got) = client.download(url, MAX_DASHBOARD_BYTES)?;
    if status != 200 {
        return Err(LinkFault::Status(status));
    }
    let host = pulse_http::scheme_and_host(&got.final_url)?.1;
    let html = String::from_utf8(got.body).map_err(|_| LinkFault::NotHtml)?;
    if !looks_like_html(&html) {
        return Err(LinkFault::NotHtml);
    }
    Ok(Fetched { host: host.clone(), bytes: html.len(), name: name_of(&got.final_url, &host), html })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    /// A local web server that is the "internet" of the test. It answers every request with the current text and counts them.
    struct Site {
        base: String,
        hits: Arc<AtomicUsize>,
        body: Arc<Mutex<(u16, Vec<u8>)>>,
    }

    fn site() -> Site {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let body: Arc<Mutex<(u16, Vec<u8>)>> = Arc::new(Mutex::new((200, b"<!doctype html><html><body>one</body></html>".to_vec())));
        let (h, b) = (hits.clone(), body.clone());
        std::thread::spawn(move || {
            for st in l.incoming() {
                let Ok(mut st) = st else { break };
                let mut buf = vec![0u8; 4096];
                let _ = st.read(&mut buf);
                h.fetch_add(1, Ordering::SeqCst);
                let (status, bytes) = b.lock().unwrap().clone();
                let head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len());
                let _ = st.write_all(head.as_bytes());
                let _ = st.write_all(&bytes);
            }
        });
        Site { base, hits, body }
    }

    fn dev_client() -> Client {
        Client::new(Duration::from_secs(5), true)
    }

    #[test]
    fn a_link_is_fetched_once_and_never_again_by_itself() {
        let s = site();
        let got = fetch(&dev_client(), &format!("{}/files/calm-evening.html", s.base)).unwrap();
        assert_eq!(got.html, "<!doctype html><html><body>one</body></html>");
        assert_eq!((got.bytes, got.name.as_str()), (44, "calm-evening"));
        assert_eq!(got.host, s.base.trim_start_matches("http://").split(':').next().unwrap());
        assert_eq!(s.hits.load(Ordering::SeqCst), 1);
        // The file on the server changes. Nothing in Pulse asks for it again: the copy of the shell is still the first one.
        *s.body.lock().unwrap() = (200, b"<!doctype html><html><body>two</body></html>".to_vec());
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(s.hits.load(Ordering::SeqCst), 1, "no second request by itself");
        assert!(got.html.contains("one") && !got.html.contains("two"));
    }

    #[test]
    fn a_wrong_answer_is_a_named_fault_and_gives_no_dashboard() {
        let s = site();
        let c = dev_client();
        *s.body.lock().unwrap() = (404, b"nope".to_vec());
        assert_eq!(fetch(&c, &s.base).unwrap_err(), LinkFault::Status(404));
        *s.body.lock().unwrap() = (200, vec![b'x'; MAX_DASHBOARD_BYTES + 1]);
        assert_eq!(fetch(&c, &s.base).unwrap_err(), LinkFault::TooBig);
        *s.body.lock().unwrap() = (200, b"just some text, no page".to_vec());
        assert_eq!(fetch(&c, &s.base).unwrap_err(), LinkFault::NotHtml);
        *s.body.lock().unwrap() = (200, vec![0xff, 0xfe, 0x3c, 0x68, 0x74, 0x6d, 0x6c]);
        assert_eq!(fetch(&c, &s.base).unwrap_err(), LinkFault::NotHtml);
    }

    #[test]
    fn only_https_and_plain_addresses_are_followed() {
        let strict = Client::new(Duration::from_secs(5), false);
        assert_eq!(fetch(&strict, "http://127.0.0.1:9/x.html").unwrap_err(), LinkFault::NotHttps);
        assert_eq!(fetch(&strict, "ftp://example.com/x.html").unwrap_err(), LinkFault::BadAddress);
        assert_eq!(fetch(&strict, "https://user:pass@example.com/x.html").unwrap_err(), LinkFault::BadAddress);
        assert_eq!(fetch(&strict, "javascript:alert(1)").unwrap_err(), LinkFault::BadAddress);
        assert_eq!(fetch(&strict, "").unwrap_err(), LinkFault::BadAddress);
        // A server that is not there is "unreachable", not a crash.
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let dead = format!("http://{}/x.html", l.local_addr().unwrap());
        drop(l);
        assert_eq!(fetch(&dev_client(), &dead).unwrap_err(), LinkFault::Unreachable);
    }

    #[test]
    fn the_name_comes_from_the_address() {
        assert_eq!(name_of("https://example.org/a/my-day.html?x=1#y", "example.org"), "my-day");
        assert_eq!(name_of("https://example.org/", "example.org"), "example.org");
        assert_eq!(name_of("https://example.org", "example.org"), "example.org");
        assert_eq!(name_of("https://example.org/dir/", "example.org"), "dir");
        assert!(name_of(&format!("https://example.org/{}.html", "n".repeat(200)), "example.org").chars().count() <= 60);
    }
}
