//! The text of an alert toast, with no system call (a macOS test machine tests it).
//!
//! The toast carries the alert id, the kind and the click target in its `launch` text, so that a click works after
//! a restart of the service (`spec/door.md` E.5, `sys.alert_clicked`).

use pulse_types::model::{AlertKind, ClickTarget};

/// The text that goes in the `launch` argument of a toast. Only plain words: the alert id is random hex, the kind
/// and the click target are names of the door.
pub fn launch_text(alert_id: &str, kind: AlertKind, click: ClickTarget) -> String {
    format!("pulse=1&alert={alert_id}&kind={}&click={}", kind.wire_name(), click.wire_name())
}

/// The argument of a button of the toast: the launch text and the id of the button. The ids are words of the door
/// (`more_time`), so only letters, digits and `_` are kept; a button with another id gets no argument and is left out.
pub fn button_text(alert_id: &str, kind: AlertKind, click: ClickTarget, button: &str) -> Option<String> {
    (!button.is_empty() && button.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')).then(|| format!("{}&button={button}", launch_text(alert_id, kind, click)))
}

/// The reverse of [`launch_text`]. A text that Pulse did not write gives `None`. A kind or a target that this build
/// does not know reads as `Unknown` (door section B). A `button` in the text is left out (see [`parse_launch_button`]).
pub fn parse_launch(text: &str) -> Option<(String, AlertKind, ClickTarget)> {
    parse_launch_button(text).map(|(a, k, c, _)| (a, k, c))
}

/// Like [`parse_launch`], and the id of the button that was pressed (`None` for a click on the toast itself).
pub fn parse_launch_button(text: &str) -> Option<(String, AlertKind, ClickTarget, Option<String>)> {
    let mut is_pulse = false;
    let mut button = None;
    let (mut alert, mut kind, mut click) = (None, None, None);
    for pair in text.split('&') {
        let (k, v) = pair.split_once('=')?;
        match k {
            "pulse" => is_pulse = v == "1",
            "alert" => alert = Some(v.to_string()),
            "kind" => kind = Some(AlertKind::ALL.iter().copied().find(|a| a.wire_name() == v).unwrap_or(AlertKind::Unknown)),
            "click" => click = Some(ClickTarget::ALL.iter().copied().find(|c| c.wire_name() == v).unwrap_or(ClickTarget::Unknown)),
            "button" if !v.is_empty() => button = Some(v.to_string()),
            _ => {}
        }
    }
    if !is_pulse {
        return None;
    }
    Some((alert?, kind?, click?, button))
}

pub fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // XML 1.0 has no room for most control characters.
            c if (c as u32) < 0x20 && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

/// The toast as XML: two lines of text and the system sound of 2.x (`ms-winsoundevent:Notification.Default`), or
/// no sound. `buttons` are the `(id, text)` of the buttons; none gives the toast of before.
pub fn toast_xml(alert_id: &str, kind: AlertKind, click: ClickTarget, title: &str, body: &str, sound: bool, buttons: &[(String, String)]) -> String {
    let audio = if sound { "<audio src=\"ms-winsoundevent:Notification.Default\"/>" } else { "<audio silent=\"true\"/>" };
    let actions: String = buttons
        .iter()
        .filter_map(|(id, text)| {
            let arg = button_text(alert_id, kind, click, id)?;
            Some(format!("<action content=\"{}\" arguments=\"{}\" activationType=\"foreground\"/>", xml_escape(text), xml_escape(&arg)))
        })
        .collect();
    let actions = if actions.is_empty() { String::new() } else { format!("<actions>{actions}</actions>") };
    format!(
        "<toast launch=\"{}\" activationType=\"foreground\"><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual>{actions}{audio}</toast>",
        xml_escape(&launch_text(alert_id, kind, click)),
        xml_escape(title),
        xml_escape(body),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_text_round_trips() {
        let t = launch_text("9b27d4e86a105c3f", AlertKind::Limit, ClickTarget::Limits);
        assert_eq!(t, "pulse=1&alert=9b27d4e86a105c3f&kind=limit&click=limits");
        assert_eq!(parse_launch(&t), Some(("9b27d4e86a105c3f".to_string(), AlertKind::Limit, ClickTarget::Limits)));
        assert_eq!(parse_launch("something=else"), None);
        assert_eq!(parse_launch("pulse=1&alert=x"), None);
        // a word of a newer release reads as Unknown, not as an error
        assert_eq!(
            parse_launch("pulse=1&alert=x&kind=brand_new&click=elsewhere"),
            Some(("x".to_string(), AlertKind::Unknown, ClickTarget::Unknown))
        );
    }

    #[test]
    fn every_kind_and_target_survives_the_launch_text() {
        for kind in AlertKind::ALL {
            for click in ClickTarget::ALL {
                let t = launch_text("abc", *kind, *click);
                assert_eq!(parse_launch(&t), Some(("abc".to_string(), *kind, *click)));
            }
        }
    }

    #[test]
    fn a_button_comes_back_with_its_id_and_the_toast_shows_it() {
        let t = button_text("9b27", AlertKind::Limit, ClickTarget::Limits, "more_time").expect("a word of the door");
        assert_eq!(t, "pulse=1&alert=9b27&kind=limit&click=limits&button=more_time");
        assert_eq!(parse_launch_button(&t), Some(("9b27".to_string(), AlertKind::Limit, ClickTarget::Limits, Some("more_time".to_string()))));
        // a click on the toast itself has no button, and the old reader ignores the field
        assert_eq!(parse_launch_button(&launch_text("9b27", AlertKind::Limit, ClickTarget::Limits)).map(|x| x.3), Some(None));
        assert_eq!(parse_launch(&t), Some(("9b27".to_string(), AlertKind::Limit, ClickTarget::Limits)));
        // an id that is not a plain word never reaches the argument
        assert_eq!(button_text("9b27", AlertKind::Limit, ClickTarget::Limits, "a&b=c"), None);
        let xml = toast_xml("9b27", AlertKind::Limit, ClickTarget::Limits, "t", "b", false, &[("more_time".to_string(), "5 more <minutes>".to_string()), ("x&y".to_string(), "no".to_string())]);
        assert!(xml.contains("<actions><action content=\"5 more &lt;minutes&gt;\" arguments=\"pulse=1&amp;alert=9b27&amp;kind=limit&amp;click=limits&amp;button=more_time\" activationType=\"foreground\"/></actions>"));
        assert_eq!(xml.matches("<action ").count(), 1);
    }

    #[test]
    fn xml_has_no_raw_markup_from_the_text() {
        let xml = toast_xml("id1", AlertKind::Limit, ClickTarget::Limits, "A <b> & \"c\"", "Discord: you reached your limit for today.", true, &[]);
        assert!(xml.contains("<text>A &lt;b&gt; &amp; &quot;c&quot;</text>"));
        assert!(xml.contains("launch=\"pulse=1&amp;alert=id1&amp;kind=limit&amp;click=limits\""));
        assert!(xml.contains("ms-winsoundevent:Notification.Default"));
        let quiet = toast_xml("id1", AlertKind::Hint, ClickTarget::ShowOnly, "t", "b", false, &[]);
        assert!(quiet.contains("<audio silent=\"true\"/>"));
        assert_eq!(xml_escape("a\u{1}b"), "ab");
    }
}
