//! The named pipe, `\\.\pipe\pulse3-user-<SID>` (door A, user mode). The pipe has the "first instance" flag, so no
//! other program can take the name. Its access list names only this user and SYSTEM, and remote clients are refused.

use super::{Accepted, BindError, Closer, Door, Listener};
use crate::os::{Identity, Pipe, PipeServer};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

struct PipeEnd(Arc<Pipe>);

impl Read for PipeEnd {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read_some(buf)
    }
}

impl Write for PipeEnd {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write_some(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct PipeCloser(Arc<Pipe>);

impl Closer for PipeCloser {
    fn close(&self) {
        self.0.close();
    }
}

struct PipeDoor {
    server: Arc<PipeServer>,
    /// Instances that exist and wait for a client. There are two as soon as the door opens, and two again before each wait,
    /// so a client that comes right after another finds a pipe that waits, not "file not found" or "all pipe instances are busy".
    ready: Vec<Pipe>,
    stop: Arc<AtomicBool>,
}

impl Listener for PipeDoor {
    fn accept(&mut self) -> io::Result<Option<Accepted>> {
        if self.stop.load(Ordering::SeqCst) {
            return Ok(None);
        }
        while self.ready.len() < 2 {
            self.ready.push(self.server.instance(false)?);
        }
        let pipe = self.ready.remove(0);
        if !self.server.connect(&pipe)? || self.stop.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let pipe = Arc::new(pipe);
        let for_identity = pipe.clone();
        Ok(Some(Accepted {
            reader: Box::new(PipeEnd(pipe.clone())),
            writer: Box::new(PipeEnd(pipe.clone())),
            closer: Arc::new(PipeCloser(pipe)),
            resolve: Box::new(move || for_identity.client_identity()),
        }))
    }
}

/// The access list of the door. User mode: only this user and SYSTEM (door A): generic all for each, nothing for anyone else.
/// System mode: every signed-in user may open the door: SYSTEM and the administrators get generic all, the authenticated users
/// get read and write, but NOT the right to make a new instance of the pipe (`FILE_CREATE_PIPE_INSTANCE`, 0x4, which is the same
/// bit as `FILE_APPEND_DATA`, so `GRGW` carries it). With that right a user could make a second instance of the name and serve
/// clients with it. The mask is `FILE_GENERIC_READ | FILE_GENERIC_WRITE` (0x0012019F) without 0x4. (SYSTEM is also an
/// authenticated user, so a deny entry for them would stop the service: only the allow entries are used.)
pub fn door_sddl(system: bool, own_sid: &str) -> String {
    if system { "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x0012019B;;;AU)".to_string() } else { format!("D:(A;;GA;;;SY)(A;;GA;;;{own_sid})") }
}

/// How many times `bind` ends a foreign holder of the system pipe and tries again (about 30 s).
const HOLDER_TRIES: u32 = 120;

pub fn bind(address: &str, own: &Identity, system: bool) -> Result<Door, BindError> {
    // The service reads who calls from the pipe (door C). Remote clients are refused by the pipe flag.
    let sddl = door_sddl(system, &own.sys_id);
    let mut tries = 0u32;
    let (server, first) = loop {
        let e = match PipeServer::create(address, &sddl) {
            Ok(v) => break v,
            Err(e) => e,
        };
        // ERROR_ACCESS_DENIED (5) and ERROR_PIPE_BUSY (231): the name exists and its first instance is taken. By whom?
        if !matches!(e.raw_os_error(), Some(5) | Some(231)) {
            return Err(BindError::Failed(format!("cannot open the door: {e}")));
        }
        // System mode: a program of a user may have made the name while the service was down (an update, a restart). The pipe of the
        // service is SYSTEM's, so a holder of another account is ended and the name is made again, not given up: the service would
        // fail to start for everyone (door item 5).
        if system && tries < HOLDER_TRIES {
            if let Some((pid, owner)) = crate::os::pipe_server_process(address) {
                if crate::os::holder_is_to_end(&owner) {
                    tries += 1;
                    let _ = crate::os::end_process(pid, true);
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }
            }
        }
        // Open it as a client and check the user of the server: a service of this user, or a program of
        // another account that made the name first.
        let checked = pulse_door_client::connect(address, if system { pulse_door_client::ServerMustBe::SystemService } else { pulse_door_client::ServerMustBe::SameUser }, Duration::from_secs(2)).map(drop);
        return Err(super::classify_holder(checked));
    };
    let spare = match server.instance(false) {
        Ok(p) => p,
        Err(e) => return Err(BindError::Failed(format!("cannot open the door: {e}"))),
    };
    let server = Arc::new(server);
    let stop = Arc::new(AtomicBool::new(false));
    let waker: Arc<dyn Fn() + Send + Sync> = {
        let (server, stop) = (server.clone(), stop.clone());
        Arc::new(move || {
            stop.store(true, Ordering::SeqCst);
            server.wake();
        })
    };
    Ok(Door { listener: Box::new(PipeDoor { server, ready: vec![first, spare], stop }), waker, address: address.to_string() })
}

#[cfg(test)]
mod tests {
    use super::door_sddl;

    /// Review 2026-12-20, door item 5: a program of a user that holds the name of the system door is ended; SYSTEM (a service that
    /// already runs) and a holder whose owner cannot be read are not.
    #[test]
    fn only_a_holder_of_another_account_is_ended() {
        assert!(crate::os::holder_is_to_end("S-1-5-21-1-2-3-1001"));
        assert!(!crate::os::holder_is_to_end("S-1-5-18"));
        assert!(!crate::os::holder_is_to_end(""));
    }

    /// The system door gives the users read and write without the right to make a pipe instance (bit 0x4, `FILE_CREATE_PIPE_INSTANCE`).
    #[test]
    fn system_door_gives_users_no_pipe_instance_right() {
        let sddl = door_sddl(true, "S-1-5-21-1-2-3-1001");
        let au = sddl.split('(').find(|a| a.ends_with(";AU)")).expect("an entry for the authenticated users");
        let mask = au.split(';').nth(2).unwrap();
        let bits = u32::from_str_radix(mask.trim_start_matches("0x"), 16).expect("an explicit hex mask");
        assert_eq!(bits & 0x4, 0, "no FILE_CREATE_PIPE_INSTANCE for users: {sddl}");
        assert_eq!(bits & 0x3, 0x3, "read and write data stay");
        assert!(!sddl.contains("GRGW") && !sddl.contains("GW"), "no generic write (it carries the instance right): {sddl}");
    }
}
