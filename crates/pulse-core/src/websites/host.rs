//! The host name of a site, cut by the 2.x rules (`BrowserTabInspector.ExtractHostname`, the project notes section 5).
//!
//! The helper cuts the host name from the address text of the browser; a full address never leaves the helper.

use std::collections::HashSet;
use std::sync::OnceLock;

/// The two-label public suffixes of 2.x (`BrowserTabInspector.cs`). Not the full Public Suffix List: a site under another
/// suffix keeps its last two labels. This is the 2.x rule and it stays (a card of its own may replace it).
const TWO_LABEL_SUFFIXES: [&str; 20] = [
    "co.uk", "org.uk", "gov.uk", "ac.uk", "me.uk", "net.uk", "co.jp", "co.in", "co.nz", "co.za", "co.kr", "com.au", "com.br", "com.mx", "com.cn",
    "com.sg", "com.hk", "com.tw", "org.au", "net.au",
];

/// The longest host name that the door takes (`site.report`).
pub const MAX_HOST_BYTES: usize = 253;

fn suffixes() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| TWO_LABEL_SUFFIXES.iter().copied().collect())
}

/// Cut the text of an address down to the main host name, or `None` when it is not a web address (a blank text, a page of
/// the browser itself, a file, plain words). The path, the query, the fragment, the port and the user name are dropped here.
pub fn cut_host(address: &str) -> Option<String> {
    let text = address.trim();
    if text.is_empty() {
        return None;
    }
    let rest = match scheme_of(text) {
        Some((scheme, after)) => {
            if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
                return None;
            }
            after.strip_prefix("//")?
        }
        // No scheme: the browser shows a plain https page without it (2.x adds `https://`).
        None => text,
    };
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or("");
    let authority = authority.rsplit('@').next().unwrap_or("");
    let host = strip_port(authority)?;
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if !is_host_name(&host) {
        return None;
    }
    Some(registrable(&host))
}

/// The scheme and the text after the colon, when the text starts with a scheme (`https://x`, `about:blank`). A word that is
/// followed by a port (`localhost:3000/x`) is a host, not a scheme.
fn scheme_of(text: &str) -> Option<(&str, &str)> {
    let colon = text.find(':')?;
    let (scheme, after) = (&text[..colon], &text[colon + 1..]);
    let mut chars = scheme.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    if !first_ok || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    let digits = after.bytes().take_while(u8::is_ascii_digit).count();
    let port_follows = digits > 0 && (after[digits..].is_empty() || after[digits..].starts_with(['/', '?', '#']));
    if port_follows { None } else { Some((scheme, after)) }
}

/// The host part of an authority without the port. A bracketed address (IPv6) is not a name: `None`.
fn strip_port(authority: &str) -> Option<&str> {
    if authority.starts_with('[') {
        return None;
    }
    Some(match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
        Some(_) => return None,
        None => authority,
    })
}

/// Letters, digits, dot, hyphen and underscore only, no empty label, within the door's length limit.
pub fn is_host_name(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= MAX_HOST_BYTES
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        && host.split('.').all(|l| !l.is_empty())
}

fn is_ip4(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// The main host: the last two labels, or three under a known two-label suffix. An IPv4 address stays whole (2.x cut it to
/// its last two numbers, which named no site).
fn registrable(host: &str) -> String {
    if is_ip4(host) {
        return host.to_string();
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() <= 2 {
        return host.to_string();
    }
    let n = labels.len();
    let last_two = format!("{}.{}", labels[n - 2], labels[n - 1]);
    if suffixes().contains(last_two.as_str()) { format!("{}.{}", labels[n - 3], last_two) } else { last_two }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(a: &str) -> Option<String> {
        cut_host(a)
    }

    /// `ExtractHostname_NullOrBlank_ReturnsNull`.
    #[test]
    fn a_blank_address_gives_no_host() {
        for t in ["", " ", "   ", "\t"] {
            assert_eq!(h(t), None);
        }
    }

    /// `ExtractHostname_PlainHostname_NoScheme`.
    #[test]
    fn a_plain_host_without_a_scheme_is_a_host() {
        assert_eq!(h("example.com"), Some("example.com".to_string()));
        assert_eq!(h("example.com/page"), Some("example.com".to_string()));
    }

    /// `ExtractHostname_FullUrlWithScheme_DiscardsPathAndQuery`.
    #[test]
    fn the_path_and_the_query_are_dropped() {
        assert_eq!(h("https://example.com/a/b?c=d#e"), Some("example.com".to_string()));
        assert_eq!(h("http://example.com:8080/x"), Some("example.com".to_string()));
        let host = h("https://me:pw@www.shop.example.com:8443/a/b?c=d#e").unwrap();
        assert_eq!(host, "example.com");
        assert!(is_host_name(&host));
    }

    /// `ExtractHostname_CollapsesCommonSubdomains`: `www` is dropped and `mail.google.com` is `google.com`.
    #[test]
    fn common_subdomains_collapse() {
        assert_eq!(h("https://www.example.com/"), Some("example.com".to_string()));
        assert_eq!(h("https://mail.google.com/mail"), Some("google.com".to_string()));
        assert_eq!(h("https://docs.google.com/document"), Some("google.com".to_string()));
    }

    /// `ExtractHostname_TwoLabelPublicSuffix_KeepsThreeLabels`.
    #[test]
    fn a_two_label_suffix_keeps_three_labels() {
        assert_eq!(h("https://www.bbc.co.uk/news"), Some("bbc.co.uk".to_string()));
        assert_eq!(h("https://shop.example.com.au/"), Some("example.com.au".to_string()));
    }

    /// `ExtractHostname_UnknownSuffix_FallsBackToLastTwoLabels` (2.x: `.com.ng` collapses wrongly; the rule stays).
    #[test]
    fn an_unknown_suffix_keeps_the_last_two_labels() {
        assert_eq!(h("https://a.b.example.com.ng/"), Some("com.ng".to_string()));
    }

    /// `ExtractHostname_NonHttpScheme_ReturnsNull` and `ExtractHostname_GarbageText_ReturnsNull`.
    #[test]
    fn other_schemes_and_garbage_give_no_host() {
        for t in ["ftp://example.com", "file:///C:/x.txt", "chrome://settings", "about:blank", "edge://newtab", "not a host", "https://", "[::1]"] {
            assert_eq!(h(t), None, "address: {t}");
        }
    }
}
