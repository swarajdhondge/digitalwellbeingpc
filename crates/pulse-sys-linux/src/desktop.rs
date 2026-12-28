//! Which desktop and which kind of session this is, from the environment. No system call.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Desktop {
    Gnome,
    Kde,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionType {
    Wayland,
    X11,
    Unknown,
}

/// `XDG_CURRENT_DESKTOP` is a list with colons (`ubuntu:GNOME`, `KDE`). The first match of GNOME or KDE wins.
pub fn parse_desktop(xdg_current_desktop: &str) -> Desktop {
    let up = xdg_current_desktop.to_uppercase();
    let mut found = Desktop::Other;
    for part in up.split(':') {
        match part {
            "KDE" => return Desktop::Kde,
            "GNOME" | "GNOME-CLASSIC" => found = Desktop::Gnome,
            _ => {}
        }
    }
    found
}

pub fn parse_session_type(xdg_session_type: &str) -> SessionType {
    match xdg_session_type.trim().to_ascii_lowercase().as_str() {
        "wayland" => SessionType::Wayland,
        "x11" => SessionType::X11,
        _ => SessionType::Unknown,
    }
}

pub fn detect() -> (Desktop, SessionType) {
    (
        parse_desktop(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()),
        parse_session_type(&std::env::var("XDG_SESSION_TYPE").unwrap_or_default()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_names_of_the_three_systems() {
        assert_eq!(parse_desktop("ubuntu:GNOME"), Desktop::Gnome);
        assert_eq!(parse_desktop("GNOME"), Desktop::Gnome);
        assert_eq!(parse_desktop("KDE"), Desktop::Kde);
        assert_eq!(parse_desktop("XFCE"), Desktop::Other);
        assert_eq!(parse_desktop(""), Desktop::Other);
    }

    #[test]
    fn session_types() {
        assert_eq!(parse_session_type("wayland"), SessionType::Wayland);
        assert_eq!(parse_session_type("X11\n"), SessionType::X11);
        assert_eq!(parse_session_type("tty"), SessionType::Unknown);
    }
}
