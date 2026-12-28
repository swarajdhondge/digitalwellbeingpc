# Pulse: Digital Wellbeing for PC, Free and Open Source Screen Time Tracker for Windows, Mac and Linux

_Android-style Digital Wellbeing for your PC: calm, private and 100% on-device._

**Website:** [digitalwellbeingpc.com](https://www.digitalwellbeingpc.com)

[![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-0078D6.svg)](#install)
[![GitHub release](https://img.shields.io/github/v/release/swarajdhondge/digitalwellbeingpc?sort=date&display_name=tag&label=release)](https://github.com/swarajdhondge/digitalwellbeingpc/releases)
[![Downloads](https://img.shields.io/github/downloads/swarajdhondge/digitalwellbeingpc/total)](https://github.com/swarajdhondge/digitalwellbeingpc/releases)

**Pulse** brings the Android Digital Wellbeing experience to your laptop or PC: track your screen time, see which apps eat your hours, set app limits, run focus sessions and protect your hearing, in a calm interface. Now on Windows 10, Windows 11, macOS and Linux. Free and open source, with no account, no cloud and no telemetry. Your data stays on your PC; the only network use is the update check, which asks GitHub for the latest release and sends nothing about you.

<p align="center">
  <img src=".github/demo/demo.gif" alt="Pulse demo: a quick tour of screen time, app usage, app limits, focus sessions and hearing on a Windows PC" width="800"/>
</p>

---

## Features

- **Screen time:** today, this week and past weeks. Pauses after 5 minutes away, unless a video is full screen or sound is playing.
- **App usage:** top apps by time, with app icons, app switches and average focus.
- **App limits:** a daily allowance or off-limits hours per app. Snooze up to 1 hour, like a clock timer.
- **Focus sessions:** 15, 25, 45 or 60 minutes. Warn mode nudges you; Block mode minimizes distractions (Windows and Linux; on a Mac it warns).
- **Breaks and bedtime:** 20-20-20 eye-break reminders, and a bedtime that reminds you and then dims or locks the screen where your system allows.
- **Hearing protection:** estimates listening level from system volume and flags long listening above 75 dB (you can change it). Never records audio.
- **Goals and insights:** a daily screen-time goal and weekly trends.
- **Family mode:** parental controls for a child's account, locked with a 6-digit PIN. The child always sees every rule.
- **AI assistants (MCP):** ask Claude or another MCP app about your screen time. [See below](#ai-assistants-mcp).
- **Command line:** `pulse today`, `pulse week` and `pulse apps` in any terminal.
- **Your data:** export, and delete any date range. On Windows, your Pulse 2.x history moves over on first start.
- **Your language:** English plus 13 translations\*, following your system or chosen in Settings.
  <br><sub>\* Translated with AI assistance. [Report a translation issue](https://github.com/swarajdhondge/digitalwellbeingpc/issues/new?template=translation.yml) or see [CONTRIBUTING.md](CONTRIBUTING.md#translations).</sub>

<p align="center">
  <img src=".github/screenshots/dashboard-light.png" alt="Pulse Home screen in the light theme: today's screen time and top apps" width="400"/>
  <img src=".github/screenshots/dashboard-dark.png" alt="Pulse Home screen in the dark theme" width="400"/>
</p>

---

## Install

| System | Download | Notes |
|---|---|---|
| **Windows 10 and 11** | [Microsoft Store](https://apps.microsoft.com/detail/9ND5GNMBQVQ7) | Recommended. Signed by Microsoft, updates itself. |
| Windows 10 and 11 | [DigitalWellbeingPC-win-Setup.exe](https://github.com/swarajdhondge/digitalwellbeingpc/releases/latest/download/DigitalWellbeingPC-win-Setup.exe) | Light version, no admin rights, updates itself. |
| Windows 10 and 11 | [Pulse-full.msi](https://github.com/swarajdhondge/digitalwellbeingpc/releases/latest/download/Pulse-full.msi) | Full version: limits and family mode for the whole PC. Needs admin rights. |
| **macOS 13 or newer** | [Pulse-3.0.0.dmg](https://github.com/swarajdhondge/digitalwellbeingpc/releases/download/v3.0.0/Pulse-3.0.0.dmg) | Apple silicon and Intel. |
| **Ubuntu 22.04+, Debian 12+** (Intel/AMD) | [pulse_3.0.0_amd64.deb](https://github.com/swarajdhondge/digitalwellbeingpc/releases/download/v3.0.0/pulse_3.0.0_amd64.deb) | `sudo apt install ./pulse_3.0.0_amd64.deb` |
| **Ubuntu 24.04+** (Arm) | [pulse_3.0.0_arm64.deb](https://github.com/swarajdhondge/digitalwellbeingpc/releases/download/v3.0.0/pulse_3.0.0_arm64.deb) | |
| **Fedora 40+** (Intel/AMD) | [pulse-3.0.0-1.x86_64.rpm](https://github.com/swarajdhondge/digitalwellbeingpc/releases/download/v3.0.0/pulse-3.0.0-1.x86_64.rpm) | `sudo dnf install ./pulse-3.0.0-1.x86_64.rpm` |
| **Fedora 40+** (Arm) | [pulse-3.0.0-1.aarch64.rpm](https://github.com/swarajdhondge/digitalwellbeingpc/releases/download/v3.0.0/pulse-3.0.0-1.aarch64.rpm) | |
| All | [SHA256SUMS.txt](https://github.com/swarajdhondge/digitalwellbeingpc/releases/download/v3.0.0/SHA256SUMS.txt) | Checksums to verify a download. |

<a href="https://apps.microsoft.com/detail/9ND5GNMBQVQ7">
  <img src="https://get.microsoft.com/images/en-us%20dark.svg" alt="Get Pulse from the Microsoft Store" height="52"/>
</a>

All files are on the [latest release](https://github.com/swarajdhondge/digitalwellbeingpc/releases/latest).

> [!NOTE]
> The GitHub files aren't code-signed yet. On Windows, click **More info → Run anyway**, or use the Store version. On a Mac, open it once, then **System Settings → Privacy & Security → Open Anyway**. Each release includes `SHA256SUMS.txt` to verify the download. Full steps: [INSTALL.md](INSTALL.md).

> [!NOTE]
> On Linux, use a Wayland session (GNOME or KDE Plasma). On GNOME, switch on the Pulse add-on, then sign out and in. On X11 only total screen time counts. The `.deb` and `.rpm` install the light version; an admin can switch on the full version with `sudo /opt/pulse/pulse-full on`.

**Tested on:** Windows 11 and 10, macOS 26, Ubuntu 22.04 and 24.04, Debian 12, Fedora 44.

## AI assistants (MCP)

Pulse includes an MCP server, so Claude and other AI apps that support MCP can read your screen time and help you plan your day. Add this to your AI app's MCP settings:

```json
{ "mcpServers": { "pulse": { "command": "pulse", "args": ["mcp"] } } }
```

On a Mac, use `"command": "/Applications/Pulse.app/Contents/MacOS/pulse"`.

Then ask: *"How much screen time did I have this week?"* or *"Which apps did I use most today?"*

- **Reads:** today, week, apps, sound, focus, goal and limits.
- **Asks, never changes:** an AI can ask for a focus session, a bedtime, break reminders, a limit or a block, 5 more minutes on a limit, or a dropped limit. Nothing changes until you say yes in Pulse.
- **Local only:** the MCP server talks to Pulse on your PC. Your numbers go to the AI app only when you ask it something.

## Command line

The installers add a `pulse` command (on a Mac it is inside the app, see above). Open a new terminal:

```text
pulse today    today's screen time and top apps
pulse week     this week, compared with last week
pulse apps     top apps (--week, -n 5)
pulse start    start Pulse in the background
pulse mcp      the MCP server for AI apps
```

`pulse help` lists everything. It reads what Pulse records, in the app's language.

## Questions

Answers to common questions are on the website: [FAQ](https://www.digitalwellbeingpc.com/faq). Guides: [check screen time on a laptop](https://www.digitalwellbeingpc.com/blog/how-to-check-screen-time-on-a-laptop), [on Windows 11](https://www.digitalwellbeingpc.com/blog/how-to-check-screen-time-on-windows-11), [on Windows 10](https://www.digitalwellbeingpc.com/blog/how-to-check-screen-time-on-windows-10), [on a Mac](https://www.digitalwellbeingpc.com/blog/how-to-check-screen-time-on-mac), [on Linux](https://www.digitalwellbeingpc.com/blog/how-to-check-screen-time-on-linux).

---

## Source code

Pulse is free and open source, under [GPL-3.0](LICENSE). It is written in Rust. To build it, see [BUILDING.md](BUILDING.md); to run the tests, see [TESTING.md](TESTING.md). Pulse 2.x (C# and .NET, Windows only) stays in the history of this repository and under the `v2.6.0` tag.

Contributions are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md) and the [issues](https://github.com/swarajdhondge/digitalwellbeingpc/issues).

© 2026 Swaraj Dhondge. Pulse is free and open source software, under [GPL-3.0](LICENSE), with no warranty. See [third-party notices](THIRD-PARTY-NOTICES.md), [privacy](PRIVACY.md) and [security](SECURITY.md).
