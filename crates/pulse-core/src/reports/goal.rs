//! The daily screen time goal: the setting, the progress, the amount over, the time left and the two text keys.
//! Port of the progress part of `Services/GoalService.cs` (2.6.0). The reminder rule (`IsReminderDue`) is.
//!
//! The goal is whole minutes (1 to 1440) or none. All times here are milliseconds; one minute is 60 000 ms.

use pulse_types::model::GoalProgress;

const MS_PER_MINUTE: f64 = 60_000.0;

/// The valid goal range of `SetDailyScreenTimeGoal`: 1 minute to 24 hours.
pub const GOAL_MIN_MINUTES: i64 = 1;
pub const GOAL_MAX_MINUTES: i64 = 1440;

/// What `SetDailyScreenTimeGoal(minutes)` stores: nothing (no goal) for `None` or a value of 0 or less, else the
/// value cut to 1 to 1440.
pub fn set_goal(minutes: Option<i64>) -> Option<u32> {
    match minutes {
        Some(m) if m > 0 => Some(m.clamp(GOAL_MIN_MINUTES, GOAL_MAX_MINUTES) as u32),
        _ => None,
    }
}

/// What `GetDailyScreenTimeGoal` reads from the stored text: the number if it reads as a whole number (`int.TryParse`
/// with its default style: spaces at the ends and a sign are allowed) and is above 0, else no goal. There is no upper
/// cut when reading: a stored 5000 reads as 5000.
pub fn parse_goal_setting(value: Option<&str>) -> Option<u32> {
    let text = value?.trim_matches(|c| c == ' ' || ('\t'..='\r').contains(&c));
    let minutes: i32 = text.parse().ok()?;
    u32::try_from(minutes).ok().filter(|m| *m > 0)
}

/// `GetGoalProgress`: time divided by the goal, as a number from 0 on (1.0 is the goal). 0 when there is no goal.
pub fn goal_progress(goal_minutes: Option<u32>, current_ms: i64) -> f64 {
    match goal_minutes {
        Some(goal) if goal > 0 => (current_ms as f64 / MS_PER_MINUTE) / f64::from(goal),
        _ => 0.0,
    }
}

/// `GetTimeRemaining`: the goal minus the time, in ms. Negative when over. `None` when there is no goal.
pub fn time_remaining_ms(goal_minutes: Option<u32>, current_ms: i64) -> Option<i64> {
    goal_minutes.map(|goal| i64::from(goal) * 60_000 - current_ms)
}

/// `IsOverGoal`: the time in minutes is more than the goal. False when there is no goal.
pub fn is_over_goal(goal_minutes: Option<u32>, current_ms: i64) -> bool {
    match goal_minutes {
        Some(goal) => (current_ms as f64 / MS_PER_MINUTE) > f64::from(goal),
        None => false,
    }
}

/// The two text keys of `FormatProgressText`, as the key in `Strings.resx` and the numbers for its slots. The face
/// makes the text: `Goal_ProgressOf` is "{0}% of {1} goal" with `percent` and the goal as a compact time;
/// `Goal_ProgressOver` is "{0}% - Over goal by {1}" with `percent` and the amount over as a compact time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoalText {
    /// `Goal_ProgressOf` or `Goal_ProgressOver`.
    pub key: &'static str,
    /// `(int)(progress * 100)`: cut, not rounded.
    pub percent: i32,
    /// The goal (`Goal_ProgressOf`) or the amount over the goal (`Goal_ProgressOver`), in ms.
    pub duration_ms: i64,
}

/// `FormatProgressText` without the text: `None` when there is no goal. The choice of the key is `progress > 1.0`
/// (exactly at the goal the text is still "of").
pub fn goal_text(goal_minutes: Option<u32>, current_ms: i64) -> Option<GoalText> {
    let goal = goal_minutes?;
    let progress = goal_progress(Some(goal), current_ms);
    let percent = (progress * 100.0) as i32;
    let goal_ms = i64::from(goal) * 60_000;
    if progress > 1.0 {
        Some(GoalText { key: "Goal_ProgressOver", percent, duration_ms: current_ms - goal_ms })
    } else {
        Some(GoalText { key: "Goal_ProgressOf", percent, duration_ms: goal_ms })
    }
}

/// All numbers of the goal for one moment.
#[derive(Debug, Clone, PartialEq)]
pub struct GoalView {
    pub goal_minutes: u32,
    pub progress: f64,
    /// The truncated percent (negative never happens: the time is not negative).
    pub percent: i32,
    pub over: bool,
    /// Time minus the goal, in ms, when over; else 0.
    pub over_ms: i64,
    /// The goal minus the time, in ms (negative when over).
    pub remaining_ms: i64,
    pub text: GoalText,
}

impl GoalView {
    /// The `goal` field of `usage.today`: whole seconds, cut.
    pub fn to_door(&self) -> GoalProgress {
        GoalProgress {
            goal_minutes: self.goal_minutes,
            percent: u32::try_from(self.percent).unwrap_or(0),
            over: self.over,
            over_seconds: super::door_seconds(super::whole_seconds(self.over_ms)),
        }
    }
}

/// The goal numbers for the time `current_ms`; `None` when there is no goal.
pub fn goal_view(goal_minutes: Option<u32>, current_ms: i64) -> Option<GoalView> {
    let goal = goal_minutes?;
    let text = goal_text(Some(goal), current_ms)?;
    let progress = goal_progress(Some(goal), current_ms);
    let goal_ms = i64::from(goal) * 60_000;
    let over = progress > 1.0;
    Some(GoalView {
        goal_minutes: goal,
        progress,
        percent: text.percent,
        over,
        over_ms: if over { current_ms - goal_ms } else { 0 },
        remaining_ms: goal_ms - current_ms,
        text,
    })
}
