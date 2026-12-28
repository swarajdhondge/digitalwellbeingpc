//! The queue between the threads that wait for the system and the helper loop (`poll_event` never blocks).

use pulse_sys::{SysEvent, SysEventKind};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Called from any thread when an event is waiting, so the helper loop sleeps until then.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

pub struct Shared {
    events: Mutex<VecDeque<SysEvent>>,
    waker: Option<Waker>,
    pub stop: AtomicBool,
}

impl Shared {
    pub fn new(waker: Option<Waker>) -> Arc<Self> {
        Arc::new(Shared { events: Mutex::new(VecDeque::new()), waker, stop: AtomicBool::new(false) })
    }

    pub fn push(&self, event: SysEvent) {
        self.events.lock().unwrap_or_else(|e| e.into_inner()).push_back(event);
        if let Some(w) = &self.waker {
            w();
        }
    }

    /// An event for something that just happened: both clocks are read now.
    pub fn push_now(&self, kind: SysEventKind) {
        self.push(SysEvent { at: super::clock::times_now(), kind });
    }

    pub fn pop(&self) -> Option<SysEvent> {
        self.events.lock().unwrap_or_else(|e| e.into_inner()).pop_front()
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}
