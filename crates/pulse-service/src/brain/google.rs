//! The Google step of the app's sign-in: OAuth for installed apps, Authorization Code flow with PKCE (RFC 7636) and
//! a loopback redirect (RFC 8252). The service listens on `127.0.0.1` on a port the system picks, the person signs in with Google in the
//! default browser, Google redirects the browser to that port with a `code`, and the service trades the code for an `id_token`
//! (scopes `openid email`). The `id_token` goes to the sync server and is kept nowhere else: not in the data file, not in a log.
//! Nothing here needs the network except `exchange`; the rest is plain text work and is tested with no network.

use pulse_update::sha256::Sha256;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

/// Why the browser step did not give a code.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// The person (or Google) refused: the redirect carries `error=`.
    Refused,
    /// No answer before the deadline.
    TimedOut,
    /// The sign-in was cancelled in Pulse.
    Cancelled,
    /// The socket failed.
    Io,
}

pub(crate) fn b64url(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        if c.len() > 1 {
            out.push(A[(n >> 6) as usize & 63] as char);
        }
        if c.len() > 2 {
            out.push(A[n as usize & 63] as char);
        }
    }
    out
}

/// The `code_challenge` of a `code_verifier`: BASE64URL(SHA-256(verifier)), method `S256`.
pub(crate) fn challenge(verifier: &str) -> String {
    let mut h = Sha256::new();
    h.update(verifier.as_bytes());
    b64url(&h.finish())
}

pub(crate) fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(crate) fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
                out.push(u8::from_str_radix(h, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// The address the person opens: Google's sign-in page for this client, with the PKCE challenge, the state and the loopback address.
pub(crate) fn auth_url(client_id: &str, port: u16, state: &str, challenge: &str) -> String {
    format!(
        "{}?client_id={}&redirect_uri={}&response_type=code&scope={}&code_challenge={challenge}&code_challenge_method=S256&state={state}",
        pulse_http::GOOGLE_AUTH_URL,
        percent_encode(client_id),
        percent_encode(&redirect_uri(port)),
        percent_encode("openid email"),
    )
}

pub(crate) fn redirect_uri(port: u16) -> String {
    format!("http://127.0.0.1:{port}/")
}

/// The form body of the token call.
pub(crate) fn token_form(client_id: &str, secret: Option<&str>, code: &str, verifier: &str, port: u16) -> String {
    let mut f = format!(
        "grant_type=authorization_code&code={}&client_id={}&code_verifier={}&redirect_uri={}",
        percent_encode(code),
        percent_encode(client_id),
        percent_encode(verifier),
        percent_encode(&redirect_uri(port))
    );
    if let Some(s) = secret {
        f.push_str(&format!("&client_secret={}", percent_encode(s)));
    }
    f
}

/// The `id_token` of the answer of the token call.
pub(crate) fn id_token_of(body: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    v["id_token"].as_str().filter(|t| !t.is_empty()).map(str::to_string)
}

/// What one request on the loopback port says.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Redirect {
    Code(String),
    Refused,
    /// Not the redirect of this sign-in (a favicon call, a wrong state): the listener goes on waiting.
    Other,
}

/// The first line of an HTTP request (`GET /?code=..&state=.. HTTP/1.1`) against the state of this sign-in.
pub(crate) fn parse_redirect(head: &str, state: &str) -> Redirect {
    let mut it = head.lines().next().unwrap_or("").split(' ');
    let (Some("GET"), Some(target)) = (it.next(), it.next()) else { return Redirect::Other };
    let Some(query) = target.strip_prefix("/?") else { return Redirect::Other };
    let (mut code, mut st, mut err) = (None, None, false);
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k {
            "code" => code = percent_decode(v),
            "state" => st = percent_decode(v),
            "error" => err = true,
            _ => {}
        }
    }
    if st.as_deref() != Some(state) {
        return Redirect::Other;
    }
    if err {
        return Redirect::Refused;
    }
    code.filter(|c| !c.is_empty()).map_or(Redirect::Other, Redirect::Code)
}

/// One sign-in on the loopback port.
pub(crate) struct Flow {
    listener: TcpListener,
    pub port: u16,
    pub state: String,
    pub verifier: String,
}

impl Flow {
    pub(crate) fn new() -> std::io::Result<Flow> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let mut r = [0u8; 48];
        pulse_store::os_random(&mut r)?;
        // 32 random bytes make the verifier (43 characters, inside the 43 to 128 of RFC 7636); 16 make the state.
        Ok(Flow { listener, port, state: b64url(&r[32..]), verifier: b64url(&r[..32]) })
    }

    pub(crate) fn auth_url(&self, client_id: &str) -> String {
        auth_url(client_id, self.port, &self.state, &challenge(&self.verifier))
    }

    /// Waits for the redirect of the browser. `cancelled` is asked about every 100 ms.
    pub(crate) fn wait_code(&self, deadline: Instant, cancelled: &dyn Fn() -> bool) -> Result<String, Stop> {
        loop {
            if cancelled() {
                return Err(Stop::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(Stop::TimedOut);
            }
            match self.listener.accept() {
                Ok((mut s, _)) => match answer(&mut s, &self.state) {
                    Redirect::Code(c) => return Ok(c),
                    Redirect::Refused => return Err(Stop::Refused),
                    Redirect::Other => {}
                },
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
                Err(_) => return Err(Stop::Io),
            }
        }
    }
}

const DONE_PAGE: &str = "<!doctype html><meta charset=\"utf-8\"><title>Pulse</title><p>You can close this tab and go back to Pulse.</p>";

/// Reads the head of one request, answers it, and says what it was.
fn answer(s: &mut TcpStream, state: &str) -> Redirect {
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = [0u8; 8192];
    let mut n = 0;
    while n < buf.len() {
        match s.read(&mut buf[n..]) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
        if buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let r = parse_redirect(&String::from_utf8_lossy(&buf[..n]), state);
    let (status, body) = if r == Redirect::Other { ("404 Not Found", "") } else { ("200 OK", DONE_PAGE) };
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_is_the_one_of_rfc_7636() {
        // RFC 7636 appendix B.
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn b64url_has_no_padding_and_no_plus_or_slash() {
        assert_eq!(b64url(&[0xfb, 0xff]), "-_8");
        assert_eq!(b64url(b"f"), "Zg");
        assert_eq!(b64url(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn the_auth_address_names_the_loopback_scope_and_challenge() {
        let u = auth_url("id.apps", 40123, "st", "ch");
        assert!(u.starts_with("https://accounts.google.com/o/oauth2/v2/auth?client_id=id.apps&"));
        assert!(u.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A40123%2F"));
        assert!(u.contains("scope=openid%20email") && u.contains("response_type=code"));
        assert!(u.contains("code_challenge=ch&code_challenge_method=S256&state=st"));
        assert!(pulse_http::account_page_ok(&u), "the shell may open it");
    }

    #[test]
    fn the_redirect_is_read_against_the_state() {
        assert_eq!(parse_redirect("GET /?state=s1&code=4%2F0A-b HTTP/1.1\r\n", "s1"), Redirect::Code("4/0A-b".to_string()));
        assert_eq!(parse_redirect("GET /?state=other&code=x HTTP/1.1", "s1"), Redirect::Other);
        assert_eq!(parse_redirect("GET /?code=x HTTP/1.1", "s1"), Redirect::Other);
        assert_eq!(parse_redirect("GET /?error=access_denied&state=s1 HTTP/1.1", "s1"), Redirect::Refused);
        assert_eq!(parse_redirect("GET /favicon.ico HTTP/1.1", "s1"), Redirect::Other);
        assert_eq!(parse_redirect("POST /?state=s1&code=x HTTP/1.1", "s1"), Redirect::Other);
    }

    #[test]
    fn the_token_form_carries_the_verifier_and_the_secret_only_when_there_is_one() {
        let f = token_form("id", None, "4/x", "ver", 5);
        assert!(f.contains("code=4%2Fx") && f.contains("code_verifier=ver") && f.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A5%2F"));
        assert!(!f.contains("client_secret"));
        assert!(token_form("id", Some("s e"), "c", "v", 5).ends_with("&client_secret=s%20e"));
        assert_eq!(id_token_of(br#"{"id_token":"a.b.c","access_token":"zzz"}"#).as_deref(), Some("a.b.c"));
        assert_eq!(id_token_of(br#"{"error":"invalid_grant"}"#), None);
    }

    /// The loopback part over a real local socket, with a thread that plays the browser. No network.
    #[test]
    fn the_loopback_gets_the_code_and_ignores_other_calls() {
        let flow = Flow::new().expect("a loopback port");
        assert!(flow.verifier.len() >= 43 && flow.verifier.len() <= 128);
        let (port, state) = (flow.port, flow.state.clone());
        let browser = std::thread::spawn(move || {
            let call = |path: &str| {
                let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
                write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
                let mut out = String::new();
                s.read_to_string(&mut out).unwrap();
                out
            };
            assert!(call("/favicon.ico").starts_with("HTTP/1.1 404"));
            assert!(call("/?state=wrong&code=bad").starts_with("HTTP/1.1 404"));
            assert!(call(&format!("/?state={state}&code=good%2Fcode")).starts_with("HTTP/1.1 200"));
        });
        let code = flow.wait_code(Instant::now() + Duration::from_secs(10), &|| false).expect("the code");
        assert_eq!(code, "good/code");
        browser.join().unwrap();
    }

    #[test]
    fn the_wait_ends_on_cancel_and_on_the_deadline() {
        let flow = Flow::new().unwrap();
        assert_eq!(flow.wait_code(Instant::now() + Duration::from_secs(5), &|| true), Err(Stop::Cancelled));
        assert_eq!(flow.wait_code(Instant::now(), &|| false), Err(Stop::TimedOut));
    }
}
