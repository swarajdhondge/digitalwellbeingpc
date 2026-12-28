//! The named pipe to the service (Windows). The client end lives in `pulse-door-client`, which the `pulse` command and
//! the tests use too; this module re-exports it and plugs the writer into the helper loop.

pub use pulse_door_client::*;

impl crate::run::Link for PipeWriter {
    fn send(&mut self, line: &str) -> std::io::Result<()> {
        // The inherent method of the writer, not this one.
        PipeWriter::send(self, line)
    }
}
