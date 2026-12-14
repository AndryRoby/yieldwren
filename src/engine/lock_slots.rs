// PC lock slots during a game: yieldwren atomically takes all FREE slot-N.lock files in the locks folder with
// its PID and description, refreshes EPOCH once an hour and releases them after the game. Format "PID EPOCH description" exactly as
// the lock clients of a job queue read and respect it (try, read, dead).
// What it really guarantees: a new heavy job that waits for a slot waits while yieldwren holds the slots. A client may wait
// only a limited time for a slot and then
// start anyway, so its job can still start during a game. Running jobs are not paused.
//
// Rules ("never overwrite foreign slots"): yieldwren NEVER deletes or overwrites a foreign slot,
// not even a dead one. It takes only a slot whose file does not exist (atomic create, CREATE_NEW); dead foreign slots are left
// to the lock clients (they delete them themselves). Our own slot is refreshed and deleted only via a handle opened
// without sharing, after checking the content via the same handle: between the check and the write or delete nobody can
// replace it. Every take and EPOCH refresh is written to the journal before it happens; after a crash the next start deletes only a slot
// with exactly our PID and EPOCH. A failed delete or refresh is retried in the next step.
use super::priorities::{PriorityManager, SlotEntry};
use std::fs;
use std::io::{ErrorKind, Read, Seek, Write};
use std::path::{Path, PathBuf};

/// MAX_HOURS of the lock client format.
const MAX_HOURS: u64 = 3;
/// EPOCH is refreshed once an hour, long before 3 h.
pub const REFRESH_S: u64 = 3600;

pub fn now_epoch() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Slot text "PID EPOCH note": PID, EPOCH rounded to seconds and the note from the config (one line, at most 200 characters).
pub fn slot_text(pid: u32, epoch: u64, note: &str) -> String {
    format!("{pid} {epoch} {note}")
}

/// "PID EPOCH description" as the lock client reads it (EPOCH may be fractional).
pub fn parse_value(t: &str) -> Option<(u32, f64, String)> {
    let mut c = t.splitn(3, ' ');
    let pid = c.next()?.trim().parse().ok()?;
    let timestamp: f64 = c.next()?.trim().parse().ok()?;
    timestamp.is_finite().then(|| (pid, timestamp, c.next().unwrap_or("").to_string()))
}

/// A slot is one short line: a file bigger than 4 kB is not a slot of a lock client and is not read whole (it is read every step).
pub const SLOT_MAX_BYTES: usize = 4096;

pub fn read_file(file: &Path) -> Option<(u32, f64, String)> {
    let b = crate::json::read_limited(file, SLOT_MAX_BYTES).ok()?;
    parse_value(&String::from_utf8(b).ok()?)
}

/// Like dead() of the lock client (only for listing and tests; yieldwren never deletes dead foreign slots). `alive` is
/// replaceable for tests.
pub fn dead(file: &Path, now: u64, alive: &dyn Fn(u32) -> bool) -> bool {
    match read_file(file) {
        None => fs::metadata(file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map(|d| d.as_secs() > 60).unwrap_or(false),
        Some((pid, timestamp, _)) => !alive(pid) || now as f64 - timestamp > (MAX_HOURS * 3600) as f64,
    }
}

/// Does the slot text hold exactly our entry (PID, one of our EPOCHs and exactly our note)?
fn is_ours(t: &str, x: &SlotEntry) -> bool {
    matches!(parse_value(t), Some((pid, timestamp, caption)) if pid == x.pid && (timestamp as u64 == x.epoch || timestamp as u64 == x.epoch_before) && !x.note.is_empty() && caption.trim_end() == x.note)
}

/// Opens an existing slot without sharing (nobody deletes, overwrites or reads it half written meanwhile). `to_delete`
/// adds the DELETE right. Error = the slot does not exist or someone has it open right now.
fn open_exclusive(file: &Path, write: bool, to_delete: bool) -> std::io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const DELETE: u32 = 0x0001_0000;
    let mut access = GENERIC_READ;
    if write {
        access |= GENERIC_WRITE;
    }
    if to_delete {
        access |= DELETE;
    }
    fs::OpenOptions::new().access_mode(access).share_mode(0).open(file)
}

/// Outcome of working with our own slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// The slot is no longer ours (or does not exist): we stop holding it, we changed nothing.
    Foreign,
    /// The slot cannot be opened now (a lock client is reading it): retry in the next step.
    Later,
}

/// Rewrites EPOCH in our slot via a handle opened without sharing, only if our entry is still in it.
pub fn restore_entry(x: &SlotEntry, new_epoch: u64) -> Outcome {
    let mut f = match open_exclusive(&x.file, true, false) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Outcome::Foreign,
        Err(_) => return Outcome::Later,
    };
    let mut t = String::new();
    if f.read_to_string(&mut t).is_err() {
        return Outcome::Later;
    }
    if !is_ours(&t, x) {
        return Outcome::Foreign;
    }
    let new_item = slot_text(x.pid, new_epoch, &x.note);
    let ok = f.seek(std::io::SeekFrom::Start(0)).is_ok() && f.set_len(0).is_ok() && f.write_all(new_item.as_bytes()).is_ok() && f.flush().is_ok();
    if ok {
        Outcome::Done
    } else {
        // Half written: we put the content back if possible (we still hold the handle, nobody else sees the slot).
        let _ = f.seek(std::io::SeekFrom::Start(0)).and_then(|_| f.set_len(0)).and_then(|_| f.write_all(t.as_bytes()));
        Outcome::Later
    }
}

/// Deletes the slot if it still holds exactly our entry (check and delete via the same handle without sharing).
pub fn free_entry_result(x: &SlotEntry) -> Outcome {
    let mut f = match open_exclusive(&x.file, false, true) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Outcome::Foreign,
        Err(_) => return Outcome::Later,
    };
    let mut t = String::new();
    if f.read_to_string(&mut t).is_err() {
        return Outcome::Later;
    }
    if !is_ours(&t, x) {
        return Outcome::Foreign;
    }
    if crate::ffi::delete_via_handle(&f) {
        Outcome::Done
    } else {
        Outcome::Later
    }
}

/// Deletes the slot if it still holds exactly our entry. Returns true if it was deleted.
pub fn free_entry(x: &SlotEntry) -> bool {
    free_entry_result(x) == Outcome::Done
}

/// Locks folder from the config (`lock_slots.dir`); in test mode only YIELDWREN_LOCKS. A missing folder = None:
/// yieldwren never creates it and then takes no slots.
pub fn folder(configured: Option<&Path>, test_only: bool) -> Option<PathBuf> {
    let p = if test_only { std::env::var_os("YIELDWREN_LOCKS").filter(|p| !p.is_empty()).map(PathBuf::from)? } else { configured?.to_path_buf() };
    // never a network folder (the config refuses one too): the slots are read every 2 s
    (!crate::config::is_network_path(&p.to_string_lossy()) && p.is_dir()).then_some(p)
}

/// Number of slots: the config, in test mode YIELDWREN_LOCK_SLOTS (1 to 16, default 3).
pub fn count(configured: u32, test_only: bool) -> u32 {
    let n = if test_only { std::env::var("YIELDWREN_LOCK_SLOTS").ok().and_then(|s| s.trim().parse().ok()).unwrap_or(3) } else { configured };
    n.clamp(1, 16)
}

pub struct LockSlots {
    pub data_dir: Option<PathBuf>,
    pub count: u32,
    pub pid: u32,
    /// Note written after PID and EPOCH; only a slot with exactly this note is ours.
    pub note: String,
    last_refresh: u64,
}

impl LockSlots {
    pub fn new(data_dir: Option<PathBuf>, count: u32, pid: u32, note: &str) -> LockSlots {
        LockSlots { data_dir, count, pid, note: note.to_string(), last_refresh: 0 }
    }

    /// Slots as the config says (`lock_slots`), off when `dir` is null or does not exist.
    pub fn from_config(c: &crate::config::LockSlotsConfig, test_only: bool) -> LockSlots {
        LockSlots::new(folder(c.dir.as_deref(), test_only), count(c.count, test_only), crate::ffi::my_pid(), &c.note)
    }

    /// Takes all free slots, that is those whose file does not exist. An existing slot (alive or dead, readable or
    /// not) is never changed. The journal gets the candidates before the files are created; after taking only those we really
    /// hold. Returns the number of held slots.
    pub fn take_free(&mut self, s: &mut PriorityManager, now: u64) -> u32 {
        let Some(d) = self.data_dir.clone() else { return 0 };
        let mut candidates = Vec::new();
        for n in 1..=self.count {
            let file = d.join(format!("slot-{n}.lock"));
            if s.lock_slots.iter().any(|x| x.file == file) {
                continue;
            }
            // Exists (even a dead foreign one): left to the lock clients.
            if fs::symlink_metadata(&file).is_ok() {
                continue;
            }
            candidates.push(file);
        }
        if candidates.is_empty() {
            return s.lock_slots.len() as u32;
        }
        let before = s.lock_slots.clone();
        for k in &candidates {
            s.lock_slots.push(SlotEntry { file: k.clone(), pid: self.pid, epoch: now, epoch_before: now, note: self.note.clone() });
        }
        if !s.save() {
            s.lock_slots = before;
            return s.lock_slots.len() as u32;
        }
        let mut held = before;
        for k in candidates {
            // CREATE_NEW: if someone created the file meanwhile, it fails and nothing is overwritten.
            // Err: someone else took it meanwhile (or is deleting it right now): leave it.
            if let Ok(mut f) = fs::OpenOptions::new().write(true).create_new(true).open(&k) {
                let ok = f.write_all(slot_text(self.pid, now, &self.note).as_bytes()).and_then(|_| f.flush()).is_ok();
                if ok {
                    drop(f);
                    held.push(SlotEntry { file: k, pid: self.pid, epoch: now, epoch_before: now, note: self.note.clone() });
                } else {
                    // Half written file after a write error: it is ours (we just created it), we delete it via the same
                    // handle so no unreadable slot remains.
                    let _ = crate::ffi::delete_via_handle(&f);
                }
            }
        }
        if self.last_refresh == 0 && !held.is_empty() {
            self.last_refresh = now;
        }
        if held.len() == s.lock_slots.len() && held.iter().all(|x| s.lock_slots.contains(x)) {
            return held.len() as u32;
        }
        s.lock_slots = held;
        s.save();
        s.lock_slots.len() as u32
    }

    /// Once an hour rewrites EPOCH in the held slots (via a handle without sharing, only if our entry is still in the slot).
    /// A slot that is no longer ours stops being held and is not changed. If a slot cannot be opened right now, the refresh is
    /// retried in the next step (not an hour later).
    pub fn refresh(&mut self, s: &mut PriorityManager, now: u64) {
        if s.lock_slots.is_empty() || now.saturating_sub(self.last_refresh) < REFRESH_S {
            return;
        }
        let before = s.lock_slots.clone();
        // Journal first: the new EPOCH as `epoch`, the old one as `epoch_before` (restore after a crash knows both).
        for x in s.lock_slots.iter_mut() {
            x.epoch_before = x.epoch;
            x.epoch = now;
        }
        if !s.save() {
            s.lock_slots = before;
            return;
        }
        let mut fresh = Vec::new();
        let mut everything = true;
        for x in s.lock_slots.clone() {
            match restore_entry(&x, now) {
                Outcome::Done => fresh.push(SlotEntry { epoch_before: x.epoch, ..x }),
                Outcome::Foreign => {}
                Outcome::Later => {
                    // The old content stayed: we keep holding it with the old EPOCH and retry.
                    everything = false;
                    fresh.push(SlotEntry { epoch: x.epoch_before, ..x });
                }
            }
        }
        if everything {
            self.last_refresh = now;
        }
        s.lock_slots = fresh;
        s.save();
    }

    /// Releases our slots (deletes only those that still hold our entry). A slot that cannot be deleted right now (a lock
    /// client is reading it) stays in the list and is retried in the next step. Returns the number of slots still held.
    pub fn release(&mut self, s: &mut PriorityManager) -> usize {
        if s.lock_slots.is_empty() {
            return 0;
        }
        let mut remains = Vec::new();
        for x in s.lock_slots.clone() {
            if free_entry_result(&x) == Outcome::Later {
                remains.push(x);
            }
        }
        s.lock_slots = remains;
        s.save();
        if s.lock_slots.is_empty() {
            self.last_refresh = 0;
        }
        s.lock_slots.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepare(name: &str) -> (PathBuf, PriorityManager) {
        let d = crate::config::test_dir(name);
        let z = d.join("locks");
        fs::create_dir_all(&z).unwrap();
        (z, PriorityManager::new(Some(d.join("journal.json"))))
    }

    const JA: u32 = 4242;
    const NOTE: &str = "yieldwren: game running, do not delete";
    fn alive(pid: u32) -> bool {
        pid == JA || pid == 777
    }

    /// A file opened the way Python read_text opens it (without FILE_SHARE_DELETE): while it is open, the slot cannot be deleted
    /// or opened without sharing.
    fn hold_like_python(file: &Path) -> fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new().read(true).share_mode(0x1 | 0x2).open(file).unwrap()
    }

    #[test]
    fn takes_only_missing_in_wait_lock_format() {
        let (z, mut s) = prepare("slots-free");
        // slot-2 is held by a live job (pid 777), slot-3 by a dead holder (pid 5).
        fs::write(z.join("slot-2.lock"), "777 1765550000 python queue/x.py").unwrap();
        fs::write(z.join("slot-3.lock"), "5 1765550000 python queue/y.py").unwrap();
        let mut sl = LockSlots::new(Some(z.clone()), 3, JA, NOTE);
        let t = 1_765_551_000;
        assert_eq!(sl.take_free(&mut s, t), 1);
        assert_eq!(fs::read_to_string(z.join("slot-1.lock")).unwrap(), format!("{JA} {t} {NOTE}"));
        assert_eq!(fs::read_to_string(z.join("slot-2.lock")).unwrap(), "777 1765550000 python queue/x.py", "a foreign live slot is untouched");
        assert_eq!(fs::read_to_string(z.join("slot-3.lock")).unwrap(), "5 1765550000 python queue/y.py", "a foreign dead slot is never deleted or overwritten");
        assert!(dead(&z.join("slot-3.lock"), t, &alive), "slot-3 is dead by the lock client rules and still stays");
        // Format exactly as the lock client reads it: split(" ", 2) -> int, float, description.
        let (pid, timestamp, caption) = read_file(&z.join("slot-1.lock")).unwrap();
        assert_eq!((pid, timestamp as u64, caption.as_str()), (JA, t, NOTE));
        let jr = super::super::journal::load(&s.journal.clone().unwrap()).unwrap().unwrap();
        assert_eq!(jr.lock_slots.len(), 1);
        // The second call takes nothing new; the lock client deletes the dead slot-3 and the job releases slot-2: yieldwren gets them.
        assert_eq!(sl.take_free(&mut s, t + 2), 1);
        fs::remove_file(z.join("slot-3.lock")).unwrap();
        fs::remove_file(z.join("slot-2.lock")).unwrap();
        assert_eq!(sl.take_free(&mut s, t + 4), 3);
    }

    #[test]
    fn never_overwrites_foreign_slot_even_in_race() {
        // Regression: a dead slot used to be deleted by name; if a lock client replaced it with a live one meanwhile,
        // the live one was deleted. Now an existing file is never deleted and files are created only via CREATE_NEW.
        let (z, mut s) = prepare("slots-race");
        let slot = z.join("slot-1.lock");
        fs::write(&slot, "5 1765550000 python queue/old.py").unwrap();
        let mut sl = LockSlots::new(Some(z.clone()), 1, JA, NOTE);
        assert_eq!(sl.take_free(&mut s, 1_765_551_000), 0);
        assert_eq!(fs::read_to_string(&slot).unwrap(), "5 1765550000 python queue/old.py");
        // The lock client deletes it and atomically creates its live one: yieldwren leaves it.
        fs::remove_file(&slot).unwrap();
        fs::write(&slot, "777 1765551000 python queue/wait-for-slot.py ffmpeg").unwrap();
        assert_eq!(sl.take_free(&mut s, 1_765_551_002), 0);
        assert!(fs::read_to_string(&slot).unwrap().starts_with("777 "));
        assert!(s.lock_slots.is_empty());
    }

    #[test]
    fn epoch_refresh_hourly_and_free_only_own() {
        let (z, mut s) = prepare("slots-refresh");
        let mut sl = LockSlots::new(Some(z.clone()), 2, JA, NOTE);
        let t = 1_765_000_000;
        sl.take_free(&mut s, t);
        sl.refresh(&mut s, t + 1800);
        assert_eq!(read_file(&z.join("slot-1.lock")).unwrap().1 as u64, t, "unchanged before an hour");
        sl.refresh(&mut s, t + 3600);
        assert_eq!(read_file(&z.join("slot-1.lock")).unwrap().1 as u64, t + 3600, "a new EPOCH after an hour");
        assert!(!dead(&z.join("slot-1.lock"), t + 3 * 3600 + 100, &alive), "a refreshed slot is not dead 3 h after it was first taken");
        // Someone took over slot-2 meanwhile (e.g. declared it dead): after the refresh we no longer hold it, do not overwrite or release it.
        fs::write(z.join("slot-2.lock"), "777 1765007200 foreign").unwrap();
        sl.refresh(&mut s, t + 7200);
        assert_eq!(s.lock_slots.len(), 1);
        assert_eq!(fs::read_to_string(z.join("slot-2.lock")).unwrap(), "777 1765007200 foreign", "foreign content is not overwritten on refresh");
        assert_eq!(sl.release(&mut s), 0);
        assert!(!z.join("slot-1.lock").exists(), "our slot is deleted");
        assert_eq!(fs::read_to_string(z.join("slot-2.lock")).unwrap(), "777 1765007200 foreign", "the foreign one stays");
        assert!(s.lock_slots.is_empty());
    }

    #[test]
    fn failed_epoch_refresh_retries_next_step() {
        // Regression: after a failure the refresh used to wait a whole hour.
        let (z, mut s) = prepare("slots-refresh-again");
        let mut sl = LockSlots::new(Some(z.clone()), 1, JA, NOTE);
        let t = 1_765_000_000;
        sl.take_free(&mut s, t);
        let hold = hold_like_python(&z.join("slot-1.lock"));
        sl.refresh(&mut s, t + 3600);
        assert_eq!(read_file(&z.join("slot-1.lock")).unwrap().1 as u64, t, "a lock client is reading the slot: the content stays");
        assert_eq!(s.lock_slots.len(), 1, "we still hold the slot");
        drop(hold);
        sl.refresh(&mut s, t + 3602);
        assert_eq!(read_file(&z.join("slot-1.lock")).unwrap().1 as u64, t + 3602, "refreshed one step later");
        assert_eq!(s.lock_slots[0].epoch, t + 3602);
    }

    #[test]
    fn failed_free_keeps_slot_and_retries() {
        // Regression: the list used to be emptied even on a failed delete and the slot blocked jobs for up to 3 h.
        let (z, mut s) = prepare("slots-release-again");
        let mut sl = LockSlots::new(Some(z.clone()), 1, JA, NOTE);
        sl.take_free(&mut s, 1_765_000_000);
        let hold = hold_like_python(&z.join("slot-1.lock"));
        assert_eq!(sl.release(&mut s), 1, "the delete failed, the slot stays in the list");
        assert!(z.join("slot-1.lock").exists());
        let jr = super::super::journal::load(&s.journal.clone().unwrap()).unwrap().unwrap();
        assert_eq!(jr.lock_slots.len(), 1, "and in the journal for the restore after a crash");
        drop(hold);
        assert_eq!(sl.release(&mut s), 0);
        assert!(!z.join("slot-1.lock").exists());
    }

    #[test]
    fn restore_after_crash_deletes_only_exactly_our_entry() {
        let (z, mut s) = prepare("slots-crash");
        let mut sl = LockSlots::new(Some(z.clone()), 3, JA, NOTE);
        sl.take_free(&mut s, 1_765_000_000);
        let journal = s.journal.clone().unwrap();
        std::mem::forget(s);
        // After a crash: slot-3 was taken over meanwhile by a new process with the same PID (other EPOCH).
        fs::write(z.join("slot-3.lock"), format!("{JA} 1765009999 other process")).unwrap();
        let mut f = super::super::priorities::tests::FakeWriter::default();
        // a slot outside the configured locks folder (an edited journal or another config) is never touched
        let text = fs::read_to_string(&journal).unwrap();
        let mut other = PriorityManager::new(Some(journal.clone()));
        other.slots_dir = Some(z.join("elsewhere"));
        assert_eq!(other.restore_from_journal(&mut f), 0);
        assert!(z.join("slot-1.lock").exists() && z.join("slot-2.lock").exists(), "a slot outside the configured folder stays");
        fs::write(&journal, text).unwrap();
        let mut s2 = PriorityManager::new(Some(journal));
        s2.slots_dir = Some(z.clone());
        let n = s2.restore_from_journal(&mut f);
        assert_eq!(n, 2);
        assert!(!z.join("slot-1.lock").exists() && !z.join("slot-2.lock").exists());
        assert!(z.join("slot-3.lock").exists(), "foreign content with our PID stays");
        // Second start: nothing.
        assert_eq!(PriorityManager::new(s2.journal.clone()).restore_from_journal(&mut f), 0);
    }

    #[test]
    fn no_dir_and_no_journal_nothing() {
        let (z, _) = prepare("slots-none");
        let mut s = PriorityManager::new(Some(z.join("file-not-folder").join("x").join("journal.json")));
        fs::write(z.join("file-not-folder"), "x").unwrap();
        let mut sl = LockSlots::new(Some(z.clone()), 3, JA, NOTE);
        assert_eq!(sl.take_free(&mut s, 1), 0, "the journal cannot be written: nothing is taken");
        assert!(!z.join("slot-1.lock").exists());
        let mut sl = LockSlots::new(None, 3, JA, NOTE);
        assert_eq!(sl.take_free(&mut PriorityManager::new(None), 1), 0);
    }

    #[test]
    fn only_exactly_our_note_is_ours() {
        let (z, mut s) = prepare("slots-note");
        let mut sl = LockSlots::new(Some(z.clone()), 1, JA, NOTE);
        let t = 1_765_000_000;
        sl.take_free(&mut s, t);
        // Someone rewrote our slot with our PID and EPOCH but another note: it is not ours, never deleted.
        fs::write(z.join("slot-1.lock"), format!("{JA} {t} other note")).unwrap();
        assert_eq!(sl.release(&mut s), 0);
        assert!(z.join("slot-1.lock").exists(), "a slot with another note stays");
        assert_eq!(slot_text(5, 7, "x y"), "5 7 x y");
    }

    #[test]
    fn folder_and_count_from_config_only() {
        let (z, _) = prepare("slots-config");
        assert_eq!(folder(None, false), None, "null in the config: off");
        assert_eq!(folder(Some(&z.join("missing")), false), None, "a missing folder is never created");
        assert_eq!(folder(Some(&z), false), Some(z.clone()));
        assert!(!z.join("missing").exists());
        assert_eq!(count(5, false), 5);
        assert_eq!(count(0, false), 1);
        assert_eq!(count(99, false), 16);
        let c = crate::config::LockSlotsConfig { dir: None, count: 3, note: NOTE.into() };
        let sl = LockSlots::from_config(&c, false);
        assert!(sl.data_dir.is_none());
        assert_eq!(sl.note, NOTE);
    }
}
