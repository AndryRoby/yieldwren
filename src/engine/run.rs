// Engine thread: measuring once every 2 s (once a second with the panel open), mode state machine, priorities by mode, lock
// slots during games, freeing GPU memory, window commands and the snapshot for the window. ALL writes to processes are done only by
// this thread (under the priorities::WRITE lock, which the emergency restore takes too).
//
// The engine has a replaceable environment (measuring, lock, idle time, clock) and writer, so the main loop step() has
// cargo tests with fake measuring and fake processes; the real ones are RealEnv and
// RealWriter.
use super::local_http::{self, FreeOutcome};
use super::lock_slots::{self, LockSlots};
use super::measure::{Measurement, Outcome, Process};
use super::minute_log::MinuteLog;
use super::modes::{ManualEnd, ModeInput, ModeMachine};
use super::presence;
use super::priorities::{self, ObserveWriter, PriorityManager, RealWriter, Reason, Targets, Writer, TARGETS_GAME, TARGETS_YOU};
use super::rules::{Group, Protection, Rules, VramRelease};
use crate::config::{Loaded, SaveError, Store};
use crate::ffi;
use crate::state::{Command, GroupRow, Link, Mode, Msg, Settings, Snapshot};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// VRAM warning hysteresis: turns off only 256 MB below the threshold (one warning, no blinking).
const VRAM_HYSTERESIS: u64 = 256 * 1024 * 1024;
/// In a game above the VRAM threshold models are freed at most once a minute.
const AUTO_FREE_S: f64 = 60.0;
/// Automatic freeing in a game only when the VRAM of AI processes (Local model and ComfyUI) grew by at least this much
/// since the lowest value after the last freeing (VRAM held by the game itself does not shrink by freeing models;
/// a review finding).
const VRAM_AI_GROWTH: u64 = 256 * 1024 * 1024;
/// An HTTP free thread that did not finish within this time is dropped (another click on Free works again).
const FREE_MAX_S: f64 = 150.0;
/// A model or ComfyUI was loaded again when its processes have at least this much VRAM.
const RELOADED: u64 = 500 << 20;

/// Priority targets of a process by mode (pure logic, the group flags decide).
/// - Away: nothing; only during media streaming groups with `yield_to_streaming` as if the user were present.
/// - Present: Below normal, I/O Low, GPU Below normal; groups with `lower_while_present: false` not.
///   Groups with `memory_low` also low memory priority.
/// - Game: Idle, I/O Very Low, GPU Idle (and memory Low with `memory_low`).
pub fn process_targets(group: &Group, may: bool, mode: Mode, streaming: bool) -> Targets {
    if !may {
        return Targets::NONE;
    }
    let memory = group.memory_low;
    match mode {
        Mode::Game if memory => TARGETS_GAME.with_memory(),
        Mode::Game => TARGETS_GAME,
        Mode::Present if !group.lower_while_present => Targets::NONE,
        Mode::Present if memory => TARGETS_YOU.with_memory(),
        Mode::Present => TARGETS_YOU,
        Mode::Away if streaming && group.yield_to_streaming => TARGETS_YOU,
        Mode::Away => Targets::NONE,
    }
}

/// May the process priority change (rules, hard guard, Orphans)?
pub fn may_lower(p: &Rules, x: &Process) -> bool {
    if x.orphan {
        return x.protection != Protection::Never;
    }
    p.may_lower(&x.classification, x.protection)
}

/// May the process be paused on a manual click? Only from the allowed list, never claude.exe or protected ones and never a process
/// under the slot of a running agent job.
pub fn may_pause(p: &Rules, x: &Process) -> bool {
    !x.orphan && !x.under_slot && p.may_pause(&x.classification, x.protection)
}

/// May an orphaned process be ended on click? Never a protected one and never a process under the slot of a running agent job.
pub fn may_end(x: &Process) -> bool {
    x.orphan && x.protection != Protection::Never && !x.under_slot
}

/// Should VRAM be freed by itself in a game (pure logic)? Only in a game above the threshold, at most once a minute and only when the VRAM of AI
/// processes grew since the lowest value after the last freeing (or nothing was freed in this game yet).
pub fn needs_auto_free(mode: Mode, vram_warning: bool, t: f64, last: f64, vram_ai: u64, base: Option<u64>) -> bool {
    mode == Mode::Game && vram_warning && t - last >= AUTO_FREE_S && base.is_none_or(|z| vram_ai > z + VRAM_AI_GROWTH)
}

/// Inputs from Windows that step needs. The real one is RealEnv, tests have fakes.
pub trait Env: Send {
    /// One measurement (real: Measurement::measure_now on the live PC, read only).
    fn measure_now(&mut self, m: &mut Measurement, t: f64, holders: &[u32]) -> Outcome;
    /// Session locked (Win+L).
    fn locked(&mut self) -> bool;
    /// Idle seconds from real input (hooks; a fallback when they fail).
    fn idle(&mut self, hooks: bool) -> u32;
    /// Unix time for lock slots.
    fn epoch(&mut self) -> u64;
    /// SetThreadExecutionState (the PC does not sleep while AI works).
    fn keep_awake(&mut self, active: bool);
    /// Is a window of this class open (another priority tool, `refuse_if_window_class`)? Read only.
    fn window_class_exists(&mut self, class: &str) -> bool;
}

pub struct RealEnv;

impl Env for RealEnv {
    fn measure_now(&mut self, m: &mut Measurement, t: f64, holders: &[u32]) -> Outcome {
        m.measure_now(t, holders)
    }
    fn locked(&mut self) -> bool {
        ffi::session_locked()
    }
    fn idle(&mut self, hooks: bool) -> u32 {
        let hooks = hooks && presence::hooks_running();
        let (s, reinstall) = presence::idle_with_health(ffi::tick_ms(), presence::last_input(), presence::last_hook_event(), hooks, ffi::idle_ms());
        if reinstall {
            // Windows silently removed a hook: install it again; until then the fallback.
            presence::reinstall_hooks();
        }
        s
    }
    fn epoch(&mut self) -> u64 {
        lock_slots::now_epoch()
    }
    fn keep_awake(&mut self, active: bool) {
        ffi::execution_state(if active { ffi::ES_CONTINUOUS | ffi::ES_SYSTEM_REQUIRED } else { ffi::ES_CONTINUOUS });
    }
    fn window_class_exists(&mut self, class: &str) -> bool {
        crate::ffi_window::window_class_exists(class)
    }
}

/// Frees VRAM through the local services on these ports (replaceable for tests, which count the calls).
pub type Freer = Arc<dyn Fn(Option<u16>, Option<u16>) -> FreeOutcome + Send + Sync>;

fn port_from_env(name: &str) -> Option<u16> {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).filter(|&p: &u16| p > 0)
}

pub struct Engine {
    pub measure: Measurement,
    pub priorities: PriorityManager,
    pub writer: Box<dyn Writer + Send>,
    pub environment: Box<dyn Env>,
    pub lock_slots: LockSlots,
    pub modes: ModeMachine,
    pub config: Settings,
    /// config.json as loaded (saved by merging, never over a change made outside the app).
    pub store: Store,
    settings_error: Option<Msg>,
    /// Size of the largest graphics card (bytes, 0 = unknown); the VRAM warning threshold comes from it.
    pub card_bytes: u64,
    /// Window classes of other priority tools; while one is open the engine changes nothing.
    pub refuse: Vec<String>,
    /// The class that is open right now (an empty text = no data folder, see `no_data_folder`).
    pub refused: Option<String>,
    /// No data folder (neither APPDATA nor USERPROFILE): there is no journal, so nothing is ever changed.
    pub no_data_folder: bool,
    /// Frees VRAM (local_http::free_everything; tests count calls).
    pub freer: Freer,
    pub mode: Mode,
    vram_warning: bool,
    freeing: Option<(Receiver<FreeOutcome>, f64)>,
    model_freed: bool,
    comfy_freed: bool,
    last_auto_free: f64,
    /// Lowest VRAM of AI processes since the last automatic freeing in this game.
    vram_ai_base: Option<u64>,
    /// How many times the engine started freeing VRAM (manual and automatic); trials and tests.
    pub free_count: u32,
    transient_error: Option<(f64, Msg)>,
    hooks: bool,
    start: Instant,
    /// Clock for tests (None = time since start).
    pub test_time: Option<f64>,
    version: u64,
    performance_held: bool,
    minute_log: MinuteLog,
    /// Ports of Ollama and ComfyUI on 127.0.0.1; None = never asked (local models off).
    pub ollama: Option<u16>,
    pub comfy: Option<u16>,
    last: Outcome,
    pub open: bool,
    /// Observe mode: measures and classifies like a normal run, but never writes a priority, never pauses, ends or frees,
    /// never takes slots, never keeps the PC awake and writes no journal (only log.txt).
    pub observe: bool,
}

impl Engine {
    pub fn new() -> Engine {
        let test_items = super::test_only();
        let store = Store::load(super::config_path());
        let c = store.config.clone();
        let dir = store.dir();
        let mut rules = match &dir {
            Some(d) => Rules::load(&c.rules_path(d)),
            None => Rules::builtin(),
        };
        if test_items {
            rules.add_test();
        }
        // In test mode never real slots or the real Ollama and ComfyUI (only via environment variables).
        let lock_slots = LockSlots::from_config(&c.lock_slots, test_items);
        let minute_log = MinuteLog::from_config(&c, dir.as_deref(), test_items);
        let journal = super::journal_path();
        let mut j = Engine::build(store, journal, rules, Box::new(RealEnv), Box::new(RealWriter::new(test_items)), lock_slots, minute_log);
        j.set_card_bytes(vram_total());
        // Every change is written to the journal before it happens; without a data folder there is no journal and no change.
        j.no_data_folder = j.priorities.journal.is_none();
        if test_items {
            j.ollama = port_from_env("YIELDWREN_OLLAMA_PORT");
            j.comfy = port_from_env("YIELDWREN_COMFYUI_PORT");
        }
        j
    }

    /// Engine of the observe mode: the config and rules are read without touching any file, the writer refuses everything,
    /// there is no journal, no lock slots, no minute log and no local models (no network).
    pub fn new_observe() -> Engine {
        let path = super::config_path();
        let c = crate::config::read_only(path.as_deref());
        let rules = match path.as_deref().and_then(std::path::Path::parent) {
            Some(d) => Rules::load(&c.rules_path(d)),
            None => Rules::builtin(),
        };
        let mut c = c;
        c.local_models.enabled = false;
        let lock_slots = LockSlots::new(None, 0, ffi::my_pid(), "");
        let mut j = Engine::build(Store::in_memory(c), None, rules, Box::new(RealEnv), Box::new(ObserveWriter), lock_slots, MinuteLog::new(None));
        j.observe = true;
        j.set_card_bytes(vram_total());
        j
    }

    /// Local models from the config: ports only with `local_models.enabled`, otherwise no network at all.
    fn local_models_from_config(&mut self) {
        let m = &self.store.config.local_models;
        (self.ollama, self.comfy) = if m.enabled { (Some(m.ollama_port), Some(m.comfyui_port)) } else { (None, None) };
    }

    /// Card size for the VRAM warning (the threshold is recomputed).
    pub fn set_card_bytes(&mut self, b: u64) {
        self.card_bytes = b;
        self.config = self.store.config.settings(b);
    }

    /// Engine with the given config, journal, environment and writer (tests pass fakes).
    pub fn build(
        store: Store,
        journal: Option<PathBuf>,
        rules: Rules,
        environment: Box<dyn Env>,
        writer: Box<dyn Writer + Send>,
        lock_slots: LockSlots,
        minute_log: MinuteLog,
    ) -> Engine {
        let settings_error = match store.loaded {
            Loaded::Corrupt => Some(Msg::ConfigCorrupt),
            Loaded::Error => Some(Msg::ConfigUnreadable),
            _ => None,
        };
        let c = &store.config;
        let mut measure = Measurement::new(rules);
        measure.orphan_after_s = c.orphans.after_seconds;
        measure.script_dirs = c.orphans.script_dirs.clone();
        let mut priorities = PriorityManager::new(journal);
        priorities.slots_dir = lock_slots.data_dir.clone();
        let mut j = Engine {
            measure,
            priorities,
            writer,
            environment,
            lock_slots,
            modes: ModeMachine::new(),
            config: c.settings(0),
            refuse: c.refuse_if_window_class.clone(),
            refused: None,
            no_data_folder: false,
            card_bytes: 0,
            freer: Arc::new(local_http::free_everything),
            store,
            settings_error,
            mode: Mode::Present,
            vram_warning: false,
            freeing: None,
            model_freed: false,
            comfy_freed: false,
            last_auto_free: f64::NEG_INFINITY,
            vram_ai_base: None,
            free_count: 0,
            transient_error: None,
            hooks: false,
            start: Instant::now(),
            test_time: None,
            version: 0,
            performance_held: false,
            minute_log,
            ollama: None,
            comfy: None,
            last: Outcome::default(),
            open: false,
            observe: false,
        };
        j.local_models_from_config();
        j
    }

    fn now(&self) -> f64 {
        self.test_time.unwrap_or_else(|| self.start.elapsed().as_secs_f64())
    }

    fn error(&mut self, t: Msg) {
        self.transient_error = Some((self.now(), t));
    }

    /// Restore from the journal after a crash of a previous instance (before the first measurement).
    pub fn restore_after_crash(&mut self) -> usize {
        if self.observe {
            return 0;
        }
        let _g = priorities::lock_write();
        let n = self.priorities.restore_from_journal(self.writer.as_mut());
        if n > 0 {
            self.priorities.event(format!("Changes from the journal of the previous run were restored ({}).", super::cli::restore_sentence(n)));
        }
        // The sentence about a corrupt journal or skipped items: the next successful journal write clears it, so
        // the window shows it as a transient message (a minute).
        if let Some(v) = self.priorities.journal_error.clone() {
            self.error(v);
        }
        n
    }

    pub fn thread_start(&mut self) {
        presence::start_pos(ffi::tick_ms());
        self.hooks = presence::start_hooks();
    }

    /// PIDs of foreign slot holders (for "under a slot holder"), read only.
    fn slot_holders(&self) -> Vec<u32> {
        let Some(d) = self.lock_slots.data_dir.as_ref() else { return Vec::new() };
        let ja = self.lock_slots.pid;
        (1..=self.lock_slots.count).filter_map(|n| lock_slots::read_file(&d.join(format!("slot-{n}.lock")))).map(|x| x.0).filter(|&p| p != ja).collect()
    }

    /// VRAM of the processes of groups freed by the given service.
    fn release_vram(&self, v: &Outcome, kind: VramRelease) -> u64 {
        let g = &self.measure.rules.groups;
        v.processes.iter().filter(|x| g[x.group].vram_release == Some(kind)).map(|x| x.g.vram).sum()
    }

    /// One measurement and all decisions. Returns a new snapshot.
    pub fn step(&mut self) -> Snapshot {
        let t = self.now();
        // Another priority tool is open: this engine changes nothing (and gives back what it changed) until it closes.
        let refuse = self.refuse.clone();
        self.refused = refuse.into_iter().find(|c| self.environment.window_class_exists(c));
        if self.refused.is_none() && self.no_data_folder {
            self.refused = Some(String::new());
        }
        let holders = self.slot_holders();
        let v = self.environment.measure_now(&mut self.measure, t, &holders);
        let locked = self.environment.locked();
        let idle = self.environment.idle(self.hooks);
        let input = ModeInput { now_s: t, idle_s: idle, window: v.window.clone(), locked, rustdesk: v.rustdesk, creative: v.creative };
        let p = &self.measure.rules.games;
        let (threshold_3d, threshold_3d_s) = (p.threshold_3d, p.threshold_3d_s);
        let new_item = self.modes.step(&input, &self.config, threshold_3d, threshold_3d_s);
        if let Some(k) = self.modes.manual_end.take() {
            self.error(match k {
                ManualEnd::Locked => Msg::GameOffLocked,
                ManualEnd::Idle => Msg::GameOffIdle,
                ManualEnd::GameIdle => Msg::GameOffIdleSlots,
            });
        }
        let old = self.mode;
        self.mode = new_item;

        // VRAM: warning with hysteresis, in a game above the threshold free models (pause nothing), only when AI VRAM grew.
        // Threshold 0 = card size unknown: no warning.
        let threshold = self.config.vram_threshold_bytes;
        if threshold == 0 {
            self.vram_warning = false;
        } else if v.card_used > threshold {
            self.vram_warning = true;
        } else if v.card_used + VRAM_HYSTERESIS < threshold {
            self.vram_warning = false;
        }
        let vram_model = self.release_vram(&v, VramRelease::Ollama);
        let vram_comfy = self.release_vram(&v, VramRelease::ComfyUi);
        let vram_ai = vram_model + vram_comfy;
        if new_item != Mode::Game {
            self.vram_ai_base = None;
        } else if let Some(z) = self.vram_ai_base {
            self.vram_ai_base = Some(z.min(vram_ai));
        }
        if self.refused.is_none() && !self.observe && needs_auto_free(new_item, self.vram_warning, t, self.last_auto_free, vram_ai, self.vram_ai_base) {
            self.last_auto_free = t;
            self.vram_ai_base = Some(vram_ai);
            self.start_free();
        }

        if self.observe {
            // observe: the decisions stay in the snapshot, nothing reaches the system
        } else if self.refused.is_some() {
            let _g = priorities::lock_write();
            self.priorities.restore_all(self.writer.as_mut());
            self.lock_slots.release(&mut self.priorities);
        } else {
            let _g = priorities::lock_write();
            if old == Mode::Game && new_item != Mode::Game {
                self.priorities.resume_reason(self.writer.as_mut(), Reason::Game);
            }
            // Release slots after the game; what could not be deleted (a lock client is reading it) is retried in every step.
            if new_item != Mode::Game && !self.priorities.lock_slots.is_empty() {
                self.lock_slots.release(&mut self.priorities);
            }
            if new_item == Mode::Game {
                let e = self.environment.epoch();
                self.lock_slots.take_free(&mut self.priorities, e);
                self.lock_slots.refresh(&mut self.priorities, e);
            }
            let rules = &self.measure.rules;
            for x in &v.processes {
                let g = &rules.groups[x.group];
                let c = process_targets(g, may_lower(rules, x), new_item, v.media_transfer);
                if c.empty() && !self.priorities.entries.contains_key(&x.id) {
                    continue;
                }
                self.priorities.adjust(self.writer.as_mut(), x.id, &x.display, &g.id, c);
            }
            self.priorities.purge(self.writer.as_mut(), &v.live);
        }

        // Result of freeing from the HTTP thread; a thread that did not finish in time is dropped.
        if let Some((rx, from)) = &self.freeing {
            match rx.try_recv() {
                Ok(u) => {
                    self.freeing = None;
                    self.model_freed = u.ollama > 0;
                    self.comfy_freed = u.comfy;
                    if let Some(e) = u.error {
                        super::log_line(&format!("freeing VRAM: {e}"));
                        self.error(Msg::FreeVramFailed(e));
                    }
                }
                Err(_) if t - *from > FREE_MAX_S => {
                    self.freeing = None;
                    self.error(Msg::FreeVramTimeout);
                }
                Err(_) => {}
            }
        }
        // A model or ComfyUI was loaded again: no longer freed.
        if self.freeing.is_none() {
            if self.model_freed && vram_model > RELOADED {
                self.model_freed = false;
            }
            if self.comfy_freed && vram_comfy > RELOADED {
                self.comfy_freed = false;
            }
        }

        self.keep_pc_awake(&v);
        let snapshot = self.snapshot(&v, idle);
        self.minute_log.write(&snapshot, ffi::local_time());
        self.last = v;
        snapshot
    }

    /// SetThreadExecutionState: the PC does not sleep while background groups or groups with `keep_awake` work (a mouse jiggler is not changed).
    fn keep_pc_awake(&mut self, v: &Outcome) {
        if self.observe {
            return;
        }
        let p = &self.measure.rules;
        let mut load_score: std::collections::HashMap<usize, f32> = std::collections::HashMap::new();
        for x in &v.processes {
            let w = &p.groups[x.group];
            if w.background || w.keep_awake {
                *load_score.entry(x.group).or_default() += x.cpu + x.g.percent;
            }
        }
        let active = self.refused.is_none() && (v.media_transfer || load_score.values().any(|&z| z >= 2.0));
        if active != self.performance_held {
            self.performance_held = active;
            self.environment.keep_awake(active);
        }
    }

    fn start_free(&mut self) {
        if self.freeing.is_some() {
            return;
        }
        self.free_count += 1;
        // Without local models (or while another priority tool runs) no connection is ever opened.
        let (o, c) = (self.ollama, self.comfy);
        if (o.is_none() && c.is_none()) || self.refused.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let freer = self.freer.clone();
        let ok = std::thread::Builder::new().name("yieldwren-free".into()).stack_size(128 * 1024).spawn(move || {
            let _ = tx.send(freer(o, c));
        });
        if ok.is_ok() {
            self.freeing = Some((rx, self.now()));
        }
    }

    /// Runs a window command. Returns false on Quit.
    pub fn command(&mut self, p: Command) -> bool {
        if self.observe {
            match p {
                Command::Quit => return false,
                Command::PanelOpen(b) => self.open = b,
                // settings apply in memory only, nothing is saved
                Command::SaveSettings(n) => {
                    self.store.config.apply_settings(&n);
                    self.config = self.store.config.settings(self.card_bytes);
                }
                Command::GameMode(b) => {
                    let t = self.now();
                    self.modes.manual(b, t);
                }
                Command::Pause(_) | Command::Resume(_) | Command::FreeVram | Command::End(..) => self.error(Msg::ObserveOnly),
            }
            return true;
        }
        match p {
            Command::GameMode(b) => {
                let t = self.now();
                self.modes.manual(b, t);
            }
            Command::Pause(id) => self.pause(&id),
            Command::Resume(id) => {
                let _g = priorities::lock_write();
                let ids: Vec<_> = self.priorities.entries.iter().filter(|(_, r)| r.paused > 0 && r.group == id).map(|(k, _)| *k).collect();
                for i in ids {
                    self.priorities.resume(self.writer.as_mut(), i);
                }
            }
            Command::FreeVram => self.start_free(),
            Command::End(id, seen) => self.stop(&id, seen.as_deref()),
            Command::PanelOpen(b) => self.open = b,
            Command::SaveSettings(n) => {
                self.store.config.apply_settings(&n);
                if let Err(e) = self.store.save() {
                    let t = match &e {
                        SaveError::NoFolder => Msg::SaveNoFolder,
                        SaveError::NotLoaded => Msg::SaveNotLoaded,
                        SaveError::ChangedOutside => Msg::ConfigChanged,
                        SaveError::Io(e) => Msg::NotSaved(e.to_string()),
                    };
                    super::log_line(&format!("settings not saved: {e:?}"));
                    self.error(t);
                }
                self.local_models_from_config();
                self.config = self.store.config.settings(self.card_bytes);
            }
            Command::Quit => return false,
        }
        true
    }

    fn pause(&mut self, id: &str) {
        if self.refused.is_some() {
            self.error(Msg::OtherToolNoPause);
            return;
        }
        let reason = if self.mode == Mode::Game { Reason::Game } else { Reason::Manual };
        let (mut ok, mut under_slot, mut forbidden) = (0, 0, 0);
        let _g = priorities::lock_write();
        let rules = &self.measure.rules;
        for x in &self.last.processes {
            if rules.groups[x.group].id != id {
                continue;
            }
            if x.under_slot && rules.may_pause(&x.classification, x.protection) {
                under_slot += 1;
                continue;
            }
            if !may_pause(rules, x) {
                forbidden += 1;
                continue;
            }
            if self.priorities.pause(self.writer.as_mut(), x.id, &x.display, id, reason) {
                ok += 1;
            }
        }
        drop(_g);
        if ok == 0 && under_slot > 0 {
            self.error(Msg::PauseUnderSlot);
        } else if ok == 0 && forbidden > 0 && !self.measure.rules.index(id).is_some_and(|k| self.measure.rules.groups[k].pause) {
            self.error(Msg::PauseNotAllowed);
        }
    }

    /// Ends orphaned processes on the user's confirmed click. `seen` = the (pid, creation time) list from the first click:
    /// only processes on it that may still be ended are ended (None only from the scripted test mode).
    fn stop(&mut self, id: &str, seen: Option<&[(u32, u64)]>) {
        if self.refused.is_some() {
            self.error(Msg::OtherToolNoEnd);
            return;
        }
        if self.measure.rules.index(id) != Some(self.measure.rules.orphans) {
            self.error(Msg::EndOnlyOrphans);
            return;
        }
        let _g = priorities::lock_write();
        let mut n = 0;
        let under_slot = self.last.processes.iter().filter(|x| x.orphan && x.under_slot).count();
        let targets: Vec<(super::priorities::Id, String)> =
            self.last.processes.iter().filter(|x| may_end(x) && seen.is_none_or(|s| s.contains(&x.id))).map(|x| (x.id, x.display.clone())).collect();
        for (i, exe) in targets {
            match self.writer.stop(i) {
                Ok(()) => {
                    n += 1;
                    self.priorities.event(format!("{exe} ({}): orphaned process ended on a click", i.0));
                }
                Err(e) => self.priorities.event(format!("{exe} ({}): ending failed ({e:?})", i.0)),
            }
        }
        drop(_g);
        if n == 0 && under_slot > 0 {
            self.error(Msg::EndUnderSlot);
        } else if n == 0 {
            self.error(Msg::EndFailed);
        }
    }

    /// On exit: restores all priorities, resumes the paused ones, releases slots, the PC may sleep.
    pub fn finish(&mut self) {
        if self.observe {
            // nothing was changed, so there is nothing to give back (and no journal to write)
            presence::stop_hooks();
            return;
        }
        {
            let _g = priorities::lock_write();
            self.priorities.restore_all(self.writer.as_mut());
            self.lock_slots.release(&mut self.priorities);
        }
        if self.performance_held {
            self.environment.keep_awake(false);
            self.performance_held = false;
        }
        presence::stop_hooks();
    }

    pub fn snapshot(&mut self, v: &Outcome, idle: u32) -> Snapshot {
        self.version += 1;
        let p = &self.measure.rules;
        let mut groups: Vec<GroupRow> = Vec::new();
        for (k, w) in p.groups.iter().enumerate() {
            let ps: Vec<&Process> = v.processes.iter().filter(|x| x.group == k).collect();
            if ps.is_empty() {
                continue;
            }
            let paused_flag = ps.iter().any(|x| self.priorities.paused_flag(x.id));
            let freed = match w.vram_release {
                Some(VramRelease::Ollama) => self.model_freed,
                Some(VramRelease::ComfyUi) => self.comfy_freed,
                None => false,
            };
            let mut names: Vec<(&str, u64)> = Vec::new();
            for x in &ps {
                match names.iter_mut().find(|m| m.0 == x.display) {
                    Some(m) => m.1 += x.ram,
                    None => names.push((&x.display, x.ram)),
                }
            }
            names.sort_by(|a, b| b.1.cmp(&a.1));
            let mut lines: Vec<&str> = ps.iter().filter_map(|x| x.line.as_deref()).collect();
            lines.sort();
            lines.dedup();
            // Only names without words of a language; the window words "paused", "freed" and the process count.
            let (subtitle, subtitle_count) = if !lines.is_empty() {
                (lines.iter().take(3).copied().collect::<Vec<_>>().join(", "), 0)
            } else if names.len() == 1 && ps.len() > 1 {
                (names[0].0.to_string(), ps.len() as u32)
            } else {
                (names.iter().take(2).map(|m| m.0).collect::<Vec<_>>().join(", "), 0)
            };
            // observe mode shows no Pause, Free or End button (it never changes anything)
            let pausable: Vec<&&Process> = ps.iter().filter(|x| !self.observe && p.may_pause(&x.classification, x.protection) && !x.orphan).collect();
            groups.push(GroupRow {
                id: w.id.clone(),
                name: w.name.clone(),
                subtitle,
                subtitle_count,
                icon: w.icon(),
                ai: w.background,
                can_pause: pausable.iter().any(|x| !x.under_slot),
                can_free: !self.observe && w.vram_release.is_some() && (self.ollama.is_some() || self.comfy.is_some()),
                paused_flag,
                freed,
                lowered_flag: ps.iter().any(|x| self.priorities.lowered_flag(x.id)),
                processor: ps.iter().map(|x| x.cpu).sum::<f32>().min(100.0),
                gpu: ps.iter().map(|x| x.g.percent).sum::<f32>().min(100.0),
                ram_bytes: ps.iter().map(|x| x.ram).sum(),
                vram_bytes: ps.iter().map(|x| x.g.vram).sum(),
                process_count: ps.len() as u32,
                can_end: !self.observe && k == p.orphans && ps.iter().any(|x| may_end(x)),
                end_ids: if !self.observe && k == p.orphans { ps.iter().filter(|x| may_end(x)).map(|x| x.id).collect() } else { Vec::new() },
                under_slot_holder: pausable.iter().any(|x| x.under_slot),
                yields_to_streaming: w.yield_to_streaming,
            });
        }
        groups.sort_by(|a, b| {
            let key_a = (a.paused_flag || a.freed) as u8;
            let key_b = (b.paused_flag || b.freed) as u8;
            key_a.cmp(&key_b).then((b.processor + b.gpu).total_cmp(&(a.processor + a.gpu))).then(b.ram_bytes.cmp(&a.ram_bytes))
        });
        let t = self.now();
        let transient = self.transient_error.as_ref().filter(|(c, _)| t - c < 60.0).map(|x| x.1.clone());
        let other_tool = self.refused.as_ref().map(|c| if c.is_empty() { Msg::NoDataFolder } else { Msg::OtherTool(c.clone()) });
        let error = other_tool
            .or(transient)
            .or_else(|| self.priorities.journal_error.clone())
            .or_else(|| p.error.clone())
            .or_else(|| self.settings_error.clone())
            .or_else(|| (!self.hooks && self.test_time.is_none()).then_some(Msg::NoHooks));
        Snapshot {
            version: self.version,
            mode: self.mode,
            game_manual: self.modes.game_manual,
            vram_warning: self.vram_warning,
            vram_used: v.card_used,
            vram_total: vram_total(),
            vram_last: self.measure.vram_last.clone(),
            idle_s: idle,
            closing: false,
            observe: self.observe,
            groups,
            config: self.config.clone(),
            error,
            taken_slots: self.priorities.lock_slots.len() as u32,
            media_transfer: v.media_transfer,
            whole_pc: self.measure.whole_pc(),
            hung_window: v.hung.clone(),
        }
    }

    /// Empty snapshot before the first measurement.
    pub fn empty_snapshot(&self) -> Snapshot {
        Snapshot {
            version: 0,
            mode: Mode::Present,
            game_manual: false,
            vram_warning: false,
            vram_used: 0,
            vram_total: vram_total(),
            vram_last: None,
            idle_s: 0,
            closing: false,
            observe: self.observe,
            groups: Vec::new(),
            config: self.config.clone(),
            error: None,
            taken_slots: 0,
            media_transfer: false,
            whole_pc: Default::default(),
            hung_window: None,
        }
    }

    pub fn interval(&self) -> Duration {
        Duration::from_millis(if self.open { 1000 } else { 2000 })
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

fn vram_total() -> u64 {
    use std::sync::OnceLock;
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(ffi::card_vram)
}

/// Engine mutex for the given journal. None = the mutex existed already (another engine with the same journal runs, for example --run-for or
/// yieldwren-testload with the engine switch): this engine then must not change or restore anything.
pub fn acquire_engine_mutex(name: &str) -> Option<ffi::Handle> {
    match ffi::named_mutex(name) {
        Some((h, false)) => Some(h),
        _ => None,
    }
}

/// Starts the engine thread. `notify` is called after each new snapshot (the window posts itself WM_APP). The thread ends after
/// Command::Quit or when the window drops the Sender; before that it restores everything.
pub fn start(notify: Box<dyn Fn() + Send + Sync>) -> (Link, JoinHandle<()>) {
    start_with(false, notify)
}

/// Like `start`; `observe` = the observe mode (no safeguards that restore from the journal, no engine mutex, nothing written).
pub fn start_with(observe: bool, notify: Box<dyn Fn() + Send + Sync>) -> (Link, JoinHandle<()>) {
    let mut engine = if observe {
        Engine::new_observe()
    } else {
        super::install_safeguards();
        Engine::new()
    };
    let snapshot = Arc::new(Mutex::new(engine.empty_snapshot()));
    let (tx, rx) = channel::<Command>();
    let s2 = snapshot.clone();
    let thread = std::thread::Builder::new()
        .name("yieldwren-engine".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            // Engine mutex for this journal: the restore and test write modes in another process refuse then. If it existed already,
            // another engine with the same journal runs and this one changes nothing (neither restore after a crash nor slots).
            let _mutex = if observe { None } else { acquire_engine_mutex(&super::mutex_name()) };
            if !observe && _mutex.is_none() {
                let mut s = engine.empty_snapshot();
                s.version = 1;
                s.error = Some(Msg::OtherInstance);
                if let Ok(mut g) = s2.lock() {
                    *g = s;
                }
                notify();
                while let Ok(p) = rx.recv() {
                    if p == Command::Quit {
                        break;
                    }
                }
                return;
            }
            let mut publish = |s: Snapshot| {
                if let Ok(mut g) = s2.lock() {
                    *g = s;
                }
                notify();
            };
            engine_loop(&mut engine, &rx, &mut publish, true);
        })
        .expect("engine thread");
    (Link { snapshot, commands: tx }, thread)
}

/// The body of the engine thread: restores the journal of a crashed previous run first, then measures and handles window
/// commands until Command::Quit or until the window drops the Sender, and at the end gives back everything (`finish`) and
/// publishes the closing snapshot. `real_thread` = the app (input hooks, working set trimmed after the first measurement);
/// tests pass false.
pub fn engine_loop(engine: &mut Engine, rx: &Receiver<Command>, publish: &mut dyn FnMut(Snapshot), real_thread: bool) {
    engine.restore_after_crash();
    if real_thread {
        engine.thread_start();
    }
    let mut next_ones = Instant::now();
    let mut first = true;
    loop {
        let wait = next_ones.saturating_duration_since(Instant::now());
        match rx.recv_timeout(wait) {
            Ok(p) => {
                let open_before = engine.open;
                let resume = engine.command(p);
                if !resume {
                    break;
                }
                // Right after a click a new measurement (the window sees the result), after opening too.
                if engine.open != open_before && !engine.open {
                    continue;
                }
                next_ones = Instant::now();
                continue;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        let s = engine.step();
        publish(s);
        if first && real_thread {
            // The memory peak is at the first measurement (opening about 450 processes, PDH): trim the working set at once.
            crate::ffi_window::trim_memory();
        }
        first = false;
        next_ones = Instant::now() + engine.interval();
    }
    engine.finish();
    let mut last_one = engine.empty_snapshot();
    last_one.version = u64::MAX;
    last_one.closing = true;
    publish(last_one);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::gpu::ProcessGpu;
    use crate::engine::priorities::tests::FakeWriter;

    #[test]
    fn targets_by_mode_and_group_flags() {
        let p = Rules::from_text(
            r#"{"version":1,"groups":[
            {"id":"main","background":true,"lower":true,"lower_while_present":false},
            {"id":"lines","background":true,"lower":true,"memory_low":true,"yield_to_streaming":true},
            {"id":"plain","background":true,"lower":true}],"rules":[]}"#,
        )
        .unwrap();
        let g = |id: &str| p.groups[p.index(id).unwrap()].clone();
        // lower_while_present false: not while the user is present, in a game yes.
        assert_eq!(process_targets(&g("main"), true, Mode::Present, false), Targets::NONE);
        assert_eq!(process_targets(&g("main"), true, Mode::Game, false), TARGETS_GAME);
        // memory_low: memory too while the user is present and in a game.
        assert_eq!(process_targets(&g("lines"), true, Mode::Present, false), TARGETS_YOU.with_memory());
        assert_eq!(process_targets(&g("lines"), true, Mode::Game, false), TARGETS_GAME.with_memory());
        assert_eq!(process_targets(&g("plain"), true, Mode::Present, false), TARGETS_YOU, "without memory priority");
        assert_eq!(process_targets(&g("plain"), true, Mode::Away, false), Targets::NONE);
        // Media streaming: yield_to_streaming groups lower even while the user is away, others not.
        assert_eq!(process_targets(&g("lines"), true, Mode::Away, true), TARGETS_YOU);
        assert_eq!(process_targets(&g("plain"), true, Mode::Away, true), Targets::NONE);
        // Protected never.
        for r in [Mode::Away, Mode::Present, Mode::Game] {
            assert_eq!(process_targets(&g("lines"), false, r, true), Targets::NONE);
        }
    }

    fn process(p: &Rules, work: &str, exe: &str, protection: Protection, under_slot: bool, orphan: bool) -> Process {
        process_id(p, (1, 1), work, exe, protection, under_slot, orphan)
    }

    fn process_id(p: &Rules, id: (u32, u64), work: &str, exe: &str, protection: Protection, under_slot: bool, orphan: bool) -> Process {
        let k = p.index(work).unwrap();
        let w = &p.groups[k];
        Process {
            id,
            ppid: 0,
            group: k,
            classification: super::super::rules::Classification { group: k, background: w.background, lower: w.lower, pause: w.pause, rule: None },
            protection,
            display: exe.into(),
            exe_m: exe.into(),
            cpu: 0.0,
            ram: 0,
            g: Default::default(),
            orphan,
            under_slot,
            line: None,
        }
    }

    #[test]
    fn manual_pause_refused_under_slot_and_without_pause_flag() {
        let p = Rules::builtin();
        assert!(may_pause(&p, &process(&p, "renders", "ffmpeg.exe", Protection::Free, false, false)));
        assert!(!may_pause(&p, &process(&p, "renders", "ffmpeg.exe", Protection::Free, true, false)), "never under a foreign slot");
        assert!(!may_pause(&p, &process(&p, "emulators", "qemu-system-x86_64.exe", Protection::Free, false, false)));
        assert!(!may_pause(&p, &process(&p, "builds", "java.exe", Protection::Free, false, false)));
        assert!(!may_pause(&p, &process(&p, "ai_agents", "claude.exe", Protection::NoPause, false, false)), "claude.exe never");
        assert!(!may_pause(&p, &process(&p, "ai_agents", "bash.exe", Protection::Free, false, false)), "AI agents have no pause");
        // Orphans: may be lowered (not protected), not paused, ended only on click and never under a slot.
        let o = process(&p, "orphans", "chrome-headless-shell.exe", Protection::Free, false, true);
        assert!(may_lower(&p, &o) && !may_pause(&p, &o) && may_end(&o));
        assert!(!may_lower(&p, &process(&p, "orphans", "chrome.exe", Protection::Never, false, true)));
        assert!(!may_end(&process(&p, "orphans", "python.exe", Protection::Free, true, true)), "an orphan under a foreign slot is not ended");
    }

    // ------------------------------------------------------------ step() with a fake environment and writer

    #[derive(Default)]
    struct EnvState {
        result: Outcome,
        locked: bool,
        idle: u32,
        epoch: u64,
        windows: Vec<String>,
        awake_calls: u32,
    }

    struct FakeEnv(Arc<Mutex<EnvState>>);

    impl Env for FakeEnv {
        fn measure_now(&mut self, _m: &mut Measurement, _t: f64, _d: &[u32]) -> Outcome {
            self.0.lock().unwrap().result.clone()
        }
        fn locked(&mut self) -> bool {
            self.0.lock().unwrap().locked
        }
        fn idle(&mut self, _hooks: bool) -> u32 {
            self.0.lock().unwrap().idle
        }
        fn epoch(&mut self) -> u64 {
            self.0.lock().unwrap().epoch
        }
        fn keep_awake(&mut self, _active: bool) {
            self.0.lock().unwrap().awake_calls += 1;
        }
        fn window_class_exists(&mut self, class: &str) -> bool {
            self.0.lock().unwrap().windows.iter().any(|w| w == class)
        }
    }

    struct Shared(Arc<Mutex<FakeWriter>>);

    impl Writer for Shared {
        fn read(&mut self, id: priorities::Id, r: priorities::Dimension) -> Result<i32, ffi::Error> {
            self.0.lock().unwrap().read(id, r)
        }
        fn write(&mut self, id: priorities::Id, r: priorities::Dimension, v: i32) -> Result<(), ffi::Error> {
            self.0.lock().unwrap().write(id, r, v)
        }
        fn pause(&mut self, id: priorities::Id) -> Result<(), ffi::Error> {
            self.0.lock().unwrap().pause(id)
        }
        fn resume(&mut self, id: priorities::Id) -> Result<(), ffi::Error> {
            self.0.lock().unwrap().resume(id)
        }
        fn is_paused(&mut self, id: priorities::Id) -> Option<bool> {
            self.0.lock().unwrap().is_paused(id)
        }
        fn stop(&mut self, id: priorities::Id) -> Result<(), ffi::Error> {
            self.0.lock().unwrap().stop(id)
        }
    }

    /// Ports the fake free function was called with.
    type FreeCalls = Arc<Mutex<Vec<(Option<u16>, Option<u16>)>>>;

    struct Test {
        j: Engine,
        env: Arc<Mutex<EnvState>>,
        f: Arc<Mutex<FakeWriter>>,
        locks: PathBuf,
        dir: PathBuf,
        free_calls: FreeCalls,
    }

    impl Test {
        fn new(name: &str) -> Test {
            Self::with_config(name, "{\"local_models\": {\"enabled\": true}}")
        }
        fn with_config(name: &str, config_text: &str) -> Test {
            let d = crate::config::test_dir(name);
            let locks = d.join("locks");
            std::fs::create_dir_all(&locks).unwrap();
            let cfg = d.join(crate::config::CONFIG_FILE);
            std::fs::write(&cfg, config_text).unwrap();
            let store = Store::load(Some(cfg));
            let env = Arc::new(Mutex::new(EnvState { idle: 1, epoch: 1_765_551_000, ..Default::default() }));
            let f = Arc::new(Mutex::new(FakeWriter::default()));
            let note = store.config.lock_slots.note.clone();
            let mut j = Engine::build(
                store,
                Some(d.join("journal.json")),
                Rules::builtin(),
                Box::new(FakeEnv(env.clone())),
                Box::new(Shared(f.clone())),
                LockSlots::new(Some(locks.clone()), 3, ffi::my_pid(), &note),
                MinuteLog::new(None),
            );
            // A fixed 8 GiB card: the default 85 % warning threshold is 6 963 MiB.
            j.set_card_bytes(8 << 30);
            let free_calls = Arc::new(Mutex::new(Vec::new()));
            let fc = free_calls.clone();
            j.freer = Arc::new(move |o, c| {
                fc.lock().unwrap().push((o, c));
                FreeOutcome { ollama: 0, comfy: false, error: None }
            });
            Test { j, env, f, locks, dir: d, free_calls }
        }
        fn processes(&self, ps: Vec<Process>) {
            let mut e = self.env.lock().unwrap();
            e.result.live = ps.iter().map(|x| x.id).collect();
            e.result.processes = ps;
        }
        fn step(&mut self, t: f64) -> Snapshot {
            self.j.test_time = Some(t);
            self.j.step()
        }
        fn values(&self, pid: u32) -> (u32, u32, i32, u32) {
            self.f.lock().unwrap().values(pid)
        }
        fn paused(&self, pid: u32) -> u32 {
            self.f.lock().unwrap().processes[&pid].paused
        }
        /// Waits for the free thread (at most 2 s) and returns the number of calls.
        fn free_calls(&self) -> usize {
            for _ in 0..200 {
                if !self.free_calls.lock().unwrap().is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            self.free_calls.lock().unwrap().len()
        }
    }

    /// Observe mode: 100 steps present, away and in a game with processes that would be lowered, VRAM above the threshold and
    /// clicks on every button: the writer is never called, no slot, no journal, no keep awake, no connection.
    #[test]
    fn observe_mode_never_writes() {
        let mut s = Test::new("run-observe");
        s.j.observe = true;
        let p = Rules::builtin();
        for pid in [10, 11] {
            s.f.lock().unwrap().add(pid, 7);
        }
        let mut busy = process_id(&p, (10, 7), "renders", "ffmpeg", Protection::Free, false, false);
        busy.cpu = 40.0;
        let mut model = process_id(&p, (11, 7), "local_models", "llama-server", Protection::Free, false, false);
        model.g.vram = 7 << 30;
        s.processes(vec![busy, model]);
        s.env.lock().unwrap().result.card_used = 7_900 << 20;
        for i in 0..100 {
            let t = i as f64 * 2.0;
            s.env.lock().unwrap().idle = if i < 30 {
                1
            } else if i < 60 {
                900
            } else {
                1
            };
            if i == 60 {
                assert!(s.j.command(Command::GameMode(true)));
            }
            if i == 70 {
                for c in [Command::Pause("renders".into()), Command::FreeVram, Command::End("orphans".into(), None), Command::Resume("renders".into())] {
                    assert!(s.j.command(c));
                }
            }
            let snap = s.step(t);
            assert!(snap.observe);
            assert!(snap.groups.iter().all(|g| !g.can_pause && !g.can_free && !g.can_end), "no buttons in observe mode");
            if i == 70 {
                assert_eq!(snap.error, Some(Msg::ObserveOnly));
            }
        }
        assert_eq!(s.step(201.0).mode, Mode::Game, "the decisions are still made");
        s.j.finish();
        assert!(s.f.lock().unwrap().calls.is_empty(), "writer calls: {:?}", s.f.lock().unwrap().calls);
        assert_eq!(s.env.lock().unwrap().awake_calls, 0, "never keeps the PC awake");
        std::thread::sleep(Duration::from_millis(50));
        assert!(s.free_calls.lock().unwrap().is_empty(), "never asks Ollama or ComfyUI");
        assert_eq!(std::fs::read_dir(&s.locks).unwrap().count(), 0, "no slot taken");
        assert!(!s.dir.join("journal.json").exists(), "no journal written");
        assert_eq!(s.j.restore_after_crash(), 0);
        // the real constructor: refusing writer, no journal, no slots, no local models
        let o = Engine::new_observe();
        assert!(o.observe && o.priorities.journal.is_none() && o.lock_slots.data_dir.is_none() && o.ollama.is_none() && o.comfy.is_none());
        let mut w = ObserveWriter;
        assert!(w.write((1, 1), priorities::Dimension::Cpu, 0).is_err() && w.pause((1, 1)).is_err() && w.stop((1, 1)).is_err());
    }

    #[test]
    fn step_mode_transitions_slots_and_return() {
        let mut s = Test::new("run-transitions");
        s.f.lock().unwrap().add(10, 7);
        let p = Rules::builtin();
        s.processes(vec![process_id(&p, (10, 7), "renders", "ffmpeg", Protection::Free, false, false)]);
        // A foreign dead slot-2 stays untouched.
        std::fs::write(s.locks.join("slot-2.lock"), "5 1765000000 python queue/old.py").unwrap();
        // User at the PC: Below normal, I/O Low, GPU Below normal, memory Low.
        assert_eq!(s.step(0.0).mode, Mode::Present);
        assert_eq!(s.values(10), (ffi::BELOW_NORMAL_PRIORITY_CLASS, ffi::IO_LOW, ffi::GPU_BELOW_NORMAL, ffi::MEM_LOW));
        // Manual game mode: Idle, slots 1 and 3 taken, foreign slot-2 untouched, nothing paused by itself.
        s.j.command(Command::GameMode(true));
        let snap = s.step(2.0);
        assert_eq!((snap.mode, snap.taken_slots), (Mode::Game, 2));
        assert_eq!(s.values(10).0, ffi::IDLE_PRIORITY_CLASS);
        assert_eq!(std::fs::read_to_string(s.locks.join("slot-2.lock")).unwrap(), "5 1765000000 python queue/old.py");
        let slot1 = std::fs::read_to_string(s.locks.join("slot-1.lock")).unwrap();
        assert!(slot1.ends_with(crate::config::DEFAULT_NOTE), "the note from the config: {slot1}");
        assert!(s.locks.join("slot-3.lock").exists());
        assert!(s.f.lock().unwrap().calls.iter().all(|v| !v.starts_with("pause")), "nothing pauses by itself in a game");
        // Game end: slots released, back to Below normal.
        s.j.command(Command::GameMode(false));
        let snap = s.step(4.0);
        assert_eq!((snap.mode, snap.taken_slots), (Mode::Present, 0));
        assert!(!s.locks.join("slot-1.lock").exists() && !s.locks.join("slot-3.lock").exists());
        assert_eq!(s.values(10).0, ffi::BELOW_NORMAL_PRIORITY_CLASS);
        // The user left: exactly the original values.
        s.env.lock().unwrap().idle = 400;
        assert_eq!(s.step(6.0).mode, Mode::Away);
        assert_eq!(s.values(10), (ffi::NORMAL_PRIORITY_CLASS, 2, 2, 5));
        assert!(s.j.priorities.entries.is_empty());
    }

    #[test]
    fn step_empty_sample_keeps_manual_pause() {
        // Regression at the level of the main loop: an empty sample must not drop a manual pause.
        let mut s = Test::new("run-empty-sample");
        s.f.lock().unwrap().add(10, 7);
        let p = Rules::builtin();
        let ps = vec![process_id(&p, (10, 7), "renders", "ffmpeg", Protection::Free, false, false)];
        s.processes(ps.clone());
        s.step(0.0);
        s.j.command(Command::Pause("renders".into()));
        assert_eq!(s.paused(10), 1);
        // Sampling failed: empty result.
        s.env.lock().unwrap().result = Outcome::default();
        s.step(2.0);
        s.step(4.0);
        assert!(s.j.priorities.paused_flag((10, 7)), "the entry stays");
        s.processes(ps);
        let snap = s.step(6.0);
        assert!(snap.groups.iter().find(|x| x.id == "renders").unwrap().paused_flag, "the window shows it as paused");
        s.j.command(Command::Resume("renders".into()));
        assert_eq!(s.paused(10), 0, "Resume resumed it");
    }

    #[test]
    fn step_win_l_turns_off_manual_game_and_frees_slots() {
        // Regression at the level of the main loop: slots must not be held all night.
        let mut s = Test::new("run-win-l");
        s.processes(vec![]);
        s.step(0.0);
        s.j.command(Command::GameMode(true));
        assert_eq!(s.step(2.0).taken_slots, 3);
        s.env.lock().unwrap().locked = true;
        let snap = s.step(4.0);
        assert_eq!((snap.mode, snap.game_manual, snap.taken_slots), (Mode::Away, false, 0));
        assert_eq!(snap.error, Some(Msg::GameOffLocked));
        assert!(!s.locks.join("slot-1.lock").exists());
    }

    #[test]
    fn step_auto_game_after_hour_idle_frees_slots() {
        // Regression: a full screen game in its menu held automatic game mode and the slots all night.
        let mut s = Test::new("run-game-idle");
        let p = Rules::builtin();
        s.f.lock().unwrap().add(10, 7);
        s.processes(vec![process_id(&p, (10, 7), "renders", "ffmpeg", Protection::Free, false, false)]);
        let game = crate::engine::modes::FullscreenWindow { id: (77, 1), d3: 0.0, game_path: true, exception: false, presence: true };
        s.env.lock().unwrap().result.window = Some(game);
        s.step(0.0);
        let snap = s.step(6.0);
        assert_eq!((snap.mode, snap.taken_slots), (Mode::Game, 3), "a game from steamapps turned game mode on by itself");
        assert_eq!(s.values(10).0, ffi::IDLE_PRIORITY_CLASS);
        s.env.lock().unwrap().idle = 3599;
        assert_eq!(s.step(3600.0).taken_slots, 3, "under an hour it still holds");
        s.env.lock().unwrap().idle = 3600;
        let snap = s.step(3602.0);
        assert_eq!((snap.mode, snap.taken_slots), (Mode::Present, 0), "after an hour the slots are released");
        assert!(!s.locks.join("slot-1.lock").exists() && !s.locks.join("slot-3.lock").exists());
        assert_eq!(s.values(10).0, ffi::BELOW_NORMAL_PRIORITY_CLASS, "background back to the present level");
        assert!(matches!(snap.error, Some(Msg::GameOffIdle) | Some(Msg::GameOffIdleSlots)), "{:?}", snap.error);
        // The night goes on: the slots are not taken again.
        s.env.lock().unwrap().idle = 20_000;
        assert_eq!(s.step(20_000.0).taken_slots, 0);
        // The user came back: the game turns on again.
        s.env.lock().unwrap().idle = 0;
        s.step(20_002.0);
        assert_eq!(s.step(20_008.0).mode, Mode::Game);
    }

    #[test]
    fn step_auto_free_vram_only_on_ai_growth() {
        // Regression: VRAM above the threshold was held by the game and the engine freed every minute.
        let mut s = Test::new("run-vram");
        let p = Rules::builtin();
        let mut model = process_id(&p, (20, 1), "local_models", "ollama", Protection::Free, false, false);
        s.f.lock().unwrap().add(20, 1);
        s.processes(vec![model.clone()]);
        s.env.lock().unwrap().result.card_used = 7_500 << 20;
        s.j.command(Command::GameMode(true));
        let mut t = 0.0;
        while t <= 300.0 {
            s.step(t);
            t += 2.0;
        }
        assert_eq!(s.j.free_count, 1, "five minutes of a game with the game's VRAM: one freeing, not five");
        // The model was loaded again (AI VRAM grew by 2 GB): another freeing.
        model.g = ProcessGpu { vram: 2 << 30, ..Default::default() };
        s.processes(vec![model]);
        s.env.lock().unwrap().result.card_used = 7_500 << 20;
        s.step(302.0);
        assert_eq!(s.j.free_count, 2);
        assert!(needs_auto_free(Mode::Game, true, 100.0, 0.0, 0, None));
        assert!(!needs_auto_free(Mode::Game, true, 59.0, 0.0, 0, None), "at most once a minute");
        assert!(!needs_auto_free(Mode::Present, true, 100.0, 0.0, 0, None), "not outside a game");
    }

    #[test]
    fn vram_warning_threshold_from_card_or_mb() {
        let mut s = Test::new("run-vram-threshold");
        s.processes(vec![]);
        s.env.lock().unwrap().result.card_used = 7_000 << 20;
        assert!(s.step(0.0).vram_warning, "7 000 MiB is above 85 % of 8 GiB (6 963 MiB)");
        s.j.set_card_bytes(0);
        let snap = s.step(2.0);
        assert!(!snap.vram_warning && snap.config.vram_threshold_bytes == 0, "unknown card size: no warning");
        let mut s = Test::with_config("run-vram-mb", "{\"vram_warn_mb\": 7200}");
        s.processes(vec![]);
        s.env.lock().unwrap().result.card_used = 7_000 << 20;
        assert!(!s.step(0.0).vram_warning, "vram_warn_mb 7 200 wins over the percent");
        s.j.set_card_bytes(0);
        s.env.lock().unwrap().result.card_used = 7_300 << 20;
        assert!(s.step(2.0).vram_warning, "vram_warn_mb works without the card size");
    }

    #[test]
    fn local_models_off_opens_no_connection() {
        // Without local_models.enabled the free function is never called: not on a click, not in a game above the threshold.
        let mut s = Test::with_config("run-no-network", "{}");
        let p = Rules::builtin();
        assert_eq!((s.j.ollama, s.j.comfy), (None, None));
        s.processes(vec![process_id(&p, (20, 1), "local_models", "ollama", Protection::Free, false, false)]);
        s.env.lock().unwrap().result.card_used = 7_900 << 20;
        let snap = s.step(0.0);
        assert!(!snap.groups.iter().find(|x| x.id == "local_models").unwrap().can_free, "no Free VRAM button");
        s.j.command(Command::FreeVram);
        s.j.command(Command::GameMode(true));
        for i in 1..100 {
            s.step(i as f64 * 2.0);
        }
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(s.free_calls.lock().unwrap().len(), 0, "no network call at all");
        // Turned on in the settings: the configured ports on 127.0.0.1 are used.
        let mut n = s.j.config.clone();
        n.local_models = true;
        s.j.command(Command::SaveSettings(n));
        assert_eq!((s.j.ollama, s.j.comfy), (Some(11434), Some(8188)));
        s.j.command(Command::FreeVram);
        assert_eq!(s.free_calls(), 1);
        assert_eq!(s.free_calls.lock().unwrap()[0], (Some(11434), Some(8188)));
    }

    #[test]
    fn refuse_if_window_class_changes_nothing() {
        let mut s = Test::with_config("run-refuse", "{\"refuse_if_window_class\": [\"OtherPriorityTool\"], \"local_models\": {\"enabled\": true}}");
        let p = Rules::builtin();
        s.f.lock().unwrap().add(10, 7);
        s.processes(vec![process_id(&p, (10, 7), "renders", "ffmpeg", Protection::Free, false, false)]);
        s.env.lock().unwrap().windows = vec!["OtherPriorityTool".into()];
        let snap = s.step(0.0);
        assert_eq!(s.values(10), (ffi::NORMAL_PRIORITY_CLASS, 2, 2, 5), "nothing lowered while the other tool runs");
        assert_eq!(snap.error, Some(Msg::OtherTool("OtherPriorityTool".into())));
        s.j.command(Command::Pause("renders".into()));
        assert_eq!(s.paused(10), 0, "no pause either");
        s.j.command(Command::GameMode(true));
        assert_eq!(s.step(2.0).taken_slots, 0, "no slots");
        s.j.command(Command::FreeVram);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(s.free_calls.lock().unwrap().len(), 0, "no network");
        s.j.command(Command::GameMode(false));
        // The other tool closed: yieldwren starts working.
        s.env.lock().unwrap().windows.clear();
        s.step(4.0);
        assert_eq!(s.values(10).0, ffi::BELOW_NORMAL_PRIORITY_CLASS);
        // It opens again: our change is given back at once.
        s.env.lock().unwrap().windows = vec!["OtherPriorityTool".into()];
        s.step(6.0);
        assert_eq!(s.values(10).0, ffi::NORMAL_PRIORITY_CLASS);
        assert!(s.j.priorities.entries.is_empty());
    }

    #[test]
    fn no_data_folder_changes_nothing() {
        let mut s = Test::new("run-no-folder");
        let p = Rules::builtin();
        s.j.no_data_folder = true;
        s.f.lock().unwrap().add(10, 7);
        s.processes(vec![process_id(&p, (10, 7), "renders", "ffmpeg", Protection::Free, false, false)]);
        let snap = s.step(0.0);
        assert_eq!(s.values(10), (ffi::NORMAL_PRIORITY_CLASS, 2, 2, 5), "no journal, no change");
        assert_eq!(snap.error, Some(Msg::NoDataFolder));
        s.j.command(Command::Pause("renders".into()));
        assert_eq!(s.paused(10), 0);
    }

    #[test]
    fn settings_are_saved_into_config_json() {
        let mut s = Test::with_config("run-save", "{\"my_key\": 1, \"vram_warn_mb\": 6800, \"away_after_minutes\": 5}");
        let mut n = s.j.config.clone();
        n.idle_minutes = 9;
        n.game_auto = false;
        s.j.command(Command::SaveSettings(n));
        let j = crate::json::parse(&std::fs::read_to_string(s.dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(j.get("away_after_minutes").u(), Some(9));
        assert_eq!(j.get("game_mode_auto").b(), Some(false));
        assert_eq!((j.get("my_key").u(), j.get("vram_warn_mb").u()), (Some(1), Some(6800)), "other keys stay");
        assert_eq!(s.j.config.idle_minutes, 9);
        // Changed outside the app: nothing is saved and the window is told.
        std::fs::write(s.dir.join("config.json"), "{\"away_after_minutes\": 30}").unwrap();
        let mut n = s.j.config.clone();
        n.idle_minutes = 11;
        s.j.command(Command::SaveSettings(n));
        assert_eq!(std::fs::read_to_string(s.dir.join("config.json")).unwrap(), "{\"away_after_minutes\": 30}");
        s.processes(vec![]);
        assert_eq!(s.step(0.0).error, Some(Msg::ConfigChanged));
    }

    #[test]
    fn step_comfyui_after_free_is_freed_and_model_not() {
        // Regression: the "freed" state went only to the local model, even when only ComfyUI was freed.
        let mut s = Test::new("run-comfy-freed");
        let p = Rules::builtin();
        s.processes(vec![
            process_id(&p, (20, 1), "local_models", "ollama", Protection::Free, false, false),
            process_id(&p, (21, 1), "comfyui", "python", Protection::Free, false, false),
        ]);
        let (tx, rx) = channel();
        tx.send(FreeOutcome { ollama: 0, comfy: true, error: None }).unwrap();
        s.j.freeing = Some((rx, 0.0));
        let snap = s.step(1.0);
        let w = |id: &str| snap.groups.iter().find(|x| x.id == id).unwrap().freed;
        assert!(w("comfyui"), "ComfyUI freed after /free");
        assert!(!w("local_models"), "Ollama freed nothing");
        // A freeing that does not finish is dropped after a while and another click works.
        let (_tx2, rx2) = channel::<FreeOutcome>();
        s.j.freeing = Some((rx2, 10.0));
        s.step(10.0 + FREE_MAX_S + 1.0);
        assert!(s.j.freeing.is_none());
    }

    #[test]
    fn step_end_orphans_skips_under_slot() {
        let mut s = Test::new("run-end");
        let p = Rules::builtin();
        s.f.lock().unwrap().add(30, 1);
        s.f.lock().unwrap().add(31, 1);
        s.processes(vec![
            process_id(&p, (30, 1), "orphans", "chrome-headless-shell", Protection::Free, false, true),
            process_id(&p, (31, 1), "orphans", "python", Protection::Free, true, true),
        ]);
        s.step(0.0);
        s.j.command(Command::End("renders".into(), None));
        assert!(!s.f.lock().unwrap().processes[&30].ended, "End works only for the orphans group");
        s.j.command(Command::End("orphans".into(), None));
        let f = s.f.lock().unwrap();
        assert!(f.processes[&30].ended);
        assert!(!f.processes[&31].ended, "a process under a foreign slot is not ended");
    }

    /// End from the window carries the list the user saw at the first click: an orphan that appeared after it stays.
    #[test]
    fn end_only_ends_what_the_first_click_saw() {
        let mut s = Test::new("run-end-seen");
        let p = Rules::builtin();
        for pid in [40, 41] {
            s.f.lock().unwrap().add(pid, 1);
        }
        s.processes(vec![process_id(&p, (40, 1), "orphans", "chrome-headless-shell", Protection::Free, false, true)]);
        let snap = s.step(0.0);
        let seen = snap.groups.iter().find(|g| g.id == "orphans").map(|g| g.end_ids.clone()).unwrap();
        assert_eq!(seen, vec![(40, 1)]);
        // a new orphan between the first and the second click
        s.processes(vec![
            process_id(&p, (40, 1), "orphans", "chrome-headless-shell", Protection::Free, false, true),
            process_id(&p, (41, 1), "orphans", "chrome-headless-shell", Protection::Free, false, true),
        ]);
        s.step(2.0);
        s.j.command(Command::End("orphans".into(), Some(seen)));
        let f = s.f.lock().unwrap();
        assert!(f.processes[&40].ended);
        assert!(!f.processes[&41].ended, "not on the list from the first click");
    }

    /// Quit: everything yieldwren lowered or paused goes back, slots are released, the journal is empty, the PC may sleep.
    #[test]
    fn finish_restores_everything() {
        let mut s = Test::new("run-finish");
        let p = Rules::builtin();
        s.f.lock().unwrap().add(10, 7);
        let mut busy = process_id(&p, (10, 7), "renders", "ffmpeg.exe", Protection::Free, false, false);
        busy.cpu = 40.0;
        s.processes(vec![busy]);
        assert_eq!(s.step(0.0).mode, Mode::Present);
        assert_eq!(s.values(10).0, ffi::BELOW_NORMAL_PRIORITY_CLASS);
        assert!(s.j.command(Command::Pause("renders".into())));
        assert_eq!(s.paused(10), 1);
        s.j.command(Command::GameMode(true));
        assert_eq!(s.step(2.0).taken_slots, 3);
        assert_eq!(s.values(10).0, ffi::IDLE_PRIORITY_CLASS);
        assert!(s.j.performance_held && s.env.lock().unwrap().awake_calls == 1, "busy background work keeps the PC awake");
        s.j.finish();
        assert_eq!(s.values(10), (ffi::NORMAL_PRIORITY_CLASS, 2, 2, 5), "the original values");
        assert_eq!(s.paused(10), 0, "resumed");
        assert!(s.j.priorities.entries.is_empty());
        let j = super::super::journal::load(&s.dir.join("journal.json")).unwrap().unwrap();
        assert!(j.processes.is_empty() && j.lock_slots.is_empty(), "the journal is empty");
        assert_eq!(std::fs::read_dir(&s.locks).unwrap().count(), 0, "slots released");
        assert!(!s.j.performance_held && s.env.lock().unwrap().awake_calls == 2, "the PC may sleep again");
    }

    /// Start after a crash: a journal with a lowered and a paused process is restored before the first measurement.
    #[test]
    fn restore_after_crash_restores_from_the_journal() {
        let mut s = Test::new("run-crash");
        {
            let mut f = s.f.lock().unwrap();
            f.add(20, 9);
            let x = f.processes.get_mut(&20).unwrap();
            x.cpu = ffi::IDLE_PRIORITY_CLASS;
            x.io = 0;
            x.paused = 1;
        }
        std::fs::write(
            s.dir.join("journal.json"),
            r#"{"version": 2, "processes": [{"pid": 20, "created": "9", "exe": "ffmpeg.exe", "group": "renders",
              "cpu": [32, 64], "io": [2, 0], "gpu": null, "mem": null, "suspended": 1, "threads_before": 0, "reason": "manual"}], "slots": []}"#,
        )
        .unwrap();
        assert!(s.j.restore_after_crash() >= 1);
        assert_eq!(s.values(20), (ffi::NORMAL_PRIORITY_CLASS, 2, 2, 5), "the original values from the journal");
        assert_eq!(s.paused(20), 0, "resumed");
        assert!(s.j.priorities.entries.is_empty());
    }

    /// A Test with a journal from a crashed run (pid 20 lowered and paused) and a busy render (pid 10) that the engine lowers.
    fn crashed_run(name: &str) -> Test {
        let s = Test::new(name);
        let p = Rules::builtin();
        {
            let mut f = s.f.lock().unwrap();
            f.add(10, 7);
            f.add(20, 9);
            let x = f.processes.get_mut(&20).unwrap();
            x.cpu = ffi::IDLE_PRIORITY_CLASS;
            x.io = 0;
            x.paused = 1;
        }
        std::fs::write(
            s.dir.join("journal.json"),
            r#"{"version": 2, "processes": [{"pid": 20, "created": "9", "exe": "ffmpeg.exe", "group": "renders",
              "cpu": [32, 64], "io": [2, 0], "gpu": null, "mem": null, "suspended": 1, "threads_before": 0, "reason": "manual"}], "slots": []}"#,
        )
        .unwrap();
        let mut busy = process_id(&p, (10, 7), "renders", "ffmpeg.exe", Protection::Free, false, false);
        busy.cpu = 40.0;
        s.processes(vec![busy]);
        s
    }

    /// After the loop: the crashed run was restored, what the loop lowered is back, the journal is empty, the last snapshot closes.
    fn assert_loop_gave_everything_back(s: &Test, seen: &[(u64, u32, bool)]) {
        assert!(seen.iter().any(|&(v, cpu, _)| v != u64::MAX && cpu == ffi::BELOW_NORMAL_PRIORITY_CLASS), "the loop lowered the render: {seen:?}");
        assert_eq!(seen.last().map(|x| (x.0, x.2)), Some((u64::MAX, true)), "the closing snapshot is published last: {seen:?}");
        assert_eq!(s.values(20), (ffi::NORMAL_PRIORITY_CLASS, 2, 2, 5), "the journal of the crashed run was restored");
        assert_eq!(s.paused(20), 0, "the process paused by the crashed run was resumed");
        assert_eq!(s.values(10), (ffi::NORMAL_PRIORITY_CLASS, 2, 2, 5), "what the loop lowered went back on quit");
        let j = super::super::journal::load(&s.dir.join("journal.json")).unwrap().unwrap();
        assert!(j.processes.is_empty() && j.lock_slots.is_empty(), "the journal is empty");
    }

    /// The engine thread body as the app runs it: restore after a crash at the start, give everything back after Quit.
    #[test]
    fn engine_loop_restores_at_start_and_gives_back_on_quit() {
        let mut s = crashed_run("run-loop-quit");
        s.j.test_time = Some(0.0);
        let (tx, rx) = channel::<Command>();
        let f = s.f.clone();
        let mut seen = Vec::new();
        let mut publish = |snap: Snapshot| {
            seen.push((snap.version, f.lock().unwrap().values(10).0, snap.closing));
            if snap.version != u64::MAX {
                tx.send(Command::Quit).unwrap();
            }
        };
        engine_loop(&mut s.j, &rx, &mut publish, false);
        assert_loop_gave_everything_back(&s, &seen);
    }

    /// The same when the window goes away without Quit (the Sender is dropped).
    #[test]
    fn engine_loop_gives_back_when_the_window_disappears() {
        let mut s = crashed_run("run-loop-gone");
        s.j.test_time = Some(0.0);
        let (tx, rx) = channel::<Command>();
        let mut tx = Some(tx);
        let f = s.f.clone();
        let mut seen = Vec::new();
        let mut publish = |snap: Snapshot| {
            seen.push((snap.version, f.lock().unwrap().values(10).0, snap.closing));
            tx.take();
        };
        engine_loop(&mut s.j, &rx, &mut publish, false);
        assert_loop_gave_everything_back(&s, &seen);
    }

    /// The real engine thread runs exactly this loop (a refactor must not bypass it).
    #[test]
    fn the_engine_thread_runs_engine_loop() {
        let src = include_str!("run.rs");
        let body = &src[src.find("pub fn start_with(").unwrap()..src.find("pub fn engine_loop(").unwrap()];
        assert_eq!(body.matches("engine_loop(&mut engine, &rx, &mut publish, true)").count(), 1, "start_with calls engine_loop once");
        assert!(!body.contains(".step()") && !body.contains(".command("), "no second loop in start_with");
    }

    /// Hard protection inside the engine step: a protected process sorted into a lowered group by a rule is never written,
    /// present, away or in a game.
    #[test]
    fn step_never_writes_a_protected_process() {
        let mut s = Test::new("run-protected");
        let p = Rules::builtin();
        for pid in [12, 13, 14] {
            s.f.lock().unwrap().add(pid, 7);
        }
        let mut shell = process_id(&p, (12, 7), "renders", "explorer.exe", Protection::Never, false, false);
        shell.cpu = 30.0;
        let agent = process_id(&p, (13, 7), "ai_agents", "explorer.exe", Protection::Never, false, false);
        let render = process_id(&p, (14, 7), "renders", "ffmpeg.exe", Protection::Free, false, false);
        s.processes(vec![shell, agent, render]);
        s.step(0.0);
        assert_eq!(s.values(14).0, ffi::BELOW_NORMAL_PRIORITY_CLASS, "the free neighbour is lowered");
        s.env.lock().unwrap().idle = 900;
        assert_eq!(s.step(2.0).mode, Mode::Away);
        s.env.lock().unwrap().idle = 1;
        s.j.command(Command::GameMode(true));
        assert_eq!(s.step(4.0).mode, Mode::Game);
        s.j.command(Command::Pause("renders".into()));
        s.j.command(Command::Pause("ai_agents".into()));
        s.step(6.0);
        let calls = s.f.lock().unwrap().calls.clone();
        assert!(calls.iter().any(|c| c.ends_with(" 14") || c.contains(" 14 ")), "the free process was changed: {calls:?}");
        for pid in [12, 13] {
            assert!(!calls.iter().any(|c| c.split(' ').nth(1) == Some(&pid.to_string())), "protected pid {pid} written: {calls:?}");
            assert_eq!(s.values(pid), (ffi::NORMAL_PRIORITY_CLASS, 2, 2, 5));
        }
    }

    #[test]
    fn second_engine_with_same_mutex_does_not_start() {
        // Regression: the engine dropped the information that the mutex already existed.
        let name = format!("Local\\yieldwren-test-{}", ffi::my_pid());
        let first_one = acquire_engine_mutex(&name);
        assert!(first_one.is_some());
        assert!(acquire_engine_mutex(&name).is_none(), "a second engine with the same journal does not get the mutex");
        drop(first_one);
        assert!(acquire_engine_mutex(&name).is_some(), "after the first one ended it does");
    }
}
