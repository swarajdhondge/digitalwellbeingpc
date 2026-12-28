//! Website time as in 2.x: the call `sys.site` of the Windows helper, and the glue between the counting
//! core and the site core (`pulse_core::websites`). Windows only, opt-in (the setting `track.websites`, off by default), no
//! extension: the helper reads the address bar of the front browser every 7 s and says only the host name.
//!
//! After every step of the counting core the site core gets the front app and the "session is live" state
//! (`Core::site_context`). So a site counts only while its browser is in front, and the sites of a browser never add up to more
//! than its app time. As in 2.x there is no idle check.

use super::*;
use crate::errors::{CallResult, DoorError};
use pulse_core::websites::host::is_host_name;
use pulse_core::websites::{WebInput, WebOutput};
use pulse_types::helper::{DoSiteWatch, SysSiteParams};

impl Brain {
    /// `sys.site`: the helper says which site is in the front tab of a browser (or none). Only the helper of the active
    /// session counts, and only while the setting is on.
    pub(crate) fn call_sys_site(&mut self, conn: ConnId, p: SysSiteParams) -> CallResult {
        if !self.is_active(conn) {
            return Ok(serde_json::json!({}));
        }
        let browser = pulse_types::model::AppKey::new(&p.browser).map_err(|_| DoorError::bad_field("bad_value", "browser"))?;
        if let Some(h) = &p.host {
            if !is_host_name(h) {
                return Err(DoorError::bad_field("bad_value", "host"));
            }
        }
        // The host is lower case (a host name has no case; 2.x lowers it too).
        let host = p.host.map(|h| h.to_ascii_lowercase());
        let m = Moment { mono_ms: p.mono_ms, utc_ms: p.at.utc_ms, offset_min: self.zone.offset_min(p.at.utc_ms) };
        let out = self.user.web.step(WebInput::Report { at: m, browser, host });
        self.apply_web_out(out, m);
        Ok(serde_json::json!({}))
    }

    /// `do.site_watch`: the helper reads the address bar only while the setting is on and the session is live (2.x stops the
    /// reader on lock, logoff, disconnect and sleep, and starts it again at the return only if the setting is on). Sent when
    /// the helper is ready, when the setting changes, after a restore and when the session state changes. Linux and macOS
    /// helpers answer `done` and do nothing (the item `websites` is `limited` there).
    pub(crate) fn sync_website_watch(&mut self, _m: Moment) {
        let Some(session) = self.active_session.clone() else { return };
        let on = self.user.web.enabled() && !matches!(self.user.session_state, SessionState::Locked | SessionState::Asleep);
        self.send_command(&session, "do.site_watch", true, None, None, |n| Self::command_params(DoSiteWatch { command_id: n, on }));
    }

    /// Give the site core what the counting core says about the front app. Runs after every step of the counting core.
    pub(crate) fn feed_web_context(&mut self, m: Moment) {
        let Some(ctx) = self.user.core.site_context() else { return };
        let out = self.user.web.step(WebInput::Context(ctx));
        self.apply_web_out(out, m);
    }

    /// The counting core stopped: the site core closes its row.
    pub(crate) fn stop_web(&mut self, m: Moment) {
        let out = self.user.web.step(WebInput::Stop(m));
        self.apply_web_out(out, m);
        self.user.wake_web = None;
    }

    /// A person's delete removed the open site row: open a new one from now.
    pub(crate) fn forget_today_web(&mut self, m: Moment) {
        let out = self.user.web.step(WebInput::ForgetToday(m));
        self.apply_web_out(out, m);
    }

    /// The setting `track.websites` is on or off (at the start of the counting, after a change, after a restore).
    pub(crate) fn set_web_enabled(&mut self, on: bool, m: Moment) {
        if self.user.web.enabled() == on {
            return;
        }
        let out = self.user.web.step(WebInput::SetEnabled { at: m, on });
        self.apply_web_out(out, m);
        self.sync_website_watch(m);
    }

    /// Read the setting and give it to the site core.
    pub(crate) fn sync_web_enabled(&mut self, m: Moment) {
        match super::rulesdb::load_settings(&self.store, self.user.store_id, &*self.zone) {
            Ok(s) => self.set_web_enabled(s.website_tracking, m),
            Err(e) => self.log.error("could not read the setting for website tracking", Some(&e)),
        }
    }

    pub(crate) fn run_web_wake(&mut self) {
        self.user.wake_web = None;
        let m = self.now();
        let out = self.user.web.step(WebInput::Wake(m));
        self.apply_web_out(out, m);
    }

    /// Write what the site core said and keep its wake.
    fn apply_web_out(&mut self, out: WebOutput, m: Moment) {
        match self.user.persist.apply_web(&mut self.store, self.user.store_id, &out.calls) {
            Ok(0) => {}
            Ok(n) => self.log.warning(&format!("{n} website calls named a row that was never saved")),
            Err(e) => self.log.error("could not write the rows of the site core", Some(&e)),
        }
        self.user.wake_web = out.next_wake_mono_ms;
        if !out.calls.is_empty() {
            self.maybe_usage_changed(m, false);
        }
    }
}
