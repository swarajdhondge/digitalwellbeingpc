//! The test machine check of: start the Linux system part, print its capability list, and print every event that
//! it gives, one line each, until the time is up. the test script runs it in a GNOME or KDE room and makes
//! the events happen (lock, unlock, clock change, time zone change, sign out, an alert).
//!
//! Usage: sys_watch [--seconds N] [--alert] [--idle S1,S2] [--minimize KEY@SECONDS]
//! Lines: `CAPS name=state...` (again as `CAPS2` when the list changes), `EVENT <debug text>`, `QUERY offset_min=<n>`,
//! `QUERY front=<debug text>` after each front app event, `QUERY idle_s=<n>` at the end, `DONE`.
//! `--idle` registers idle thresholds (seconds). `--minimize` asks to minimize an app key after that many seconds
//! (the test script).

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("sys_watch runs on Linux only");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
fn main() {
    use pulse_sys::{Capability, SysEventKind, SystemPart};
    use pulse_sys_linux::LinuxSystemPart;
    use pulse_types::helper::DoShowAlert;
    use pulse_types::model::{AlertKind, ClickTarget};
    use std::io::Write;
    use std::time::{Duration, Instant};

    let args: Vec<String> = std::env::args().collect();
    let seconds: u64 = args.iter().position(|a| a == "--seconds").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(30);
    let alert = args.iter().any(|a| a == "--alert");
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let idle: Vec<u32> = arg("--idle").map(|v| v.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default();
    let minimize: Option<(String, u64)> = arg("--minimize").and_then(|v| {
        let (k, s) = v.split_once('@')?;
        Some((k.to_string(), s.parse().ok()?))
    });
    let started = Instant::now();
    let mut minimized = false;

    let mut out = std::io::stdout();
    let mut part = LinuxSystemPart::new(None);
    let caps = match part.start() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("start failed: {e}");
            std::process::exit(1);
        }
    };
    let caps_line = |c: &pulse_sys::CapabilityList| {
        c.entries()
            .iter()
            .map(|(i, c)| {
                let s = match c {
                    Capability::Yes => "yes",
                    Capability::No => "no",
                    Capability::Limited { .. } => "limited",
                };
                format!("{}={s}", i.name())
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let _ = writeln!(out, "CAPS {}", caps_line(&caps));
    let _ = writeln!(out, "DESKTOP {:?} SESSION {:?}", part.desktop(), part.session_type());
    match part.local_offset(1_700_000_000_000) {
        Ok(m) => {
            let _ = writeln!(out, "QUERY offset_min={m}");
        }
        Err(e) => {
            let _ = writeln!(out, "QUERY offset failed: {e}");
        }
    }
    let _ = out.flush();
    if !idle.is_empty() {
        let _ = writeln!(out, "IDLE registered {idle:?}: {:?}", part.register_idle_thresholds(&idle));
        let _ = out.flush();
    }
    if alert {
        let r = part.show_alert(DoShowAlert {
            command_id: 1,
            alert_id: "roomcheck-1".to_string(),
            kind: AlertKind::Hint,
            title: "Pulse room check".to_string(),
            body: "A test alert".to_string(),
            click: ClickTarget::ShowOnly,
            sound: false,
            buttons: Vec::new(),
        });
        let _ = writeln!(out, "ALERT shown: {r:?}");
        let _ = out.flush();
    }
    let end = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < end {
        if let Some((key, after)) = &minimize {
            if !minimized && started.elapsed() >= Duration::from_secs(*after) {
                minimized = true;
                let r = part.minimize_app(pulse_types::helper::DoMinimizeApp {
                    command_id: 7,
                    app: pulse_types::model::AppKey::new(key).expect("a valid app key"),
                });
                let _ = writeln!(out, "MINIMIZE asked: {r:?}");
            }
        }
        while let Some(ev) = part.poll_event() {
            let tag = match ev.kind {
                SysEventKind::AlertClicked { .. } => "CLICK",
                _ => "EVENT",
            };
            if let SysEventKind::CapabilitiesChanged(list) = &ev.kind {
                let _ = writeln!(out, "CAPS2 {}", caps_line(list));
            }
            if matches!(ev.kind, SysEventKind::FrontAppChanged(_)) {
                let _ = writeln!(out, "QUERY front={:?}", part.front_app_now().map(|t| t.value));
            }
            let _ = writeln!(out, "{tag} mono_ms={} wall_ms={} off={} {:?}", ev.at.mono_ms, ev.at.wall.utc_ms, ev.at.wall.offset_min, ev.kind);
            let _ = out.flush();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if let Ok(t) = part.idle_seconds_now() {
        let _ = writeln!(out, "QUERY idle_s={}", t.value);
    }
    let _ = writeln!(out, "DONE");
}
