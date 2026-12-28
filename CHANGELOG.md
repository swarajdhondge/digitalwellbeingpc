# Changelog

## [v3.0.0] - TODO(launch day: write the date, YYYY-MM-DD)

Pulse for Windows, macOS and Linux, with new screens.

**If you use Pulse 2.x:** Pulse updates itself to 3.0 (Store users get it from the Store). On the first start Pulse 3.0 copies your history. The old 2.x folder is never changed or deleted, and you can go back to 2.6: see the README.

### Features
- **Windows, macOS and Linux.** Pulse now runs on all three. Windows 10 and 11, macOS 13 or newer (not notarized: the README has the steps for the first start), Ubuntu 22.04+, Debian 12+ and Fedora 40+ (`.deb` and `.rpm`).
- **New screens** in 14 languages, with app icons next to app names.
- **Light and full version.** The light version (Store or `Setup.exe`) needs no admin rights. The full version (`Pulse-full.msi` on Windows, `sudo /opt/pulse/pulse-full on` on Linux) runs one service for the whole PC, so a limit set by an admin cannot be switched off by a normal user. On Windows, the light version asks once whether to switch to the full version.
- **AI through MCP.** `pulse mcp` serves your numbers to AI tools. It only reads. When an AI asks for a change (a limit, more time, dropping a limit), nothing changes until you say yes in Pulse.
- **A bigger command line.** `pulse` now also covers controls, limits, bedtime, breaks, focus sessions, insights and `pulse export --for-pulse-2`.
- **Family mode** (full version, admin only). An admin picks a child's standard account and a 6-digit PIN. The rules are locked: changing one needs the PIN, and the child can see every rule and who set it. A lost PIN can be reset by an admin of the PC.
- **Your data is locked on disk.** The data file is encrypted with a key kept in Pulse's own folder. This stops casual looking. It does not stop an admin of the PC.

### Changes
- **Updates.** Windows and macOS read the latest GitHub release over HTTPS and install a package only when its signature matches the key built into Pulse. Linux does not update itself: Settings shows "Update available" and opens the release page. The Store version updates through the Store.
- **Data folders.** Windows light version: `%LocalAppData%\Pulse3` (the 2.x folder `%LocalAppData%\Pulse` is left alone). Full version: `C:\ProgramData\Pulse`. macOS: `~/Library/Application Support/Pulse`. Linux: `~/.local/share/pulse`, and `/var/opt/pulse` for the full version.
- **The `Setup.exe` and `.msi` are not code-signed**, as before. Windows may say "Windows protected your PC": More info, then Run anyway.
- **Website time** is still Windows only and off by default. It reads the address bar of the front browser and keeps only the host name.

### Tested on
- Tested on Windows 11 and 10, macOS 26 (Apple silicon, Intel apps through Rosetta), Ubuntu 22.04 and 24.04, Debian 12 and Fedora 44. The older versions named above are minimums that were not tried.

## [v2.6.0] - 2026-12-12

You choose how Pulse updates itself.

**If you installed Pulse with `Setup.exe`:** open **Settings** and click **Check for updates** once. Pulse 2.5.0 and older skip the update check when Pulse starts with Windows, so most installs do not find this version by themselves. The Microsoft Store version is not affected.

You can update to 2.6.0 from any earlier version. This was tested from 1.1.0, 2.0.0, 2.4.0, 2.4.1 and 2.5.0: your data and settings stay.

### Features
- **Choose how Pulse updates itself.** **Settings → About → Updates** has three choices: "Install automatically" (Pulse downloads the update in the background, installs it when you next quit, and a Windows notification says what was installed), "Download and ask me" (the default; Pulse downloads it and a Windows notification says "Pulse X is ready. Restart to update."; clicking it opens Settings, which has a "Restart now" button) and "Only when I check" (no background checks; the "Check for updates" button still works). The Microsoft Store version is still updated by the Store.

### Fixes
- **Pulse now looks for updates when it starts with Windows, and every 24 hours while it runs.** Before, the check was skipped when Pulse started with Windows, ran once per launch, and asked in a pop-up window. It now checks 60 seconds after start, then every 24 hours, and only uses a Windows notification.
- **"Download and ask me" never installs without your click.** A downloaded update waits for "Restart now", also after you quit Pulse and start it again.
- **Updating from Pulse 2.0.0 or older keeps your history.** Those versions keep their data in another folder. Since 2.1.0 an update left it there, so Pulse opened with an empty history. Pulse now moves the old folder first. If you updated from 2.0.0 or older in the past, your earlier history is still on your PC in `%LocalAppData%\Digital Wellbeing`; this release does not import it.
- **Every dropdown looks the same.** All dropdowns in Pulse now share one style, in the light and the dark theme.

### Other
- The data file now has a version number.

## [v2.5.0] - 2026-11-24

### Features
- **Choose whether and how often Pulse tells you that you reached your daily goal** (#64). Under **Settings → Screen time goal** there is now a "Remind me when I reach my goal" switch (on by default) and a "Remind me again" choice: every 5, 15, 30 or 60 minutes, or once a day (the default). A restart no longer repeats a reminder you already got today, and changing the goal starts it over.
- **Switch off the loud listening alert.** **Settings → Hearing** has a new "Alert me about loud listening" switch (on by default).

### Fixes
- **Every Pulse alert is now a Windows notification** (#64). Break, goal, Wind Down, hearing and focus alerts, and the first-close hint, used the old tray balloon, which Windows often hides. They now use the same Windows notification as app limits, and clicking one opens the matching page in Pulse. The tray balloon is only a fallback when Windows cannot show notifications.

## [v2.4.1] - 2026-11-01

Pulse on the command line, and more accurate tracking.

### Features
- **`pulse` command-line tool.** Installed with the app (Microsoft Store and `Setup.exe`). `pulse today`, `pulse week` and `pulse apps` show the same numbers as the app, in the same language; `pulse start` starts Pulse in the notification area and `pulse stop` saves and quits it; `pulse help` lists everything. It only reads the data Pulse records on your PC.
- **Choose how often an app limit reminds you.** "Remind me" limits now repeat every 5, 15, 30 or 60 minutes or once a day (15 minutes by default) instead of every 30 seconds.

### Fixes
- **Sharper text at display scaling above 100%** (#58). The window shadow was drawn by an effect on the whole window, so all text was rendered through an offscreen bitmap and looked soft, most visibly with Chinese text at 125%. The shadow is now its own layer and layout snaps to whole pixels.
- **Break reminders show up when Pulse is open but behind other windows** (#60). The reminder only appeared inside the Pulse window, so it went unseen until Pulse was opened from the notification area. It now also shows a Windows notification whenever Pulse isn't the window you're using.
- **App time is no longer lost after switching with Alt+Tab or the taskbar.** On Windows 11 the task switcher can report itself as the foreground window just after the app you switched to, which ended tracking until your next switch. Pulse now notices within a second and keeps tracking the app in front.
- **An unanswered break reminder no longer blocks later ones.** Stepping away for 5 minutes now counts as the break even while a reminder is waiting, and the next one fires on schedule.
- **Your break reminder interval is kept.** Pulse reset it to 20 minutes every time it started.
- **App limit warnings show up for the `Setup.exe` install.** Windows was discarding them without showing anything.
- **Opening Pulse while it runs in the notification area shows its window.** Before, the Start menu or desktop icon did nothing until Pulse was opened from the notification area.
- **The window fits on smaller screens.** On screens such as 1366×768, or 1920×1080 at 125% scaling, Pulse opened taller than the screen with its title bar out of reach.
- **Focus history keeps every session.** Each new session replaced the previous one, so history and Insights only ever showed the latest.
- **Screen Time and App Usage show live numbers.** The Screen Time page stayed at the total from when Pulse started, and "Now using" always said "No app active".
- **A minimized app stays minimized.** With a "Minimize the app" limit, reopening the app straight away gave it 30 seconds before Pulse minimized it again; it is now 5 seconds, as in Focus sessions.
- **Deleting today's data starts today over.** Pulse kept showing the deleted total and stopped saving today's screen time until it was restarted.
- **Restoring a backup quits Pulse properly.** It hid Pulse to the notification area instead of closing it.
- **The daily goal reads "1 min per day"** instead of "1 minutes per day".
- **`Setup.exe` works on a PC without .NET.** The GitHub installer now includes the .NET runtime, like the Microsoft Store version, instead of failing with "You must install .NET to run this application".
- **Up-to-date libraries.** NAudio, Material Design, Velopack and the other libraries Pulse uses are on their latest stable versions.

## [v2.4.0] - 2026-09-27

Pulse speaks your language.

### Features
- **Translation-ready UI** (#35). All text now comes from standard `.resx` resources, so Pulse can ship in any language. It follows the Windows display language, or you can pick one in **Settings → Appearance → Language**. Dates, times and chart labels follow the chosen language. Ships in 14 languages: English, Chinese (Simplified and Traditional), Spanish, Hindi, Portuguese (Brazil), Russian, Japanese, German, French, Korean, Italian, Turkish and Indonesian. Languages marked * in Settings were translated with AI assistance; the **Report a translation issue** link under the picker opens a short form for corrections.

## [v2.3.1] - 2026-09-26

Accurate app tracking and security updates.

### Fixes
- **File Explorer no longer counts time you didn't use it** (#32). Clicking the desktop or taskbar was recorded as File Explorer usage.
- **Away time isn't credited to the app in front.** After 5 minutes without input, app time stops unless that app is fullscreen or playing audio. Background music no longer adds hours to whatever window was left open.
- **Clock changes don't inflate totals.** A daylight-saving, time-zone or manual clock change no longer adds the jump to screen time or app time.
- **No double counting around saves and midnight.** Live app time is read together with saved time, sessions are split at midnight on shutdown, and a day's total is kept when the clock returns to it.
- **Pages show current numbers.** Insights, Settings diagnostics and the Hearing page now reload when opened instead of showing values from startup.
- **Help page corrected** to describe how tracking actually works.

### Security & dependencies
- Patched vulnerable website dependencies (Next.js, sharp, browserslist, nanoid, baseline-browser-mapping).
- Updated LiveCharts 2.0.5 (stable), Material Design 5.3.2, NAudio 2.4.0, System.Drawing.Common 9.0.20 and Velopack 1.2.158.

### Thanks
- @Arham254 for the File Explorer tracking fix.

## [v2.3.0] - 2026-08-01

Per-app time limits, Windows Focus integration, opt-in website tracking, and more honest hearing guidance.

### Features
- **Per-app time limits.** New **Limits** page with a simple guided flow: choose an app, pick a daily allowance, optionally set unavailable hours, then choose whether Pulse should remind you or minimize the app. Existing limits are listed first with plain-language summaries, pause switches, and direct Edit actions.
- **Windows Focus integration.** Turning on Windows' own Focus (Settings → System → Focus, or the Clock app) now auto-starts a matching Pulse focus session. A **Settings → Startup** toggle turns this off if you'd rather they stay independent.
- **Opt-in website tracking.** Settings → Data & Privacy can now log which site you're on by hostname only (e.g. `youtube.com`) across Chrome, Edge, and Firefox-family browsers — never the full URL, search terms, or page content. Off by default.
- **Manual backup & restore.** Settings → Data & Privacy can export your database and settings to a timestamped `.zip`, and restore from one.
- **Common apps start pre-categorized.** VS Code, Slack, Spotify, Steam, Discord, and other well-known apps now get an automatic Work/Entertainment tag the first time they're seen, instead of starting Uncategorized on the Dashboard's Categories tile and the Focus vs Leisure report. Always overridable by hand; browsers are deliberately left uncategorized since their usage isn't app-level.
- **Better history navigation.** Screen Time, App Usage, and Insights now share proper previous/next week paging plus a calendar jump, quick four-week jump, and oldest-record shortcut. Weekly app totals and per-day Dashboard durations make it clear where the week went.
- **Quieter Windows startup.** When launch-at-login is enabled, Pulse now starts directly in the notification area instead of opening its main window. Startup and appearance controls are also placed first in Settings.
- **Truly silent startup.** Login activation now constructs the tray/background process without loading or flashing the main window, suppresses duplicate-instance and updater prompts, and logs background startup errors without showing desktop dialogs.
- **Website and update links.** The About card now links to the Pulse website, and update checks correctly route Store installations to Microsoft Store while development/portable builds show a useful status instead of a Velopack locator error.
- **Readable dark mode.** Secondary labels, hints, chart captions, settings descriptions, and Help content now use high-contrast text colors throughout the app. Form controls on the Limits page also remain visible against dark surfaces.

### Accuracy & reliability
- **Hearing guidance is now upfront about being an estimate.** Sound page copy and peak-level badges (`~72 dB`) make clear these are estimates from system volume, not a calibrated measurement — Windows has no API for that on arbitrary hardware. A new **Settings → Hearing** card lets you override the auto-detected device type if it's wrong.
- **Fixed a ~10x undercount** in continuous listening-duration tracking.
- **Fixed a day-rollover bug** that could collapse multiple days' screen-time summaries onto a single row on a PC that stays running across real midnights without restarting.
- **Consistent weekly totals.** Dashboard, Screen Time, App Usage, and Insights now use the same seven-day boundaries, include the active in-memory session, and avoid rounding away partial minutes before totals are calculated.
- **More accurate activity metrics.** Five-minute crash-safety checkpoints are merged into continuous sessions before calculating app switches, averages, longest sessions, and timeline blocks. Sub-minute focus averages retain seconds instead of appearing as `0m`. App, website, and sound sessions are also split exactly at midnight.
- **Reliable long-listening alerts.** Harmful-listening duration now continues across persistence checkpoints, and average volume is weighted by actual listening time.
- **Tracking-health diagnostics.** A new Settings card shows a live Healthy/Stale/Down status for each tracker, plus a shortcut to the log folder.
- **Lower App Usage overhead.** The live duration still ticks every second, while database-backed lists and focus aggregates refresh every five seconds instead of re-reading full history on every tick; the always-running status-dot animation is now static.
- **Safer shutdown.** Fixed a re-entrant single-instance mutex release and a late WPF resource lookup that could display an unexpected null-reference error while Pulse was closing.

### Under the hood
- Bumped the target Windows SDK to build 26100 (needed for the Windows Focus API).
- Updated the Velopack bootstrap and patched desktop/website dependencies; enabled startup entries are also refreshed to the currently installed executable instead of retaining an old development path.
- Groundwork for signed builds (SignPath) and automated dependency updates (Dependabot) — signing isn't active yet, so SmartScreen may still warn until real credentials are configured.

---

## [v2.2.3] - 2026-07-07

Pulse now stays out of your way while it keeps tracking — and it's on the Microsoft Store.

### Background & tray
- **Closing keeps Pulse running.** Clicking the window's X now tucks Pulse into the system tray and keeps tracking your screen time in the background, instead of quitting outright — the same behavior as Discord, Teams, and Telegram. The first time it happens you get a one-time heads-up; quit for real anytime from the tray icon's **Exit**. A **Settings → Startup** toggle turns it off if you'd rather X quit the app. A Windows sign-out or shutdown always exits cleanly.

### Distribution
- **Now on the Microsoft Store.** [Install from the Store](https://apps.microsoft.com/detail/9ND5GNMBQVQ7) for a Microsoft-signed build that updates itself and never triggers a SmartScreen prompt. The direct `Setup.exe` download remains available.

---

## [v2.2.2] - 2026-07-05

Interface polish and a more trustworthy installer.

### Interface
- **Right-sized window.** The default window is now a smaller, centered 1220×870 and opens centered (only the maximized flag is restored between runs).
- **App Usage, by week.** App Usage gains a Today / Week toggle, and the Screen Time week carousel is bounded to the first tracked week so you can't page into empty history.
- **Tidier chrome.** Window controls (theme, Private, minimize/maximize/close) are pinned to the top-right corner while the page title stays aligned with the centered content.
- **Sharper details.** An HD app logo, a dashboard gauge ring that shows even with no goal set, and cleaner separated split-bar pills.
- **Theme toggle fixed.** Switching Light/Dark now applies and persists correctly.

### Installer & distribution
- **The installer looks like a real app.** `Setup.exe` now carries the Pulse name, icon, and publisher instead of a generic unbranded bundle. (Heads-up: Windows SmartScreen may still warn until code signing lands — see the README download note.)
- **A demo video leads the README and website**, and refreshes automatically with each release.

### Performance
- **No more switch/resize lag.** App Usage and Sound refresh timers are gated to the visible page instead of always running.

---

## [v2.2.1] - 2026-07-05

Reliability and release-pipeline fixes.

### Fixes
- **Screen-time tracker won't crash on a bad row.** A `ScreenTimePeriod` with a missing or unparseable start time no longer throws on startup — it falls back gracefully. Today's session start is also clamped to midnight so a PC with multi-day uptime can't stamp today's usage with a prior date.

### Under the hood
- **Deterministic test suite.** Each test now runs against a fresh isolated database, removing the order-dependent flakiness that intermittently failed the release gate (including a UTC-midnight boundary case in the "today" tests).
- **Store MSIX builds in CI again.** The Store package is now built with the Windows SDK (`makeappx`) instead of the `.wapproj`, which the hosted runners can no longer package (APPX3217). Every tagged release produces an x64 `.msix`.
- Tighter README/site screenshots (cropped to content) and a `/privacy` page + app logo on the marketing site.

---

## [v2.2.0] - 2026-07-05

Release-hardening: real data-consistency fixes, a Microsoft Store channel, an open-source relicense, and a repeatable screenshot pipeline.

### Data accuracy
- **Categories now count.** Focus-Mode app categories are attributed correctly on the Dashboard "Categories" tile and the Weekly Report "Focus vs Leisure" — previously everything showed as Uncategorized because lookups keyed on a process name but were queried by full path.
- **Consistent "today" everywhere.** The Dashboard, App Usage page, and reports now read today's totals through one shared source (persisted rows + the live session), so App Time and Screen Time agree across the app instead of drifting by up to the 5-minute save interval.
- **Corrupt rows can't poison totals.** Session writes are validated (no reversed intervals, no >24h durations) and reads filter bad rows; a clock/timezone change mid-session flushes the trackers so a day's usage can't split across buckets.
- **Truthful exports & recovery.** Sound CSV exports now include actual listening/harmful seconds (not just wall-clock span); a crashed focus session recovers to its last heartbeat instead of its full planned length.
- **Housekeeping.** Configurable retention (default 12 months) with a daily purge + VACUUM, and a Settings option to delete a specific date range.

### Microsoft Store
- Official **Microsoft Store** channel (MSIX) alongside the existing GitHub/Velopack build, from one codebase. Runtime channel detection disables self-update and switches launch-at-startup to the OS StartupTask API when installed from the Store.

### Open source & privacy
- Relicensed to **GPL-3.0** with third-party notices; added `PRIVACY.md`, `SECURITY.md`, `CONTRIBUTING.md`, a Code of Conduct, and issue/PR templates.

### Tooling
- Repeatable, DPI-correct **screenshot pipeline** (FlaUI + fixture seeder) — README/site screenshots are generated full and uncropped, in Light and Dark.
- CI: test-gated release pipeline (Velopack + MSIX + SHA256SUMS), PR build/test + site build, winget auto-publish, and single-sourced versioning from the git tag.

---

## [v2.1.0] - 2026-05-31

### Pulse Redesign

A complete visual redesign to the **Pulse** design language — a calm graphite base, soft solid surfaces with a 1px border and gentle shadow, generous 24px radii, and a per-section signature accent — recreated from the Pulse design reference.

### New Look
- **Rebranded to Pulse** - the app is now **Pulse - DigitalWellbeingPC** ("Pulse" in the UI, full name in About/installer). Existing data, settings, and logs **migrate automatically** on first launch, so updates and reinstalls keep all your history.
- **New shell** - a slim icon navigation rail and a top bar with a time-of-day greeting ("Good morning/afternoon/evening"), a live "Tracking" indicator, and a one-click theme toggle.
- **Every view rebuilt** to the Pulse layout: Today (Dashboard), Screen Time, App Usage, Hearing (Sound), Focus, Insights (Weekly Report), Settings, and Help.
  - Dashboard now leads with a goal ring, a "split across your top apps" bar, a most-used sparkline, and a this-week mini chart.
  - Two-column layouts with content centered to a comfortable max width.
- **Per-section signature accents** - each section carries its own calm hue (Dashboard indigo, Screen Time cyan, App Usage orchid, Hearing teal, Focus amber, Insights rose, Settings steel, Help slate), applied live as you navigate.
- **Refined light & dark themes** - a graphite/indigo dark palette and a soft-neutral light palette; per-section accents deepen slightly in light mode for legibility on white.
- **Rounded-rectangle controls** - buttons, duration chips, segmented tabs, and progress bars use clean rounded rectangles; small status badges stay pill-shaped.

### Improvements
- Fixed a screen-time calculation mismatch and tightened UI consistency.

### Technical
- New token-driven theming foundation (Pulse design tokens, palettes, and a per-section accent service).
- `ThemeService` now retints the live accent per section and is theme-aware (deeper hues in light mode).
- Added FlaUI-based UI smoke tests for the shell.
- Reconciled version metadata: `csproj`, `AssemblyInfo`, and the in-app version displays now all report **2.1.0**.

---

## [v2.0.0] - 2026-01-31

### Production Hardening and Feature Update

Major release with production-grade reliability improvements, new features, and UI refinements.

### New Features
- **Welcome Screen** - First-run onboarding experience
  - Introduces key features to new users
  - Only shown once (persisted via settings)

- **Help Section** - Built-in FAQ and troubleshooting
  - Common questions about screen time, app usage, and sound tracking
  - Accessible from the navigation sidebar

- **Data Export** - Export all tracking data to CSV
  - Screen time, app usage, and sound exposure
  - Date range selection
  - Opens file picker for save location

- **Week Navigation** - Browse past weeks in Screen Time view
  - Chevron buttons to go forward/back between weeks
  - Week label shows ISO week number and date range (e.g. "W5 . Jan 27-Feb 2")
  - Forward button disabled when on the current week

### Improvements
- **Dashboard auto-refresh** - Values now update immediately when switching back to Dashboard tab
  - Added IsVisibleChanged handler as backup for WPF Loaded/Unloaded events
  - Start/stop refresh methods are now idempotent (safe to call multiple times)

- **Proportional weekly bars** - Weekly usage bars now fill the container proportionally
  - Longest day fills the full width, other days scale relative to it
  - Replaced hardcoded 300px max width with dynamic percentage-based sizing

- **Consistent badge styling** - Neutral category badge in Focus view now uses the PillBadge style system
  - Matches corner radius and padding of Work and Entertainment badges

- **Version display** - Settings page now shows correct version from assembly info

### Technical
- Added `Properties/AssemblyInfo.cs` with proper version attributes
- Added `LogService` for structured application logging
- Added `app.manifest` with DPI awareness (Per-Monitor V2) and execution level config
- Extended test suite with `ScreenTimeTrackerExtendedTests` and `SettingsServiceTests`
- Cleaned up `.gitignore` (added `.claude/`, confirmed `docs/` exclusion)
- Removed stray test artifacts

---

## [v1.7.0] - 2025-06-20

### Design Revamp - Samsung Digital Wellbeing Style

Major visual overhaul matching Samsung Digital Wellbeing aesthetic.

### New Features
- **App Name Service** - Intelligent app name display
  - 80+ known apps mapped to friendly names (Chrome → Google Chrome, explorer → File Explorer)
  - Falls back to executable metadata for unknown apps
  - Prettifies raw process names with proper capitalization

- **View Toggle** - Today/Weekly view switching
  - Added functional toggle to Screen Time view
  - Visual state changes on selection
  - Framework for other views

- **Set Goal Button** - Dashboard quick action now works
  - Clicking "Set goal" navigates to Settings

### Visual Changes
- **Removed oval/pill shapes** - All progress bars now use flat rectangles
  - Stacked bars: 4px corner radius (was fully rounded)
  - Status badges: 8px corner radius (was pill-shaped)
  - Week selectors: 8px corner radius (was pill-shaped)
  - Comparison bars: 4px corner radius (was fully rounded)

- **Improved app list display**
  - App icons shown in colored containers
  - Proper display names instead of raw process names
  - Duration formatting maintained

- **Simplified charts**
  - Replaced LiveCharts horizontal bar chart with list-based progress bars
  - Replaced pie/donut chart with horizontal stacked bar
  - Added `PercentOfMax` for relative progress visualization

### New Components
- `Services/AppNameService.cs` - App name prettification
- `Converters/PercentToGridLengthConverter` - For stacked bar widths

### Bug Fixes
- Fixed "Most used apps" chart showing "0h" on all axes
- Fixed Focus vs Leisure chart showing raw decimal numbers
- Fixed dashboard app list missing icons and showing raw names

---

## [v1.5.1] - 2025-12-21

### Bug Fixes
- **Wind Down notification spam** - Fixed notification showing repeatedly on settings change
  - Notification now only shows once per Wind Down session (with 60-min throttle safety)
  - Settings changes no longer reset notification state
- **Break Reminder state reset** - Fixed timer resetting when changing settings
  - Timer state preserved when updating Break Reminder settings
- **System sleep/resume handling** - Added proper pause/resume for all services
  - Wind Down and Break Reminder now pause on screen lock and system sleep
  - Services resume correctly without notification spam on wake
- **Duplicate resize grips** - Fixed two resize grips appearing at window corner
  - Custom styled resize grip now inside the window border
- **Timer interval** - Fixed Break Reminder polling from 2s to 30s (reduced CPU usage)

### Improvements
- Custom resize grip styled to match app theme
- Better state management for all timer-based services

---

## [v1.5.0] - 2025-12-20

### Features
- **Wind Down Mode** - Subtle end-of-day awareness (non-blocking)
  - Scheduled quiet hours with configurable start/end time
  - Gentle notification when Wind Down starts ("Time to Wind Down")
  - Subtle visual border glow around window edges during quiet hours
  - Three visual styles: Amber (warm), Purple (calm), Dim (subtle)
  - All settings configurable in Settings view

### Wind Down Behavior
- **Non-blocking**: Wind Down only provides awareness, never blocks anything
- **Gradual**: Visual cue is gentle and non-distracting (30% opacity by default)
- **Overnight support**: Schedules like 9 PM to 7 AM work correctly
- Notification only shown once per Wind Down session
- Visual cue automatically appears/disappears based on schedule

### Settings
- Enable/disable Wind Down mode
- Set start and end times (30-minute increments)
- Toggle notification when Wind Down starts
- Toggle visual border effect
- Choose visual style (Amber/Purple/Dim)

---

## [v1.4.0] - 2025-12-20

### Features
- **Focus Sessions** - Windows-native Focus Mode with user-controlled enforcement
  - Start/stop focus sessions with customizable duration (15/25/45/60/90 min or custom)
  - Two enforcement levels: Warn (balloon notification), Block (auto-minimize distracting apps)
  - App categorization: Work, Entertainment, Neutral
  - Per-app category assignment from last 7 days of usage (sorted by usage time)
  - Real-time focus timer with progress bar
  - Distraction tracking with warnings and override counts
  - Focus session history with daily stats and completion status
  - Custom "End Session" confirmation dialog (not Windows MessageBox)
  - System tray balloon notifications for distraction warnings

### Enforcement Behavior
- **Warn Mode**: Shows tray balloon notification every 30 seconds if user stays on entertainment app
- **Block Mode**: Auto-minimizes entertainment apps every 5 seconds if user keeps restoring them
- Apps that resist minimize (admin/fullscreen) automatically fallback to Warn mode
- Clicking "Allow This App" permits that app for the rest of the session
- Clicking "Back to Work" allows re-warning if user returns to same app

### Edge Cases Handled
- System apps excluded from blocking (explorer, Task Manager, Start Menu, etc.)
- Cooldown-based warning system prevents spam while allowing repeated reminders
- Per-app tracking (switching apps doesn't reset warnings for other apps)
- Long app names show with ellipsis and tooltip

### Theme Improvements
- Duration buttons update both background AND foreground when selected
- Enforcement options (Warn/Block) have proper selected state colors
- Custom dialogs match app's dark/light theme

### Technical
- Consolidated NativeMethods into Platform/Windows folder
- Added SW_FORCEMINIMIZE for aggressive window minimize
- Debug logging for focus check behavior

---

## [v1.3.0] - 2025-12-19

### Features
- **Break Reminders** - Periodic reminders following the 20-20-20 rule
  - Centered overlay dialog when app is visible
  - System tray balloon notification when minimized
  - Snooze (5 min, max 3 times) and Dismiss controls
  - "Turn off reminders" quick action in overlay
  - User idle detection - idle time counts as break
  - Configurable intervals in Settings

### Improvements
- Proper notification state management (no duplicate alerts)
- Overlay auto-shows when app restored with pending break
- Theme-aware overlay design (Dark/Light)

---

## [v1.2.0] - 2025-12-19

### Features

- Complete modern UI redesign with Material Design
- Dark/Light/Auto theme switching with system integration
- Daily screen time goals with progress tracking
- Screen time timeline visualization
- App usage real-time refresh and focus metrics
- Sound exposure monitoring with SPL calculation
- System tray support with minimize to tray
- Single instance enforcement
- Session tracking with idle detection
- Auto-updates via Velopack

### Technical

- MVVM architecture with INotifyPropertyChanged
- SQLite for local data storage
- Win32 API integration for focus tracking
- NAudio for sound monitoring
- DispatcherTimer for UI refresh
- Event-driven app switching

---

## [v1.1.0] - 2025-12-11

- New modern dashboard with overview cards
- App usage tracking with focus metrics (switches, avg focus, longest session)
- Screen time daily timeline and weekly breakdown
- Sound exposure monitoring with harmful exposure alerts
- Daily screen time goals
- Light, Dark, and Auto theme support
- Auto-updates via Velopack
- Launch on Windows startup option
- Improved UI with Material Design

## [v0.0.1] - 2024-04-03

- Added screen time live graph
- Refactored to MVVM
- SQLite session tracking
