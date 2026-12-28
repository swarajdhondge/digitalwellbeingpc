# Install Pulse

How to install Pulse on Windows, macOS and Linux, check the download, and move from Pulse 2.x. Back to the [README](README.md).

## Get the files

Get the files from the [latest release](https://github.com/swarajdhondge/digitalwellbeingpc/releases/latest). Pulse is free.

### Windows 10 and 11

<a href="https://apps.microsoft.com/detail/9ND5GNMBQVQ7">
  <img src="https://get.microsoft.com/images/en-us%20dark.svg" alt="Get Pulse from the Microsoft Store" height="52"/>
</a>

| Choose | File | Good to know |
|---|---|---|
| Light, from the Store | [Microsoft Store](https://apps.microsoft.com/detail/9ND5GNMBQVQ7) | Signed by Microsoft, no warning, updates through the Store. It tracks and nudges. It cannot lock limits against a normal user. |
| Light, from GitHub | `DigitalWellbeingPC-win-Setup.exe` | No admin rights. Updates itself. Same as the Store version. |
| Full, for the whole PC | `Pulse-full.msi` | Needs admin rights. Runs one service for every user and lets an admin lock limits. |

The `Setup.exe` and the `.msi` are not code-signed yet, so Windows may say **"Windows protected your PC"**. Click **More info**, then **Run anyway**. The Store version never shows this.

If you start with the light `Setup.exe`, Pulse asks once, about 2 minutes after it starts, whether to switch to the full version. One admin prompt. Say no and it stays light and does not ask again.

### macOS 13 or newer

Download `Pulse-3.0.0.dmg` (one file for Apple silicon and Intel). The app is not notarized by Apple, so the first start needs one extra step:

1. Open the disk image and drag Pulse to the Applications folder.
2. Open Pulse from Applications. macOS says "Pulse" Not Opened because Apple could not verify it. Click Done.
3. Open System Settings, then Privacy & Security, and scroll down to Security.
4. Next to "Pulse was blocked to protect your Mac", click Open Anyway, then Open Anyway again, and type your Mac password.
5. Pulse opens. You do this once.


### Linux

| System | File |
|---|---|
| Ubuntu 22.04 or newer, Debian 12 or newer, 64-bit Intel or AMD | `pulse_3.0.0_amd64.deb` |
| Ubuntu 24.04 or newer, 64-bit Arm | `pulse_3.0.0_arm64.deb` |
| Fedora 40 or newer, 64-bit Intel or AMD | `pulse-3.0.0-1.x86_64.rpm` |
| Fedora 40 or newer, 64-bit Arm | `pulse-3.0.0-1.aarch64.rpm` |

```text
sudo apt install ./pulse_3.0.0_amd64.deb
sudo dnf install ./pulse-3.0.0-1.x86_64.rpm
```

- Not for RHEL, AlmaLinux or Rocky Linux.
- Best on GNOME or KDE Plasma with Wayland. On an X11 session Pulse counts screen time only (no front app, no idle time).
- The packages install the light version for your user. To run the full version for the whole PC, run `sudo /opt/pulse/pulse-full on`.
- Linux does not update itself. Settings shows "Update available" and opens the release page.


**Tested on:** Windows 11 and Windows 10, macOS 26 (Apple silicon, plus Intel apps through Rosetta), Ubuntu 22.04 and 24.04, Debian 12, Fedora 44. The minimums above are the oldest versions we aim at.

### Check your download

Every release has `SHA256SUMS.txt`. A file is good when its SHA-256 matches the line for that file.

```text
Windows (PowerShell):  Get-FileHash .\Pulse-full.msi -Algorithm SHA256
macOS:                 shasum -a 256 Pulse-3.0.0.dmg
Linux:                 sha256sum --ignore-missing -c SHA256SUMS.txt
```

The update files (`.nupkg`, `.tar`, `.sig`, `.json`, `RELEASES`) are for Pulse's own updater. Do not download them by hand. Pulse installs an update only when its signature is good for the key built into the app.

## Command line

The installers add a `pulse` command. Open a new terminal:

```text
pulse today    today's screen time and top apps
pulse week     this week, compared with last week
pulse apps     top apps (--week, -n 5)
pulse start    start Pulse in the background (pulse stop to quit)
pulse mcp      serve your numbers to AI tools (MCP)
```

`pulse help` lists everything. It reads what Pulse records, in the app's language.

## If you used Pulse 2.x

- **Setup.exe and Store users** get 3.0 as a normal update. Pulse 3.0 copies your 2.x history on first start. The old 2.x folder is never changed or deleted.
- **To go back to 2.6**, run `pulse export --for-pulse-2` to write the days 3.0 tracked into the 2.x data, then install [2.6.0](https://github.com/swarajdhondge/digitalwellbeingpc/releases/tag/v2.6.0).
- The 2.x releases stay on the [Releases page](https://github.com/swarajdhondge/digitalwellbeingpc/releases).
