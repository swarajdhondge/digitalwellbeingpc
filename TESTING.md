# Testing Pulse

Test each part at the cheapest level that proves it.

- Pure logic and mappings: unit tests, every case.
- Each real Windows path (install, toast, tray, Store package): one end-to-end check in Windows Sandbox.
- Setup.exe and the Store package are different paths. Check each one on its own.
- No test for coverage's sake, and no duplicates.

## The three layers

| Layer | What | When it runs |
|---|---|---|
| Unit | xUnit tests for the app and the `pulse` tool | Every PR (CI) and the release workflow |
| UI and soak | FlaUI tests that drive the real built app: `ShellTests` (pages, navigation) and `SoakTests` (kill and relaunch with a Focus session) | The release workflow only: on a `v*.*.*` tag, or by hand with the build-only trigger. A failure stops the release |
| Sandbox release checks | The installed app in a clean Windows Sandbox: install, alerts, upgrade, uninstall | By hand, on the build-only release build, before the tag is pushed (a tag push publishes at once) |

## How to run each layer

Unit (needs the .NET 9 SDK and Windows):

```powershell
dotnet test digital-wellbeing-app/Tests/Tests.csproj
dotnet test pulse-cli/Tests/pulse-cli.Tests.csproj
```

UI and soak (needs an interactive desktop and a built app; one class at a time, because each kills every running Pulse):

```powershell
dotnet build DigitalWellbeing.sln -c Release
$env:DW_APP_EXE = "$PWD\digital-wellbeing-app\bin\Release\net9.0-windows10.0.26100.0\DigitalWellbeing.exe"
dotnet test UITests/UITests.csproj -c Release --no-build --filter "FullyQualifiedName~ShellTests"
dotnet test UITests/UITests.csproj -c Release --no-build --filter "FullyQualifiedName~SoakTests"
```

Sandbox release checks need a Windows 11 Pro machine with Windows Sandbox enabled. Start them from the
signed-in desktop session, because Windows Sandbox does not open anywhere else (see `scripts/sandbox/launch.cmd`).

```powershell
scripts\sandbox\run-release-check.ps1 -Setup <path to Setup.exe> -Previous <previous tag> -Checks smoke
scripts\sandbox\run-release-check.ps1 -Setup <path to Setup.exe> -Previous <previous tag> -Checks smoke,alerts,tracking,ui,upgrade
scripts\sandbox\run-release-check.ps1 -Setup <path to Setup.exe> -Msix <path to .msix> -Checks msix
scripts\sandbox\run-release-check.ps1 -Previous <old tag> -Package <path to DigitalWellbeingPC-<version>-full.nupkg> -Checks apply
scripts\sandbox\run-release-check.ps1 -Previous <old tag> -Package <path to DigitalWellbeingPC-<version>-full.nupkg> -Checks owndata
scripts\sandbox\run-release-check.ps1 -Previous <old tag> -ExpectedVersion <new version> -Checks inapp
```

Limits of the harness: the Notification Center has no UI Automation tree, so the checks click its newest item and
its bell by fixed positions (relative to the screen size, which the sandbox sets). The alert checks need a build that has `--test-notify` (v2.5.0 does not, so use a build from this branch or later). A failed `alerts` line with a
good screenshot of the toast can mean the position moved on a new Windows build. Look at `*-after-click.png` first.
`tracking` takes about 17 minutes, because it waits out the 5-minute idle threshold. The `msix` check signs a copy of
the package with a throwaway certificate inside the sandbox, so it needs `signtool.exe` from the Windows SDK on the
host (mapped read-only).

The `apply` check is the path real users of an old version take. It installs the old Setup.exe, then the old install's own
`Update.exe` applies the new full package (`Update.exe --silent apply --package <file>`, the command Velopack's `UpdateManager` builds).
Old releases have no test feed, so the download step is not covered. `upgrade` and `apply` prove "data kept" against a reference copy
that the fixture seeder wrote, so they do not need the old build to have the `pulse` tool. A run with no rows to compare is a `FAIL`.

The `owndata` check proves the other half: data that an old version recorded itself, in its own folder and file layout. It installs the old
Setup.exe, lets that Pulse run for about 4 minutes with input and two windows in turn, stops it, and reads the database with `FixtureSeeder --dump`
(table row counts and screen time seconds per day). Then `Update.exe` applies the new package, and the same facts are read again.
It takes about 10 minutes, because the old app writes to its database every 5 minutes. It is `FAIL` when the old version recorded nothing.

The `inapp` check is the real in-app update, after the new release is public. It is the only check where the sandbox has network access. The old install shows its "Update Available" box after one click on
"Check for updates" in Settings. The check answers Yes, waits for the new version, and proves that the data is kept. It needs `-Previous` only.

The script writes `PASS` and `FAIL` lines to `RESULTS.txt` in its run folder, with logs and screenshots. Run one
sandbox at a time.

### Test-only alert switch

Waiting for a real alert takes minutes. A test run can show one at once:

```powershell
$env:PULSE_TEST_MODE = '1'
DigitalWellbeing.exe --test-notify goal     # goal, limit, break, winddown, focus, hearing, hint or update
```

Each alert has one method in `MainWindow.xaml.cs`. The real call site and the test switch both call it, so the
alert text and the launch argument are the same and a click on it behaves the same. The switch does nothing unless `PULSE_TEST_MODE=1` is set. Only the test scripts set it. Pulse
and its installers never do, so a normal launch cannot use it.

### Test-only update feed

To test a real update without a GitHub release, point Pulse at a local Velopack feed (a folder made by `vpk pack`, or a web address):

```powershell
$env:PULSE_TEST_MODE = '1'
$env:PULSE_TEST_UPDATE_FEED = 'C:\feed'
DigitalWellbeing.exe --startup
```

`UpdateService.CreateSource` uses the feed only when both variables are set. Otherwise it uses GitHub, and the
`UpdateServiceTests` prove that. Pulse and its installers never set them. The sandbox check
`run-release-check.ps1 -Checks update -Setup <old Setup.exe> -Feed <folder> -Feed2 <folder with one more version>`
runs both update modes this way.

## What each part needs

Level: U = unit test, UI = FlaUI test (release workflow), S = Windows Sandbox check.

Sandbox checks: only a check with a proven date below has run end to end. The others are written but not yet proven.

| Check | First proven |
|---|---|
| `smoke` | 2026-11-25 |
| `alerts` | 2026-11-25 |
| `tracking` | 2026-11-25 |
| `ui` | 2026-11-25 |
| `upgrade` | 2026-11-25 |
| `msix` | 2026-11-25 |
| `apply` | 2026-12-12 |
| `owndata` | 2026-12-12 |
| `inapp` | 2026-12-12 |

| Component | What can break | Proof | Level |
|---|---|---|---|
| Screen time counting | Idle or media handling, double counting | `ScreenTimeTrackerTests`; `tracking` | U, S |
| App usage and focus tracking | Wrong app credited, shell windows | `AppUsageTrackerTests`, `FocusChangeListenerTests` | U |
| Day change and clock change | Lost or split time at midnight | `ScreenTimeTrackerTests`, `AppUsageTrackerTests`; `tracking` | U, S |
| Hearing exposure | Wrong duration or alert | `SoundExposureManagerTests`, `SoundMonitoringServiceTests` | U |
| Database, retention, validation | Corrupt or lost rows | `DatabaseServiceTests` | U |
| Settings, backup, export | Lost or unreadable data | `SettingsServiceTests`, `BackupServiceTests`, `DataExportServiceTests` | U |
| Reports and categories | Totals that disagree | `ReportServiceTests`, `CategoryRuleServiceTests`, `LiveUsageProviderTests` | U |
| Goals, limits, breaks, wind-down, focus rules | Alert at the wrong time | `GoalServiceTests`, `AppLimitServiceTests`, `BreakReminderServiceTests`, `WindDownServiceTests`, `FocusSessionServiceTests` | U |
| Alert click routing | A click opens the wrong place | `NotificationRoutingTests`; `alerts` | U, S |
| Toast or tray balloon shows | No alert reaches the user | `smoke`, `alerts` (Setup.exe); `msix` (Store package) | S |
| Test switch | Alert name or guard parsed wrongly | `TestNotifyRequestTests` | U |
| `pulse` command-line tool | Wrong output, changed data | `CliTests`; `smoke` runs the installed tool | U, S |
| PATH entry for `pulse` | Folder added twice or other entries changed | `CommandLinePathTests` | U |
| Translations | Missing key, broken placeholder | `LocTests` | U |
| Window, pages, navigation | A page is missing or empty | `ShellTests`; `smoke` | UI, S |
| Relaunch after a crash | Hang or crash with an orphaned session | `FocusSessionServiceTests`, `SoakTests` | U, UI |
| Setup.exe install and uninstall | Install fails, files left behind | `smoke` | S |
| Update over an older version | Data or settings lost | `upgrade`, `apply`, `owndata`, `inapp` | S |
| Store package (MSIX) | Package does not install, alert or alias fails | `msix` | S |
| In-app update | Update not offered or not applied | Post-release check below | manual |
| Tray icon and menu, start with Windows | Not covered by a script | Look at it before a release that touches them | manual |
| Look of the pages (light and dark) | Layout or colour drift | Compare with the README screenshots (`scripts/capture-screenshots.ps1`) | manual |

## Release checklist

A tag push builds and publishes the release at once. So run the sandbox checks before you push the tag.

1. CI is green on the release branch.
2. Run the release workflow (`release.yml`) by hand with the build-only `workflow_dispatch` trigger. It runs the
   unit, UI and soak tests and builds Setup.exe, and it does not publish. Download the `velopack-releases`
   artifact. Run the smoke set on its Setup.exe: `-Checks smoke`.
3. Add the checks for the areas the release diff touches:
   - tracking code (`CoreLogic/`, idle, clock): `tracking`
   - alerts, notifications, `MainWindow` routing: `alerts`
   - pages, navigation, controls: `ui`
   - installer, Velopack, startup, data format: `upgrade` (and check the old data still opens)
   - run `apply` from the versions still in use (give it the new `-full.nupkg`): it covers the in-app update path that `upgrade` does not
   - run `owndata` from the same versions: it proves data that the old version recorded itself still opens
   - anything in `digital-wellbeing-app.Package/` or the manifest: `msix`
4. Fix every `FAIL`, or write down why it is not a bug. Do not push the tag on a `FAIL`.
   When all checks pass, push the `v*.*.*` tag. The release then publishes.
5. Before the Store upload, build the package (`scripts/build-msix.ps1 -Version <x.y.z>`) and run `-Checks msix` on it.

## After the release

1. GitHub release: Setup.exe, the full and delta packages and `RELEASES` are attached.
2. The website download page points to the new Setup.exe and shows the new version.
3. In-app update: run `inapp` with `-Previous <old tag> -ExpectedVersion <new version>` (the old release finds the new one, installs it, keeps its data).
4. Store listing: the new version is live after certification, and the listing text and screenshots are right.
