//! A stub of the updater, with a state that a test sets, as `StubImporter` is for the import.

use pulse_service::errors::DoorError;
use pulse_service::updater::{UpdateView, Updater, Waker};
use pulse_types::update::UpdateState;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct Stub {
    pub view: Option<UpdateView>,
    /// The `download` flag of each check that was started.
    pub checks: Vec<bool>,
    pub handovers: Vec<Vec<String>>,
    pub install_ready: bool,
    pub pending: Option<String>,
    pub wake: Option<Waker>,
}

#[derive(Clone)]
pub struct StubUpdater(pub Arc<Mutex<Stub>>);

pub fn view(state: UpdateState, available: Option<&str>) -> UpdateView {
    UpdateView {
        state,
        current_version: "3.0.0".to_string(),
        available_version: available.map(str::to_string),
        last_checked_ms: None,
        reason: None,
        message: None,
    }
}

impl StubUpdater {
    pub fn new(state: UpdateState, available: Option<&str>) -> StubUpdater {
        StubUpdater(Arc::new(Mutex::new(Stub { view: Some(view(state, available)), ..Stub::default() })))
    }
    pub fn st(&self) -> std::sync::MutexGuard<'_, Stub> {
        self.0.lock().expect("lock")
    }
    /// The thread of the updater sets a whole view and wakes the brain.
    pub fn set_view(&self, v: UpdateView) {
        let wake = {
            let mut s = self.st();
            s.view = Some(v);
            s.wake.clone()
        };
        (wake.expect("the brain gave a waker"))();
    }

    /// The thread of the updater changes the state and wakes the brain.
    pub fn change(&self, state: UpdateState, available: Option<&str>) {
        let wake = {
            let mut s = self.st();
            s.view = Some(view(state, available));
            s.wake.clone()
        };
        (wake.expect("the brain gave a waker"))();
    }
}

impl Updater for StubUpdater {
    fn view(&self) -> UpdateView {
        self.st().view.clone().expect("a view")
    }
    fn set_runtime(&mut self, _log: Arc<pulse_service::log::Logger>, wake: Waker) {
        self.st().wake = Some(wake);
    }
    fn start_check(&mut self, download: bool) -> Result<(), DoorError> {
        let mut s = self.st();
        s.checks.push(download);
        s.view = Some(view(UpdateState::Checking, None));
        Ok(())
    }
    fn request_install(&mut self) -> Result<(), DoorError> {
        let mut s = self.st();
        match s.view.as_ref().map(|v| v.state) {
            Some(UpdateState::Ready) => {
                s.install_ready = true;
                Ok(())
            }
            _ => Err(DoorError::bad_params("no_update")),
        }
    }
    fn install_ready(&mut self) -> bool {
        std::mem::take(&mut self.st().install_ready)
    }
    fn hand_over(&mut self, _wait_pid: u32, restart_args: &[&str]) -> Result<(), String> {
        let mut s = self.st();
        s.handovers.push(restart_args.iter().map(|a| a.to_string()).collect());
        let mut v = s.view.clone().expect("a view");
        v.state = UpdateState::Installing;
        s.view = Some(v);
        Ok(())
    }
    fn pending_version(&self) -> Option<String> {
        self.st().pending.clone()
    }
}

