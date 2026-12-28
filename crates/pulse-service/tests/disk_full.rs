//! Plan path h: an import that fails in the middle (the disk is full) does not start Pulse empty, and says what it did.
//! The data folder is a real small volume (a tmpfs that the test mounts with `sudo`, as the test machine's system mode tests use `sudo`)
//! that is filled up to a chosen number of free KiB. It needs `sudo -n mount` and so runs in a Linux test machine; elsewhere it fails
//! loudly rather than pass without proving anything (set `PULSE_NO_MOUNT_OK=1` to skip it on a machine with no `sudo`).
#![cfg(target_os = "linux")]

mod common;

use common::*;
use pulse_store::import::{hash_folder, ImportSource, LABEL_PULSE};
use pulse_service::clock::TestClock;
use serde_json::json;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

/// A small volume under `dir`, unmounted when it drops.
struct Volume {
    dir: PathBuf,
}

impl Volume {
    fn mount(dir: &Path, size_kib: u64) -> Option<Volume> {
        let id = |flag: &str| -> String {
            let out = Command::new("id").arg(flag).output().expect("run id");
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let opts = format!("size={size_kib}k,uid={},gid={},mode=0700", id("-u"), id("-g"));
        let ok = Command::new("sudo")
            .args(["-n", "mount", "-t", "tmpfs", "-o", &opts, "tmpfs"])
            .arg(dir)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        ok.then(|| Volume { dir: dir.to_path_buf() })
    }

    /// Write one file until the volume says it is full, then give `free_kib` back.
    fn fill_leaving(&self, free_kib: u64) {
        let path = self.dir.join("filler.bin");
        let mut f = std::fs::File::create(&path).expect("make the filler");
        let chunk = [0u8; 4096];
        let mut n = 0u64;
        loop {
            match f.write_all(&chunk) {
                Ok(()) => n += 4096,
                Err(e) => {
                    assert!(pulse_service_io_full(&e), "the filler stopped for another reason: {e}");
                    break;
                }
            }
        }
        f.set_len(n.saturating_sub(free_kib * 1024)).expect("give the free space back");
    }

    fn free_the_space(&self) {
        std::fs::remove_file(self.dir.join("filler.bin")).expect("remove the filler");
    }
}

fn pulse_service_io_full(e: &std::io::Error) -> bool {
    e.raw_os_error() == Some(28)
}

impl Drop for Volume {
    fn drop(&mut self) {
        let _ = Command::new("sudo").args(["-n", "umount"]).arg(&self.dir).status();
    }
}

fn days(rig: &Rig) -> Vec<(String, i64)> {
    let mut door = rig.sock();
    door.hello(rig.svc(), "cli");
    let r = door.call(rig.svc(), "usage.range", json!({ "from": "2026-11-29", "to": "2026-12-12" }));
    result_of(&r)["days"]
        .as_array()
        .expect("days")
        .iter()
        .map(|d| (d["day"].as_str().expect("day").to_string(), d["screen_seconds"].as_i64().expect("seconds")))
        .collect()
}

#[test]
fn a_full_disk_stops_the_first_start_with_a_reason_and_the_next_start_imports() {
    let old = test_dir("full-old");
    let facts = old2x::make_folder(&old, old2x::LAST_DAY, 14);
    let want: Vec<(String, i64)> = facts.iter().map(|d| (d.day.clone(), d.screen_seconds)).collect();
    let before = hash_folder(&old).expect("hash the old folder");
    let mut failed_at = Vec::new();
    let mut with_log = 0;
    for free_kib in [0u64, 4, 8, 12, 16, 24, 32, 48, 64, 96, 128, 192] {
        let data = test_dir(&format!("full-{free_kib}"));
        let Some(vol) = Volume::mount(&data, 512) else {
            assert!(std::env::var_os("PULSE_NO_MOUNT_OK").is_some(), "this machine does not let the test mount a small volume (sudo -n mount)");
            eprintln!("SKIPPED: no small volume can be mounted here: not proven");
            return;
        };
        vol.fill_leaving(free_kib);
        let clock = Arc::new(TestClock::new(M0, T0_UTC));
        let mut cfg = config(&data, &clock);
        cfg.fixed_key = None; // the real key files are made, as in the evidence
        cfg.import_sources = vec![ImportSource { label: LABEL_PULSE, dir: old.clone() }];
        match pulse_service::start(cfg) {
            Ok(svc) => {
                svc.stop();
                continue; // enough space: not a failure at this size
            }
            Err(e) => {
                assert!(e.is_disk_full(&data), "free {free_kib} KiB: the start failed for a reason that is not the full disk: {e}");
                failed_at.push((free_kib, e.to_string()));
                // The reason is in the log when the log itself could be written (free_kib 0 leaves no room even for the line).
                let log: String = std::fs::read_dir(data.join("logs"))
                    .map(|rd| rd.flatten().map(|f| std::fs::read_to_string(f.path()).unwrap_or_default()).collect())
                    .unwrap_or_default();
                if log.contains("the service could not start, the disk is full") {
                    assert!(log.contains("bytes free"), "the free space is in the line: {log}");
                    with_log += 1;
                } else {
                    assert_eq!(free_kib, 0, "free {free_kib} KiB: no reason in the log: {log}");
                }
            }
        }
        // Space comes back: the next start must import the old data, not start empty.
        vol.free_the_space();
        let rig = Rig::start_in(&data, T0_UTC, |c| {
            c.fixed_key = None;
            c.import_sources = vec![ImportSource { label: LABEL_PULSE, dir: old.clone() }];
        });
        assert_eq!(days(&rig), want, "free {free_kib} KiB: the old data is imported at the next start");
        rig.stop();
        assert_eq!(hash_folder(&old).expect("hash the old folder"), before, "the old folder is the same");
    }
    eprintln!("failed starts (free KiB, error): {failed_at:#?}");
    assert!(failed_at.len() >= 3 && with_log >= 1, "the sizes did not cover enough failures: {failed_at:?}, with a log line: {with_log}");
}
