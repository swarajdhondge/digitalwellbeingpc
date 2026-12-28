# Rules tables

Each file `NN-name.table` (here `<engine>-<name>.table`) is one case of the rule engines of Pulse 2.x: the
events and door calls that come in, and the alerts, commands, rows and values that must come out, with their moments.
The runner is `crates/pulse-core/tests/rules_tables.rs` (driver: `tests/rules_common/rig.rs`). The format of the
header and of the script lines is that of the counting tables (`tests/tables/README.md`), with the additions below.
The expected values come from the 2.x code and tests; each table says in comments which old rule gives them. Like the
counting tables they are "read from the code", not yet run against the 2.6.0 C# code.

## Events block

- Lines `at <mono ms> wall <utc ms> off <min> <step>`: the script of the fake system part (front, input, session, sound,
  alertclick, clockjump).
- Lines `repeat <from mono> <to mono> <step ms> <step text>`: the same step at every `step` ms from `from` to `to`
  (inclusive), with the wall clock and offset of the start. For a user who stays active (`input`) and for sound samples.
- Lines `call <mono ms> <name> key=value...`: a call of the door at that moment (after the script events of the same
  moment): `goal.set minutes= notify= every=`, `limit.put app= minutes= schedule=<start>-<end> enforce= remind=`,
  `limit.delete app=`, `break.set enabled= interval= sound=`, `break.snooze`, `break.dismiss`,
  `winddown.set enabled= start= end= notice= cue=`, `focus.start minutes= enforce=`, `focus.stop`,
  `focus.allow app=`, `focus.back app=`, `category.set app= category=`, `hearing.set alerts= threshold= kind=`, and
  `minimize.failed app=` (the helper's answer "failed" to the last minimize command for that app). Flags are 0 or 1.
- A line before `start_mono` is history. The driver gives the engines the same events as the counting core, and its own
  wake: it gives a wake to the engines ONLY when the engines asked for one. The counting core has its own wakes, which
  the engines do not see. `wakes N` counts the wakes that the engines asked for and got.

## Expect block (every line, in the order in which it happened)

Per moment the order is: rows, saves, minimize commands, alert events, cues.

```text
alert <time> <kind> <body key> <click target> <toast|silent> [key=value...]   alert.raised (silent: no toast, a cue only)
clear <time> <kind> <rule_ended|clicked|replaced|expired>                      alert.cleared
minimize <time> <app>                                                          do.minimize_app
save goal_last_reminder <time|none>                                            the setting `device.goal.last_reminder_ms`
cue <time> focus_completed                                                     the system sound at the end of a session
sound_row <start> <end> listen_ms= harm_ms= avg= max_spl= harmful=0|1 [crash] a closed sound row
focus_row <start> <end> planned= level= completed=0|1 warnings= overrides= [crash]
focus_note <time> warnings= overrides=                                         only with `log_notes: on`
wakes <n>
old_window <alert|clear> <kind> <from> <to>                                    not compared as a line; see below
```

Times are local times with offset (`2026-12-12T10:00:00.001+01:00`). An alert that Pulse 3 raises while an older one of the
same kind is raised first gives `clear... replaced`. Alerts expire after 10 minutes, except `winddown`, `break` and
`focus`. The title key is not listed (it follows the body key).

`old_window <alert|clear> <kind> <from> <to>` is the window in which Pulse 2.x does the same thing, from its check
rhythm (30 s for limits, breaks and wind-down, 60 s for the goal, 2 s for focus). The runner checks that the first
such thing of Pulse 3 is inside the window and that the window is not longer than 60 s. For the due moments of plan
table A5 the Pulse 3 moment is the start of the window (2.x is later). For the idle return of table A6 (`breaks-idle-
counts-as-a-break`) it is the end of the window (2.x resets "last break" at the last check before the return, so it is
up to 30 s earlier).
