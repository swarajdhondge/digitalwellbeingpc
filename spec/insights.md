# Insights

An insight is one plain finding about the last week, with one action. Pulse shows at most 3 at a time. The code is
`crates/pulse-core/src/insights/`; the calls are `insights.list`, `insights.act` and `insights.dismiss`
(`spec/door.md` E.2 and E.3).

## 1. What the maintainer approved

- Source: the choice is taken as the maintainer's recommendation
  (run sheet box 2.11c): keep all 10 rules, show at most 3, a dismissed insight comes back after 7 days, thresholds as
  built in the probe the project notes. He looks at the list again in.
- The real-data counts that led to it: the project notes (7 of the 10 rules fired in the 3
  usable weeks of his history).
- A rule that is not in section 4 is not an insight. The test `insight_ids_are_the_ids_of_the_spec` reads this file and
  fails for any id of the code that is not in the table of section 4, and for any id of the table that the code lacks.

## 2. The numbers a person sees

| Number | Value |
|---|---|
| Insights given at a time (`insights.list`) | at most 3 (`MAX_SHOWN`) |
| A dismissed insight comes back after | 7 days (`DISMISS_DAYS`): dismissed on day D, hidden through day D + 6, shown again on day D + 7 if it still holds |
| Days of data a week needs | 3 or more days with screen time (`MIN_DAYS_IN_WEEK`); a week with fewer gives no insight |

## 3. When an insight is computed

- Never on a timer of its own. The rules are pure functions of the daily totals and the rows of the week
  (`pulse_core::insights`). The service computes them when a face asks (`insights.list`, `insights.act`) and when the
  weekly summary is made (stage 2 asks `insights_for_week` of the service and takes the first insight of the list).
- The week is Monday to Sunday (local days). `insights.list` with no `date` uses the week of today; if that week has
  fewer than 3 days with screen time (for example on a Monday), it uses the week before. With a `date` it uses the week
  of that day, and gives nothing when that week has too few days.
- The open rows of today are not counted: a rule reads closed rows and the daily totals, as the probe does.
- "Last week" is the Monday to Sunday week before; it counts only when it has 3 or more days with screen time.
- The rules use only data that Pulse keeps: day totals (screen, harmful listening), time per app and day, app rows,
  screen segments, focus rows, the goal, the wind-down window and the app limits.

## 4. The ten insights, in the fixed order

The order is the order of this table. `insights.list` sorts by it, then drops the dismissed ones, then keeps the first 3.
The first reasons: an insight about a rule the person set comes first, then the late-night pair, then the habits, then
the ones with a softer action, and the one with no action last.

| # | id | Text key | Rule (fires when) | Action (control, the change call, its numbers) |
|---|---|---|---|---|
| 1 | `limit_passed` | `Insight_LimitPassed` | An enabled app limit with a daily cap was passed on 2 or more days of the week (more than its minutes on that day; its schedule is not used). If two apps pass, the one with more days; a tie keeps the first app by key. | block: `limit.put` for that app with its own daily minutes, its schedule and reminder kept, enforcement `block`. |
| 2 | `goal_streak` | `Insight_GoalStreak` | A goal is set, and the longest run of days of the week with screen time at or over the goal is 3 or more. | time limit: `limit.put` for the app with the most time this week, daily minutes = 75 % of its average per day with data, cut down to a multiple of 5, at least 5, enforcement `warn`. No action when the week has no app time. |
| 3 | `late_night` | `Insight_LateNight` | 2 or more days of the week with 30 min or more of screen time inside the wind-down window (the default 21:00 to 07:00 when the person set none). | bedtime: `winddown.set` with `enabled` true (the window stays as it is). |
| 4 | `late_app` | `Insight_LateApp` | The app with the most time inside the wind-down window has 30 min or more. The empty app does not count. | block: `limit.put` for that app with a schedule equal to the wind-down window and enforcement `block`; an existing cap, reminder and enabled flag of that app's limit are kept (daily minutes 0 when it had none). |
| 5 | `no_break` | `Insight_NoBreak` | Screen segments are joined while the gap between two is under 5 min; the longest joined stretch of the week is 90 min or more. | break: `break.set` with `enabled` true (the interval stays as it is). |
| 6 | `app_grew` | `Insight_AppGrew` | The app with the biggest growth over last week grew by 30 min or more and is 125 % or more of last week (needs last week). | time limit: `limit.put` for that app, daily minutes = last week's average per day with data for that app, rounded up to a multiple of 5, at least 5, enforcement `warn`. |
| 7 | `top_app_share` | `Insight_TopAppShare` | One app holds 40 % or more of at least 2 h of app time of the week. | time limit: `limit.put` for that app, daily minutes = 75 % of its average per day with data, cut down to a multiple of 5, at least 5, enforcement `warn`. |
| 8 | `no_focus` | `Insight_NoFocus` | 3 or more days with 6 h or more of screen time and no focus session row. | focus session: `focus.start` with no parameters (the length and the level of the person's focus settings). |
| 9 | `busy_hour` | `Insight_BusyHour` | The local hour with the most app rows holds 12 % or more of at least 50 app rows. | focus session: `focus.start` with no parameters. |
| 10 | `loud_days` | `Insight_LoudDays` | 2 or more days of the week with 5 min or more of harmful listening. | none. |

Details that the table does not say:

- "Minutes" in a sentence is the milliseconds plus 30 s, divided by 60 s (rounded to the nearest minute). A percent is
  cut down. Hours in `top_app_share` are rounded to the nearest hour.
- A tie between apps for the biggest value goes to the app whose key sorts first. (The probe went by the order of the
  app ids; the two agree unless two apps have exactly the same milliseconds.)
- The goal and the wind-down window are the live rules of the person (the goal rule, the wind-down rule).
- `app_grew` uses the largest growth in milliseconds; the app must also be at 125 % of last week (`ms * 4 >= before * 5`).
- `busy_hour`: the hour of an app row is the local hour of its start, 00 to 23, and the hour with the most rows wins; a tie
  goes to the later hour (as in the probe).
- `no_break` names the weekday of the stretch. `Insight_NoBreak` gets the weekday as a number 0 (Monday) to 6 (Sunday)
  in `args.weekday`; the service writes the weekday name in the language of the person.
- Texts: the key and the sentence are in all 14 languages in `texts/`. The slots are in section 5.

## 5. The texts

`Insight` keys have the slots below (the English text is the sentence of the probe, so the probe and the service say the same
words). `args` of an insight holds the named values; the service puts them in the slots.

| Text key | English | Slots (`args` name) |
|---|---|---|
| `Insight_LimitPassed` | `{0} went over its limit of {1} min on {2} days.` | 0 `app`, 1 `minutes`, 2 `days` |
| `Insight_GoalStreak` | `The screen-time goal of {0} min was passed on {1} days in a row.` | 0 `minutes`, 1 `days` |
| `Insight_LateNight` | `On {0} days the screen was on {1} min or more after the wind-down time of {2}.` | 0 `days`, 1 `minutes`, 2 `time` |
| `Insight_LateApp` | `{0} had {1} min after {2}, the most of any app, on {3} days.` | 0 `app`, 1 `minutes`, 2 `time`, 3 `days` |
| `Insight_NoBreak` | `The longest stretch with no break of 5 min was {0} min, on {1}.` | 0 `minutes`, 1 `weekday` (name) |
| `Insight_AppGrew` | `{0} took {1} min this week, {2} min more than last week.` | 0 `app`, 1 `minutes`, 2 `more` |
| `Insight_TopAppShare` | `{0} was {1} % of the app time this week ({2} h).` | 0 `app`, 1 `percent`, 2 `hours` |
| `Insight_NoFocus` | `No focus session was started on {0} of the {1} days with 6 h or more of screen time.` | 0 `days`, 1 `of` |
| `Insight_BusyHour` | `Most app switches, {0} of {1} ({2} %), came between {3}:00 and {3}:59.` | 0 `n`, 1 `total`, 2 `percent`, 3 `hour` (two digits) |
| `Insight_LoudDays` | `Listening passed the hearing threshold on {0} days, {1} min in all.` | 0 `days`, 1 `minutes` |

## 6. What an action does

- `insights.list` gives each insight its `action`: the control (`time_limit`, `block`, `bedtime`, `focus_session`,
  `break`), the change call and its parameters, as they will be sent. A face shows the control and the number; it never
  builds the call itself. An insight with no action has `action` null.
- `insights.act` with an insight id runs that one change call. It runs with the caller and the client kind of the connection,
  the same check as the call it names: an `mcp` client gets `needs_confirm` with the summary of the change, and a person
  answers it (door E.4). The call is the one of the table, with the numbers of the table; the caller cannot change a number.
- When the change worked, the insight is dismissed for 7 days (it cannot be done twice). When it failed, nothing is dismissed.
  When an `mcp` client asked and a person confirmed, the change runs as the confirm flow runs it and the insight is not dismissed.
- `insights.dismiss` hides one insight for 7 days without a change. The day of the dismissal is kept in the setting
  `device.insights.dismissed` (data-format 3.5).
- `insights.act` also says what it changed (`changed`: the rule before and after) and keeps the last act, so that `insights.undo`
  can put the old value back: only the last act of that insight, and only in the week of the act. `insights.undo` shows the insight again.
  `insights.restore` shows a dismissed insight again without any change of a rule. The record is the setting `device.insights.last_act`
  (data-format 3.5).
- The weekly summary (stage 2) takes its one suggestion from the first insight of the list for the week, before the
  dismissals are applied.

## 7. What is not here

- No insight from an id that is not in section 4, and no insight from website data (stage 4 website time is a later card).
- No learning from what a person dismissed, and no ranking by a score. The order is the table.
