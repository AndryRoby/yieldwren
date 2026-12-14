// Change journal (JSON) in the data folder: every lowered or paused process (pid, creation time, exe name,
// original and set values, number of own pauses) and every PC lock slot that yieldwren holds. It is written
// atomically (temporary file, flush to disk, rename) BEFORE the process or slot changes. After a crash the next start
// reads it and restores everything.
// Privacy: only pid, creation time, exe name and group id, never the program path or command line (the slot path is
// our own slot-N.lock file in the configured locks folder; reading checks the form, the restore checks the folder).
use super::priorities::{Change, Dimension, Entry, Id, Reason, SlotEntry, DIMENSIONS};
use crate::i18n::Msg;
use crate::json::{self, J};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Journal {
    pub processes: BTreeMap<Id, Entry>,
    pub lock_slots: Vec<SlotEntry>,
    /// Number of invalid items or values that were skipped (the rest is valid).
    pub bad: usize,
}

pub fn to_json(z: &BTreeMap<Id, Entry>, lock_slots: &[SlotEntry]) -> String {
    let mut o = format!("{{\n  \"version\": 1,\n  \"pid\": {},\n  \"processes\": [", crate::ffi::my_pid());
    let mut first = true;
    for (id, r) in z.iter().filter(|(_, r)| !r.empty_one()) {
        if !first {
            o.push(',');
        }
        first = false;
        let mut changes = String::new();
        for dim in DIMENSIONS {
            let t = r.change(dim).map(|c| format!("[{}, {}]", c.original_value, c.set_value)).unwrap_or_else(|| "null".into());
            changes.push_str(&format!(", \"{}\": {t}", dim.key()));
        }
        let reason = r.reason.map(|d| json::string(d.text())).unwrap_or_else(|| "null".into());
        o.push_str(&format!(
            "\n    {{\"pid\": {}, \"created\": \"{}\", \"exe\": {}, \"group\": {}{changes}, \"suspended\": {}, \"threads_before\": {}, \"reason\": {reason}}}",
            id.0,
            id.1,
            json::string(&r.exe),
            json::string(&r.group),
            r.paused,
            r.threads_before
        ));
    }
    o.push_str(if first { "],\n  \"slots\": [" } else { "\n  ],\n  \"slots\": [" });
    for (i, s) in lock_slots.iter().enumerate() {
        if i > 0 {
            o.push(',');
        }
        o.push_str(&format!(
            "\n    {{\"file\": {}, \"pid\": {}, \"epoch\": {}, \"epoch_prev\": {}, \"note\": {}}}",
            json::string(&s.file.to_string_lossy()),
            s.pid,
            s.epoch,
            s.epoch_before,
            json::string(&s.note)
        ));
    }
    o.push_str(if lock_slots.is_empty() { "]\n}\n" } else { "\n  ]\n}\n" });
    o
}

fn pair(j: &J, r: Dimension) -> Result<Option<Change>, ()> {
    match j {
        J::Null => Ok(None),
        J::Arr(v) if v.len() == 2 => {
            let a = v[0].n().filter(|x| x.fract() == 0.0).map(|x| x as i64).filter(|&x| r.valid(x)).ok_or(())?;
            let b = v[1].n().filter(|x| x.fract() == 0.0).map(|x| x as i64).filter(|&x| r.valid(x)).ok_or(())?;
            let (a, b) = (a as i32, b as i32);
            // yieldwren only ever lowers from a lowerable value: an edited journal cannot make a restore raise a process above
            // a value it could have found (High, Realtime) or "restore" to a value that is not above the one it set.
            if !r.lowerable(a) || r.rank(b) >= r.rank(a) {
                return Err(());
            }
            Ok(Some(Change { original_value: a, set_value: b }))
        }
        _ => Err(()),
    }
}

/// None = the text is not a valid journal (not JSON or the processes field is missing). An invalid item is skipped and counted in
/// `bad`, the rest is valid: an item without a valid pid or creation time as a whole, an invalid priority value only that one
/// (the pause from the same item is restored). Version 1 (without memory and slots) is read too.
pub fn from_json(t: &str) -> Option<Journal> {
    let j = json::parse(t.trim_start_matches('\u{FEFF}'))?;
    let mut d = Journal::default();
    let J::Arr(v) = j.get("processes") else { return None };
    for p in v {
        let (Some(pid), Some(created)) = (p.get("pid").u().filter(|&x| x > 0 && x <= u32::MAX as u64), p.get("created").exact()) else {
            d.bad += 1;
            continue;
        };
        let mut changes = [None; 4];
        for r in DIMENSIONS {
            match pair(p.get(r.key()), r) {
                Ok(z) => changes[r.index()] = z,
                Err(()) => d.bad += 1,
            }
        }
        let r = Entry {
            exe: p.get("exe").s().unwrap_or("").to_string(),
            group: p.get("group").s().unwrap_or("").to_string(),
            changes,
            paused: p.get("suspended").u().map(|x| x.min(1000) as u32).unwrap_or(0),
            threads_before: p.get("threads_before").u().map(|x| x.min(100_000) as u32).unwrap_or(0),
            reason: p.get("reason").s().and_then(Reason::from_text),
            targets: None,
            restore_attempts: 0,
        };
        d.processes.insert((pid as u32, created), r);
    }
    for s in j.get("slots").arr() {
        let (Some(file), Some(pid), Some(epoch)) = (s.get("file").s(), s.get("pid").u().filter(|&x| x > 0 && x <= u32::MAX as u64), s.get("epoch").u()) else {
            d.bad += 1;
            continue;
        };
        if !slot_file_form(file) {
            d.bad += 1;
            continue;
        }
        let epoch_before = s.get("epoch_prev").u().unwrap_or(epoch);
        let note = s.get("note").s().unwrap_or("").to_string();
        d.lock_slots.push(SlotEntry { file: PathBuf::from(file), pid: pid as u32, epoch, epoch_before, note });
    }
    Some(d)
}

/// A slot path from the journal has the form yieldwren writes: an absolute local path (no network path, no `..`) to a file
/// named slot-1.lock to slot-16.lock. Whether it is in the configured locks folder is checked at restore.
pub fn slot_file_form(file: &str) -> bool {
    let p = Path::new(file);
    let name_ok = p
        .file_name()
        .and_then(|m| m.to_str())
        .and_then(|m| m.strip_prefix("slot-"))
        .and_then(|m| m.strip_suffix(".lock"))
        .is_some_and(|n| !n.starts_with('0') && n.parse::<u32>().is_ok_and(|n| (1..=16).contains(&n)));
    name_ok && p.is_absolute() && !crate::config::is_network_path(file) && !p.components().any(|c| matches!(c, std::path::Component::ParentDir))
}

pub fn save(path: &Path, z: &BTreeMap<Id, Entry>, lock_slots: &[SlotEntry]) -> std::io::Result<()> {
    crate::config::write_atomic(path, &to_json(z, lock_slots))
}

/// Ok(None) = no journal. Err = there is a journal but it cannot be read (a message for the user); a corrupt one is renamed.
pub fn load(path: &Path) -> Result<Option<Journal>, Msg> {
    let b = match crate::json::read_limited(path, crate::json::MAX_BYTES) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Msg::JournalUnreadable(e.to_string())),
    };
    match std::str::from_utf8(&b).ok().and_then(from_json) {
        Some(m) => Ok(Some(m)),
        None => {
            let _ = std::fs::rename(path, path.with_file_name("journal.corrupt.json"));
            Err(Msg::JournalCorrupt)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_with_exact_creation_time_and_slots() {
        let mut m = BTreeMap::new();
        let id = (4321u32, 134_123_456_789_012_345u64);
        let mut changes = [None; 4];
        changes[Dimension::Cpu.index()] = Some(Change { original_value: 0x20, set_value: 0x40 });
        changes[Dimension::Io.index()] = Some(Change { original_value: 2, set_value: 0 });
        changes[Dimension::Mem.index()] = Some(Change { original_value: 5, set_value: 2 });
        m.insert(
            id,
            Entry {
                exe: "ffmpeg.exe".into(),
                group: "renders".into(),
                changes,
                paused: 1,
                threads_before: 2,
                reason: Some(Reason::Game),
                targets: None,
                restore_attempts: 0,
            },
        );
        m.insert((5, 6), Entry::default()); // an empty one is not written
        let lock_slots = vec![SlotEntry {
            file: PathBuf::from(r"C:\queue\locks\slot-2.lock"),
            pid: 77,
            epoch: 1_765_555_555,
            epoch_before: 1_765_550_000,
            note: "busy".into(),
        }];
        let t = to_json(&m, &lock_slots);
        assert!(!t.contains("\"pid\": 5,"));
        let back = from_json(&t).unwrap();
        assert_eq!(back.processes.len(), 1);
        assert_eq!(back.processes[&id], m[&id], "a creation time above 2^53 is not rounded");
        assert_eq!(back.lock_slots, lock_slots);
        let empty_one = from_json(&to_json(&BTreeMap::new(), &[])).unwrap();
        assert!(empty_one.processes.is_empty() && empty_one.lock_slots.is_empty());
        // A journal without mem and slots.
        let v1 = "{\"version\": 1, \"processes\": [{\"pid\": 3, \"created\": \"9\", \"exe\": \"a.exe\", \"cpu\": [32, 16384], \"io\": null, \"gpu\": null, \"suspended\": 0}]}";
        assert_eq!(from_json(v1).unwrap().processes[&(3, 9)].change(Dimension::Cpu), Some(Change { original_value: 32, set_value: 16384 }));
    }

    #[test]
    fn corrupt_journal() {
        let d = crate::config::test_dir("journal-corrupt-test");
        let c = d.join("journal.json");
        assert_eq!(load(&c), Ok(None));
        std::fs::write(&c, "{\"processes\": [{\"pid\": 1, \"created\": \"7\"").unwrap();
        assert!(load(&c).is_err(), "nie JSON");
        assert!(d.join("journal.corrupt.json").exists());
        std::fs::write(&c, "{\"processes\": 5}").unwrap();
        assert!(load(&c).is_err(), "processes is not an array");
        // Invalid items and values are skipped, the journal stays valid.
        std::fs::write(&c, "{\"processes\": [{\"pid\": 1, \"created\": \"x\"}]}").unwrap();
        let m = load(&c).unwrap().unwrap();
        assert_eq!((m.processes.len(), m.bad), (0, 1), "bad creation time: the item is dropped");
        std::fs::write(&c, "{\"processes\": [{\"pid\": 1, \"created\": \"7\", \"io\": [9, 1], \"suspended\": 1}]}").unwrap();
        let m = load(&c).unwrap().unwrap();
        assert_eq!(
            (m.processes[&(1, 7)].change(Dimension::Io), m.processes[&(1, 7)].paused, m.bad),
            (None, 1, 1),
            "a nonsense I/O priority is skipped, the pause stays"
        );
        std::fs::write(&c, "{\"processes\": [{\"pid\": 1, \"created\": \"7\", \"cpu\": [12345, 32]}]}").unwrap();
        assert_eq!(load(&c).unwrap().unwrap().bad, 1, "unknown processor priority class");
        save(&c, &BTreeMap::new(), &[]).unwrap();
        assert_eq!(load(&c).unwrap().unwrap().processes.len(), 0);
        assert!(std::fs::read_dir(&d).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp")));
    }

    #[test]
    fn edited_journal_cannot_raise_a_priority() {
        // High (0x80) or Realtime (0x100) as the "original" value, or an original that is not above the set value: the
        // value is skipped and counted, so a restore never raises a process above what yieldwren could have found.
        for cpu in ["[128, 64]", "[256, 16384]", "[64, 32]", "[32, 32]", "[16384, 32]"] {
            let t = format!("{{\"processes\": [{{\"pid\": 1, \"created\": \"7\", \"cpu\": {cpu}}}]}}");
            let m = from_json(&t).unwrap();
            assert_eq!((m.processes[&(1, 7)].change(Dimension::Cpu), m.bad), (None, 1), "{cpu}");
        }
        for (key, v) in [("io", "[3, 0]"), ("io", "[0, 1]"), ("gpu", "[5, 0]"), ("mem", "[1, 1]"), ("mem", "[2, 5]")] {
            let t = format!("{{\"processes\": [{{\"pid\": 1, \"created\": \"7\", {}: {v}}}]}}", crate::json::string(key));
            assert_eq!(from_json(&t).unwrap().bad, 1, "{key} {v}");
        }
        // Normal (0x20) lowered to Idle (0x40) is what yieldwren writes: accepted.
        let ok = from_json("{\"processes\": [{\"pid\": 1, \"created\": \"7\", \"cpu\": [32, 64]}]}").unwrap();
        assert_eq!((ok.processes[&(1, 7)].change(Dimension::Cpu), ok.bad), (Some(Change { original_value: 32, set_value: 64 }), 0));
    }

    /// An edited journal cannot name another file as a slot: only slot-1.lock to slot-16.lock on a local absolute path.
    #[test]
    fn edited_journal_cannot_point_a_slot_elsewhere() {
        for bad in [
            r"\\server\share\locks\slot-1.lock",
            r"//server/share/slot-1.lock",
            r"\\?\UNC\server\share\slot-1.lock",
            r"D:\Documents\thesis.docx",
            r"C:\locks\slot-0.lock",
            r"C:\locks\slot-17.lock",
            r"C:\locks\slot-01.lock",
            r"C:\locks\slot-1.lock.txt",
            r"C:\locks\..\slot-1.lock",
            r"slot-1.lock",
        ] {
            let t = format!("{{\"processes\": [], \"slots\": [{{\"file\": {}, \"pid\": 5, \"epoch\": 1, \"note\": \"n\"}}]}}", crate::json::string(bad));
            let m = from_json(&t).unwrap();
            assert_eq!((m.lock_slots.len(), m.bad), (0, 1), "{bad}");
        }
        for good in [r"C:\locks\slot-1.lock", r"D:\queue\locks\slot-16.lock"] {
            let t = format!("{{\"processes\": [], \"slots\": [{{\"file\": {}, \"pid\": 5, \"epoch\": 1, \"note\": \"n\"}}]}}", crate::json::string(good));
            assert_eq!(from_json(&t).unwrap().lock_slots.len(), 1, "{good}");
        }
    }

    #[test]
    fn one_bad_item_does_not_drop_other_pauses() {
        // Regression: one bad item used to drop all pauses; this test checks the opposite.
        let d = crate::config::test_dir("journal-bad-item");
        let c = d.join("journal.json");
        std::fs::write(
            &c,
            r#"{"version": 1, "pid": 1, "processes": [
 {"pid": 10, "created": "777", "exe": "ffmpeg.exe", "group": "renders", "cpu": null, "io": null, "gpu": null, "mem": null, "suspended": 1, "reason": "manual"},
 {"pid": 11, "created": "778", "exe": "x.exe", "group": "renders", "cpu": null, "io": null, "gpu": [2, 9], "mem": null, "suspended": 0, "reason": null}
], "slots": []}"#,
        )
        .unwrap();
        let mut f = super::super::priorities::tests::FakeWriter::default();
        f.add(10, 777);
        f.processes.get_mut(&10).unwrap().paused = 1;
        let mut s = super::super::priorities::PriorityManager::new(Some(c));
        assert_eq!(s.restore_from_journal(&mut f), 1);
        assert_eq!(f.processes[&10].paused, 0, "a validly written paused process was resumed");
        assert_eq!(s.journal_error, Some(Msg::JournalSkipped(1)));
        assert!(d.join("journal.corrupt.json").exists(), "a copy for inspection");
    }
}
