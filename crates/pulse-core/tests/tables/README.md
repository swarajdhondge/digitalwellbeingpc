# Counting tables

Each file `NN-name.table` is one case of the counting rules of Pulse 2.x: the events that come in, and the
seconds and rows that must come out. A table is plain text. The Rust runner is `crates/pulse-core/tests/tables.rs`
(driver: `tests/common/mod.rs`). A reader in C# must be possible from this file alone; every rule it needs is here.

The expected numbers come from the 2.x code and tests (the project notes, checked against the C# files).
Each table says in comments which old test or code line gives each number. The plan says that the tables must also
run against the 2.6.0 C# code in a Windows test machine to prove them. That run is not done yet ("change").
Until then a table is "read from the code", not "run".

## 1. File format

- UTF-8, one line per fact. A line that starts with `#` (after spaces) is a comment. Empty lines are ignored.
- Three parts, in this order: the header, the line `events:`, the events, the line `expect:`, the expected values.
- A header line is `key: value`. A key appears once. A key that this file does not list is ignored.

### 1.1 Header

| Key | Value | Meaning |
|-----|-------|---------|
| `table` | text | The file name without `.table`. The reader checks it. |
| `about` | text | One sentence. |
| `tolerance_ms` | whole number | The largest difference in milliseconds that one compared number may have. Default 0 (all tables use 0). A table that sets a tolerance must say why in a comment. |
| `vs_2x` | text | What is known about this table against the 2.6.0 code, with the ids of table A of the plan (the project notes section 9). It is read from the code, not run. Not used by the Rust runner. |
| `start_mono` | whole number | The monotonic time (ms) at which the core starts. |
| `start_wall` | whole number | The wall clock (UTC ms) at that moment. |
| `start_off` | whole number | The local offset in minutes at that moment. |
| `until_mono` | whole number | The monotonic time (ms) at which the run ends and the core is stopped (section 2, step 7). |
| `timer` | `on` or `off` | `on`: the driver gives the core the wakes that it asks for. `off`: no wake is ever given (a timer that never fires; the core is only woken by events and by the stop). |
| `crash_mono` | whole number, optional | The monotonic time at which the service dies. Needs the three keys below. |
| `restart_mono`, `restart_wall`, `restart_off` | whole numbers | When the service starts again: the same three values as `start_*`. |

All times are whole milliseconds. A monotonic time is on a clock that never jumps. A wall clock is UTC milliseconds
since 1970-01-01. An offset is the minutes that local time is ahead of UTC (+60 for Berlin in winter).

### 1.2 Events

Everything between `events:` and `expect:` is a script for the fake system part (`crates/pulse-sys/src/fake/script.rs`).
The grammar is that of the fake, one step per line:

```text
at <mono ms> wall <utc ms> off <minutes> front <app key> "<display name>" [fullscreen]
at <mono ms> wall <utc ms> off <minutes> front none
at <mono ms> wall <utc ms> off <minutes> input
at <mono ms> wall <utc ms> off <minutes> session locked|unlocked|sleep|wake|signout|timezone|remote_on|remote_off
at <mono ms> wall <utc ms> off <minutes> clockjump <new wall utc ms>
at <mono ms> wall <utc ms> off <minutes> sound <level 0..1> <playing 0|1> <device kind> [app keys]
```

- `at` is the monotonic time. It never goes down from line to line. `wall` and `off` are the wall clock and the offset
  that the PC shows at that step. On a `clockjump` line, `wall` is the wall clock just before the jump and the
  argument is the wall clock after it.
- `front <key> "<name>"`: this app came to the front. The key is the normalized app key (lower case, no folder, no
  extension; `identity::normalize_key`). `front none`: nothing trackable is in front (desktop, taskbar, lock screen).
  `fullscreen` says that the front window covers the whole screen.
- `input`: the user did something (key or mouse). There is no line for an idle notice. The fake makes it: 300 s after
  an `input` line with no further `input` line, the core is told "idle for 300 s" at that moment. The next `input`
  line after a notice tells the core "input returned". A table that must keep the user active has an `input` line at
  least every 299 s after the last one. Before the first `input` line the user counts as active.
- `sound <level> <playing> <device kind> [app keys]`: a sound sample (the 10 s poll). `playing` is 1 when something
  plays. The app keys are the apps that play.
- A line may end with the word `!lost`. The word is removed before the line is given to the fake. The line still
  changes what the world looks like (what a question about the front app answers), but its event never reaches the
  core. This makes the "lost front app event" of table 18.
- A line that is a comment or empty stays in the text that the fake reads, so line numbers stay the same.

#### Time of a line against the start

- A line with `at` before `start_mono` is history. It sets the world (which app is in front, when the last input
  was) and no event reaches the core.
- A line with `at` equal to or after `start_mono` is an event for the core, in the order of the file. At one moment,
  script events go first and the wake that the core asked for goes after them.

## 2. What the driver does

The driver is the loop that the service will own. It has one clock, `now`, in monotonic milliseconds.

1. Make the fake from the events text. Run the fake to the time just before `start_mono` and throw its events away
   (history).
2. Tell the system part the idle thresholds that the core wants (one: 300 s). A threshold that is already
   passed gives its notice at once (also one that was sent before: a restarted service gets it again), with the time at which it was passed. Give those notices to the core, which is not
   started yet; it only remembers them.
3. Start the core with `(start_mono, start_wall, start_off)`. The core answers that it wants the front app now.
4. Whenever the core answers that it wants the front app (also after every later call), ask the fake "what is in
   front now" and give the answer to the core. The answer is the world as the script has it at `now`, also when the
   event of a line was lost. The answer carries its own times.
5. Run forward. The next moment is the smallest of: the time of the next script line, the wake that the core asked for
   (only if `timer: on`), and the moment at which the idle notice is due (last `input` + 300 s). Move `now` there,
   give the core every event that the fake makes (in order), then, if the asked wake is due, give the core a wake.
   - An event from the fake carries the wall clock and the offset of its script line. The driver gives the core the
     offset of the line.
   - A wake has the moment `now`. Its wall clock is the wall clock of the last event or answer plus the monotonic time
     that passed since. Its offset is the offset that the fake gives for that wall clock: the `off` of the last script
     line (in file order) whose `wall` is not after it.
   - A table with a daylight saving change has one `input` line at the moment of the change, with the new offset. The
     fake knows offsets only from its lines.
   - Each answer of the core replaces the wake that it asked for before. There is one timer.
6. If `crash_mono` is set: run to `crash_mono`, then drop the core. Nothing is written for the rows that were open.
   The events of the system part until `restart_mono` are lost (history). At `restart_mono`: give the core the rows
   that were still open in the store (with their last seen time), so that it closes them (flag `crash`), then repeat
   steps 2 and 3 with the `restart_*` values, and run on.
7. Run to `until_mono` and stop the core: every open row is closed at that moment.

The core writes through four calls only: open a row, update "last seen", close a row, add to the daily totals. The
driver records them. A row that is opened and closed at the same millisecond in one step is not recorded.

## 3. Expected values

Each line starts with a word.

```text
screen <date> <seconds>
app_secs <date> <app key> <seconds>
screen_row <start> <end> [crash|clock]
app_row <app key> <start> <end> [crash|clock] [name=<display name>]
```

- `<date>` is a local date `yyyy-mm-dd`. `<seconds>` is a number with up to 3 digits after the point (`340`, `12.5`).
- `<start>` and `<end>` are local times with their offset: `yyyy-mm-ddTHH:MM:SS[.mmm]+HH:MM`. A row has one offset, so
  start and end have the same offset. The offset is part of the check: the row must have been opened with it.
- `screen <date> <seconds>`: the screen time of that local day, in seconds, as the daily totals hold it after the
  stop. A day that is not listed must be 0. The runner reads the whole set of days: a day with time that is not
  listed is a failure.
- `app_secs <date> <key> <seconds>`: the app time of that app on that day. The same rule: not listed means 0.
- `screen_row` lists the screen rows, `app_row` the app rows, **in the order in which they were opened**. The list
  must be complete: a row that is not listed, or a listed row that does not exist, is a failure. A table with no
  `screen_row` line does not check the screen rows.
- The word `crash` means that the row was closed after a crash, at its last seen time. `clock` means that it was
  closed because the clock jumped, the zone changed or the offset changed. No word means a normal close (an event, the
  cut at midnight, a lock, the stop).
- `name=<text>`: the display name that the row was opened with. A space in the name is written `_`.
- Every number is compared with `abs(expected - actual) <= tolerance_ms`. With the default of 0 it is exact.
- The daily totals hold milliseconds. `<seconds>` times 1000 is compared with them, with no cut and no rounding.

## 4. The rules in the tables (short)

The numbers are the ones of Pulse 2.6.0, with the differences of table A of the plan. The long form is in
the project notes and in the comments of each table.

- Screen time counts while the state is Active. Idle past 300 s ends it at last input + 300 s, unless sound plays or
  the front window is full screen. The first 300 s of idle count. It starts again when input returns.
- App time is one row per stretch in front. It ends at the same notice unless the front app plays sound or is full
  screen. Focus changes while away are ignored. On return the front app opens again.
- Lock, sleep, sign out and remote disconnect pause both. Unlock, wake and remote connect resume both.
- A row is cut at exactly local midnight. A clock jump, a clock or zone change, or a change of the offset closes the
  rows (flag `clock`) and opens new ones at the new time. The jump is never credited.
- While the PC is not locked or asleep (also while idle) the core asks for the front app every 5 s. The answer opens a
  missing row, replaces a row of another app (A14), and carries the full-screen flag.
- More than 60 s between two inputs to the core while a row is open is a freeze or a sleep with no event: screen time
  counts 1 s, the app row ends at the last input and a new row starts now (2.x tick gap). The core asks to be woken at
  least every 10 s while a row is open, so normal use has no such gap.
- "Last seen" is noted for every open row every 10 s. After a crash the open rows are closed at it.

## 5. Running a table against the 2.6.0 C# code (not done yet)

A reader for the C# code drives `ScreenTimeTracker` and `AppUsageTracker` with their `Clock`, `IdleTimeProvider`,
`PassiveConsumptionProvider`, `ForegroundConsumingProvider` and `ForegroundAppProvider` set from the table, calls the
`CheckActivity` and `OnTick` methods once for every second of the monotonic time, and calls `Pause`, `Resume`,
`HandleTimeChanged` and `FlushCurrentSession` at the session and clock lines. It then reads the saved rows and totals.
Differences that table A allows (under 1 s per idle notice, return or sound change; the jump and gap rules; the crash
repair) are named in `vs_2x` of each table. A table whose `vs_2x` says "not comparable" is a check of Pulse 3 only.
