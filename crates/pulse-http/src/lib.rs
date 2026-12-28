//! The one HTTPS client of Pulse (`ureq` 3 with `rustls`).
//!
//! The rules of this crate, so that no caller has to repeat them:
//! - HTTPS only. A plain `http://` address is refused with [`HttpError::NotHttps`], unless the client was made with
//!   `allow_http` AND the build is a development build (`debug_assertions`). A release build has no way to speak plain HTTP,
//!   whatever a caller asks (spec/sync-server.md rule 2.6, threat A8).
//! - Every answer is read up to a cap the caller names. A bigger body is [`HttpError::TooBig`], never a half file.
//! - A redirect is followed by this crate, at most 3 times, and each new address must pass the HTTPS rule above. The
//!   library itself follows none.
//! - A status of 400 or more is an answer, not an error: the sync server puts its error code in the body.
//! - Nothing here logs an address, a header or a body. The errors name the kind of fault only.

use std::fmt;
use std::time::Duration;

/// At most this many redirects are followed.
const MAX_REDIRECTS: usize = 3;

/// The address of the sync server that this build calls. A release build has the address built in; until stage 8 that is
/// `None` (no server address is public yet), so `sync_server` is `None` and no call can be made. A development build
/// (`debug_assertions`) may use `PULSE_SYNC_URL` (an `http://` address of a test setup is allowed there) and nothing else.
pub const BUILT_IN_SERVER: Option<&str> = None;

/// The sync server of this build: its base address (no trailing `/`) and whether plain `http://` is allowed (development
/// builds with `PULSE_SYNC_URL` only). `None` means this build has no server: the paid sync is not available.
pub fn sync_server() -> Option<(String, bool)> {
    sync_server_from(BUILT_IN_SERVER, if cfg!(debug_assertions) { std::env::var("PULSE_SYNC_URL").ok() } else { None })
}

fn sync_server_from(built_in: Option<&str>, dev: Option<String>) -> Option<(String, bool)> {
    if let Some(d) = dev.map(|d| d.trim().trim_end_matches('/').to_string()).filter(|d| !d.is_empty()) {
        return scheme_and_host(&d).ok().map(|(scheme, _)| (d, scheme == "http"));
    }
    built_in.map(|b| (b.trim_end_matches('/').to_string(), false))
}

/// The Google client of the app's sign-in (a "Desktop app" OAuth client): its id, and its secret when there is one. Google's own docs say
/// the secret of a Desktop client is not a secret, but it is still kept in settings and never in code. A development build reads `PULSE_GOOGLE_CLIENT_ID` and
/// `PULSE_GOOGLE_CLIENT_SECRET`. With no id (a test setup), the sign-in is the page of the server (the code of RFC 8628).
pub const BUILT_IN_GOOGLE_CLIENT_ID: Option<&str> = Some("323294092680-8f07ha4377kudag4j4frb6uq6ncr60l3.apps.googleusercontent.com");
/// Google's token call needs the Desktop client's "secret" even with PKCE. It is not in the source: the build reads it from the environment
/// variable `PULSE_GOOGLE_DESKTOP_SECRET` (the build scripts take it from the Keychain of the Mac). A build without it has no Google sign-in.
pub const BUILT_IN_GOOGLE_CLIENT_SECRET: Option<&str> = option_env!("PULSE_GOOGLE_DESKTOP_SECRET");

pub fn google_client() -> Option<(String, Option<String>)> {
    let env = |n: &str| if cfg!(debug_assertions) { std::env::var(n).ok().filter(|v| !v.is_empty()) } else { None };
    let id = env("PULSE_GOOGLE_CLIENT_ID");
    let secret = env("PULSE_GOOGLE_CLIENT_SECRET");
    if let Some(id) = id {
        return Some((id, secret));
    }
    // A development build (a test setup) has no built-in client: its sign-in is the page of the server, unless PULSE_GOOGLE_CLIENT_ID is set.
    if cfg!(debug_assertions) {
        return None;
    }
    // The built-in client works only with its secret from the build: with none, a call to Google would fail, so there is no Google sign-in.
    Some((BUILT_IN_GOOGLE_CLIENT_ID?.to_string(), Some(BUILT_IN_GOOGLE_CLIENT_SECRET?.to_string())))
}

/// The one address that the app opens for the Google step: the sign-in page of Google, `https://` only.
pub const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

/// The host of the account pages in a release build (`account.<site>`). Unset until stage 8, like the server address.
pub const BUILT_IN_ACCOUNT_HOST: Option<&str> = None;

/// May the app open this address in the person's browser as the sign-in page (spec/sync-server.md 3.2)? Only an `https://` address
/// on the account host built into the release. A development build also takes the host named by `PULSE_ACCOUNT_HOST`, and
/// an address on the origin of `PULSE_SYNC_URL` (the test setup). Nothing else is ever opened.
pub fn account_page_ok(page: &str) -> bool {
    if page.starts_with(&format!("{GOOGLE_AUTH_URL}?")) {
        return true;
    }
    let Ok((scheme, host)) = scheme_and_host(page) else { return false };
    if scheme == "https" && BUILT_IN_ACCOUNT_HOST.is_some_and(|h| h.eq_ignore_ascii_case(&host)) {
        return true;
    }
    if cfg!(debug_assertions) {
        if std::env::var("PULSE_ACCOUNT_HOST").is_ok_and(|h| !h.is_empty() && h.eq_ignore_ascii_case(&host)) {
            return true;
        }
        if let Some((base, _)) = sync_server() {
            return same_origin(page, &base);
        }
    }
    false
}

/// Whether an address (for example the page of a sign-in) is on the same origin (scheme, host and port) as the server.
pub fn same_origin(a: &str, b: &str) -> bool {
    fn origin(u: &str) -> Option<String> {
        let (scheme, rest) = u.split_once("://")?;
        let auth = rest.split(['/', '?', '#']).next()?;
        Some(format!("{}://{}", scheme.to_ascii_lowercase(), auth.to_ascii_lowercase()))
    }
    matches!((origin(a), origin(b)), (Some(x), Some(y)) if x == y)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    /// The address is not `https://` (and plain `http://` is not allowed for this client).
    NotHttps,
    /// The address does not parse, or has no host.
    BadAddress,
    /// The body is bigger than the cap.
    TooBig,
    /// More than 3 redirects, or a redirect with no `Location`.
    Redirect,
    /// The server could not be reached, or the answer was cut: the text is the kind of fault.
    Network(String),
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HttpError::NotHttps => write!(f, "the address is not https"),
            HttpError::BadAddress => write!(f, "the address is not valid"),
            HttpError::TooBig => write!(f, "the answer is too big"),
            HttpError::Redirect => write!(f, "too many redirects, or a redirect with no target"),
            HttpError::Network(s) => write!(f, "network fault: {s}"),
        }
    }
}

impl std::error::Error for HttpError {}

/// An answer: the status, the body and (for a redirect) the `Location` header.
#[derive(Debug, Clone)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
    pub location: Option<String>,
    /// The first `Set-Cookie` header, as `name=value` (the attributes are cut off). Only the test of the test server uses it.
    pub set_cookie: Option<String>,
}

/// A body that was downloaded, and the address it came from after the redirects.
#[derive(Debug, Clone)]
pub struct Download {
    pub final_url: String,
    pub body: Vec<u8>,
}

#[derive(Clone)]
pub struct Client {
    agent: ureq::Agent,
    allow_http: bool,
}

/// The scheme and the host of an address, or an error. Used for the HTTPS rule and for showing the source to a person.
pub fn scheme_and_host(url: &str) -> Result<(String, String), HttpError> {
    let (scheme, rest) = url.split_once("://").ok_or(HttpError::BadAddress)?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(HttpError::BadAddress);
    }
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    // A user name and password in an address are never shown and never sent: refuse them (they hide the real host).
    if auth.contains('@') || auth.is_empty() || url.chars().any(|c| c.is_control() || c == ' ') {
        return Err(HttpError::BadAddress);
    }
    let host = auth.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map_or(auth, |(h, _)| h);
    if host.is_empty() {
        return Err(HttpError::BadAddress);
    }
    Ok((scheme, host.to_ascii_lowercase()))
}

impl Client {
    /// A client with a time limit for a whole call. `allow_http` works only in a development build.
    pub fn new(timeout: Duration, allow_http: bool) -> Client {
        let allow_http = allow_http && cfg!(debug_assertions);
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .max_redirects(0)
            .http_status_as_error(false)
            .https_only(!allow_http)
            .build();
        Client { agent: ureq::Agent::new_with_config(config), allow_http }
    }

    fn check(&self, url: &str) -> Result<(), HttpError> {
        let (scheme, _) = scheme_and_host(url)?;
        if scheme == "https" || (scheme == "http" && self.allow_http) { Ok(()) } else { Err(HttpError::NotHttps) }
    }

    fn finish(mut resp: ureq::http::Response<ureq::Body>, max: usize) -> Result<Answer, HttpError> {
        let status = resp.status().as_u16();
        let location = resp.headers().get("location").and_then(|v| v.to_str().ok()).map(str::to_string);
        let set_cookie = resp.headers().get("set-cookie").and_then(|v| v.to_str().ok()).and_then(|v| v.split(';').next()).map(str::to_string);
        let body = resp.body_mut().with_config().limit(max as u64).read_to_vec().map_err(map_error)?;
        Ok(Answer { status, body, location, set_cookie })
    }

    /// One call with a method (`GET`, `POST` or `DELETE`), extra headers and an optional body. No redirect is followed here
    /// (see [`Client::download`]). A body is sent as JSON. The headers are the caller's; nothing here logs them.
    pub fn request(&self, method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>, max: usize) -> Result<Answer, HttpError> {
        self.check(url)?;
        let resp = match (method, body) {
            ("GET", None) => {
                let mut r = self.agent.get(url);
                for (k, v) in headers {
                    r = r.header(*k, *v);
                }
                r.call()
            }
            ("DELETE", None) => {
                let mut r = self.agent.delete(url);
                for (k, v) in headers {
                    r = r.header(*k, *v);
                }
                r.call()
            }
            ("POST", b) => {
                // A body is JSON unless the caller names its own `Content-Type` (the form post of the Google token call).
                let own_type = headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
                let mut r = self.agent.post(url);
                if !own_type {
                    r = r.header("Content-Type", "application/json");
                }
                for (k, v) in headers {
                    r = r.header(*k, *v);
                }
                r.send(b.unwrap_or(b"{}"))
            }
            _ => return Err(HttpError::BadAddress),
        };
        Self::finish(resp.map_err(map_error)?, max)
    }

    fn auth(bearer: Option<&str>) -> Vec<(&'static str, String)> {
        bearer.map(|t| ("Authorization", format!("Bearer {t}"))).into_iter().collect()
    }

    fn with_auth(&self, method: &str, url: &str, bearer: Option<&str>, body: Option<&[u8]>, max: usize) -> Result<Answer, HttpError> {
        let owned = Self::auth(bearer);
        let headers: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (*k, v.as_str())).collect();
        self.request(method, url, &headers, body, max)
    }

    /// One GET with an optional bearer token.
    pub fn get(&self, url: &str, bearer: Option<&str>, max: usize) -> Result<Answer, HttpError> {
        self.with_auth("GET", url, bearer, None, max)
    }

    /// One POST with a JSON body.
    pub fn post_json(&self, url: &str, bearer: Option<&str>, body: &[u8], max: usize) -> Result<Answer, HttpError> {
        self.with_auth("POST", url, bearer, Some(body), max)
    }

    pub fn delete(&self, url: &str, bearer: Option<&str>, max: usize) -> Result<Answer, HttpError> {
        self.with_auth("DELETE", url, bearer, None, max)
    }

    /// The one download of a linked dashboard: a GET of an address with no token, redirects followed up to 3 times (each
    /// one HTTPS), the body capped at `max` bytes. A status other than 200 is `Ok` with that status in `status`.
    pub fn download(&self, url: &str, max: usize) -> Result<(u16, Download), HttpError> {
        let mut at = url.to_string();
        for _ in 0..=MAX_REDIRECTS {
            let a = self.get(&at, None, max)?;
            if matches!(a.status, 301 | 302 | 303 | 307 | 308) {
                let next = a.location.ok_or(HttpError::Redirect)?;
                at = resolve(&at, &next)?;
                continue;
            }
            return Ok((a.status, Download { final_url: at, body: a.body }));
        }
        Err(HttpError::Redirect)
    }
}

/// A `Location` value against the address it came from: a full address, or a path on the same host.
fn resolve(base: &str, location: &str) -> Result<String, HttpError> {
    if location.contains("://") {
        return Ok(location.to_string());
    }
    let (scheme, host) = scheme_and_host(base)?;
    let rest = &base[scheme.len() + 3..];
    let auth = rest.split(['/', '?', '#']).next().unwrap_or(&host);
    if let Some(path) = location.strip_prefix('/') {
        if path.starts_with('/') {
            return Err(HttpError::Redirect); // a scheme-relative address: not followed
        }
        return Ok(format!("{scheme}://{auth}/{path}"));
    }
    Err(HttpError::Redirect)
}

fn map_error(e: ureq::Error) -> HttpError {
    match e {
        ureq::Error::BodyExceedsLimit(_) => HttpError::TooBig,
        ureq::Error::RequireHttpsOnly(_) => HttpError::NotHttps,
        ureq::Error::BadUri(_) => HttpError::BadAddress,
        ureq::Error::Timeout(_) => HttpError::Network("timeout".to_string()),
        ureq::Error::Io(e) => HttpError::Network(format!("io {:?}", e.kind())),
        ureq::Error::ConnectionFailed => HttpError::Network("connection failed".to_string()),
        ureq::Error::HostNotFound => HttpError::Network("host not found".to_string()),
        _ => HttpError::Network("request failed".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Maintainer rule: quantum-safe keys where possible. The client takes the provider of `ureq`'s `rustls` feature (aws-lc-rs); with
    /// `prefer-post-quantum` its first key exchange group is the hybrid X25519MLKEM768.
    #[test]
    fn the_client_offers_the_post_quantum_hybrid_key_exchange_first() {
        let provider = rustls::crypto::aws_lc_rs::default_provider();
        assert_eq!(provider.kx_groups[0].name(), rustls::NamedGroup::X25519MLKEM768);
    }

    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// A one-thread test server: for each connection it reads the request head, and answers with `answer(head)`.
    fn serve(answer: impl Fn(&str) -> Vec<u8> + Send + 'static) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            let mut heads = Vec::new();
            l.set_nonblocking(false).unwrap();
            let (mut s, _) = l.accept().unwrap();
            let mut buf = vec![0u8; 8192];
            let mut n = 0;
            // Read the head and the whole body: a client that is still writing meets a closed socket otherwise.
            loop {
                let k = s.read(&mut buf[n..]).unwrap();
                n += k;
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                if let Some(h) = text.find("\r\n\r\n") {
                    let len = text[..h].to_ascii_lowercase().split("content-length:").nth(1).and_then(|v| v.split("\r\n").next()).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                    if n >= h + 4 + len {
                        break;
                    }
                }
                if k == 0 {
                    break;
                }
            }
            let head = String::from_utf8_lossy(&buf[..n]).to_string();
            let out = answer(&head);
            s.write_all(&out).unwrap();
            heads.push(head);
            heads
        });
        (url, h)
    }

    fn reply(status: &str, extra: &str, body: &[u8]) -> Vec<u8> {
        let mut v = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n", body.len()).into_bytes();
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn a_release_shape_client_refuses_plain_http_and_bad_addresses() {
        let c = Client::new(Duration::from_secs(5), false);
        assert_eq!(c.get("http://127.0.0.1:1/x", None, 10).unwrap_err(), HttpError::NotHttps);
        assert_eq!(c.get("ftp://example.com/x", None, 10).unwrap_err(), HttpError::BadAddress);
        assert_eq!(c.get("https://user:pw@example.com/x", None, 10).unwrap_err(), HttpError::BadAddress);
        assert_eq!(c.get("no-scheme", None, 10).unwrap_err(), HttpError::BadAddress);
        assert_eq!(c.post_json("http://127.0.0.1:1/x", None, b"{}", 10).unwrap_err(), HttpError::NotHttps);
    }

    #[test]
    fn the_server_address_is_unset_until_stage_8_and_a_dev_address_may_be_http() {
        assert_eq!(BUILT_IN_SERVER, None, "no public server address before stage 8");
        assert_eq!(sync_server_from(None, None), None);
        assert_eq!(sync_server_from(None, Some("http://127.0.0.1:18787/".into())), Some(("http://127.0.0.1:18787".to_string(), true)));
        assert_eq!(sync_server_from(None, Some("https://s.example".into())), Some(("https://s.example".to_string(), false)));
        assert_eq!(sync_server_from(None, Some("ftp://x".into())), None);
        assert_eq!(sync_server_from(Some("https://built.in/"), None), Some(("https://built.in".to_string(), false)));
        assert!(same_origin("https://a.example/x?y", "https://A.example"));
        assert!(!same_origin("https://a.example/x", "https://a.example.evil.com/x"));
        assert!(!same_origin("http://a.example", "https://a.example"));
    }

    #[test]
    fn no_sign_in_page_is_opened_in_a_build_with_no_account_host() {
        // No built-in host before stage 8, and the development switches are not set in the test run.
        assert_eq!(BUILT_IN_ACCOUNT_HOST, None);
        assert!(!account_page_ok("https://account.example/account/add-pc?code=ABCD-EFGH"));
        assert!(!account_page_ok("javascript:alert(1)"));
        assert!(!account_page_ok("file:///etc/passwd"));
        assert!(!account_page_ok(""));
    }

    #[test]
    fn host_of_an_address() {
        assert_eq!(scheme_and_host("https://Example.COM:8443/a?b#c").unwrap(), ("https".to_string(), "example.com".to_string()));
        assert_eq!(scheme_and_host("https://example.com").unwrap().1, "example.com");
        assert!(scheme_and_host("https://").is_err());
        assert!(scheme_and_host("https://exa mple.com").is_err());
    }

    #[test]
    fn get_sends_the_token_and_reads_the_body() {
        let (url, h) = serve(|_| reply("200 OK", "", b"hello"));
        let c = Client::new(Duration::from_secs(5), true);
        let a = c.get(&format!("{url}/v1/hello"), Some("tok123"), 100).unwrap();
        assert_eq!((a.status, a.body.as_slice()), (200, &b"hello"[..]));
        let heads = h.join().unwrap();
        assert!(heads[0].starts_with("GET /v1/hello HTTP/1.1"));
        assert!(heads[0].to_ascii_lowercase().contains("authorization: bearer tok123"));
    }

    #[test]
    fn a_big_body_is_too_big_and_an_error_status_is_an_answer() {
        let (url, h) = serve(|_| reply("200 OK", "", &[b'x'; 500]));
        let c = Client::new(Duration::from_secs(5), true);
        assert_eq!(c.get(&url, None, 100).unwrap_err(), HttpError::TooBig);
        h.join().unwrap();
        let (url, h) = serve(|_| reply("402 Payment Required", "", br#"{"error":{"code":"plan_required"}}"#));
        let a = c.get(&url, None, 1000).unwrap();
        assert_eq!(a.status, 402);
        assert!(String::from_utf8_lossy(&a.body).contains("plan_required"));
        h.join().unwrap();
    }

    #[test]
    fn post_json_sends_the_body() {
        let (url, h) = serve(|_| reply("200 OK", "", b"{}"));
        let c = Client::new(Duration::from_secs(5), true);
        let a = c.post_json(&format!("{url}/v1/pc/start"), None, br#"{"label":"PC 1"}"#, 100).unwrap();
        assert_eq!(a.status, 200);
        let heads = h.join().unwrap();
        assert!(heads[0].starts_with("POST /v1/pc/start"));
        assert!(heads[0].to_ascii_lowercase().contains("content-type: application/json"));
    }

    #[test]
    fn a_redirect_is_followed_on_the_same_host_and_a_redirect_to_plain_http_is_refused() {
        // The same host, a path: followed (two connections, so a small two-answer server).
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            for i in 0..2 {
                let (mut s, _) = l.accept().unwrap();
                let mut buf = vec![0u8; 4096];
                let _ = s.read(&mut buf).unwrap();
                let out = if i == 0 { reply("302 Found", "Location: /file.html\r\n", b"") } else { reply("200 OK", "", b"<html>") };
                s.write_all(&out).unwrap();
            }
        });
        let c = Client::new(Duration::from_secs(5), true);
        let (status, d) = c.download(&format!("{url}/start"), 100).unwrap();
        assert_eq!((status, d.body.as_slice()), (200, &b"<html>"[..]));
        assert!(d.final_url.ends_with("/file.html"));
        h.join().unwrap();
        // A release-shape client never follows a redirect to plain http.
        let (url, h) = serve(|_| reply("302 Found", "Location: http://127.0.0.1:9/x\r\n", b""));
        let strict = Client::new(Duration::from_secs(5), false);
        assert_eq!(resolve("https://a.example/x", "http://127.0.0.1:9/x").unwrap(), "http://127.0.0.1:9/x");
        assert_eq!(strict.get(&url, None, 10).unwrap_err(), HttpError::NotHttps);
        drop(h);
    }

    #[test]
    fn a_dead_port_is_a_network_fault_not_a_panic() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        drop(l);
        let c = Client::new(Duration::from_secs(5), true);
        assert!(matches!(c.get(&url, None, 10).unwrap_err(), HttpError::Network(_)));
    }
}
