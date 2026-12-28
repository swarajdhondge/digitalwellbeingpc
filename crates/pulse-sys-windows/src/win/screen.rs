//! Screen actions (spec 2.12): lock the screen, grey the screen.
//!
//! Lock: `LockWorkStation`. Grey: the Magnification API, a full screen colour matrix that turns every colour to
//! grey. The API wants every call on the thread that called `MagInitialize`, so one thread ("pulse-screen") owns it.
//!
//! A grey screen must never outlive Pulse. Four ends, each one resets the matrix to the identity and calls
//! `MagUninitialize`:
//! 1. `grey_off`;
//! 2. the sign-out messages (`release_for_sign_out`, called from the UI thread);
//! 3. the end of the helper in order (the thread stops when the `Screen` is dropped);
//! 4. a crash or a kill: Windows drops the colour effect of a process when the process ends. The system test
//!    (the test script) kills the helper and reads the state back; and the thread resets the
//!    matrix at its start, so a leftover effect would not stay past the next start.

use super::ui::Shared;
use pulse_sys::SysEventKind;
use pulse_types::helper::{CommandOutcome, ScreenAction};
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use std::time::Duration;
use windows_sys::Win32::System::Shutdown::LockWorkStation;
use windows_sys::Win32::UI::Magnification::{
    MAGCOLOREFFECT, MagGetFullscreenColorEffect, MagInitialize, MagSetFullscreenColorEffect, MagUninitialize,
};

/// The grey matrix of the Microsoft documentation (luminance weights). Row by row, 5 x 5.
const GREY: [f32; 25] = [
    0.3, 0.3, 0.3, 0.0, 0.0, //
    0.6, 0.6, 0.6, 0.0, 0.0, //
    0.1, 0.1, 0.1, 0.0, 0.0, //
    0.0, 0.0, 0.0, 1.0, 0.0, //
    0.0, 0.0, 0.0, 0.0, 1.0,
];
const IDENTITY: [f32; 25] = [
    1.0, 0.0, 0.0, 0.0, 0.0, //
    0.0, 1.0, 0.0, 0.0, 0.0, //
    0.0, 0.0, 1.0, 0.0, 0.0, //
    0.0, 0.0, 0.0, 1.0, 0.0, //
    0.0, 0.0, 0.0, 0.0, 1.0,
];

enum Msg {
    Do { command_id: u64, action: ScreenAction },
    /// Reset the screen and answer on the channel.
    Release(Sender<()>),
    Stop,
}

pub(crate) struct Screen {
    tx: Sender<Msg>,
    join: Option<JoinHandle<()>>,
}

fn set_matrix(m: &[f32; 25]) -> bool {
    let effect = MAGCOLOREFFECT { transform: *m };
    // SAFETY: `effect` is a valid MAGCOLOREFFECT for the call; the thread has called MagInitialize.
    unsafe { MagSetFullscreenColorEffect(&effect) != 0 }
}

fn read_matrix() -> Option<[f32; 25]> {
    let mut effect = MAGCOLOREFFECT { transform: [0.0; 25] };
    // SAFETY: `effect` is a valid out value; the thread has called MagInitialize.
    if unsafe { MagGetFullscreenColorEffect(&mut effect) } != 0 { Some(effect.transform) } else { None }
}

fn same(a: &[f32; 25], b: &[f32; 25]) -> bool {
    a.iter().zip(b.iter()).all(|(x, y)| (x - y).abs() < 0.001)
}

impl Screen {
    /// Start the thread. `Err` when the Magnification API does not start (grey is then `no`; lock still works).
    pub fn start(shared: Arc<Shared>) -> Result<Screen, String> {
        let (tx, rx) = mpsc::channel::<Msg>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let join = std::thread::Builder::new()
            .name("pulse-screen".into())
            .spawn(move || {
                // SAFETY: plain call; this thread uses the API until it ends and then calls MagUninitialize.
                if unsafe { MagInitialize() } == 0 {
                    let _ = ready_tx.send(Err("MagInitialize failed".to_string()));
                    return;
                }
                // A leftover effect (a helper that was killed before this one) does not stay.
                let _ = set_matrix(&IDENTITY);
                let _ = ready_tx.send(Ok(()));
                let mut grey = false;
                while let Ok(msg) = rx.recv() {
                    match msg {
                        Msg::Do { command_id, action } => {
                            let (outcome, detail) = match action {
                                ScreenAction::Lock => {
                                    // SAFETY: plain call, no arguments.
                                    if unsafe { LockWorkStation() } != 0 {
                                        (CommandOutcome::Done, String::new())
                                    } else {
                                        (CommandOutcome::Failed, "Windows would not lock the screen".to_string())
                                    }
                                }
                                ScreenAction::GreyOn => {
                                    if set_matrix(&GREY) && read_matrix().is_some_and(|m| same(&m, &GREY)) {
                                        grey = true;
                                        (CommandOutcome::Done, String::new())
                                    } else {
                                        let _ = set_matrix(&IDENTITY);
                                        (CommandOutcome::Failed, "Windows would not grey the screen".to_string())
                                    }
                                }
                                ScreenAction::GreyOff => {
                                    if set_matrix(&IDENTITY) {
                                        grey = false;
                                        (CommandOutcome::Done, String::new())
                                    } else {
                                        (CommandOutcome::Failed, "Windows would not restore the colours".to_string())
                                    }
                                }
                                ScreenAction::Unknown => (CommandOutcome::Failed, "the screen action is not known".to_string()),
                            };
                            shared.push_now(SysEventKind::CommandResult { command_id, outcome, detail });
                        }
                        Msg::Release(ack) => {
                            if grey {
                                let _ = set_matrix(&IDENTITY);
                                grey = false;
                            }
                            let _ = ack.send(());
                        }
                        Msg::Stop => break,
                    }
                }
                let _ = set_matrix(&IDENTITY);
                // SAFETY: pairs the MagInitialize of this thread.
                unsafe { MagUninitialize() };
            })
            .map_err(|e| format!("the screen thread did not start: {e}"))?;
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Screen { tx, join: Some(join) }),
            Ok(Err(text)) => {
                let _ = join.join();
                Err(text)
            }
            Err(_) => Err("the screen thread did not answer".to_string()),
        }
    }

    /// Run an action. The result comes later as a `CommandResult`. `false` when the thread is gone.
    pub fn run(&self, command_id: u64, action: ScreenAction) -> bool {
        self.tx.send(Msg::Do { command_id, action }).is_ok()
    }

    /// A handle for the UI thread, to end the grey screen at sign-out. It does not keep the thread alive.
    pub fn release_handle(&self) -> ReleaseHandle {
        ReleaseHandle(self.tx.clone())
    }
}

/// Ends the grey screen from another thread.
#[derive(Clone)]
pub(crate) struct ReleaseHandle(Sender<Msg>);

impl ReleaseHandle {
    /// End the grey screen and wait (at most 1 s) until it is done.
    pub fn release(&self) {
        let (ack_tx, ack_rx) = mpsc::channel();
        if self.0.send(Msg::Release(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(Duration::from_secs(1));
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Stop);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}
