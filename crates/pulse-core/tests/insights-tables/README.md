# Insights tables

Each file `<name>.table` is one case of the insight rules of `spec/insights.md`: the rows of a week come in, and
the values of the sentence and the action that must come out. The runner is `crates/pulse-core/tests/insights_tables.rs`.
The format follows the counting tables of an earlier step (`tests/tables/README.md`): a header, the line `events:`, the rows, the
line `expect:`, the expected lines. A line that starts with `#` and an empty line are ignored.

## Header

`table: <file name without.table>`, `about: <one sentence>`, `monday: <day number of the Monday of the week>` (2026-12-07 is 20794).

## Rows (between `events:` and `expect:`)

A day is a number counted from the Monday (0 to 6; -7 to -1 is the week before). A range is `a..b`. Times are `HH:MM` local
(offset 0), lengths are `<n>m` minutes.

```text
goal <minutes>                       the goal of the person
winddown <HH:MM>-<HH:MM>             the wind-down window (the default is 21:00-07:00)
limit <app key> <minutes> [off]      an app limit (off: not enabled)
name <app key> <shown name>
day <days> screen=<m> [harm=<m>]     the row of `day_total`
app <days> <app key> <m>             the row of `day_app`
approw <days> <HH:MM> <len> <app key|none> [x<n>]   an app row (x<n>: n rows, one after the other)
seg <days> <HH:MM> <len> [x<n>]      a screen segment
focus <days>                         a focus session row
```

## Expect

```text
finding <id> <name>=<value>...      the insight fired, with exactly these named values
plan <text>                          the action of the finding before it (time_limit app= daily_minutes=, block_limit app=,
                                     block_window app=, bedtime, focus_session, break, no_action)
none <id>                            the insight did not fire
week none                            the week has too few days and gives nothing
```

Other insights may fire on the same rows; a table says only what it is about. The test
`insights_every_insight_of_the_code_has_a_table_that_expects_it` needs a table that expects each id to fire.
