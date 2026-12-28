# Privacy Policy

_Last updated: TODO(launch day: write the date)_

**Pulse (DigitalWellbeingPC)** ("Pulse", "the app") is a privacy-first app for Windows, macOS and Linux. This policy says exactly what data the app handles. The short version: **everything stays on your computer.**

## What data Pulse collects

Pulse records, on your own computer only:

- **Screen time:** when you are active and when you are idle, from the fact that the mouse or keyboard was used (never which keys), and whether audio is playing or an app is full screen.
- **App usage:** which app is in front and for how long (a short name, a display name and the program's path).
- **Sound level:** the level of the audio that your PC plays out, only to warn you about long loud listening. Pulse never records, captures or listens to audio and never uses a microphone.
- **Website time (Windows only, off by default):** if you switch on "Track websites" in Settings, Pulse reads the address bar of the front browser (Chrome, Edge, Brave, Opera, Vivaldi or Firefox) through Windows UI Automation and keeps only the host name, for example `youtube.com`. The full address, the page title and the page content are never written down.
- **Your controls and settings:** limits, bedtime, break reminders, focus sessions, your goal and your settings.

- **Family mode (if an admin turns it on):** the child's account name, the fact that it is on, and a locked record of the 6-digit PIN (never the PIN itself), with the number of wrong tries.

Pulse never records what you type, never takes screenshots and never stores window titles.

By default Pulse keeps your history for 12 months. You can choose "keep forever" in Settings.

## Where your data is stored

In one small file on your own computer, locked (encrypted) with a key that Pulse keeps in its own folder. This stops casual looking with a database tool. It does not stop an administrator of the PC.

| System | Light version (for you only) | Full version (for the whole PC) |
|---|---|---|
| Windows | `%LocalAppData%\Pulse3` | `C:\ProgramData\Pulse` |
| macOS | `~/Library/Application Support/Pulse` | not offered in 3.0 |
| Linux | `~/.local/share/pulse` | `/var/opt/pulse` |

The Windows Store version keeps the same folder inside the Store's private area for the app.

In the full version each person's data is kept apart: a normal user cannot read another user's data. An administrator of the PC can.

**Pulse 2.x data:** on its first start Pulse 3.0 copies your 2.x history into its own file. It never changes or deletes the 2.x folder.

## The full version and admin rights

The full version needs admin rights once, to run one service for the whole PC (a Windows service, or a systemd service on Linux). The installer says this in plain words. The service counts the time of every user and keeps the limits that an admin sets. An admin can always remove Pulse. The service sends nothing anywhere.

## Network usage

Pulse sends **none of your data** anywhere. There is no Pulse account, no Pulse server, no sync, no analytics and no telemetry in this version. The only network activity is:

- **Update check (Setup.exe, the full MSI, macOS and Linux):** Pulse asks the latest release page of this repository on GitHub for the update files (HTTPS only). It checks about 60 seconds after it starts and then every 24 hours, unless you chose "Only when I check" in Settings. The request is a plain file download from GitHub. It carries none of your usage data. On Windows and macOS, Pulse installs a package only when its signature is good for the key built into the app. On Linux Pulse only tells you that a newer version exists. GitHub sees your IP address, as any web server does.
- **Microsoft Store version:** makes no update check of its own. The Store updates it.
- **"Link a dashboard" (only if you use it):** if you paste an address, Pulse downloads that one file once, after you have seen the host name and the size and said yes. It never fetches it again.

Nothing else.

## AI tools and the command line

`pulse mcp` serves your numbers to an AI tool that you connect yourself, over standard input and output on your own computer. Pulse does not send anything to the AI service. The AI tool you connect may send what it reads to its own provider: that is between you and that tool. The AI can only read. When it asks for a change, nothing changes until you say yes in Pulse.

The `pulse` command reads from the Pulse service on your own computer. Developer mode (off by default) opens a web address that answers only on your own computer (127.0.0.1) and only with a key that you make.

## Data sharing

None. Because no data leaves your device, there is nothing to share, sell or disclose.

## Your control over your data

- **Export:** save your screen time, app, sound and focus data as CSV files from Settings.
- **Backup:** Settings, Back up now, writes a copy to a folder you choose. It stays on your device.
- **Delete:** Settings lets you delete all stored data or a date range. Do this before you uninstall if you want nothing left behind.
- **Go back to 2.x:** `pulse export --for-pulse-2` writes the days Pulse 3.0 tracked into the 2.x data.

## Children's privacy

Pulse is a general-purpose utility and does not knowingly collect data from anyone. All data stays on the device and under the control of the device owner.

## Changes to this policy

Changes will be published in this file in the project repository and, for Microsoft Store users, at the listing's privacy policy link.

## Contact

Questions about privacy: open an issue at <https://github.com/swarajdhondge/digitalwellbeingpc/issues> or email tosdhondge@gmail.com.
