// Remembering and restoring priorities (processor, I/O, GPU, memory) and pausing processes by (pid, creation time).
// The logic sits behind the Writer trait, so it is tested with a fake backend without Windows.
//
// Rules:
// - Every write goes through Writer, which opens the process, verifies the creation time and only then writes (reused pid = nothing).
// - Original values are written to the journal (atomically) BEFORE a priority is lowered or a process paused. When the journal
//   cannot be written, nothing changes.
// - The lowering level changes with the mode (Present: Below normal, Game: Idle). The original value is remembered from
//   the first lowering and exactly that one is restored on return.
// - Restore: if the current value is still the one we set, the original is restored. If someone else changed it
//   meanwhile (e.g. a job queue or the user in Task Manager), their value stays and an event is recorded: their change
//   is newer and deliberate, our restore would overwrite it.
// - Pause: only on a manual click. The number of own pauses is kept and exactly that many NtResumeProcess calls are made.
//   On restore after a crash it is first checked whether the process is still paused (at least one thread Suspended); if not
//   a single one is, it was resumed and is not called again.
use super::rules::Protection;
use crate::ffi::{self, Error};
use crate::i18n::Msg;
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;

pub type Id = (u32, u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Dimension {
    Cpu,
    Io,
    Gpu,
    Mem,
}

pub const DIMENSIONS: [Dimension; 4] = [Dimension::Cpu, Dimension::Io, Dimension::Gpu, Dimension::Mem];

/// Order of processor priority classes (higher number = higher priority).
pub fn rank_cpu(t: u32) -> i32 {
    match t {
        ffi::IDLE_PRIORITY_CLASS => 0,
        ffi::BELOW_NORMAL_PRIORITY_CLASS => 1,
        ffi::NORMAL_PRIORITY_CLASS => 2,
        ffi::ABOVE_NORMAL_PRIORITY_CLASS => 3,
        ffi::HIGH_PRIORITY_CLASS => 4,
        ffi::REALTIME_PRIORITY_CLASS => 5,
        _ => 9,
    }
}

impl Dimension {
    pub fn index(self) -> usize {
        self as usize
    }
    pub fn key(self) -> &'static str {
        match self {
            Dimension::Cpu => "cpu",
            Dimension::Io => "io",
            Dimension::Gpu => "gpu",
            Dimension::Mem => "mem",
        }
    }
    fn title_text(self) -> &'static str {
        match self {
            Dimension::Cpu => "processor priority",
            Dimension::Io => "I/O priority",
            Dimension::Gpu => "GPU priority",
            Dimension::Mem => "memory priority",
        }
    }
    /// Order of a value (higher = more priority).
    pub fn rank(self, v: i32) -> i32 {
        match self {
            Dimension::Cpu => rank_cpu(v as u32),
            _ => v,
        }
    }
    /// May this value be lowered? Processor only from Below normal, Normal and Above normal (High and Realtime were set
    /// deliberately and restoring might need rights), I/O from Low and Normal (High needs admin rights),
    /// GPU from Below normal, Normal and Above normal, memory from Low to Normal.
    pub fn lowerable(self, v: i32) -> bool {
        let r = self.rank(v);
        match self {
            Dimension::Cpu => (1..=3).contains(&r),
            Dimension::Io => (1..=2).contains(&r),
            Dimension::Gpu => (1..=3).contains(&r),
            Dimension::Mem => (2..=5).contains(&r),
        }
    }
    /// Valid value from the journal.
    pub fn valid(self, v: i64) -> bool {
        match self {
            Dimension::Cpu => rank_cpu(v.clamp(0, u32::MAX as i64) as u32) != 9,
            Dimension::Io => (0..=3).contains(&v),
            Dimension::Gpu => (0..=5).contains(&v),
            Dimension::Mem => (1..=5).contains(&v),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// Manual pause during a game: resumed by itself when the game ends.
    Game,
    /// Manual pause outside a game: resumed on a Resume click or on exit.
    Manual,
    Vram,
    Test,
}

impl Reason {
    pub fn text(self) -> &'static str {
        match self {
            Reason::Game => "game",
            Reason::Manual => "manual",
            Reason::Vram => "vram",
            Reason::Test => "test",
        }
    }
    pub fn from_text(s: &str) -> Option<Reason> {
        Some(match s {
            "game" => Reason::Game,
            "manual" => Reason::Manual,
            "vram" => Reason::Vram,
            "test" => Reason::Test,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    pub original_value: i32,
    pub set_value: i32,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Entry {
    pub exe: String,
    pub group: String,
    /// Changes by Dimension::index (processor, I/O, GPU, memory).
    pub changes: [Option<Change>; 4],
    pub paused: u32,
    /// How many threads the process had suspended before our NtSuspendProcess (written to the journal before
    /// pausing). Restore after a crash calls NtResumeProcess only when more are suspended, otherwise it would release
    /// a thread the process suspended itself (a crash between the journal write and NtSuspendProcess).
    pub threads_before: u32,
    pub reason: Option<Reason>,
    /// Targets the process was last set to (memory only, not in the journal). None = needs setting again (for example
    /// a restore failed and is retried in the next step).
    pub targets: Option<Targets>,
    /// How many restores failed in a row (memory only); after MAX_RESTORE_ATTEMPTS it gives up.
    pub restore_attempts: u8,
}

/// A priority restore that fails with an error other than Gone is retried in every step at most this many times (with measuring
/// once every 2 s about a minute), then an event is recorded and the entry is dropped.
pub const MAX_RESTORE_ATTEMPTS: u8 = 30;

impl Entry {
    pub fn lowered_flag(&self) -> bool {
        self.changes.iter().any(|z| z.is_some())
    }
    pub fn empty_one(&self) -> bool {
        !self.lowered_flag() && self.paused == 0
    }
    pub fn change(&self, r: Dimension) -> Option<Change> {
        self.changes[r.index()]
    }
}

/// Target lowering values; None = this dimension does not change (and if it was lowered, it is restored).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Targets {
    pub cpu: Option<u32>,
    pub io: Option<u32>,
    pub gpu: Option<i32>,
    pub mem: Option<u32>,
}

impl Targets {
    pub const NONE: Targets = Targets { cpu: None, io: None, gpu: None, mem: None };

    pub fn target(&self, r: Dimension) -> Option<i32> {
        match r {
            Dimension::Cpu => self.cpu.map(|v| v as i32),
            Dimension::Io => self.io.map(|v| v as i32),
            Dimension::Gpu => self.gpu,
            Dimension::Mem => self.mem.map(|v| v as i32),
        }
    }
    pub fn with_memory(mut self) -> Targets {
        self.mem = Some(ffi::MEM_LOW);
        self
    }
    pub fn empty(&self) -> bool {
        *self == Targets::NONE
    }
}

/// Present: processor BELOW_NORMAL (not IDLE), I/O Low (not Very Low), GPU
/// BELOW_NORMAL. BELOW_NORMAL on the processor is enough, because the Windows scheduler always prefers threads with a higher priority;
/// IDLE would starve AI even against Windows services and would add nothing for the user's background apps. I/O Very Low is
/// background mode, in which git and cargo of agent jobs stall for minutes and hit command time limits; Low gives
/// priority to the user and does not stop them.
pub const TARGETS_YOU: Targets = Targets { cpu: Some(ffi::BELOW_NORMAL_PRIORITY_CLASS), io: Some(ffi::IO_LOW), gpu: Some(ffi::GPU_BELOW_NORMAL), mem: None };
/// Game: the lowest priority everywhere, nothing pauses by itself.
pub const TARGETS_GAME: Targets = Targets { cpu: Some(ffi::IDLE_PRIORITY_CLASS), io: Some(ffi::IO_VERY_LOW), gpu: Some(ffi::GPU_IDLE), mem: None };

pub trait Writer {
    fn read(&mut self, id: Id, r: Dimension) -> Result<i32, Error>;
    fn write(&mut self, id: Id, r: Dimension, v: i32) -> Result<(), Error>;
    fn pause(&mut self, id: Id) -> Result<(), Error>;
    fn resume(&mut self, id: Id) -> Result<(), Error>;
    /// Is at least one thread of the process suspended? None = unknown (the process disappeared or other creation time).
    fn is_paused(&mut self, id: Id) -> Option<bool>;
    /// (suspended threads, all threads) of a process; None = unknown. Default None (a writer that does not know threads
    /// behaves as before).
    fn threads(&mut self, _id: Id) -> Option<(u32, u32)> {
        None
    }
    /// Full image path of the process (pid and creation time verified); None = unknown. Used to check the hard guard for
    /// journal entries, whose exe name may have been edited.
    fn path(&mut self, _id: Id) -> Option<String> {
        None
    }
    fn stop(&mut self, id: Id) -> Result<(), Error>;
}

/// Writer of the observe mode: every method refuses without any system call (the engine in observe mode never calls it either).
pub struct ObserveWriter;

impl Writer for ObserveWriter {
    fn read(&mut self, _id: Id, _r: Dimension) -> Result<i32, Error> {
        Err(Error::Forbidden)
    }
    fn write(&mut self, _id: Id, _r: Dimension, _v: i32) -> Result<(), Error> {
        Err(Error::Forbidden)
    }
    fn pause(&mut self, _id: Id) -> Result<(), Error> {
        Err(Error::Forbidden)
    }
    fn resume(&mut self, _id: Id) -> Result<(), Error> {
        Err(Error::Forbidden)
    }
    fn is_paused(&mut self, _id: Id) -> Option<bool> {
        None
    }
    fn stop(&mut self, _id: Id) -> Result<(), Error> {
        Err(Error::Forbidden)
    }
}

/// PC lock slot held by yieldwren, in the journal for restore after a crash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotEntry {
    pub file: PathBuf,
    pub pid: u32,
    /// EPOCH that is in the file (and the previous one, until the refresh completes).
    pub epoch: u64,
    pub epoch_before: u64,
    /// Note in the slot (only a slot with exactly this note is deleted as ours).
    pub note: String,
}

/// For how many steps (with measuring once every 2 s about a minute) "not needed" holds before the process value is read again.
pub const NOT_NEEDED_STEPS: u32 = 30;

pub struct PriorityManager {
    pub entries: BTreeMap<Id, Entry>,
    /// Processes for which lowering to the given targets was tried and was not needed (or not possible): do not try again for at most
    /// NOT_NEEDED_STEPS steps (the second number = how many times it was skipped). Then the value is read again, so a process
    /// that raised its own priority does not stay unchanged in the same mode.
    not_needed: BTreeMap<Id, (Targets, u32)>,
    pub lock_slots: Vec<SlotEntry>,
    pub journal: Option<PathBuf>,
    pub journal_error: Option<Msg>,
    /// The configured locks folder: a slot from the journal is released only when its file is in this folder (None = no
    /// slot from the journal is touched).
    pub slots_dir: Option<PathBuf>,
    /// Recent events (without command lines, only exe and pid).
    pub events: VecDeque<String>,
}

impl PriorityManager {
    pub fn new(journal: Option<PathBuf>) -> Self {
        PriorityManager {
            entries: BTreeMap::new(),
            not_needed: BTreeMap::new(),
            lock_slots: Vec::new(),
            journal,
            journal_error: None,
            slots_dir: None,
            events: VecDeque::new(),
        }
    }

    pub fn event(&mut self, s: String) {
        if self.events.len() >= 64 {
            self.events.pop_front();
        }
        self.events.push_back(s);
    }

    /// Writes the journal (all entries with a change and the slots). false = the write failed and the caller must not change the process.
    pub fn save(&mut self) -> bool {
        let Some(c) = self.journal.clone() else { return true };
        match super::journal::save(&c, &self.entries, &self.lock_slots) {
            Ok(()) => {
                self.journal_error = None;
                true
            }
            Err(e) => {
                self.journal_error = Some(Msg::JournalWrite(e.to_string()));
                false
            }
        }
    }

    pub fn lowered_flag(&self, id: Id) -> bool {
        self.entries.get(&id).is_some_and(|z| z.lowered_flag())
    }

    pub fn paused_flag(&self, id: Id) -> bool {
        self.entries.get(&id).is_some_and(|z| z.paused > 0)
    }

    pub fn paused(&self) -> Vec<Id> {
        self.entries.iter().filter(|(_, z)| z.paused > 0).map(|(k, _)| *k).collect()
    }

    pub fn lowered(&self) -> Vec<Id> {
        self.entries.iter().filter(|(_, z)| z.lowered_flag()).map(|(k, _)| *k).collect()
    }

    /// Sets the process to the targets (lowers, lowers more, raises back up to the original value or restores). Returns true if
    /// anything was written. Targets::NONE = restore everything.
    pub fn adjust(&mut self, z: &mut dyn Writer, id: Id, exe: &str, group: &str, targets: Targets) -> bool {
        let rec = self.entries.get(&id).cloned();
        match &rec {
            Some(r) if r.targets == Some(targets) => return false,
            Some(r) if !r.lowered_flag() && targets.empty() => return false,
            None if targets.empty() => return false,
            None => {
                if let Some((c, n)) = self.not_needed.get_mut(&id) {
                    if *c == targets && *n < NOT_NEEDED_STEPS {
                        *n += 1;
                        return false;
                    }
                }
            }
            _ => {}
        }
        let rec = rec.unwrap_or_default();
        // Plan: (dimension, current, new value, original) for each dimension to be written.
        let mut plan: Vec<(Dimension, i32, i32, i32)> = Vec::new();
        let mut fresh = rec.clone();
        if fresh.exe.is_empty() {
            fresh.exe = exe.into();
            fresh.group = group.into();
        }
        // Something failed (read or restore): the entry stays and is retried in the next step.
        let mut incomplete = false;
        for r in DIMENSIONS {
            let old_one = rec.change(r);
            let target = targets.target(r);
            if old_one.is_none() && target.is_none() {
                continue;
            }
            let cur = match z.read(id, r) {
                Ok(v) => v,
                Err(Error::Gone) => {
                    self.forget(id);
                    return false;
                }
                Err(_) => {
                    incomplete |= old_one.is_some();
                    continue;
                }
            };
            match old_one {
                Some(zm) if cur != zm.set_value => {
                    self.event(format!("{} ({}): {} was changed by someone else meanwhile, keeping their value", rec.exe, id.0, r.title_text()));
                    fresh.changes[r.index()] = None;
                }
                Some(zm) => match target {
                    Some(t) if r.rank(t) < r.rank(zm.original_value) => {
                        if t != cur {
                            plan.push((r, cur, t, zm.original_value));
                            fresh.changes[r.index()] = Some(Change { original_value: zm.original_value, set_value: t });
                        }
                    }
                    // The target is not below the original value or there is none: restore exactly the original (the journal keeps the old
                    // entry until the write is done).
                    _ => plan.push((r, cur, zm.original_value, zm.original_value)),
                },
                None => {
                    if let Some(t) = target {
                        if r.lowerable(cur) && r.rank(t) < r.rank(cur) {
                            plan.push((r, cur, t, cur));
                            fresh.changes[r.index()] = Some(Change { original_value: cur, set_value: t });
                        }
                    }
                }
            }
        }
        if plan.is_empty() {
            fresh.targets = (!incomplete).then_some(targets);
            if fresh.empty_one() {
                self.entries.remove(&id);
                self.not_needed.insert(id, (targets, 0));
            } else {
                self.entries.insert(id, fresh);
            }
            self.save();
            return false;
        }
        // Journal first: lowered dimensions with the original value, restored ones still with the old entry.
        let mut before_value = fresh.clone();
        for &(r, _, _, _) in &plan {
            if before_value.changes[r.index()].is_none() {
                before_value.changes[r.index()] = rec.change(r);
            }
        }
        let original = self.entries.insert(id, before_value);
        if !self.save() {
            match original {
                Some(p) => self.entries.insert(id, p),
                None => self.entries.remove(&id),
            };
            return false;
        }
        let mut written = false;
        let name = fresh.exe.clone();
        for (r, _cur, value, original_value) in plan {
            let restoring = value == original_value;
            let ok = z.write(id, r, value);
            let back = z.read(id, r);
            if ok == Err(Error::Gone) || back == Err(Error::Gone) {
                self.forget(id);
                self.save();
                return false;
            }
            match (ok, back) {
                (Ok(()), Ok(v)) if v == value => {
                    written = true;
                    fresh.changes[r.index()] = if restoring { None } else { Some(Change { original_value, set_value: v }) };
                }
                (Ok(()), Ok(v)) => {
                    // Windows accepted another value (e.g. a class without rights): we remember the real one, so it is restored correctly.
                    written = true;
                    fresh.changes[r.index()] = if v == original_value || restoring { None } else { Some(Change { original_value, set_value: v }) };
                }
                (Err(e), _) | (_, Err(e)) => {
                    if restoring {
                        let attempt = rec.restore_attempts.saturating_add(1);
                        if attempt >= MAX_RESTORE_ATTEMPTS {
                            self.event(format!("{name} ({}): {} could not be restored on attempt {attempt} ({e:?}), giving up", id.0, r.title_text()));
                            fresh.changes[r.index()] = None;
                        } else {
                            if attempt == 1 {
                                self.event(format!("{name} ({}): {} could not be restored ({e:?}), will retry", id.0, r.title_text()));
                            }
                            // The process still has our value: the entry with the original stays in memory and in the journal.
                            fresh.changes[r.index()] = rec.change(r);
                            incomplete = true;
                        }
                    } else {
                        // Lowering refused: if the entry has an older lowering, it stays (the process still has that value).
                        fresh.changes[r.index()] = rec.change(r);
                    }
                }
            }
        }
        fresh.targets = (!incomplete).then_some(targets);
        fresh.restore_attempts = if incomplete { rec.restore_attempts.saturating_add(1) } else { 0 };
        if fresh.empty_one() {
            self.entries.remove(&id);
            if !targets.empty() {
                self.not_needed.insert(id, (targets, 0));
            }
        } else {
            self.entries.insert(id, fresh);
        }
        self.save();
        written
    }

    fn forget(&mut self, id: Id) {
        self.entries.remove(&id);
        self.not_needed.remove(&id);
    }

    /// Restores the original priorities of a process (if nobody changed them meanwhile). true = something was really written.
    pub fn restore(&mut self, z: &mut dyn Writer, id: Id) -> bool {
        self.not_needed.remove(&id);
        let (exe, group) = match self.entries.get(&id) {
            Some(r) => (r.exe.clone(), r.group.clone()),
            None => return false,
        };
        self.adjust(z, id, &exe, &group, Targets::NONE)
    }

    /// Pauses a process (one own pause, only on a manual click). The journal is written before NtSuspendProcess.
    pub fn pause(&mut self, z: &mut dyn Writer, id: Id, exe: &str, group: &str, reason: Reason) -> bool {
        if self.paused_flag(id) {
            return false;
        }
        // Threads suspended before (by the process itself or another program): the count goes to the journal.
        let before = z.threads(id);
        if let Some((p, n)) = before {
            if n > 0 && p >= n {
                self.event(format!("{exe} ({}): already suspended by another program, not pausing", id.0));
                return false;
            }
        }
        let fresh = !self.entries.contains_key(&id);
        {
            let rec = self.entries.entry(id).or_default();
            if fresh {
                rec.exe = exe.into();
                rec.group = group.into();
            }
            rec.paused = 1;
            rec.threads_before = before.map(|x| x.0).unwrap_or(0);
            rec.reason = Some(reason);
        }
        let restore_back = |s: &mut PriorityManager| {
            if let Some(r) = s.entries.get_mut(&id) {
                r.paused = 0;
                r.threads_before = 0;
                r.reason = None;
                if r.empty_one() {
                    s.entries.remove(&id);
                }
            }
        };
        if !self.save() {
            restore_back(self);
            return false;
        }
        match z.pause(id) {
            Ok(()) => true,
            Err(e) => {
                if e != Error::Gone {
                    self.event(format!("{exe} ({}): pause refused ({e:?})", id.0));
                }
                restore_back(self);
                if e == Error::Gone {
                    self.forget(id);
                }
                self.save();
                false
            }
        }
    }

    /// Undoes exactly as many pauses as we made. After each NtResumeProcess the journal is rewritten at once.
    /// true = at least one resume was really done.
    pub fn resume(&mut self, z: &mut dyn Writer, id: Id) -> bool {
        let mut restored_ok = false;
        loop {
            let Some(rec) = self.entries.get(&id) else { return restored_ok };
            if rec.paused == 0 {
                break;
            }
            let exe = rec.exe.clone();
            match z.resume(id) {
                Ok(()) => {
                    restored_ok = true;
                    let r = self.entries.get_mut(&id).unwrap();
                    r.paused -= 1;
                    if r.paused == 0 {
                        r.reason = None;
                        r.threads_before = 0;
                    }
                    self.save();
                }
                Err(Error::Gone) => {
                    self.forget(id);
                    self.save();
                    return restored_ok;
                }
                Err(e) => {
                    self.event(format!("{exe} ({}): resume failed ({e:?}), will retry", id.0));
                    return restored_ok;
                }
            }
        }
        if self.entries.get(&id).is_some_and(|r| r.empty_one()) {
            self.entries.remove(&id);
            self.save();
        }
        restored_ok
    }

    /// Resumes the paused ones with the given reason (a game end resumes the pauses made during the game).
    pub fn resume_reason(&mut self, z: &mut dyn Writer, reason: Reason) {
        let ids: Vec<Id> = self.entries.iter().filter(|(_, r)| r.paused > 0 && r.reason == Some(reason)).map(|(k, _)| *k).collect();
        for id in ids {
            self.resume(z, id);
        }
    }

    /// Restores everything (paused and priorities). On exit and after a crash. Slots are released by the caller (lock_slots.rs). Returns
    /// the number of processes into which something was really written.
    pub fn restore_all(&mut self, z: &mut dyn Writer) -> usize {
        let ids: Vec<Id> = self.entries.keys().copied().collect();
        let mut n = 0;
        for id in ids {
            let p = self.resume(z, id);
            let v = self.restore(z, id);
            n += (p || v) as usize;
        }
        self.not_needed.clear();
        self.save();
        n
    }

    /// Restores only lowered priorities (leaves pauses).
    pub fn restore_priorities(&mut self, z: &mut dyn Writer) {
        for id in self.lowered() {
            self.restore(z, id);
        }
        self.not_needed.clear();
    }

    /// Removes entries of processes that really ended (without writing to processes). An empty sample (NtQuerySystemInformation
    /// failed) purges nothing. The entry of a process missing from the sample is dropped only when the writer finds it
    /// gone on opening (pid and creation time); otherwise it stays, so a pause or priority is never lost.
    pub fn purge(&mut self, z: &mut dyn Writer, live: &std::collections::HashSet<Id>) {
        if live.is_empty() {
            return;
        }
        self.not_needed.retain(|k, _| live.contains(k));
        let missing: Vec<Id> = self.entries.keys().filter(|k| !live.contains(k)).copied().collect();
        let mut change = false;
        for id in missing {
            if z.read(id, Dimension::Cpu) == Err(Error::Gone) {
                self.entries.remove(&id);
                change = true;
            }
        }
        if change {
            self.save();
        }
    }

    /// Loads the journal (after a crash or at startup) and restores everything from it: priorities, own pauses and lock slots
    /// with the old PID. Idempotent: a process in which no thread is suspended any more is not resumed again
    /// (one suspended thread is enough to resume it); a process with another creation time does not change; a slot is deleted
    /// only when it holds exactly what yieldwren wrote. An invalid journal item is skipped, the rest is
    /// restored. Returns the number of processes and slots that really changed (not the number of loaded entries).
    pub fn restore_from_journal(&mut self, z: &mut dyn Writer) -> usize {
        let Some(c) = self.journal.clone() else { return 0 };
        let old = match super::journal::load(&c) {
            Ok(Some(m)) => m,
            Ok(None) => return 0,
            Err(e) => {
                self.journal_error = Some(e);
                return 0;
            }
        };
        let bad_sentence = (old.bad > 0).then(|| {
            let _ = std::fs::copy(&c, c.with_file_name("journal.corrupt.json"));
            Msg::JournalSkipped(old.bad)
        });
        let mut n = 0;
        for (id, mut rec) in old.processes {
            if self.entries.contains_key(&id) {
                continue;
            }
            // The journal may have been edited by hand: the hard guard decides by the real path of the process, never by the
            // exe name in the journal. yieldwren never changes a Never process and never pauses a NoPause one.
            match journal_guard(z, id) {
                Protection::Never => {
                    self.event(format!("{} ({}): protected, the journal entry is skipped", rec.exe, id.0));
                    continue;
                }
                Protection::NoPause if rec.paused > 0 => {
                    self.event(format!("{} ({}): never paused by yieldwren, the pause in the journal is skipped", rec.exe, id.0));
                    rec.paused = 0;
                    rec.threads_before = 0;
                }
                _ => {}
            }
            // Paused per the journal, but no more threads are suspended than before our pause (a crash between
            // the journal write and NtSuspendProcess, or it runs already): NtResumeProcess would release a thread the process
            // suspended itself.
            if rec.paused > 0 {
                let already_running = match z.threads(id) {
                    Some((now, _)) => now <= rec.threads_before,
                    None => z.is_paused(id) == Some(false),
                };
                if already_running {
                    self.event(format!("{} ({}): paused per the journal, but not suspended more than before, not resuming again", rec.exe, id.0));
                    rec.paused = 0;
                    rec.threads_before = 0;
                }
            }
            if !rec.empty_one() {
                self.entries.insert(id, rec);
            }
        }
        for s in old.lock_slots {
            if s.pid == ffi::my_pid() && self.lock_slots.iter().any(|x| x.file == s.file) {
                continue;
            }
            if !in_folder(&s.file, self.slots_dir.as_deref()) {
                self.event(format!("slot {} from the journal is not in the configured locks folder, left alone", s.file.display()));
                continue;
            }
            if super::lock_slots::free_entry(&s) {
                n += 1;
            }
        }
        n += self.restore_all(z);
        // Only after the journal write (a successful write clears the journal error sentence).
        if bad_sentence.is_some() {
            self.journal_error = bad_sentence;
        }
        n
    }
}

/// Is `file` directly in `dir` (case, the separator style and a final separator do not matter)? No folder = no.
fn in_folder(file: &std::path::Path, dir: Option<&std::path::Path>) -> bool {
    let norm = |p: &std::path::Path| p.to_string_lossy().to_lowercase().replace('/', "\\").trim_end_matches('\\').to_string();
    match (dir, file.parent()) {
        (Some(d), Some(parent)) => norm(parent) == norm(d),
        _ => false,
    }
}

/// Hard guard for a journal entry: pid 0, 4 and our own are Never; otherwise `protect()` with the real path and the exe name
/// taken from that path. An unknown path (the writer cannot tell) leaves the entry to the writer, which opens the process with
/// pid and creation time verified and fails for a process it may not open.
fn journal_guard(z: &mut dyn Writer, id: Id) -> Protection {
    if id.0 == 0 || id.0 == 4 || id.0 == ffi::my_pid() {
        return Protection::Never;
    }
    let Some(path) = z.path(id).map(|p| p.to_lowercase().replace('/', "\\")) else { return Protection::Free };
    let exe = path.rsplit('\\').next().unwrap_or("").to_string();
    super::rules::protect(id.0, &exe, Some(&path), &[], ffi::my_pid())
}

// ---------------------------------------------------------------- real writer (Windows)

/// Is the process a test process (real writes are allowed only on it during tests)? exe lowercase, path lowercase.
pub fn is_test(exe: &str, path: &str) -> bool {
    exe == "yieldwren-testload.exe" || (exe == "ping.exe" && path.starts_with(&super::test_prefix()))
}

/// Is process `id` a descendant of one of `roots` (pure logic)? `processes` = (pid, parent, creation time) from the process
/// list. A parent counts only when it was created before the child (reused pid = the chain ends).
pub fn is_descendant(processes: &[(u32, u32, u64)], id: Id, roots: &[Id]) -> bool {
    let map: std::collections::HashMap<u32, (u32, u64)> = processes.iter().map(|&(p, r, v)| (p, (r, v))).collect();
    let mut cur = id;
    for _ in 0..64 {
        let Some(&(ppid, created)) = map.get(&cur.0) else { return false };
        if created != cur.1 || ppid == cur.0 {
            return false;
        }
        let Some(&(_, created_r)) = map.get(&ppid) else { return false };
        if created_r > created {
            return false;
        }
        let parent = (ppid, created_r);
        if roots.contains(&parent) {
            return true;
        }
        cur = parent;
    }
    false
}

pub struct RealWriter {
    /// Write only to test processes (YIELDWREN_TEST_ONLY, the test write mode).
    pub test_only: bool,
    /// Extra allowed (pid, creation time) for the test write mode (ping from System32 started by the caller).
    pub allowed: Vec<Id>,
    /// In test mode writes go only to descendants of these processes: this process and its parent (the test script that
    /// started the engine and the test processes). Test processes of another run have another parent and do not change.
    pub roots: Vec<Id>,
}

impl RealWriter {
    pub fn new(test_only: bool) -> Self {
        let roots = if test_only { test_roots() } else { Vec::new() };
        RealWriter { test_only, allowed: Vec::new(), roots }
    }

    fn open(&self, id: Id, rights: u32, write: bool) -> Result<ffi::Handle, Error> {
        let h = ffi::open_verified(id.0, id.1, rights)?;
        if write && self.test_only && !self.allowed.contains(&id) {
            let c = ffi::process_path(&h).unwrap_or_default().to_lowercase();
            let exe = c.rsplit('\\').next().unwrap_or("").to_string();
            if !is_test(&exe, &c) {
                return Err(Error::Forbidden);
            }
            let processes: Vec<(u32, u32, u64)> = ffi::ProcessCollector::new().take().iter().map(|p| (p.pid, p.ppid, p.created)).collect();
            if !is_descendant(&processes, id, &self.roots) {
                return Err(Error::Forbidden);
            }
        }
        Ok(h)
    }
}

/// (pid, creation time) of this process and of its parent.
fn test_roots() -> Vec<Id> {
    let ja = ffi::my_pid();
    let all = ffi::ProcessCollector::new().take();
    let mut k = Vec::new();
    if let Some(m) = all.iter().find(|p| p.pid == ja) {
        k.push((m.pid, m.created));
        if let Some(r) = all.iter().find(|p| p.pid == m.ppid && p.created <= m.created) {
            k.push((r.pid, r.created));
        }
    }
    k
}

impl Writer for RealWriter {
    fn path(&mut self, id: Id) -> Option<String> {
        ffi::process_path(&self.open(id, ffi::PROCESS_QUERY_LIMITED_INFORMATION, false).ok()?)
    }
    fn read(&mut self, id: Id, r: Dimension) -> Result<i32, Error> {
        match r {
            Dimension::Cpu => ffi::cpu_priority(&self.open(id, ffi::PROCESS_QUERY_LIMITED_INFORMATION, false)?).map(|v| v as i32),
            Dimension::Io => ffi::io_priority(&self.open(id, ffi::PROCESS_QUERY_INFORMATION, false)?).map(|v| v as i32),
            // D3DKMTGetProcessSchedulingPriorityClass also wants PROCESS_SET_INFORMATION (with PROCESS_QUERY_INFORMATION
            // alone it returns STATUS_ACCESS_DENIED, measured on our own ping); the handle is used only for reading.
            Dimension::Gpu => ffi::gpu_priority(&self.open(id, ffi::PROCESS_QUERY_INFORMATION | ffi::PROCESS_SET_INFORMATION, false)?),
            Dimension::Mem => ffi::memory_priority(&self.open(id, ffi::PROCESS_QUERY_LIMITED_INFORMATION, false)?).map(|v| v as i32),
        }
    }
    fn write(&mut self, id: Id, r: Dimension, v: i32) -> Result<(), Error> {
        match r {
            Dimension::Cpu => ffi::set_cpu_priority(&self.open(id, ffi::PROCESS_SET_INFORMATION, true)?, v as u32),
            Dimension::Io => ffi::set_io_priority(&self.open(id, ffi::PROCESS_SET_INFORMATION, true)?, v as u32),
            Dimension::Gpu => ffi::set_gpu_priority(&self.open(id, ffi::PROCESS_SET_INFORMATION | ffi::PROCESS_QUERY_INFORMATION, true)?, v),
            Dimension::Mem => ffi::set_memory_priority(&self.open(id, ffi::PROCESS_SET_INFORMATION, true)?, v as u32),
        }
    }
    fn pause(&mut self, id: Id) -> Result<(), Error> {
        ffi::pause(&self.open(id, ffi::PROCESS_SUSPEND_RESUME, true)?)
    }
    fn resume(&mut self, id: Id) -> Result<(), Error> {
        ffi::resume(&self.open(id, ffi::PROCESS_SUSPEND_RESUME, true)?)
    }
    fn is_paused(&mut self, id: Id) -> Option<bool> {
        ffi::open_verified(id.0, id.1, 0).ok()?;
        let mut collect = ffi::ProcessCollector::new();
        // At least one suspended thread (not "all"): a thread added from outside must not defeat the restore.
        collect.take().into_iter().find(|p| p.pid == id.0 && p.created == id.1).map(|p| p.paused_threads > 0)
    }
    fn threads(&mut self, id: Id) -> Option<(u32, u32)> {
        ffi::open_verified(id.0, id.1, 0).ok()?;
        let mut collect = ffi::ProcessCollector::new();
        collect.take().into_iter().find(|p| p.pid == id.0 && p.created == id.1).map(|p| (p.paused_threads, p.threads_n))
    }
    fn stop(&mut self, id: Id) -> Result<(), Error> {
        ffi::end_process(&self.open(id, ffi::PROCESS_TERMINATE, true)?)
    }
}

// ---------------------------------------------------------------- one writer at a time

/// Write lock: the engine thread holds it during each batch of writes. The emergency restore (panic hook, Ctrl+C) first
/// tries to take it, so two threads never change the same process at once.
pub static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
static OWNER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub struct WriteGuard<'a> {
    _g: std::sync::MutexGuard<'a, ()>,
}

impl Drop for WriteGuard<'_> {
    fn drop(&mut self) {
        OWNER.store(0, std::sync::atomic::Ordering::SeqCst);
    }
}

pub fn lock_write() -> WriteGuard<'static> {
    let g = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    OWNER.store(ffi::my_thread(), std::sync::atomic::Ordering::SeqCst);
    WriteGuard { _g: g }
}

/// Emergency restore from the journal (panic hook, Ctrl+C, console close, --restore). If this same thread holds the lock (panic
/// during a write), it continues without it; otherwise it waits at most 3 s and without the lock changes nothing (the next start restores).
pub fn emergency_restore() -> usize {
    use std::sync::atomic::Ordering;
    let ja = ffi::my_thread();
    let _g = if OWNER.load(Ordering::SeqCst) == ja {
        None
    } else {
        let mut g = None;
        for _ in 0..60 {
            match WRITE.try_lock() {
                Ok(x) => {
                    g = Some(x);
                    break;
                }
                Err(std::sync::TryLockError::Poisoned(p)) => {
                    g = Some(p.into_inner());
                    break;
                }
                Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(50)),
            }
        }
        if g.is_none() {
            // The engine thread holds the write lock for more than 3 s: two threads must never write at once, so nothing
            // changes now; the journal stays and the next start restores it.
            return 0;
        }
        g
    };
    let mut s = PriorityManager::new(super::journal_path());
    let c = crate::config::read_only(super::config_path().as_deref());
    s.slots_dir = super::lock_slots::folder(c.lock_slots.dir.as_deref(), super::test_only());
    let mut z = RealWriter::new(super::test_only());
    s.restore_from_journal(&mut z)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Fake backend: processes (pid -> creation time, priorities, pause count) and a log of calls.
    #[derive(Default)]
    pub struct FakeWriter {
        pub processes: HashMap<u32, FakeProcess>,
        pub calls: Vec<String>,
        pub refuse_write: bool,
        /// Image paths the fake knows (pid -> path); others are unknown.
        pub paths: HashMap<u32, String>,
    }

    #[derive(Clone, Debug)]
    pub struct FakeProcess {
        pub created: u64,
        pub cpu: u32,
        pub io: u32,
        pub gpu: i32,
        pub mem: u32,
        pub paused: u32,
        pub ended: bool,
        /// Threads the process suspended itself (out of 4 threads).
        pub own_threads: u32,
    }

    impl FakeWriter {
        pub fn add(&mut self, pid: u32, created: u64) {
            self.processes
                .insert(pid, FakeProcess { created, cpu: ffi::NORMAL_PRIORITY_CLASS, io: 2, gpu: 2, mem: 5, paused: 0, ended: false, own_threads: 0 });
        }
        fn p(&mut self, id: Id) -> Result<&mut FakeProcess, Error> {
            match self.processes.get_mut(&id.0) {
                Some(p) if p.created == id.1 && !p.ended => Ok(p),
                _ => Err(Error::Gone),
            }
        }
        pub fn values(&self, pid: u32) -> (u32, u32, i32, u32) {
            let p = &self.processes[&pid];
            (p.cpu, p.io, p.gpu, p.mem)
        }
    }

    impl Writer for FakeWriter {
        fn read(&mut self, id: Id, r: Dimension) -> Result<i32, Error> {
            let p = self.p(id)?;
            Ok(match r {
                Dimension::Cpu => p.cpu as i32,
                Dimension::Io => p.io as i32,
                Dimension::Gpu => p.gpu,
                Dimension::Mem => p.mem as i32,
            })
        }
        fn write(&mut self, id: Id, r: Dimension, v: i32) -> Result<(), Error> {
            if self.refuse_write {
                return Err(Error::Refused(5));
            }
            // Like the real writer: first verify (pid, creation time), only then write and log the call.
            let p = self.p(id)?;
            match r {
                Dimension::Cpu => p.cpu = v as u32,
                Dimension::Io => p.io = v as u32,
                Dimension::Gpu => p.gpu = v,
                Dimension::Mem => p.mem = v as u32,
            }
            self.calls.push(format!("{} {} {v:#x}", r.key(), id.0));
            Ok(())
        }
        fn pause(&mut self, id: Id) -> Result<(), Error> {
            if self.refuse_write {
                return Err(Error::Refused(5));
            }
            self.p(id)?.paused += 1;
            self.calls.push(format!("pause {}", id.0));
            Ok(())
        }
        fn resume(&mut self, id: Id) -> Result<(), Error> {
            let p = self.p(id)?;
            // Like NtResumeProcess: lowers the suspend count of each thread, so without our pause it also releases
            // a thread the process suspended itself.
            if p.paused > 0 {
                p.paused -= 1;
            } else {
                p.own_threads = p.own_threads.saturating_sub(1);
            }
            self.calls.push(format!("resume {}", id.0));
            Ok(())
        }
        fn is_paused(&mut self, id: Id) -> Option<bool> {
            self.p(id).ok().map(|p| p.paused > 0 || p.own_threads > 0)
        }
        fn threads(&mut self, id: Id) -> Option<(u32, u32)> {
            self.p(id).ok().map(|p| (if p.paused > 0 { 4 } else { p.own_threads.min(4) }, 4))
        }
        fn path(&mut self, id: Id) -> Option<String> {
            self.p(id).ok()?;
            self.paths.get(&id.0).cloned()
        }
        fn stop(&mut self, id: Id) -> Result<(), Error> {
            self.p(id)?.ended = true;
            self.calls.push(format!("end {}", id.0));
            Ok(())
        }
    }

    fn journal(name: &str) -> PathBuf {
        crate::config::test_dir(name).join("journal.json")
    }

    #[test]
    fn lowering_and_exact_restore() {
        let mut f = FakeWriter::default();
        f.add(10, 111);
        f.processes.get_mut(&10).unwrap().cpu = ffi::ABOVE_NORMAL_PRIORITY_CLASS;
        let mut s = PriorityManager::new(Some(journal("manager-restore")));
        assert!(s.adjust(&mut f, (10, 111), "ffmpeg.exe", "render", TARGETS_YOU.with_memory()));
        assert_eq!(f.values(10), (ffi::BELOW_NORMAL_PRIORITY_CLASS, ffi::IO_LOW, ffi::GPU_BELOW_NORMAL, ffi::MEM_LOW));
        assert!(!s.adjust(&mut f, (10, 111), "ffmpeg.exe", "render", TARGETS_YOU.with_memory()), "nothing the second time");
        s.restore(&mut f, (10, 111));
        assert_eq!(f.values(10), (ffi::ABOVE_NORMAL_PRIORITY_CLASS, 2, 2, 5), "exactly the original (Above normal, not Normal)");
        assert!(s.entries.is_empty());
    }

    #[test]
    fn game_lowers_more_and_return_restores_original() {
        let mut f = FakeWriter::default();
        f.add(10, 1);
        let mut s = PriorityManager::new(None);
        s.adjust(&mut f, (10, 1), "ffmpeg.exe", "render", TARGETS_YOU);
        s.adjust(&mut f, (10, 1), "ffmpeg.exe", "render", TARGETS_GAME);
        assert_eq!(f.values(10), (ffi::IDLE_PRIORITY_CLASS, ffi::IO_VERY_LOW, ffi::GPU_IDLE, 5));
        assert_eq!(
            s.entries[&(10, 1)].change(Dimension::Cpu),
            Some(Change { original_value: ffi::NORMAL_PRIORITY_CLASS as i32, set_value: ffi::IDLE_PRIORITY_CLASS as i32 }),
            "the original stays from the first lowering"
        );
        // Game end, user at the PC: back to Below normal, not Normal.
        s.adjust(&mut f, (10, 1), "ffmpeg.exe", "render", TARGETS_YOU);
        assert_eq!(f.values(10), (ffi::BELOW_NORMAL_PRIORITY_CLASS, ffi::IO_LOW, ffi::GPU_BELOW_NORMAL, 5));
        // The user left: everything exactly original.
        s.restore_priorities(&mut f);
        assert_eq!(f.values(10), (ffi::NORMAL_PRIORITY_CLASS, 2, 2, 5));
        assert!(s.entries.is_empty());
    }

    #[test]
    fn job_below_normal_from_script_goes_idle_in_game_and_back_to_below() {
        let mut f = FakeWriter::default();
        f.add(12, 1);
        f.processes.get_mut(&12).unwrap().cpu = ffi::BELOW_NORMAL_PRIORITY_CLASS;
        let mut s = PriorityManager::new(None);
        assert!(s.adjust(&mut f, (12, 1), "claude.exe", "agents", TARGETS_YOU));
        assert!(s.entries[&(12, 1)].change(Dimension::Cpu).is_none(), "Below normal set by the user is not changed");
        s.adjust(&mut f, (12, 1), "claude.exe", "agents", TARGETS_GAME);
        assert_eq!(f.processes[&12].cpu, ffi::IDLE_PRIORITY_CLASS);
        s.restore_priorities(&mut f);
        assert_eq!(f.processes[&12].cpu, ffi::BELOW_NORMAL_PRIORITY_CLASS, "back to the value another tool set");
    }

    #[test]
    fn idle_and_high_not_changed() {
        let mut f = FakeWriter::default();
        f.add(10, 1);
        f.processes.get_mut(&10).unwrap().cpu = ffi::IDLE_PRIORITY_CLASS;
        f.processes.get_mut(&10).unwrap().io = 0;
        f.processes.get_mut(&10).unwrap().gpu = 0;
        f.add(11, 1);
        f.processes.get_mut(&11).unwrap().cpu = ffi::HIGH_PRIORITY_CLASS;
        f.processes.get_mut(&11).unwrap().io = 3;
        let mut s = PriorityManager::new(None);
        assert!(!s.adjust(&mut f, (10, 1), "a.exe", "render", TARGETS_YOU), "Idle is not raised to Below normal");
        assert_eq!(f.processes[&10].cpu, ffi::IDLE_PRIORITY_CLASS);
        assert!(s.adjust(&mut f, (11, 1), "b.exe", "render", TARGETS_YOU));
        assert_eq!(f.processes[&11].cpu, ffi::HIGH_PRIORITY_CLASS, "High is left alone");
        assert_eq!(f.processes[&11].io, 3, "I/O High is left alone");
        assert_eq!(f.processes[&11].gpu, ffi::GPU_BELOW_NORMAL);
        f.calls.clear();
        assert!(!s.adjust(&mut f, (10, 1), "a.exe", "render", TARGETS_YOU), "not needed: the second attempt reads and writes nothing");
        assert!(f.calls.is_empty());
    }

    #[test]
    fn process_under_target_that_raises_priority_is_lowered() {
        // Regression: a process with an inherited Below normal was remembered as "not needed" and when it raised its own priority to
        // Normal, it was never changed again in the same mode.
        let mut f = FakeWriter::default();
        f.add(10, 1);
        f.processes.get_mut(&10).unwrap().cpu = ffi::BELOW_NORMAL_PRIORITY_CLASS;
        f.processes.get_mut(&10).unwrap().io = 1;
        f.processes.get_mut(&10).unwrap().gpu = ffi::GPU_BELOW_NORMAL;
        let mut s = PriorityManager::new(None);
        assert!(!s.adjust(&mut f, (10, 1), "a.exe", "render", TARGETS_YOU), "already at the target");
        // The process raised its own priority.
        f.processes.get_mut(&10).unwrap().cpu = ffi::NORMAL_PRIORITY_CLASS;
        let mut lowered_in_step = None;
        for step in 1..=NOT_NEEDED_STEPS + 1 {
            s.adjust(&mut f, (10, 1), "a.exe", "render", TARGETS_YOU);
            if f.processes[&10].cpu == ffi::BELOW_NORMAL_PRIORITY_CLASS {
                lowered_in_step = Some(step);
                break;
            }
        }
        assert!(lowered_in_step.is_some(), "lowered again within {} steps", NOT_NEEDED_STEPS + 1);
        // And it returns exactly to the Normal it set itself.
        assert!(s.restore(&mut f, (10, 1)));
        assert_eq!(f.processes[&10].cpu, ffi::NORMAL_PRIORITY_CLASS);
    }

    #[test]
    fn outside_change_is_not_blindly_restored() {
        let mut f = FakeWriter::default();
        f.add(10, 1);
        let mut s = PriorityManager::new(None);
        s.adjust(&mut f, (10, 1), "a.exe", "render", TARGETS_YOU);
        // Someone else (e.g. a job queue) changed the processor to Idle.
        f.processes.get_mut(&10).unwrap().cpu = ffi::IDLE_PRIORITY_CLASS;
        s.restore(&mut f, (10, 1));
        assert_eq!(f.processes[&10].cpu, ffi::IDLE_PRIORITY_CLASS, "jeho hodnota ostala");
        assert_eq!(f.processes[&10].io, 2, "I/O was restored");
        assert!(s.events.iter().any(|u| u.contains("someone else")));
        assert!(s.entries.is_empty());
    }

    #[test]
    fn reused_pid_with_other_creation_time_is_not_changed() {
        let mut f = FakeWriter::default();
        f.add(10, 1);
        let mut s = PriorityManager::new(None);
        s.adjust(&mut f, (10, 1), "a.exe", "render", TARGETS_YOU);
        assert!(s.pause(&mut f, (10, 1), "a.exe", "render", Reason::Manual));
        // The process ended and pid 10 went to a new process.
        f.add(10, 2);
        f.calls.clear();
        s.restore_all(&mut f);
        assert!(f.calls.is_empty(), "nothing was written into a new process with the same pid: {:?}", f.calls);
        assert_eq!((f.processes[&10].cpu, f.processes[&10].paused), (ffi::NORMAL_PRIORITY_CLASS, 0));
        assert!(s.entries.is_empty());
        assert!(!s.adjust(&mut f, (10, 1), "a.exe", "render", TARGETS_YOU));
        assert!(!s.pause(&mut f, (10, 1), "a.exe", "render", Reason::Manual));
        assert!(f.stop((10, 1)).is_err(), "nor an end by the old id");
        assert!(f.calls.is_empty());
    }

    #[test]
    fn pause_journal_before_write_and_exact_count() {
        let mut f = FakeWriter::default();
        f.add(20, 5);
        let d = journal("manager-pause");
        let mut s = PriorityManager::new(Some(d.clone()));
        assert!(s.pause(&mut f, (20, 5), "ffmpeg.exe", "render", Reason::Game));
        assert!(!s.pause(&mut f, (20, 5), "ffmpeg.exe", "render", Reason::Game), "never paused twice");
        assert_eq!(f.processes[&20].paused, 1);
        let m = super::super::journal::load(&d).unwrap().unwrap();
        assert_eq!(m.processes[&(20, 5)].paused, 1, "it is in the journal before it is resumed");
        // Someone else paused the process too: after our resume it stays paused by their pause.
        f.processes.get_mut(&20).unwrap().paused += 1;
        s.resume(&mut f, (20, 5));
        assert_eq!(f.processes[&20].paused, 1, "only our own was resumed");
        s.resume(&mut f, (20, 5));
        assert_eq!(f.processes[&20].paused, 1, "a repeated resume does nothing");
        assert!(super::super::journal::load(&d).unwrap().map(|m| m.processes.is_empty()).unwrap_or(true));
    }

    #[test]
    fn game_end_restores_only_game_pauses() {
        let mut f = FakeWriter::default();
        f.add(1, 1);
        f.add(2, 2);
        let mut s = PriorityManager::new(None);
        s.pause(&mut f, (1, 1), "ffmpeg.exe", "render", Reason::Game);
        s.pause(&mut f, (2, 2), "python.exe", "comfyui", Reason::Manual);
        s.resume_reason(&mut f, Reason::Game);
        assert_eq!((f.processes[&1].paused, f.processes[&2].paused), (0, 1));
    }

    /// An edited journal cannot reach a protected process: the hard guard is checked with the real path at restore, not with
    /// the exe name written in the journal. A Never process is not touched at all, a NoPause one is never resumed.
    #[test]
    fn edited_journal_never_touches_a_protected_process() {
        let d = journal("manager-journal-guard");
        let mut f = FakeWriter::default();
        for (pid, path) in [
            (40, r"C:\Program Files\WindowsApps\Claude_1.0_x64\app\claude.exe"),
            (41, r"C:\Windows\System32\cmd.exe"),
            (42, r"D:\renders\ffmpeg.exe"),
            (43, r"C:\Program Files\Windows Defender Advanced Threat Protection\MsSense.exe"),
        ] {
            f.add(pid, 5);
            let x = f.processes.get_mut(&pid).unwrap();
            x.cpu = ffi::IDLE_PRIORITY_CLASS;
            x.own_threads = 1;
            f.paths.insert(pid, path.into());
        }
        let item = |pid: u32| {
            format!(
                "{{\"pid\": {pid}, \"created\": \"5\", \"exe\": \"ffmpeg.exe\", \"group\": \"renders\", \"cpu\": [32, 64], \"io\": null, \
                 \"gpu\": null, \"mem\": null, \"suspended\": 1, \"threads_before\": 0, \"reason\": \"manual\"}}"
            )
        };
        let items: Vec<String> = [40, 41, 42, 43, 4].iter().map(|&p| item(p)).collect();
        std::fs::write(&d, format!("{{\"version\": 2, \"processes\": [{}], \"slots\": []}}", items.join(", "))).unwrap();
        PriorityManager::new(Some(d.clone())).restore_from_journal(&mut f);
        for pid in [40, 43] {
            assert_eq!(f.processes[&pid].cpu, ffi::IDLE_PRIORITY_CLASS, "{pid}: Never, its priority is not touched");
            assert_eq!(f.processes[&pid].own_threads, 1, "{pid}: Never, not resumed");
        }
        assert_eq!(f.processes[&41].own_threads, 1, "a program from the Windows folder is never resumed from the journal");
        assert_eq!(f.processes[&41].cpu, ffi::NORMAL_PRIORITY_CLASS, "its priority may go back");
        assert_eq!(f.processes[&42].cpu, ffi::NORMAL_PRIORITY_CLASS, "a free process is restored");
        assert!(!f.calls.iter().any(|c| c.ends_with(" 40") || c.ends_with(" 43") || c.contains(" 40 ") || c.contains(" 43 ")), "{:?}", f.calls);
    }

    #[test]
    fn restore_after_crash_and_idempotence() {
        let d = journal("manager-crash");
        let mut f = FakeWriter::default();
        f.add(30, 7);
        f.add(31, 8);
        f.add(32, 9);
        {
            // First instance: lowers and pauses, then "crashes" (restores nothing).
            let mut s = PriorityManager::new(Some(d.clone()));
            s.adjust(&mut f, (30, 7), "ffmpeg.exe", "render", TARGETS_GAME.with_memory());
            s.pause(&mut f, (30, 7), "ffmpeg.exe", "render", Reason::Game);
            s.pause(&mut f, (31, 8), "python.exe", "comfyui", Reason::Game);
            s.pause(&mut f, (32, 9), "x.exe", "render", Reason::Game);
            std::mem::forget(s);
        }
        // Pid 32 ended meanwhile and a new one with the same pid started; 31 was restored by someone else manually.
        f.add(32, 99);
        f.processes.get_mut(&31).unwrap().paused = 0;
        let mut s2 = PriorityManager::new(Some(d.clone()));
        f.calls.clear();
        s2.restore_from_journal(&mut f);
        let p = f.processes[&30].clone();
        assert_eq!((p.cpu, p.io, p.gpu, p.mem, p.paused), (ffi::NORMAL_PRIORITY_CLASS, 2, 2, 5, 0), "original values after a crash");
        assert!(!f.calls.iter().any(|v| v.ends_with(" 31")), "31 was running already: no further resume");
        assert!(!f.calls.iter().any(|v| v.contains(" 32")), "a new process with pid 32 did not change");
        // Next start: the journal is empty, nothing is called (idempotent).
        f.calls.clear();
        PriorityManager::new(Some(d.clone())).restore_from_journal(&mut f);
        assert!(f.calls.is_empty());
    }

    #[test]
    fn without_journal_write_nothing_changes() {
        let mut f = FakeWriter::default();
        f.add(40, 1);
        // Journal into a folder that is really a file: the write fails.
        let d = crate::config::test_dir("manager-bad-journal");
        std::fs::write(d.join("file"), "x").unwrap();
        let mut s = PriorityManager::new(Some(d.join("file").join("journal.json")));
        assert!(!s.pause(&mut f, (40, 1), "a.exe", "render", Reason::Manual));
        assert!(!s.adjust(&mut f, (40, 1), "a.exe", "render", TARGETS_YOU));
        assert!(f.calls.is_empty(), "nothing without a journal: {:?}", f.calls);
        assert!(s.journal_error.is_some());
    }

    #[test]
    fn refused_write_leaves_no_entry() {
        let mut f = FakeWriter { refuse_write: true, ..Default::default() };
        f.add(50, 1);
        let mut s = PriorityManager::new(None);
        assert!(!s.adjust(&mut f, (50, 1), "a.exe", "render", TARGETS_YOU));
        assert!(!s.pause(&mut f, (50, 1), "a.exe", "render", Reason::Manual));
        assert!(s.entries.is_empty());
    }

    #[test]
    fn empty_sample_keeps_paused_process() {
        // Regression: process sampling failed (empty list) and the entry of a paused process disappeared from the journal too.
        let d = journal("manager-empty-sample");
        let mut f = FakeWriter::default();
        f.add(10, 777);
        let mut s = PriorityManager::new(Some(d.clone()));
        assert!(s.pause(&mut f, (10, 777), "ffmpeg.exe", "render", Reason::Manual));
        s.purge(&mut f, &std::collections::HashSet::new());
        assert!(s.paused_flag((10, 777)), "an empty collection cleans nothing");
        // A sample without this process (for example incomplete), but the process lives: the entry stays.
        let other: std::collections::HashSet<Id> = [(99, 1)].into_iter().collect();
        s.purge(&mut f, &other);
        assert!(s.paused_flag((10, 777)), "a process that lives when opened is not forgotten");
        s.restore_all(&mut f);
        assert_eq!(f.processes[&10].paused, 0, "Koniec ho obnovil");
        // The process really ended: the entry is dropped.
        s.pause(&mut f, (10, 777), "ffmpeg.exe", "render", Reason::Manual);
        f.processes.get_mut(&10).unwrap().ended = true;
        s.purge(&mut f, &other);
        assert!(s.entries.is_empty());
        assert!(super::super::journal::load(&d).unwrap().map(|m| m.processes.is_empty()).unwrap_or(true));
    }

    #[test]
    fn failed_restore_is_retried() {
        // Regression: a restore failed with an error other than Gone and the entry was forgotten, the process stayed lowered.
        let d = journal("manager-restore-retry");
        let mut f = FakeWriter::default();
        f.add(10, 1);
        let mut s = PriorityManager::new(Some(d.clone()));
        s.adjust(&mut f, (10, 1), "ffmpeg.exe", "render", TARGETS_GAME);
        f.refuse_write = true;
        s.restore(&mut f, (10, 1));
        assert_eq!(f.processes[&10].cpu, ffi::IDLE_PRIORITY_CLASS, "Windows refused the restore");
        assert!(s.lowered_flag((10, 1)), "the entry with the original value stays");
        assert!(super::super::journal::load(&d).unwrap().unwrap().processes.contains_key(&(10, 1)), "in the journal too");
        // Next step (targets NONE like in step() when away): Windows accepts now.
        f.refuse_write = false;
        assert!(s.adjust(&mut f, (10, 1), "ffmpeg.exe", "render", Targets::NONE));
        assert_eq!(f.values(10), (ffi::NORMAL_PRIORITY_CLASS, 2, 2, 5), "exactly the original");
        assert!(s.entries.is_empty());
        // Attempt limit: after MAX_RESTORE_ATTEMPTS it gives up.
        s.adjust(&mut f, (10, 1), "ffmpeg.exe", "render", TARGETS_GAME);
        f.refuse_write = true;
        for _ in 0..MAX_RESTORE_ATTEMPTS {
            s.adjust(&mut f, (10, 1), "ffmpeg.exe", "render", Targets::NONE);
        }
        assert!(s.entries.is_empty(), "after the attempt limit the entry is dropped");
        assert!(s.events.iter().any(|u| u.contains("giving up")));
    }

    #[test]
    fn restore_counts_only_real_changes() {
        // Regression: --restore printed "1 change restored" although nothing changed.
        let d = journal("manager-restore-count");
        let mut f = FakeWriter::default();
        f.add(10, 1);
        f.add(11, 2);
        {
            let mut s = PriorityManager::new(Some(d.clone()));
            s.adjust(&mut f, (10, 1), "a.exe", "render", TARGETS_YOU);
            s.adjust(&mut f, (11, 2), "b.exe", "render", TARGETS_YOU);
            std::mem::forget(s);
        }
        // 10 was restored meanwhile by someone else (Task Manager) on all dimensions, 11 ended.
        let p = f.processes.get_mut(&10).unwrap();
        (p.cpu, p.io, p.gpu) = (ffi::NORMAL_PRIORITY_CLASS, 2, 2);
        f.processes.get_mut(&11).unwrap().ended = true;
        f.calls.clear();
        assert_eq!(PriorityManager::new(Some(d.clone())).restore_from_journal(&mut f), 0, "nothing was written");
        assert!(f.calls.is_empty());
        // A real change counts.
        let mut s = PriorityManager::new(Some(d.clone()));
        s.adjust(&mut f, (10, 1), "a.exe", "render", TARGETS_YOU);
        std::mem::forget(s);
        assert_eq!(PriorityManager::new(Some(d)).restore_from_journal(&mut f), 1);
        assert_eq!(f.processes[&10].cpu, ffi::NORMAL_PRIORITY_CLASS);
    }

    #[test]
    fn restore_after_crash_even_if_not_all_threads_paused() {
        // Regression: a process with a thread added from outside does not have "all threads suspended". The writer now reports
        // a pause already for one suspended thread (ffi: paused_threads > 0) and the restore resumes it.
        let d = journal("manager-crash-foreign-thread");
        let mut f = FakeWriter::default();
        f.add(30, 7);
        {
            let mut s = PriorityManager::new(Some(d.clone()));
            s.pause(&mut f, (30, 7), "ffmpeg.exe", "render", Reason::Manual);
            std::mem::forget(s);
        }
        assert_eq!(PriorityManager::new(Some(d)).restore_from_journal(&mut f), 1);
        assert_eq!(f.processes[&30].paused, 0);
    }

    #[test]
    fn restore_after_crash_keeps_thread_paused_by_process() {
        // Regression: a crash after the journal write and before NtSuspendProcess; the process has one thread it suspended itself.
        // The restore must not call NtResumeProcess (it would release that thread).
        let d = journal("manager-crash-before-pause");
        let mut f = FakeWriter::default();
        f.add(40, 7);
        f.processes.get_mut(&40).unwrap().own_threads = 1;
        {
            let mut s = PriorityManager::new(Some(d.clone()));
            s.pause(&mut f, (40, 7), "ffmpeg.exe", "render", Reason::Manual);
            assert_eq!(s.entries[&(40, 7)].threads_before, 1, "the journal knows the thread suspended before");
            std::mem::forget(s);
        }
        // Crash before NtSuspendProcess: our pause did not happen.
        f.processes.get_mut(&40).unwrap().paused = 0;
        f.calls.clear();
        PriorityManager::new(Some(d.clone())).restore_from_journal(&mut f);
        assert_eq!(f.processes[&40].own_threads, 1, "a thread the process suspended itself stays suspended");
        assert!(!f.calls.iter().any(|v| v.starts_with("resume")), "resume was not called");
        // Crash after NtSuspendProcess: the restore releases only our pause.
        let d = journal("manager-crash-own-thread-after-pause");
        {
            let mut s = PriorityManager::new(Some(d.clone()));
            assert!(s.pause(&mut f, (40, 7), "ffmpeg.exe", "render", Reason::Manual));
            std::mem::forget(s);
        }
        assert_eq!(PriorityManager::new(Some(d)).restore_from_journal(&mut f), 1);
        assert_eq!((f.processes[&40].paused, f.processes[&40].own_threads), (0, 1));
        // A process that is already fully stopped (paused by another program) is not paused.
        let mut f2 = FakeWriter::default();
        f2.add(41, 7);
        f2.processes.get_mut(&41).unwrap().own_threads = 4;
        let mut s = PriorityManager::new(Some(journal("manager-whole-stopped")));
        assert!(!s.pause(&mut f2, (41, 7), "ffmpeg.exe", "render", Reason::Manual));
        assert!(!f2.calls.iter().any(|v| v.starts_with("pause")));
    }

    #[test]
    fn test_mode_only_test_descendants() {
        // Regression: test mode wrote to every yieldwren-testload.exe, even of another run.
        let script = (100, 10);
        let engine = (101, 20);
        let processes = [(100, 1, 10), (101, 100, 20), (102, 100, 30), (103, 102, 40), (200, 1, 15), (201, 200, 25), (300, 999, 50)];
        let roots = [engine, script];
        assert!(is_descendant(&processes, (102, 30), &roots), "a child of the test script");
        assert!(is_descendant(&processes, (103, 40), &roots), "a grandchild through the slot holder");
        assert!(!is_descendant(&processes, (201, 25), &roots), "a test process of another agent");
        assert!(!is_descendant(&processes, (300, 50), &roots), "without a parent");
        assert!(!is_descendant(&processes, (102, 31), &roots), "another creation time");
        // A parent with the same pid, but younger (reused pid): not the parent.
        let again = [(100, 1, 99), (102, 100, 30)];
        assert!(!is_descendant(&again, (102, 30), &[(100, 99)]));
    }

    #[test]
    fn test_process() {
        assert!(is_test("yieldwren-testload.exe", r"c:\build\release\yieldwren-testload.exe"));
        assert!(is_test("ping.exe", &format!("{}ping.exe", crate::engine::test_prefix())));
        assert!(!is_test("ping.exe", r"c:\windows\system32\ping.exe"));
        assert!(!is_test("ffmpeg.exe", &format!("{}ffmpeg.exe", crate::engine::test_prefix())));
    }
}
