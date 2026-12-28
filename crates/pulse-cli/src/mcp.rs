//! `pulse mcp`: the MCP server over standard input and output. It is a client of the door, like `pulse`:
//! every number comes from the service. The read tools change nothing. The three `ask_` tools of an earlier step only ask: the
//! door answers `needs_confirm` to the client kind `mcp`, nothing changes, and a person answers in the tray, on the main
//! screen or with `pulse confirm`. No tool can answer. The test `only_the_fixed_read_tools_exist` fails on any name outside
//! [`READ_TOOLS`] and [`CHANGE_TOOLS`].
//!
//! Each tool call opens its own connection to the door and never starts the service. When no service runs, the tool
//! answers (as an error result) that Pulse is not running, with the same text as the commands.
//!
//! `pulse mcp` says the client kind `mcp` in `hello`, so the door answers `needs_confirm` to any change
//! call. Each read of the service has a limit of 30 s (`door::MCP_READ_TIMEOUT`): a tool call to a hung
//! service answers an error result, and when the client closes standard input, `pulse mcp` ends.
//!
//! Nothing but the protocol may go to standard output. Faults go to standard error.

use crate::door::{Backend, CallError, ConnectError, Door};
use crate::texts;
use rmcp::{
    ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

/// The fixed list of tools. All of them read. A test compares this list with what the server offers.
pub const READ_TOOLS: [&str; 7] = ["today", "week", "apps", "sound", "focus", "goal", "limits"];

/// The fixed list of tools that ask for a change. None of them changes anything: each ends in `needs_confirm`.
pub const CHANGE_TOOLS: [&str; 3] = ["ask_control", "ask_more_time", "ask_drop_limit"];

/// A range of days. Days are written `YYYY-MM-DD`. With neither `from` nor `to`, the range is today; with one of them,
/// the range is that one day.
#[derive(Debug, Default, Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct RangeArgs {
    /// First day, as YYYY-MM-DD (local day). Default: today.
    pub from: Option<String>,
    /// Last day, as YYYY-MM-DD (local day). Default: the first day.
    pub to: Option<String>,
    /// How many rows to return at most (1 to 100). Default: 5.
    pub top: Option<u32>,
}

#[derive(Debug, Default, Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct WeekArgs {
    /// Any day of the wanted week, as YYYY-MM-DD. Default: today. The week runs from Monday to Sunday.
    pub date: Option<String>,
}

/// One of the five simple controls (door `controls.set`).
#[derive(Debug, Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct ControlArgs {
    /// Which control: time_limit, block, bedtime, focus_session or break.
    pub control: String,
    /// For time_limit and block: the app key (lower case, as `limits` shows it). Limits are on apps only.
    pub target: Option<String>,
    /// The switch: true is on, false is off. focus_session needs it.
    pub enabled: Option<bool>,
    /// The number: minutes a day for a limit (0 to 1440), minutes after midnight for bedtime (in steps of 30), minutes
    /// between reminders for break (15, 20, 30, 45 or 60), minutes of the session for focus_session (1 to 240).
    pub number: Option<u32>,
}

/// A limit, by the key that `limits` shows (an app key).
#[derive(Debug, Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct TargetArgs {
    pub target: String,
}

// ---------------- the tools, on a backend ----------------

/// One call on an open door, with the door's error turned into plain words.
fn ask(door: &mut dyn Door, method: &str, params: Value) -> Result<Value, String> {
    door.call(method, params).map_err(|e| match &e {
        CallError::Door { name, .. } if name == "data_not_ready" => texts::get("Cli_DataBusy"),
        _ => texts::format("Cli_Failed", &[&e.text()]),
    })
}

/// Open the door. With no service: say so. Never starts anything.
fn open(backend: &dyn Backend) -> Result<Box<dyn Door>, String> {
    backend.connect().map_err(|e| match e {
        ConnectError::NotRunning => texts::get("Cli_NotRunning"),
        ConnectError::Refused(why) => texts::format(
            "Cli_Failed",
            &[&format!("the program that answers on the door of Pulse is not the Pulse service of this user ({why})")],
        ),
        ConnectError::Failed(why) => texts::format("Cli_Failed", &[&why]),
    })
}

/// The range to ask for: the days as given, or today (the day of the service, so no clock is needed here).
fn days(door: &mut dyn Door, from: &Option<String>, to: &Option<String>) -> Result<(String, String), String> {
    match (from, to) {
        (Some(f), Some(t)) => Ok((f.clone(), t.clone())),
        (Some(d), None) | (None, Some(d)) => Ok((d.clone(), d.clone())),
        (None, None) => {
            let today = ask(door, "usage.today", json!({}))?;
            let day = today["day"].as_str().ok_or_else(|| texts::format("Cli_Failed", &["usage.today gave no day"]))?.to_string();
            Ok((day.clone(), day))
        }
    }
}

///: `pulse mcp` on any PC of a person sees all of that person's linked PCs. The service holds the data of every
/// linked PC (spec/linking.md section 7), so the AI reads it through this PC; the sync server never reads data for an AI. With
/// no linked PC `all` is this PC, so nothing changes for a PC that is alone.
fn all_pcs(mut params: Value) -> Value {
    params["pcs"] = json!(["all"]);
    params
}

fn range_params(from: &str, to: &str, top: Option<u32>) -> Value {
    let mut params = json!({ "from": from, "to": to });
    if let Some(top) = top {
        params["top"] = json!(top);
    }
    params
}

/// The tools as plain functions; each answers with JSON text.
pub mod tools {
    use super::*;

    pub fn today(backend: &dyn Backend) -> Result<String, String> {
        let mut door = open(backend)?;
        Ok(ask(&mut *door, "usage.today", all_pcs(json!({})))?.to_string())
    }

    pub fn week(backend: &dyn Backend, args: &WeekArgs) -> Result<String, String> {
        let mut door = open(backend)?;
        let params = args.date.as_ref().map_or_else(|| json!({}), |d| json!({ "date": d }));
        Ok(ask(&mut *door, "usage.week", all_pcs(params))?.to_string())
    }

    pub fn apps(backend: &dyn Backend, args: &RangeArgs) -> Result<String, String> {
        let mut door = open(backend)?;
        let (from, to) = days(&mut *door, &args.from, &args.to)?;
        Ok(ask(&mut *door, "usage.apps", all_pcs(range_params(&from, &to, args.top)))?.to_string())
    }

    pub fn sound(backend: &dyn Backend, args: &RangeArgs) -> Result<String, String> {
        let mut door = open(backend)?;
        let (from, to) = days(&mut *door, &args.from, &args.to)?;
        Ok(ask(&mut *door, "usage.sound", range_params(&from, &to, None))?.to_string())
    }

    /// The running focus session (null when none) and the sessions of the range.
    pub fn focus(backend: &dyn Backend, args: &RangeArgs) -> Result<String, String> {
        let mut door = open(backend)?;
        let (from, to) = days(&mut *door, &args.from, &args.to)?;
        let current = ask(&mut *door, "focus.current", json!({}))?;
        let list = ask(&mut *door, "focus.list", range_params(&from, &to, None))?;
        Ok(json!({ "current": current["session"], "from": from, "to": to, "sessions": list["sessions"] }).to_string())
    }

    /// The goal rule and how far today is.
    pub fn goal(backend: &dyn Backend) -> Result<String, String> {
        let mut door = open(backend)?;
        let rules = ask(&mut *door, "rules.get", json!({}))?;
        let today = ask(&mut *door, "usage.today", all_pcs(json!({})))?;
        Ok(json!({ "rule": rules["goal"], "day": today["day"], "screen_seconds": today["screen_seconds"], "progress": today["goal"] }).to_string())
    }

    /// A change that waits for a person. The door holds it (`needs_confirm`); the answer says what happens next. Nothing
    /// changed, and no tool of this server can answer for the person.
    fn request(backend: &dyn Backend, method: &str, params: Value) -> Result<String, String> {
        let mut door = open(backend)?;
        match door.call(method, params) {
            Err(CallError::NeedsConfirm { confirm_id, summary, expires_at, .. }) => Ok(json!({
                "status": "waiting_for_a_person",
                "changed": false,
                "confirm_id": confirm_id,
                "summary": summary,
                "expires_at": expires_at,
                "next": "Nothing has changed yet. A person must confirm this in Pulse (the tray or the main window) or by running \"pulse confirm\" in a terminal. You cannot confirm it."
            })
            .to_string()),
            Ok(v) => Ok(v.to_string()),
            Err(e) => Err(match &e {
                CallError::Door { name, .. } if name == "data_not_ready" => texts::get("Cli_DataBusy"),
                _ => texts::format("Cli_Failed", &[&e.text()]),
            }),
        }
    }

    pub fn ask_control(backend: &dyn Backend, args: &ControlArgs) -> Result<String, String> {
        let mut params = json!({ "control": args.control });
        if let Some(t) = &args.target {
            params["target"] = json!(t);
        }
        if let Some(e) = args.enabled {
            params["enabled"] = json!(e);
        }
        if let Some(n) = args.number {
            params["number"] = json!(n);
        }
        request(backend, "controls.set", params)
    }

    pub fn ask_more_time(backend: &dyn Backend, args: &TargetArgs) -> Result<String, String> {
        request(backend, "limit.more_time", json!({ "app": args.target }))
    }

    pub fn ask_drop_limit(backend: &dyn Backend, args: &TargetArgs) -> Result<String, String> {
        request(backend, "limit.delete", json!({ "app": args.target }))
    }

    /// Every app limit with its rule and the seconds used today (`used_seconds_today` comes from the service).
    pub fn limits(backend: &dyn Backend) -> Result<String, String> {
        let mut door = open(backend)?;
        let rules = ask(&mut *door, "rules.get", json!({}))?;
        Ok(json!({ "limits": rules["limits"] }).to_string())
    }
}

// ---------------- the MCP server ----------------

#[derive(Clone)]
pub struct PulseMcp {
    backend: Arc<dyn Backend + Send + Sync>,
    tool_router: ToolRouter<Self>,
}

impl PulseMcp {
    pub fn new(backend: Arc<dyn Backend + Send + Sync>) -> PulseMcp {
        PulseMcp { backend, tool_router: PulseMcp::tool_router() }
    }

    /// The door calls block, so they run on the blocking pool; the protocol keeps answering meanwhile.
    async fn run(&self, job: impl FnOnce(&dyn Backend) -> Result<String, String> + Send + 'static) -> Result<String, String> {
        let backend = self.backend.clone();
        tokio::task::spawn_blocking(move || job(&*backend))
            .await
            .map_err(|e| texts::format("Cli_Failed", &[&format!("the tool stopped: {e}")]))?
    }
}

#[tool_router]
impl PulseMcp {
    #[tool(description = "Today's screen time in seconds, progress to the daily goal, the top 5 apps and the work / entertainment / other split. Same numbers as `pulse today --json`.")]
    async fn today(&self) -> Result<String, String> {
        self.run(|b| tools::today(b)).await
    }

    #[tool(description = "One week (Monday to Sunday): screen seconds for each day, total, daily average, last week's total, the change in percent, and the focus sessions completed.")]
    async fn week(&self, Parameters(args): Parameters<WeekArgs>) -> Result<String, String> {
        self.run(move |b| tools::week(b, &args)).await
    }

    #[tool(description = "Seconds per app over a range of days (default: today), with the display name, the category and the share, the biggest first. Optional `from`, `to` (YYYY-MM-DD) and `top`.")]
    async fn apps(&self, Parameters(args): Parameters<RangeArgs>) -> Result<String, String> {
        self.run(move |b| tools::apps(b, &args)).await
    }

    #[tool(description = "Listening time and harmful listening time (above the sound line) over a range of days (default: today), the line in dB, and each listening session. Optional `from`, `to`.")]
    async fn sound(&self, Parameters(args): Parameters<RangeArgs>) -> Result<String, String> {
        self.run(move |b| tools::sound(b, &args)).await
    }

    #[tool(description = "The focus session that runs now (null when none) and the focus sessions of a range of days (default: today). Optional `from`, `to`.")]
    async fn focus(&self, Parameters(args): Parameters<RangeArgs>) -> Result<String, String> {
        self.run(move |b| tools::focus(b, &args)).await
    }

    #[tool(description = "The daily screen time goal (minutes, reminder settings) and today's progress: percent, and whether it is over.")]
    async fn goal(&self) -> Result<String, String> {
        self.run(|b| tools::goal(b)).await
    }

    #[tool(description = "Every app limit: the app, whether it is on, the daily minutes (0 means no cap), the schedule, what happens at the limit, and the seconds used today.")]
    async fn limits(&self) -> Result<String, String> {
        self.run(|b| tools::limits(b)).await
    }

    #[tool(description = "Ask for a change of one control: a time limit or a block for an app, bedtime, a focus session or break reminders. Nothing changes until the person confirms in Pulse; the answer says so. You cannot confirm it.")]
    async fn ask_control(&self, Parameters(args): Parameters<ControlArgs>) -> Result<String, String> {
        self.run(move |b| tools::ask_control(b, &args)).await
    }

    #[tool(description = "Ask for 5 more minutes on a limit that is reached (once a day for each limit). Nothing changes until the person confirms in Pulse.")]
    async fn ask_more_time(&self, Parameters(args): Parameters<TargetArgs>) -> Result<String, String> {
        self.run(move |b| tools::ask_more_time(b, &args)).await
    }

    #[tool(description = "Ask to take away the limit of an app. Nothing changes until the person confirms in Pulse.")]
    async fn ask_drop_limit(&self, Parameters(args): Parameters<TargetArgs>) -> Result<String, String> {
        self.run(move |b| tools::ask_drop_limit(b, &args)).await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for PulseMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(
            "Pulse: tools for the screen time, app, sound, focus, goal and limit data that the Pulse service \
             records on this PC. The read tools change nothing. The ask_ tools only ask for a change: nothing changes until the \
             person confirms it in Pulse, and you cannot confirm it. If a tool says Pulse is not running, tell the user to run: pulse start",
        )
    }
}

/// Serve MCP on standard input and output until the client closes it.
pub fn serve(backend: Arc<dyn Backend + Send + Sync>) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| format!("tokio runtime: {e}"))?;
    runtime.block_on(async {
        let service = PulseMcp::new(backend).serve(rmcp::transport::stdio()).await.map_err(|e| format!("mcp start: {e}"))?;
        service.waiting().await.map_err(|e| format!("mcp wait: {e}"))?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_router_offers_exactly_the_read_tools_and_the_ask_tools() {
        let router = PulseMcp::tool_router();
        let mut names: Vec<String> = router.list_all().iter().map(|t| t.name.to_string()).collect();
        names.sort();
        let mut want: Vec<String> = READ_TOOLS.iter().chain(CHANGE_TOOLS.iter()).map(|s| (*s).to_string()).collect();
        want.sort();
        assert_eq!(names, want);
    }
}
