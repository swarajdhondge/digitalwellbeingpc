//! The words of an alert. The engines give text keys of 2.x and the values (`args`); the helper shows words
//! (`do.show_alert` has `title` and `body`). The words come from `texts/` through the `pulse-texts` crate, in the
//! language of the user; this file only says which value goes into which `{0}` slot of a key.

use std::collections::BTreeMap;

use pulse_texts::{Language, format_in, get_in};

fn arg<'a>(args: &'a BTreeMap<String, String>, name: &str) -> &'a str {
    args.get(name).map_or("", String::as_str)
}

fn number(args: &BTreeMap<String, String>, name: &str) -> i64 {
    arg(args, name).parse().unwrap_or(0)
}

/// The language that serves the setting of the user: a tag, or empty to follow the system.
pub fn language_of(setting: &str) -> &'static Language {
    if setting.trim().is_empty() { pulse_texts::resolve(&pulse_texts::system_language()) } else { pulse_texts::resolve(setting) }
}

/// The language of the words for one user: the language that the user chose; else, in system mode, the language that the
/// helper of the user's session told (door E.6, `helper.hello`); else the language of the PC. The service of system mode runs
/// as SYSTEM or root and cannot read the "follow the system" language of a user itself.
pub fn language_for(setting: &str, session_tag: &str) -> &'static Language {
    if setting.trim().is_empty() && !session_tag.trim().is_empty() { pulse_texts::resolve(session_tag) } else { language_of(setting) }
}

/// A time in minutes as 2.x writes it in the compact form: "2h 5m", "5m".
fn compact(lang: &Language, ms: i64) -> String {
    let minutes = ms / 60_000;
    if minutes >= 60 {
        format_in(lang, "Time_HoursMinutesCompact", &[&(minutes / 60).to_string(), &(minutes % 60).to_string()])
    } else {
        format_in(lang, "Time_MinutesCompact", &[&minutes.to_string()])
    }
}

/// `Goal_Minutes` and `Goal_HoursMinutes`: the goal as 2.x shows it in the reminder.
fn goal_text(lang: &Language, minutes: i64) -> String {
    if minutes >= 60 {
        format_in(lang, "Goal_HoursMinutes", &[&(minutes / 60).to_string(), &(minutes % 60).to_string()])
    } else {
        format_in(lang, "Goal_Minutes", &[&minutes.to_string()])
    }
}

/// The name of a weekday in the language: 0 is Monday, 6 is Sunday. `Format_DayNames` lists Sunday first.
fn weekday_name(lang: &Language, from_monday: i64) -> String {
    let names = get_in(lang, "Format_DayNames");
    names.split('|').nth((from_monday + 1).rem_euclid(7) as usize).unwrap_or("").to_string()
}

/// The text for one key, with the values of `args`, in a language. An unknown key gives the key itself, so that nothing
/// is empty.
pub fn text_for(lang: &Language, key: &str, args: &BTreeMap<String, String>) -> String {
    match key {
        // The insights (spec/insights.md section 5): the slots follow the order of the table there.
        "Insight_LimitPassed" => format_in(lang, key, &[arg(args, "app"), arg(args, "minutes"), arg(args, "days")]),
        "Insight_GoalStreak" => format_in(lang, key, &[arg(args, "minutes"), arg(args, "days")]),
        "Insight_LateNight" => format_in(lang, key, &[arg(args, "days"), arg(args, "minutes"), arg(args, "time")]),
        "Insight_LateApp" => format_in(lang, key, &[arg(args, "app"), arg(args, "minutes"), arg(args, "time"), arg(args, "days")]),
        "Insight_NoBreak" => format_in(lang, key, &[arg(args, "minutes"), &weekday_name(lang, number(args, "weekday"))]),
        "Insight_AppGrew" => format_in(lang, key, &[arg(args, "app"), arg(args, "minutes"), arg(args, "more")]),
        "Insight_TopAppShare" => format_in(lang, key, &[arg(args, "app"), arg(args, "percent"), arg(args, "hours")]),
        "Insight_NoFocus" => format_in(lang, key, &[arg(args, "days"), arg(args, "of")]),
        "Insight_BusyHour" => format_in(lang, key, &[arg(args, "n"), arg(args, "total"), arg(args, "percent"), arg(args, "hour")]),
        "Insight_LoudDays" => format_in(lang, key, &[arg(args, "days"), arg(args, "minutes")]),
        "Link_ChangeTitle" | "Link_LateTitle" => get_in(lang, key),
        "Link_ChangeBody" | "Link_ParentChangeBody" => format_in(lang, key, &[arg(args, "pc"), arg(args, "what")]),
        "Link_LateBody" => format_in(lang, key, &[arg(args, "pc")]),
        "Notify_UpdateReadyTitle" | "Notify_UpdateInstalledTitle" => get_in(lang, key),
        "Notify_UpdateReadyBody" | "Notify_UpdateInstalledBody" => format_in(lang, key, &[arg(args, "version")]),
        "Notify_AppLimitWarn" | "Notify_AppLimitMinimized" => format_in(lang, key, &[arg(args, "app")]),
        "Notify_AppClosed" => format_in(lang, key, &[arg(args, "app")]),
        "Notify_AppCloseWarn" => format_in(lang, key, &[arg(args, "app"), arg(args, "seconds")]),
        "Notify_BedtimeLockWarn" => format_in(lang, key, &[arg(args, "seconds")]),
        "Notify_DistractingAppBody" => format_in(lang, key, &[arg(args, "app"), arg(args, "time")]),
        "Goal_ReachedBody" => {
            let current_ms = (number(args, "current_hours") * 60 + number(args, "current_minutes")) * 60_000;
            format_in(lang, key, &[&compact(lang, current_ms), &goal_text(lang, number(args, "goal_minutes"))])
        }
        "WindDown_NotifyBody" => {
            // 2.x adds the summary of the day on a new line when it knows the screen time.
            let summary = match (args.get("summary_hours"), args.get("summary_minutes")) {
                (Some(h), Some(m)) => format!("\n{}", format_in(lang, "WindDown_SummaryToday", &[h, m])),
                _ => String::new(),
            };
            format_in(lang, key, &[&summary])
        }
        "Notify_WeeklyTitle" => format_in(lang, key, &[&compact(lang, number(args, "total_seconds") * 1000)]),
        "Notify_WeeklyBody" => weekly_body(lang, args),
        "Ctl_MoreTime" | "Shell_BackWork" | "Settings_RestartNow" | "Notify_StartButton" | "Notify_AppLimitTitle" | "Shell_TimeBreak" | "Break_FollowRule" | "Notify_DistractingAppTitle" | "Notify_HearingAlertTitle"
        | "Notify_HearingAlertBody" | "Tray_StillRunningTitle" | "Tray_StillRunningBody" | "Goal_ReachedTitle" | "WindDown_NotifyTitle" => {
            get_in(lang, key)
        }
        other => other.to_string(),
    }
}

/// The body of the weekly summary: the change against last week, then the longest day. The suggestion line of the design is
/// empty until stage 4, so it is not here.
fn weekly_body(lang: &Language, args: &BTreeMap<String, String>) -> String {
    let compare = if number(args, "last_week_seconds") > 0 {
        let change: f64 = arg(args, "change_percent").parse().unwrap_or(0.0);
        // 2.x (`pulse week`): less than one percent either way reads "same as last week".
        if change.abs() < 1.0 {
            get_in(lang, "Notify_WeeklySame")
        } else {
            let percent = format!("{:.0}", change.abs());
            format_in(lang, if change < 0.0 { "Notify_WeeklyDown" } else { "Notify_WeeklyUp" }, &[&percent])
        }
    } else {
        String::new()
    };
    let day = usize::try_from(number(args, "longest_day")).unwrap_or(0);
    let names = get_in(lang, "Format_DayNames");
    let day_name = names.split('|').nth(day).unwrap_or("");
    let longest = format_in(lang, "Notify_WeeklyLongest", &[day_name, &compact(lang, number(args, "longest_seconds") * 1000)]);
    format_in(lang, "Notify_WeeklyBody", &[&compare, &longest]).trim().to_string()
}
