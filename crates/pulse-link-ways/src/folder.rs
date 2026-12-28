//! The folder way (spec/linking.md 13.2). It writes and reads only locked files, in one folder that the person
//! picked and keeps in step with their own tool. It runs as the person: in system mode the helper owns it and the
//! service never opens the path (13.2, "Who touches the folder").

use crate::{MAX_BLOB, MAX_ENVELOPE, MeetId, MemberId, Received, Rng, Way, WayError, WayName, envelope_to, hex, random_hex};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const ROOT: &str = "pulse-link-v1";
/// A meeting file older than this is not offered (spec 4.3).
const MEET_MAX_AGE: Duration = Duration::from_secs(10 * 60);
/// A file that cannot be opened is moved aside after this many tries, and deleted after 7 days (13.2).
const MAX_TRIES: u32 = 3;
const ASIDE_KEEP: Duration = Duration::from_secs(7 * 24 * 3600);

pub struct FolderWay {
    base: PathBuf,
    members: Vec<MemberId>,
    rng: Rng,
    tries: HashMap<String, u32>,
    opened: HashSet<String>,
    offer_written: HashSet<String>,
    own_files: HashSet<PathBuf>,
}

impl FolderWay {
    /// `folder` is the folder the person picked; `members` are the members of this PC that use this way.
    pub fn new(folder: &Path, members: Vec<MemberId>, rng: Rng) -> Result<FolderWay, WayError> {
        let base = folder.join(ROOT);
        fs::create_dir_all(base.join("meet"))?;
        fs::create_dir_all(base.join("to"))?;
        for m in &members {
            fs::create_dir_all(base.join("to").join(hex(m)))?;
        }
        Ok(FolderWay { base, members, rng, tries: HashMap::new(), opened: HashSet::new(), offer_written: HashSet::new(), own_files: HashSet::new() })
    }

    /// The person removed a member: its folder goes (13.2).
    pub fn remove_member_folder(&mut self, m: &MemberId) -> Result<(), WayError> {
        self.members.retain(|x| x != m);
        let d = self.base.join("to").join(hex(m));
        if d.exists() {
            fs::remove_dir_all(d)?;
        }
        Ok(())
    }

    /// A file is written once: to `<name>.tmp`, flushed, then renamed (13.2).
    fn write_once(&self, dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, WayError> {
        fs::create_dir_all(dir)?;
        let tmp = dir.join(format!("{name}.tmp"));
        {
            use std::io::Write;
            let mut f = fs::File::create(&tmp)?;
            f.write_all(bytes)?;
            f.sync_all()?;
        }
        let fin = dir.join(name);
        fs::rename(&tmp, &fin)?;
        Ok(fin)
    }

    fn purge_aside(&self, dir: &Path) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "bad") && age(&p).is_some_and(|a| a > ASIDE_KEEP) {
                if let Err(err) = fs::remove_file(&p) {
                    eprintln!("pulse-link-ways: cannot delete the old file {}: {err}", p.display());
                }
            }
        }
    }
}

fn age(p: &Path) -> Option<Duration> {
    let m = fs::metadata(p).ok()?.modified().ok()?;
    SystemTime::now().duration_since(m).ok()
}

impl Way for FolderWay {
    fn name(&self) -> WayName {
        WayName::Folder
    }
    fn live(&self) -> bool {
        false
    }

    fn send(&mut self, to: MemberId, env: &[u8]) -> Result<(), WayError> {
        if env.len() > MAX_ENVELOPE {
            return Err(WayError::TooBig);
        }
        if envelope_to(env) != Some(to) {
            return Err(WayError::NotAnEnvelope);
        }
        let name = format!("{}.plk", random_hex(self.rng, 8));
        self.write_once(&self.base.join("to").join(hex(&to)), &name, env)?;
        Ok(())
    }

    fn take(&mut self) -> Result<Vec<Received>, WayError> {
        let mut out = Vec::new();
        for m in self.members.clone() {
            let dir = self.base.join("to").join(hex(&m));
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            self.purge_aside(&dir);
            let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "plk")).collect();
            files.sort();
            for p in files {
                let bytes = match fs::read(&p) {
                    Ok(b) => b,
                    Err(e) => {
                        eprintln!("pulse-link-ways: cannot read {}: {e}", p.display());
                        continue;
                    }
                };
                if envelope_to(&bytes) != Some(m) {
                    let r = Received { to: m, env: Vec::new(), token: p.to_string_lossy().into_owned() };
                    self.failed(&r)?;
                    continue;
                }
                out.push(Received { to: m, env: bytes, token: p.to_string_lossy().into_owned() });
            }
        }
        Ok(out)
    }

    fn done(&mut self, r: &Received) -> Result<(), WayError> {
        self.tries.remove(&r.token);
        match fs::remove_file(&r.token) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    fn failed(&mut self, r: &Received) -> Result<(), WayError> {
        let n = self.tries.entry(r.token.clone()).or_insert(0);
        *n += 1;
        if *n >= MAX_TRIES {
            self.tries.remove(&r.token);
            let from = PathBuf::from(&r.token);
            fs::rename(&from, from.with_extension("bad"))?;
        }
        Ok(())
    }

    fn meet_open(&mut self) -> Result<MeetId, WayError> {
        let id = random_hex(self.rng, 16);
        self.opened.insert(id.clone());
        Ok(MeetId(id))
    }

    fn meet_find(&mut self) -> Result<Vec<MeetId>, WayError> {
        let mut out = Vec::new();
        let Ok(rd) = fs::read_dir(self.base.join("meet")) else { return Ok(out) };
        for e in rd.flatten() {
            let p = e.path();
            let Some(stem) = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".plm")) else { continue };
            // The offer is the file with a bare id. Files `<id>-<rand>` are answers.
            if stem.contains('-') || self.opened.contains(stem) || age(&p).is_none_or(|a| a > MEET_MAX_AGE) {
                continue;
            }
            out.push(MeetId(stem.to_string()));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    fn meet_send(&mut self, m: &MeetId, blob: &[u8]) -> Result<(), WayError> {
        if blob.len() > MAX_BLOB {
            return Err(WayError::TooBig);
        }
        let dir = self.base.join("meet");
        let first = self.opened.contains(&m.0) && self.offer_written.insert(m.0.clone());
        let name = if first { format!("{}.plm", m.0) } else { format!("{}-{}.plm", m.0, random_hex(self.rng, 8)) };
        let p = self.write_once(&dir, &name, blob)?;
        self.own_files.insert(p);
        Ok(())
    }

    fn meet_take(&mut self, m: &MeetId) -> Result<Vec<Vec<u8>>, WayError> {
        let mut out = Vec::new();
        let Ok(rd) = fs::read_dir(self.base.join("meet")) else { return Ok(out) };
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        files.sort();
        for p in files {
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
            let Some(stem) = name.strip_suffix(".plm") else { continue };
            let belongs = stem == m.0 || stem.strip_prefix(&m.0).is_some_and(|r| r.starts_with('-'));
            if belongs && !self.own_files.contains(&p) {
                out.push(fs::read(&p)?);
            }
        }
        Ok(out)
    }

    fn meet_close(&mut self, m: &MeetId) {
        let Ok(rd) = fs::read_dir(self.base.join("meet")) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let Some(stem) = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".plm")) else { continue };
            if stem == m.0 || stem.strip_prefix(&m.0).is_some_and(|r| r.starts_with('-')) {
                if let Err(err) = fs::remove_file(&p) {
                    eprintln!("pulse-link-ways: cannot delete the meeting file {}: {err}", p.display());
                }
                self.own_files.remove(&p);
            }
        }
        self.opened.remove(&m.0);
        self.offer_written.remove(&m.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    const A: MemberId = [1; 16];
    const B: MemberId = [2; 16];

    #[test]
    fn envelope_goes_across_and_only_locked_files_are_written() {
        let dir = tmpdir("folder");
        let mut a = FolderWay::new(&dir, vec![A], rng).unwrap();
        let mut b = FolderWay::new(&dir, vec![B], rng).unwrap();
        let env = envelope(B, 2048, 7);
        a.send(B, &env).unwrap();
        assert!(a.take().unwrap().is_empty(), "A does not read B's folder");
        let got = b.take().unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].env, env);
        // nothing but.plk files and no.tmp is left behind
        let files: Vec<_> = fs::read_dir(dir.join(ROOT).join("to").join(hex(&B))).unwrap().flatten().collect();
        assert_eq!(files.len(), 1);
        assert!(files[0].path().extension().unwrap() == "plk");
        b.done(&got[0]).unwrap();
        assert!(b.take().unwrap().is_empty());
        // a repeat writes a new random name, never a second version of one file
        a.send(B, &env).unwrap();
        a.send(B, &env).unwrap();
        assert_eq!(b.take().unwrap().len(), 2);
    }

    fn envelope(to: MemberId, size: usize, fill: u8) -> Vec<u8> {
        env(to, size, fill)
    }

    #[test]
    fn junk_and_wrong_recipient_never_reach_the_caller_and_go_aside() {
        let dir = tmpdir("junk");
        let mut b = FolderWay::new(&dir, vec![B], rng).unwrap();
        let d = dir.join(ROOT).join("to").join(hex(&B));
        fs::write(d.join("x.plk"), b"not an envelope").unwrap();
        fs::write(d.join("y.plk"), envelope(A, 1024, 1)).unwrap();
        for _ in 0..3 {
            assert!(b.take().unwrap().is_empty());
        }
        assert!(d.join("x.bad").exists() && d.join("y.bad").exists());
        assert!(b.send(B, b"junk").is_err());
        assert!(matches!(b.send(B, &vec![0u8; MAX_ENVELOPE + 1]), Err(WayError::TooBig)));
    }

    #[test]
    fn failed_envelope_is_kept_for_two_tries_then_moved_aside() {
        let dir = tmpdir("failed");
        let mut a = FolderWay::new(&dir, vec![A], rng).unwrap();
        let mut b = FolderWay::new(&dir, vec![B], rng).unwrap();
        a.send(B, &envelope(B, 1024, 3)).unwrap();
        for i in 0..3 {
            let got = b.take().unwrap();
            assert_eq!(got.len(), 1, "try {i}");
            b.failed(&got[0]).unwrap();
        }
        assert!(b.take().unwrap().is_empty());
    }

    #[test]
    fn meeting_offer_answer_and_age() {
        let dir = tmpdir("meet");
        let mut a = FolderWay::new(&dir, vec![A], rng).unwrap();
        let mut b = FolderWay::new(&dir, vec![B], rng).unwrap();
        let m = a.meet_open().unwrap();
        assert!(b.meet_find().unwrap().is_empty(), "no offer before A writes it");
        a.meet_send(&m, b"share-a").unwrap();
        assert!(a.meet_find().unwrap().is_empty(), "A does not find its own meeting");
        let found = b.meet_find().unwrap();
        assert_eq!(found, vec![m.clone()]);
        assert_eq!(b.meet_take(&found[0]).unwrap(), vec![b"share-a".to_vec()]);
        b.meet_send(&found[0], b"share-b").unwrap();
        assert_eq!(a.meet_take(&m).unwrap(), vec![b"share-b".to_vec()]);
        a.meet_close(&m);
        assert!(b.meet_find().unwrap().is_empty());
        assert!(b.meet_take(&m).unwrap().is_empty());
    }
}
