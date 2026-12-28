//! Clients of the door in the tests: the real Unix socket, and a connection with no socket.

use pulse_service::{LocalConn, Running};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

/// The client end of the door: a Unix socket, or a named pipe opened as a file (Windows). On Windows the client reads and
/// writes one after the other, never at the same time: a read that waits on a pipe handle blocks a write on it.
#[cfg(unix)]
type Stream = std::os::unix::net::UnixStream;
#[cfg(windows)]
type Stream = std::fs::File;

fn open_stream(address: &str) -> Stream {
    #[cfg(unix)]
    {
        Stream::connect(address).unwrap_or_else(|e| panic!("cannot connect to the door {address}: {e}"))
    }
    #[cfg(windows)]
    {
        // ERROR_PIPE_BUSY (231): many clients come at once and no pipe instance waits at this moment. A client of a pipe
        // waits and tries again.
        let end = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            match std::fs::OpenOptions::new().read(true).write(true).open(address) {
                Ok(f) => break f,
                Err(e) if e.raw_os_error() == Some(231) && std::time::Instant::now() < end => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => panic!("cannot connect to the door {address}: {e}"),
            }
        }
    }
}

fn clone_stream(s: &Stream) -> Stream {
    s.try_clone().expect("clone the connection")
}

/// A read time limit. Unix: the socket option. Windows: a pipe read has no time limit, so wait with `PeekNamedPipe` until a byte
/// is there (true), the pipe is broken (true: the read then ends the stream) or the time has passed (false).
fn set_timeout(s: &Stream, wait: Duration) -> bool {
    #[cfg(unix)]
    {
        // A socket that the service has closed refuses the setting: the stream has ended.
        s.set_read_timeout(Some(wait)).is_ok()
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        let end = std::time::Instant::now() + wait;
        // Spin for the first 50 ms: `sleep(5 ms)` on Windows wakes at the next tick of the system timer (15.6 ms) or later, and on
        // a busy PC 50 to 100 ms later. The service had written its answer 1.5 to 3 ms after the call (measured on a test machine), so the
        // latency of the tests was that of this wait, not of the service.
        let spin_until = std::time::Instant::now() + Duration::from_millis(50);
        loop {
            let mut avail: u32 = 0;
            // SAFETY: the handle is a pipe handle that `s` owns; the out pointer is a local that lives through the call.
            let ok = unsafe {
                windows_sys::Win32::System::Pipes::PeekNamedPipe(s.as_raw_handle() as _, std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut avail, std::ptr::null_mut())
            };
            if ok == 0 || avail > 0 {
                return true;
            }
            if std::time::Instant::now() >= end {
                return false;
            }
            if std::time::Instant::now() < spin_until {
                std::thread::yield_now();
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

pub trait Wire {
    /// Send a call and return the whole response object. Lines that come in between (events, commands) are kept.
    fn call(&mut self, svc: &Running, method: &str, params: Value) -> Value;
    /// The events and commands that came, oldest first.
    fn notes(&mut self) -> Vec<Value>;
    /// Send a line as it is and return the next response (for a request that the helper types cannot make).
    fn raw(&mut self, svc: &Running, line: &str) -> Value;
    fn hello(&mut self, svc: &Running, kind: &str) -> Value {
        self.call(svc, "hello", json!({ "door_version": 1, "client": kind, "client_version": "3.0.0" }))
    }
}

pub struct Sock {
    reader: BufReader<Stream>,
    writer: Stream,
    next: i64,
    kept: Vec<Value>,
}

impl Sock {
    /// A call with no service object (the program of the service runs in another process).
    pub fn req(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        let line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
        self.write_line(&line);
        let v = self.read_response();
        assert_eq!(v["id"], json!(id), "the answer is for another call: {v}");
        v
    }

    /// A call whose answer may take up to `secs` seconds (a long import step). None when no answer came in that time.
    pub fn req_within(&mut self, method: &str, params: Value, secs: u64) -> Option<Value> {
        let id = self.next;
        self.next += 1;
        let line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
        self.write_line(&line);
        let end = std::time::Instant::now() + Duration::from_secs(secs);
        while std::time::Instant::now() < end {
            if let Some(v) = self.read_line(Duration::from_secs(1)) {
                if v.get("id").is_some() {
                    return Some(v);
                }
                self.kept.push(v);
            }
        }
        None
    }

    pub fn connect(address: &str) -> Sock {
        let s = open_stream(address);
        #[cfg(unix)]
        let _ = set_timeout(&s, Duration::from_secs(10));
        Sock { reader: BufReader::new(clone_stream(&s)), writer: s, next: 1, kept: Vec::new() }
    }

    /// Write a line; false when the service closed the connection before the end of the line.
    pub fn try_write_line(&mut self, line: &str) -> bool {
        self.writer.write_all(line.as_bytes()).and_then(|()| self.writer.write_all(b"\n")).is_ok()
    }

    pub fn write_line(&mut self, line: &str) {
        self.writer.write_all(line.as_bytes()).expect("write to the door");
        self.writer.write_all(b"\n").expect("write to the door");
    }

    /// The next line, or None at the end of the stream or after the time.
    pub fn read_line(&mut self, wait: Duration) -> Option<Value> {
        // Bytes that the buffer already holds need no wait (a Windows pipe cannot tell: the peek sees only the pipe).
        if !(cfg!(windows) && !self.reader.buffer().is_empty()) && !set_timeout(self.reader.get_ref(), wait) {
            return None;
        }
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) => None,
            Ok(_) => Some(serde_json::from_str(line.trim_end()).unwrap_or_else(|e| panic!("the door sent no JSON ({e}): {line}"))),
            Err(_) => None,
        }
    }

    fn read_response(&mut self) -> Value {
        loop {
            let v = self.read_line(Duration::from_secs(10)).expect("an answer from the door");
            if v.get("id").is_some() {
                return v;
            }
            self.kept.push(v);
        }
    }

    /// Read until the connection ends. Returns every line.
    pub fn read_to_end(&mut self) -> Vec<Value> {
        let mut out = Vec::new();
        while let Some(v) = self.read_line(Duration::from_secs(5)) {
            out.push(v);
        }
        out
    }
}

impl Wire for Sock {
    fn call(&mut self, _svc: &Running, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        let line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
        self.write_line(&line);
        let v = self.read_response();
        assert_eq!(v["id"], json!(id), "the answer is for another call: {v}");
        v
    }
    fn notes(&mut self) -> Vec<Value> {
        let mut out = std::mem::take(&mut self.kept);
        while let Some(v) = self.read_line(Duration::from_millis(50)) {
            out.push(v);
        }
        out
    }
    fn raw(&mut self, _svc: &Running, line: &str) -> Value {
        self.write_line(line);
        self.read_response()
    }
}

pub struct Loc {
    conn: LocalConn,
    next: i64,
    kept: Vec<Value>,
}

impl Loc {
    pub fn new(conn: LocalConn) -> Loc {
        Loc { conn, next: 1, kept: Vec::new() }
    }

    fn take_response(&mut self, svc: &Running) -> Value {
        // A call that ends on a job of its own (an export, a backup) is answered when the job ends: a thread, or in system mode a child
        // process, so the answer may come a moment after the first sync. Wait for it, at most 30 s.
        let start = std::time::Instant::now();
        loop {
            svc.sync();
            let mut found = None;
            for v in self.conn.drain() {
                if found.is_none() && v.get("id").is_some() {
                    found = Some(v);
                } else {
                    self.kept.push(v);
                }
            }
            match found {
                Some(v) => return v,
                None if start.elapsed() < std::time::Duration::from_secs(30) => std::thread::sleep(std::time::Duration::from_millis(15)),
                None => panic!("an answer from the brain"),
            }
        }
    }

    /// End the connection (the other side closes it).
    pub fn close(&self) {
        self.conn.close();
    }

    /// Send a notification (no id).
    pub fn notify(&mut self, svc: &Running, method: &str, params: Value) {
        self.conn.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string());
        svc.sync();
    }
}

impl Wire for Loc {
    fn call(&mut self, svc: &Running, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.conn.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string());
        let v = self.take_response(svc);
        assert_eq!(v["id"], json!(id), "the answer is for another call: {v}");
        v
    }
    fn notes(&mut self) -> Vec<Value> {
        let mut out = std::mem::take(&mut self.kept);
        out.extend(self.conn.drain());
        out
    }
    fn raw(&mut self, svc: &Running, line: &str) -> Value {
        self.conn.send(line);
        self.take_response(svc)
    }
}
