//! Own dashboards in the shell. A dashboard is one HTML file. The shell never loads it as a page of its own: the
//! locked box (`ui/box.html`, window label `box`) puts it into a sandboxed frame with a content policy that allows no network
//! at all, and the frame reaches the door only through the box window, which has the dashboard list of the forwarder. Three
//! locks, so one mistake is not enough:
//!
//! 1. the frame is sandboxed with no `allow-same-origin`: the dashboard has an empty origin and cannot reach the box page,
//!    the commands of the shell or the door of the shell;
//! 2. the policy that [`wrap`] puts first in the file (`connect-src 'none'` and the rest) blocks every fetch, socket, form,
//!    frame and `base` change (NOT `<link rel=dns-prefetch>`: no policy directive governs it, see below), and a page that the frame is sent to by a script or a refresh is refused by the
//!    box page's policy (`frame-src 'none'` of `tauri.conf.json`);
//!    Known gap (2026-12-23, read in the Chromium and WebKit sources): an explicit `<link rel=dns-prefetch>` is gated only by the
//!    web view's own setting (Chromium `DNSPrefetchingEnabled`) or content blockers (WebKit), not by the policy, and not by
//!    `x-dns-prefetch-control`. A dashboard can so send a name lookup of an outside name. The Windows test machine measures it.
//! 3. the box has the forwarder list for a `dashboard` client: read calls and events only. The service checks it again.
//!
//! Also here: the ready prompt of "Make my own dashboard", built from `door.describe` and the examples of `spec/door.md`.

use pulse_types::registry::{ForwarderProfile, forwarder_allows};
use serde_json::Value;

/// The spec of the door as the program was built. The ready prompt takes its sample requests and answers from it.
pub const SPEC: &str = include_str!("../../../spec/door.md");

/// The content policy at the top of every dashboard. `'unsafe-inline'` is for the file itself (one HTML file with its own style
/// and script). There is no `'unsafe-eval'`, no `connect-src`, no `frame-src`, no `form-action`, no `base-uri`, no `object-src`:
/// each is `'none'`. Images, fonts and media may be `data:` or `blob:` only.
pub const BOX_POLICY: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; \
font-src data:; media-src data: blob:; connect-src 'none'; frame-src 'none'; child-src 'none'; worker-src 'none'; object-src 'none'; \
form-action 'none'; base-uri 'none'";

/// WebView2 browser arguments of the box window: no name outside localhost resolves (Chromium `--host-resolver-rules`; this stops
/// `<link rel=dns-prefetch>`, which no policy governs), no peer connection may use the network except through a proxy, and the two features
/// that wry turns off by default stay off. Windows only; the box window has its own data folder because of these arguments.
pub const BOX_BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --force-webrtc-ip-handling-policy=disable_non_proxied_udp \
--host-resolver-rules=\"MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE *.localhost\"";

/// Takes WebRTC away from the page (every system). Run first in the box page and in every dashboard page. It does not stop a fresh
/// about:blank frame of a dashboard: the web view setting above (Windows) and the hostile test rows are what hold that.
pub const NO_WEBRTC_SCRIPT: &str = "(function(){['RTCPeerConnection','webkitRTCPeerConnection','RTCDataChannel','RTCSessionDescription',\
'RTCIceCandidate','RTCRtpSender','RTCRtpReceiver'].forEach(function(n){try{Object.defineProperty(window,n,{value:undefined,configurable:false,writable:false});}catch(_){}});})();";

/// The small helper that every dashboard gets as `pulse`: `pulse.call(method, params)` returns a promise, and `pulse.on(fn)` hears
/// the door events as `fn(method, params)`. It only passes messages to the box page, which holds the forwarder.
const SHIM: &str = "(function(){var n=0,p={},l=[];window.pulse={call:function(m,a){return new Promise(function(ok,no){var i=++n;p[i]=[ok,no];\
parent.postMessage({pulse:'call',id:i,method:String(m),params:a||{}},'*');});},on:function(f){if(typeof f==='function')l.push(f);}};\
addEventListener('message',function(e){var d=e.data;if(e.source!==parent||!d||typeof d!=='object')return;\
if(d.pulse==='answer'&&p[d.id]){var x=p[d.id];delete p[d.id];if(d.ok)x[0](d.result);else x[1](d.error);}\
else if(d.pulse==='event'){l.slice().forEach(function(f){try{f(d.method,d.params);}catch(_){}});}});})();";

/// The page that the frame shows: the policy first, then the helper, then the file of the person as it is.
pub fn wrap(html: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{BOX_POLICY}\">\
<script>{NO_WEBRTC_SCRIPT}{SHIM}</script></head><body>{html}</body></html>"
    )
}

/// The calls that a dashboard may use, from `door.describe`: the calls of the box list (session, read, events) that a person's
/// connection may make. The door answer is the source, so a call of a later stage is in the prompt without a change here.
pub fn dashboard_calls(describe: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for call in describe.get("calls").and_then(Value::as_array).into_iter().flatten() {
        let (Some(name), Some(summary)) = (call.get("name").and_then(Value::as_str), call.get("summary").and_then(Value::as_str)) else { continue };
        let person = call.get("callers").and_then(Value::as_array).is_some_and(|c| c.iter().any(|x| x == "os_user"));
        if person && forwarder_allows(ForwarderProfile::Dashboard, name) {
            out.push((name.to_string(), summary.to_string()));
        }
    }
    out
}

/// The examples of `spec/door.md` for one call: its request and its response, as the spec writes them (sample data only).
pub fn spec_examples(spec: &str, name: &str) -> Option<(String, String)> {
    let find = |kind: &str| -> Option<String> {
        let head = format!("Example: {name} {kind}\n```json\n");
        let start = spec.find(&head)? + head.len();
        let end = spec[start..].find("\n```")?;
        Some(spec[start..start + end].to_string())
    };
    Some((find("request")?, find("response")?))
}

/// The ready prompt. It holds the rules of the box, the calls with a sample for each, and nothing of the person's data (the
/// samples are the invented ones of the spec). The person adds what they want to see after it.
pub fn prompt(describe: &Value, spec: &str) -> String {
    let calls = dashboard_calls(describe);
    let mut p = String::new();
    p.push_str(
        "I want you to make a dashboard for Pulse, a program that shows my screen time. A dashboard is ONE HTML file. Pulse shows it \
in a locked box. Write only the file, in one code block, and nothing else in it that is not HTML.\n\n\
Ask me first what I want to see and how it should look. Then make it.\n\n\
Rules of the locked box:\n\
- One file. Put the style in a <style> tag and the script in a <script> tag. Do not use any other file.\n\
- No network at all. Do not load fonts, images, scripts, styles or data from any address. A picture must be inline (data: or an SVG). \
Every fetch, WebSocket, link, form and frame is blocked.\n\
- The dashboard only reads. It cannot change a setting, a goal or a limit.\n\
- Do not use eval or new Function.\n\
- Pulse gives the page a helper named `pulse`:\n\
    const today = await pulse.call('usage.today', {});   // the answer is the `result` of the call below\n\
    pulse.call('events.subscribe', { topics: ['usage.changed'] });   // then hear the events:\n\
    pulse.on((method, params) => { if (method === 'usage.changed') { /* draw again */ } });\n\
- A failed call throws an error with a `name` (for example `not_running` when the service is off). Show a short plain message, not a blank page.\n\
- Make the page work at any window size, and give it a light and a dark look that follow `prefers-color-scheme`.\n\
- Show times as hours and minutes. The numbers are seconds.\n\n\
The calls that you may use (name, what it does, then a sample request and a sample answer; the samples are invented, they are not my data):\n\n",
    );
    for (name, summary) in &calls {
        p.push_str(&format!("### {name}\n{summary}\n"));
        if let Some((req, resp)) = spec_examples(spec, name) {
            p.push_str(&format!("Request:\n{req}\nAnswer:\n{resp}\n"));
        }
        p.push('\n');
    }
    p.push_str("Events you may subscribe to with events.subscribe: usage.changed, front_app.changed, session.changed, alert.raised, alert.cleared, rules.changed, settings.changed, capabilities.changed, update.changed.\n");
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A `door.describe` answer built from the registry, as the service builds it.
    fn describe() -> Value {
        json!({ "door_version": 1, "calls": pulse_types::registry::describe_calls() })
    }

    #[test]
    fn the_policy_allows_no_network_and_no_way_out() {
        for must in ["default-src 'none'", "connect-src 'none'", "frame-src 'none'", "form-action 'none'", "base-uri 'none'", "object-src 'none'", "worker-src 'none'"] {
            assert!(BOX_POLICY.contains(must), "{must}");
        }
        assert!(!BOX_POLICY.contains("unsafe-eval"));
        // No address of any kind: not a scheme that reaches out, not a wildcard, not 'self'.
        for bad in ["http:", "https:", "ws:", "wss:", "*", "'self'", "ipc:", "blob: http", "localhost", "127.0.0.1"] {
            assert!(!BOX_POLICY.contains(bad), "{bad}");
        }
        // Where a source is allowed at all, it is `data:`, `blob:` or the inline file.
        for part in BOX_POLICY.split(';') {
            let words: Vec<&str> = part.split_whitespace().collect();
            let Some((directive, sources)) = words.split_first() else { continue };
            for s in sources {
                assert!(matches!(*s, "'none'" | "'unsafe-inline'" | "data:" | "blob:"), "{directive} allows {s}");
            }
        }
    }

    #[test]
    fn the_policy_comes_first_and_the_file_comes_last_and_unchanged() {
        let hostile = "<script>fetch('https://example.com')</script><meta http-equiv=refresh content='0;url=https://example.com'>";
        let page = wrap(hostile);
        let policy_at = page.find("Content-Security-Policy").expect("policy");
        let file_at = page.find(hostile).expect("the file is in the page as it is");
        assert!(policy_at < file_at, "the policy is parsed before any line of the file");
        assert!(page.starts_with("<!doctype html>"));
        // The helper that the file gets has no address in it.
        assert!(!SHIM.contains("http") && !SHIM.contains("fetch") && !SHIM.contains("XMLHttp"), "the helper holds no address and no request");
    }

    #[test]
    fn the_prompt_names_only_the_calls_of_the_box() {
        let spec = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../spec/door.md")).expect("spec");
        let calls = dashboard_calls(&describe());
        assert!(calls.iter().any(|(n, _)| n == "usage.today"));
        assert!(calls.iter().any(|(n, _)| n == "events.subscribe"));
        for (name, _) in &calls {
            assert!(forwarder_allows(ForwarderProfile::Dashboard, name), "{name}");
            let call = pulse_types::registry::find_call(name).expect("call");
            assert!(!matches!(call.class, pulse_types::session::CallClass::Change | pulse_types::session::CallClass::Admin | pulse_types::session::CallClass::Confirm), "{name}");
        }
        for never in ["goal.set", "limit.put", "data.delete_all", "dashboards.add", "dashboards.propose", "dashboards.activate", "dashboards.remove", "confirm.answer", "service.stop"] {
            assert!(!calls.iter().any(|(n, _)| n == never), "{never}");
        }
        let text = prompt(&describe(), &spec);
        assert!(text.contains("### usage.today"));
        assert!(text.contains("\"method\": \"usage.today\""), "a sample request of the spec is in the prompt");
        assert!(!text.contains("### goal.set"));
    }
}
