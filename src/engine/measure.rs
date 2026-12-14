// Measuring: process list (NtQuerySystemInformation), classification into groups with a cache by (pid, creation time),
// processor like Task Manager (percent of the whole PC), RAM like the Memory column (private working set), GPU and VRAM from PDH,
// Orphans, media transfer, RustDesk, the foreground window and the whole PC for the last minute.
// Path and command line are read only for a new (pid, creation time); the command line is used in memory for
// classification and dropped at once (never stored or printed). The cache drops processes that no longer run.
use super::gpu::{GpuCollector, ProcessGpu};
use super::modes::FullscreenWindow;
use super::presence;
use super::rules::{self, Classification, Input, Protection, Rules};
use crate::ffi::{self, RawProcess};
use std::collections::{HashMap, HashSet, VecDeque};

pub type Id = (u32, u64);

/// Default for `orphans.after_seconds`: an orphaned process must be without a parent at least this long (the parent may have just ended normally).
pub const ORPHAN_AFTER_S: u64 = 600;

/// Exes for which reading the command line pays off (rules by command, agent jobs, media, RustDesk, Orphans).
const WANTS_CMD: &[&str] = &[
    "bash.exe",
    "sh.exe",
    "python.exe",
    "pythonw.exe",
    "java.exe",
    "javaw.exe",
    "claude.exe",
    "node.exe",
    "chrome-headless-shell.exe",
    "chrome.exe",
    "ffmpeg.exe",
    "ffprobe.exe",
    "rustdesk.exe",
];

/// Creative apps that turn on game mode when in the foreground with heavy GPU use. Their children
/// (for example ffmpeg.exe of Topaz) are the user's work and the hard guard never changes them.
pub const CREATIVE_APPS: &[&str] = &["topaz*.exe", "*premiere*.exe", "lightroom*.exe", "blender.exe", "resolve.exe", "adobe media encoder.exe"];

/// What is remembered about a process (without path and command line).
#[derive(Clone, Debug)]
pub struct ProcessInfo {
    /// Exe name for display (without .exe).
    pub display: String,
    pub exe_m: String,
    pub classification: Classification,
    pub protection: Protection,
    pub game_path: bool,
    pub game_exception: bool,
    pub creative: bool,
    /// Label from `label_after` (a file name, nothing else from the command line).
    pub line: Option<String>,
    /// Media ffmpeg that is transferring (ErsatzTV, Jellyfin HLS).
    pub transfer: bool,
    pub rustdesk_cm: bool,
    /// Process type that counts as Orphan after losing its parent (agent puppeteer, node and python).
    pub orphan_candidate: bool,
    pub cpu_before: u64,
}

/// Reads the path and command line of a process (Windows or a fake in tests). The process is opened with the least rights and
/// the creation time is verified.
pub trait Counter {
    fn path_and_cmd(&mut self, pid: u32, created: u64, wants_cmd: bool) -> (Option<String>, Option<String>);
}

pub struct RealCounter;

impl Counter for RealCounter {
    fn path_and_cmd(&mut self, pid: u32, created: u64, wants_cmd: bool) -> (Option<String>, Option<String>) {
        let Ok(h) = ffi::open_verified(pid, created, ffi::PROCESS_QUERY_LIMITED_INFORMATION) else { return (None, None) };
        let c = ffi::process_path(&h);
        let cmd = if wants_cmd { ffi::command_line(&h) } else { None };
        (c, cmd)
    }
}

/// One process in this measurement.
#[derive(Clone, Debug)]
pub struct Process {
    pub id: Id,
    pub ppid: u32,
    pub group: usize,
    pub classification: Classification,
    pub protection: Protection,
    pub display: String,
    pub exe_m: String,
    pub cpu: f32,
    pub ram: u64,
    pub g: ProcessGpu,
    pub orphan: bool,
    pub under_slot: bool,
    pub line: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub processes: Vec<Process>,
    pub live: HashSet<Id>,
    pub window: Option<FullscreenWindow>,
    pub creative: Option<Id>,
    pub hung: Option<String>,
    pub rustdesk: bool,
    pub media_transfer: bool,
    pub card_used: u64,
    pub whole_cpu: f32,
    pub whole_gpu: f32,
    pub whole_ram: f32,
    pub valid_percents: bool,
}

/// Displayed exe name (without .exe, the Claude app and agent Chrome in plain words).
fn display(exe: &str, path: Option<&str>) -> String {
    let m = exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE")).unwrap_or(exe);
    let ml = m.to_lowercase();
    if ml == "claude" && path.is_some_and(|c| c.contains("\\windowsapps\\")) {
        return "Claude app".into();
    }
    if ml == "chrome-headless-shell" {
        return "agent Chrome".into();
    }
    m.to_string()
}

/// The media ffmpeg command line is transferring (not thumbnails): ErsatzTV always, Jellyfin only HLS.
pub fn is_transfer(ancestor_media: &str, cmd: &str) -> bool {
    if ancestor_media.starts_with("ersatztv") {
        return !cmd.contains("-f image2") && !cmd.contains("-vframes 1") && !cmd.contains("-frames:v 1");
    }
    if ancestor_media.starts_with("jellyfin") {
        let hls = cmd.contains("-f hls") || cmd.contains(".m3u8") || cmd.contains("-hls_segment");
        let preview = cmd.contains("trickplay") || cmd.contains("-f image2") || cmd.contains("-vframes 1") || cmd.contains("-frames:v 1");
        return hls && !preview;
    }
    false
}

/// Orphan candidate: agent Chrome (puppeteer) always; node and python only with a command in the configured script folders
/// (`orphans.script_dirs`), in the puppeteer cache or as an MCP server (the user's own scripts elsewhere are never marked); Git Bash
/// tools (bash, sh, sleep, head and others from Git\usr\bin) left without a parent after agent jobs.
pub fn orphan_candidate(exe: &str, path: Option<&str>, cmd: Option<&str>, script_dirs: &[String]) -> bool {
    if exe == "chrome-headless-shell.exe" {
        return true;
    }
    if path.is_some_and(|c| c.contains("\\git\\usr\\bin\\") || c.contains("\\git\\bin\\")) {
        return true;
    }
    if matches!(exe, "node.exe" | "python.exe" | "pythonw.exe") {
        let Some(c) = cmd else { return false };
        return script_dirs.iter().any(|d| !d.is_empty() && c.contains(d.as_str()))
            || c.contains("/.cache/puppeteer/")
            || c.contains("mcp-server")
            || c.contains("@modelcontextprotocol");
    }
    path.is_some_and(|c| c.contains("\\.cache\\puppeteer\\"))
}

/// The hard guard of a process with its ancestors: `rules::protect`, and children of creative apps (Topaz ffmpeg, Premiere
/// encoding) are the user's work, a guard the JSON rules cannot bypass either. `exe` and `path` lowercase.
pub fn protection_for(pid: u32, exe: &str, path: Option<&str>, ancestors: &[(String, usize)], never_extra: &[String], my_pid: u32) -> Protection {
    if ancestors.iter().any(|(e, _)| CREATIVE_APPS.iter().any(|x| rules::pattern_matches(x, e))) {
        return Protection::Never;
    }
    rules::protect(pid, exe, path, never_extra, my_pid)
}

pub struct Measurement {
    pub rules: Rules,
    cache: HashMap<Id, ProcessInfo>,
    collect: ProcessCollector,
    gpu: GpuCollector,
    sys_before: Option<(u64, u64, u64)>,
    /// (time s, processor, GPU, RAM) for the last minute.
    pub history: VecDeque<(f64, f32, f32, f32)>,
    pub ram_total: u64,
    vram_before: HashMap<Id, u64>,
    /// Group whose process took VRAM last (growth of at least 100 MB).
    pub vram_last: Option<crate::state::Name>,
    /// Since when (now_s) the process has no live parent: orphan age counts from the parent's exit, not from the process start.
    orphan_since: HashMap<Id, f64>,
    /// `orphans.after_seconds` from the config.
    pub orphan_after_s: u64,
    /// `orphans.script_dirs` from the config (lowercase, with /).
    pub script_dirs: Vec<String>,
}

use crate::ffi::ProcessCollector;

impl Measurement {
    pub fn new(rules: Rules) -> Self {
        Measurement {
            rules,
            cache: HashMap::new(),
            collect: ProcessCollector::new(),
            gpu: GpuCollector::new(),
            sys_before: None,
            history: VecDeque::new(),
            ram_total: 0,
            vram_before: HashMap::new(),
            vram_last: None,
            orphan_since: HashMap::new(),
            orphan_after_s: ORPHAN_AFTER_S,
            script_dirs: Vec::new(),
        }
    }

    /// One measurement on the live PC. `slot_holders` = PIDs from the slot-N.lock files (foreign).
    pub fn measure_now(&mut self, now_s: f64, slot_holders: &[u32]) -> Outcome {
        let raw_items = self.collect.take();
        let sys = ffi::system_times();
        let g = self.gpu.collect();
        let (total, free_mem) = ffi::ram_total_and_free();
        self.ram_total = total;
        let foreground = ffi::foreground();
        let (cpu_sys, whole_cpu) = match (self.sys_before, sys) {
            (Some((i0, k0, u0)), Some((i1, k1, u1))) => {
                let total_d = (k1.saturating_sub(k0) + u1.saturating_sub(u0)).max(1);
                let idle = i1.saturating_sub(i0);
                (total_d, (100.0 * (1.0 - idle as f64 / total_d as f64)).clamp(0.0, 100.0) as f32)
            }
            _ => (0, 0.0),
        };
        self.sys_before = sys;
        let mut v = self.handle(&raw_items, cpu_sys, &g.processes, slot_holders, now_s, &mut RealCounter);
        v.card_used = g.card_used;
        v.whole_cpu = whole_cpu;
        v.whole_gpu = g.overall;
        v.whole_ram = if total > 0 { (100.0 * (total - free_mem.min(total)) as f64 / total as f64) as f32 } else { 0.0 };
        v.valid_percents = g.valid_percents && cpu_sys > 0;
        if let Some(p) = foreground {
            self.foreground_window(&mut v, &p);
        }
        self.history.push_back((now_s, v.whole_cpu, v.whole_gpu, v.whole_ram));
        while self.history.front().is_some_and(|h| now_s - h.0 > 60.0) || self.history.len() > 60 {
            self.history.pop_front();
        }
        v
    }

    fn foreground_window(&self, v: &mut Outcome, p: &ffi::Foreground) {
        let Some(pr) = v.processes.iter().find(|x| x.id.0 == p.pid) else { return };
        let info = self.cache.get(&pr.id);
        if p.hung {
            v.hung = Some(pr.display.clone());
        }
        let class_exception = self.rules.games.exception_classes.contains(&p.class);
        if p.fullscreen {
            let lock = matches!(pr.exe_m.as_str(), "lockapp.exe" | "logonui.exe");
            v.window = Some(FullscreenWindow {
                id: pr.id,
                d3: pr.g.d3,
                game_path: info.is_some_and(|i| i.game_path),
                exception: class_exception || info.is_none_or(|i| i.game_exception),
                presence: !lock && !class_exception,
            });
        }
        // Creative app in the foreground with heavy GPU use (even without full screen).
        if v.creative.is_none() && info.is_some_and(|i| i.creative) && pr.g.percent >= self.rules.games.threshold_3d {
            v.creative = Some(pr.id);
        }
    }

    /// Pure part of the measurement (testable): classification, percentages, Orphans, slots, transfer, RustDesk.
    pub fn handle(
        &mut self,
        raw_items: &[RawProcess],
        cpu_sys: u64,
        gpu: &HashMap<u32, ProcessGpu>,
        slot_holders: &[u32],
        now_s: f64,
        counter: &mut dyn Counter,
    ) -> Outcome {
        // The process sampling failed (empty list): nothing is purged, neither the cache nor orphans (the engine sees it as empty
        // `live` and keeps its entries too).
        if raw_items.is_empty() {
            return Outcome::default();
        }
        let ja = ffi::my_pid();
        // Parent before child: by creation time.
        let mut order: Vec<&RawProcess> = raw_items.iter().filter(|p| p.pid != 0).collect();
        order.sort_by_key(|p| (p.created, p.pid));
        let by_pid: HashMap<u32, &RawProcess> = raw_items.iter().map(|p| (p.pid, p)).collect();
        let parent_alive = |p: &RawProcess| by_pid.get(&p.ppid).is_some_and(|r| r.created <= p.created && r.pid != p.pid);
        let mut live = HashSet::with_capacity(order.len());
        let mut orphan: HashMap<u32, bool> = HashMap::new();
        let mut out = Outcome::default();
        for p in &order {
            let id = (p.pid, p.created);
            live.insert(id);
            if !self.cache.contains_key(&id) {
                let info = self.classify_new(p, &by_pid, counter, ja);
                self.cache.insert(id, info);
            }
            let info = self.cache.get_mut(&id).unwrap();
            let cpu = if cpu_sys > 0 && info.cpu_before > 0 && p.cpu_time >= info.cpu_before {
                (100.0 * (p.cpu_time - info.cpu_before) as f64 / cpu_sys as f64).min(100.0) as f32
            } else {
                0.0
            };
            info.cpu_before = p.cpu_time.max(1);
            out.rustdesk |= info.rustdesk_cm;
            out.media_transfer |= info.transfer;
            // Orphan: a candidate without a live parent for at least 10 minutes since we first saw the parent missing
            // (at startup it is unknown when the parent ended, so it counts from startup), or a child of an orphan.
            let parent_orphan = parent_alive(p) && orphan.get(&p.ppid).copied().unwrap_or(false);
            let orphan_s = if info.orphan_candidate && !parent_alive(p) { now_s - *self.orphan_since.entry(id).or_insert(now_s) } else { 0.0 };
            let is_orphan = info.orphan_candidate
                && info.protection != Protection::Never
                && ((!parent_alive(p) && orphan_s >= self.orphan_after_s as f64) || parent_orphan);
            orphan.insert(p.pid, is_orphan);
            let group = if is_orphan { self.rules.orphans } else { info.classification.group };
            out.processes.push(Process {
                id,
                ppid: p.ppid,
                group,
                classification: info.classification,
                protection: info.protection,
                display: info.display.clone(),
                exe_m: info.exe_m.clone(),
                cpu,
                ram: p.ram,
                g: gpu.get(&p.pid).copied().unwrap_or_default(),
                orphan: is_orphan,
                under_slot: false,
                line: info.line.clone(),
            });
        }
        // Under a slot holder: some ancestor holds a foreign slot (PID in the slot).
        let holders: HashSet<u32> = slot_holders.iter().copied().filter(|&d| d != ja && d != 0).collect();
        if !holders.is_empty() {
            for x in out.processes.iter_mut() {
                let mut cur = by_pid.get(&x.id.0).copied();
                for _ in 0..64 {
                    let Some(a) = cur else { break };
                    if holders.contains(&a.pid) {
                        x.under_slot = true;
                        break;
                    }
                    cur = by_pid.get(&a.ppid).copied().filter(|r| r.created <= a.created && r.pid != a.pid);
                }
            }
        }
        // OBS while recording: the obs64 video encoder runs.
        out.creative = out.processes.iter().find(|x| x.exe_m == "obs64.exe" && x.g.enc >= 1.0).map(|x| x.id);
        // VRAM last: the group of the process whose VRAM grew by at least 100 MB.
        let mut newest: Option<(u64, usize)> = None;
        for x in &out.processes {
            let before = self.vram_before.get(&x.id).copied().unwrap_or(0);
            if x.g.vram > before + 100 * 1024 * 1024 && newest.is_none_or(|(n, _)| x.id.1 > n) {
                newest = Some((x.id.1, x.group));
            }
        }
        if let Some((_, k)) = newest {
            self.vram_last = Some(self.rules.groups[k].name.clone());
        }
        self.vram_before = out.processes.iter().filter(|x| x.g.vram > 0).map(|x| (x.id, x.g.vram)).collect();
        self.cache.retain(|k, _| live.contains(k));
        self.orphan_since.retain(|k, _| live.contains(k));
        out.live = live;
        out
    }

    fn classify_new(&self, p: &RawProcess, by_pid: &HashMap<u32, &RawProcess>, counter: &mut dyn Counter, ja: u32) -> ProcessInfo {
        let exe_m = p.name.to_lowercase();
        let wants_cmd = WANTS_CMD.contains(&exe_m.as_str());
        let (path, cmd) = counter.path_and_cmd(p.pid, p.created, wants_cmd);
        let path_l = path.as_ref().map(|c| c.to_lowercase().replace('/', "\\"));
        let cmd_l = cmd.as_ref().map(|c| c.to_lowercase().replace('\\', "/"));
        drop(cmd);
        // Parent and ancestors (only those created before the child and present in the cache).
        let mut ancestors: Vec<(String, usize)> = Vec::new();
        let mut parent: Option<(String, usize)> = None;
        let mut cur = by_pid.get(&p.ppid).copied().filter(|r| r.created <= p.created && r.pid != p.pid);
        for i in 0..32 {
            let Some(a) = cur else { break };
            let Some(ia) = self.cache.get(&(a.pid, a.created)) else { break };
            if i == 0 {
                parent = Some((ia.exe_m.clone(), ia.classification.group));
            }
            ancestors.push((ia.exe_m.clone(), ia.classification.group));
            cur = by_pid.get(&a.ppid).copied().filter(|r| r.created <= a.created && r.pid != a.pid);
        }
        let v = Input {
            exe: &exe_m,
            path: path_l.as_deref(),
            cmd: cmd_l.as_deref(),
            parent: parent.as_ref().map(|(e, k)| (e.as_str(), *k)),
            ancestors: &ancestors,
        };
        let classification = self.rules.classify(&v);
        let protection = protection_for(p.pid, &exe_m, path_l.as_deref(), &ancestors, &self.rules.never_exe, ja);
        let groups = &self.rules.groups;
        let ancestor_media = ancestors.iter().find(|(_, k)| groups[*k].media_server).map(|(e, _)| e.clone());
        let transfer = matches!(exe_m.as_str(), "ffmpeg.exe")
            && groups[classification.group].media_server
            && ancestor_media.as_deref().is_some_and(|m| cmd_l.as_deref().is_some_and(|c| is_transfer(m, c)));
        let line = self.rules.label(&classification, cmd_l.as_deref());
        let games = &self.rules.games;
        ProcessInfo {
            display: display(&p.name, path_l.as_deref()),
            game_path: path_l.as_deref().is_some_and(|c| self.rules.game_path(c)),
            game_exception: games.exception_exe.iter().any(|x| rules::pattern_matches(x, &exe_m)) || games.browsers.contains(&exe_m),
            creative: CREATIVE_APPS.iter().any(|x| rules::pattern_matches(x, &exe_m)),
            line,
            transfer,
            rustdesk_cm: presence::rustdesk_connection(&exe_m, cmd_l.as_deref()),
            // A group with `can_be_orphan: false` never (for example a job launcher that drives live work without a parent).
            orphan_candidate: orphan_candidate(&exe_m, path_l.as_deref(), cmd_l.as_deref(), &self.script_dirs)
                && self.rules.groups[classification.group].can_be_orphan,
            exe_m,
            classification,
            protection,
            cpu_before: 0,
        }
    }

    pub fn whole_pc(&self) -> crate::state::WholePc {
        crate::state::WholePc {
            processor: self.history.iter().map(|h| h.1).collect(),
            gpu: self.history.iter().map(|h| h.2).collect(),
            ram: self.history.iter().map(|h| h.3).collect(),
            ram_total: self.ram_total,
        }
    }

    /// Releases buffers (e.g. while closed for long). The classification cache stays.
    pub fn saves(&mut self) {
        self.collect.release();
    }

    pub fn cache_size(&self) -> usize {
        self.cache.len()
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Fake reader: pid -> (path, command line).
    #[derive(Default)]
    pub struct FakeCounter {
        pub data: HashMap<u32, (Option<String>, Option<String>)>,
        pub reads: Vec<u32>,
    }

    impl Counter for FakeCounter {
        fn path_and_cmd(&mut self, pid: u32, _created: u64, wants_cmd: bool) -> (Option<String>, Option<String>) {
            self.reads.push(pid);
            let (c, k) = self.data.get(&pid).cloned().unwrap_or((None, None));
            (c, if wants_cmd { k } else { None })
        }
    }

    pub fn sp(pid: u32, ppid: u32, created: u64, name: &str, cpu: u64, ram: u64) -> RawProcess {
        RawProcess { pid, ppid, created, cpu_time: cpu, ram, name: name.into(), threads_n: 1, paused_flag: false, paused_threads: 0 }
    }

    const S: u64 = 10_000_000; // 1 s in FILETIME

    fn tree() -> (Vec<RawProcess>, FakeCounter) {
        let t = 134_000_000_000_000_000u64;
        let mut c = FakeCounter::default();
        let mut d = |pid: u32, path: &str, cmd: &str| {
            c.data.insert(pid, (Some(path.to_string()), Some(cmd.to_string())));
        };
        d(100, r"C:\Program Files\Git\usr\bin\bash.exe", "bash jobs/run.sh jobs/team/job-alpha.md alpha");
        d(101, r"C:\home\me\AppData\Roaming\npm\node_modules\@anthropic-ai\claude-code\claude.exe", "claude -p x");
        d(102, r"C:\ffmpeg\bin\ffmpeg.exe", "ffmpeg -i a.mp4 b.mp4");
        d(200, r"C:\Program Files\ErsatzTV\ErsatzTV.exe", "ersatztv");
        d(201, r"C:\ffmpeg\ffmpeg.exe", "ffmpeg -re -i x -f mpegts pipe:1");
        d(300, r"C:\Program Files\Jellyfin\Server\jellyfin.exe", "jellyfin");
        d(301, r"C:\Program Files\Jellyfin\Server\ffmpeg.exe", "ffmpeg -i film.mkv -f image2 -vframes 1 trickplay/x.jpg");
        d(400, r"C:\home\me\.cache\puppeteer\chrome-headless-shell\win64\chrome-headless-shell.exe", "chrome-headless-shell --remote-debugging-pipe");
        d(401, r"C:\home\me\.cache\puppeteer\chrome-headless-shell\win64\chrome-headless-shell.exe", "chrome-headless-shell --type=renderer");
        d(500, r"C:\Program Files\nodejs\node.exe", "node e:/own/server.js");
        d(600, r"C:\Program Files\RustDesk\rustdesk.exe", "rustdesk.exe --cm");
        d(700, r"C:\Python313\python.exe", "python queue/wait-for-slot.py ffmpeg");
        d(701, r"C:\ffmpeg\ffmpeg.exe", "ffmpeg -i x y");
        let v = vec![
            sp(4, 0, t - 9000 * S, "System", 0, 0),
            sp(100, 50, t - 3000 * S, "bash.exe", 0, 1 << 20),
            sp(101, 100, t - 2990 * S, "claude.exe", 0, 300 << 20),
            sp(102, 101, t - 100 * S, "ffmpeg.exe", 0, 50 << 20),
            sp(200, 60, t - 5000 * S, "ErsatzTV.exe", 0, 200 << 20),
            sp(201, 200, t - 50 * S, "ffmpeg.exe", 0, 80 << 20),
            sp(300, 60, t - 5000 * S, "jellyfin.exe", 0, 400 << 20),
            sp(301, 300, t - 40 * S, "ffmpeg.exe", 0, 30 << 20),
            // Orphaned agent Chrome: parent 999 does not exist, runs for 20 minutes; its renderer is an orphan too.
            sp(400, 999, t - 1200 * S, "chrome-headless-shell.exe", 0, 100 << 20),
            sp(401, 400, t - 1190 * S, "chrome-headless-shell.exe", 0, 60 << 20),
            // The user's node without a parent (terminal closed): not an orphan, because it is not from the script folders.
            sp(500, 998, t - 4000 * S, "node.exe", 0, 70 << 20),
            sp(600, 61, t - 10 * S, "rustdesk.exe", 0, 20 << 20),
            // A lock client holds a slot and an agent ffmpeg runs under it.
            sp(700, 101, t - 30 * S, "python.exe", 0, 10 << 20),
            sp(701, 700, t, "ffmpeg.exe", 0, 90 << 20),
        ];
        (v, c)
    }

    fn by(v: &Outcome, pid: u32) -> &Process {
        v.processes.iter().find(|p| p.id.0 == pid).unwrap()
    }

    #[test]
    fn classification_orphans_transfer_rustdesk_and_slot() {
        let (v, mut c) = tree();
        let mut m = Measurement::new(Rules::builtin());
        let r0 = m.handle(&v, 0, &HashMap::new(), &[700], 0.0, &mut c);
        assert!(!by(&r0, 400).orphan, "the parent is missing only since the first measurement: not 10 minutes yet");
        let r = m.handle(&v, 0, &HashMap::new(), &[700], 600.0, &mut c);
        let id = |p: &Process| m.rules.groups[p.group].id.clone();
        assert_eq!(id(by(&r, 101)), "ai_agents");
        assert_eq!(id(by(&r, 100)), "orphans", "a Git Bash shell without a parent for 10 minutes is orphaned");
        assert_eq!(by(&r, 100).line, None, "no label without label_after");
        assert_eq!(id(by(&r, 102)), "renders");
        assert_eq!(id(by(&r, 201)), "media_servers");
        assert_eq!(id(by(&r, 301)), "media_servers");
        assert!(r.media_transfer, "ErsatzTV is streaming");
        assert!(by(&r, 400).orphan && by(&r, 401).orphan);
        assert_eq!(id(by(&r, 400)), "orphans");
        assert!(!by(&r, 500).orphan, "the user's own node outside the script folders is not orphaned");
        assert!(r.rustdesk);
        assert!(by(&r, 701).under_slot && by(&r, 700).under_slot);
        assert_eq!(id(by(&r, 701)), "renders");
        assert!(!by(&r, 102).under_slot, "ffmpeg outside the slot");
        // Second measurement: neither path nor command is read again.
        let n = c.reads.len();
        m.handle(&v, 0, &HashMap::new(), &[], 1.0, &mut c);
        assert_eq!(c.reads.len(), n, "cache by (pid, creation time)");
    }

    #[test]
    fn labels_launchers_and_script_dirs_from_config() {
        // A group of job launchers with a label and can_be_orphan false, plus script folders from the config.
        let t_rules = r#"{"version":1,"groups":[{"id":"jobs","icon":"batch","background":true,"lower":true,"can_be_orphan":false,
            "label_after":"jobs/","label_until":".md","label_strip":"job-"}],
            "rules":[{"id":"launcher","group":"jobs","exe":["bash.exe"],"cmd_all":["jobs/",".md"]},
                     {"id":"inherit","group":"$parent","parent_group":["jobs"]}]}"#;
        let (v, mut c) = tree();
        let mut m = Measurement::new(Rules::from_text(t_rules).unwrap());
        m.script_dirs = vec!["e:/own/".into()];
        m.orphan_after_s = 60;
        m.handle(&v, 0, &HashMap::new(), &[], 0.0, &mut c);
        let r = m.handle(&v, 0, &HashMap::new(), &[], 60.0, &mut c);
        assert_eq!(m.rules.groups[by(&r, 100).group].id, "jobs");
        assert_eq!(by(&r, 100).line.as_deref(), Some("alpha"), "label from the command line, nothing else");
        assert!(!by(&r, 100).orphan, "can_be_orphan false: a launcher without a parent is never orphaned");
        assert_eq!(by(&r, 101).line, None, "claude -p x has no label");
        assert!(by(&r, 500).orphan, "node from a configured script folder, 60 s without a parent");
    }

    /// Displayed names go to `--list`, `--list --json` and the hung window tag: plain English, never another language.
    #[test]
    fn displayed_names_are_english() {
        assert_eq!(display("claude.exe", Some("c:\\program files\\windowsapps\\claude_1\\app\\claude.exe")), "Claude app");
        assert_eq!(display("claude.exe", Some("d:\\tools\\bin\\claude.exe")), "claude");
        assert_eq!(display("chrome-headless-shell.exe", None), "agent Chrome");
        assert_eq!(display("Code.EXE", None), "Code");
        for s in [display("claude.exe", Some("\\windowsapps\\")), display("chrome-headless-shell.exe", None)] {
            assert!(s.is_ascii(), "{s}");
            for w in ["appka", "agentov"] {
                assert!(!s.to_lowercase().contains(w), "{s}");
            }
        }
    }

    #[test]
    fn jellyfin_only_hls_is_transfer() {
        assert!(!is_transfer("jellyfin.exe", "ffmpeg -i x -f image2 -vframes 1 trickplay/a.jpg"));
        assert!(is_transfer("jellyfin.exe", "ffmpeg -i film.mkv -c:v h264_nvenc -f hls -hls_time 6 /transcodes/x.m3u8"));
        assert!(!is_transfer("jellyfin.exe", "ffmpeg -i x -f hls -vframes 1 trickplay/x.m3u8"), "a preview is not");
        assert!(is_transfer("ersatztv.exe", "ffmpeg -re -i x -f mpegts pipe:1"));
        assert!(!is_transfer("ersatztv.exe", "ffmpeg -i x -f image2 -vframes 1 thumb.jpg"));
        assert!(!is_transfer("audiobookshelf.exe", "ffmpeg -f hls"));
    }

    #[test]
    fn orphan_candidates_and_script_dirs() {
        let dirs = vec!["/work/scripts/".to_string()];
        assert!(orphan_candidate("chrome-headless-shell.exe", None, None, &[]));
        assert!(orphan_candidate("node.exe", Some(r"c:\program files\nodejs\node.exe"), Some("node c:/work/scripts/x.mjs"), &dirs));
        assert!(!orphan_candidate("node.exe", Some(r"c:\program files\nodejs\node.exe"), Some("node c:/work/scripts/x.mjs"), &[]), "no folders, no candidate");
        assert!(!orphan_candidate("node.exe", Some(r"c:\program files\nodejs\node.exe"), Some("node c:/home/x.mjs"), &dirs));
        assert!(orphan_candidate("python.exe", Some(r"c:\python\python.exe"), Some("python -m mcp-server-x"), &[]));
        assert!(!orphan_candidate("node.exe", Some(r"c:\program files\nodejs\node.exe"), Some("node x"), &["".to_string()]), "an empty fragment never matches");
        assert!(orphan_candidate("sleep.exe", Some(r"c:\program files\git\usr\bin\sleep.exe"), None, &[]));
    }

    #[test]
    fn young_orphan_and_reused_pid() {
        let t = 134_000_000_000_000_000u64;
        let mut c = FakeCounter::default();
        c.data.insert(10, (Some(r"C:\home\me\.cache\puppeteer\x\chrome-headless-shell.exe".into()), Some("x".into())));
        // Parent pid 9 exists but was created AFTER the child: pid reused, the real parent is not alive.
        let v = vec![sp(10, 9, t - 30 * S, "chrome-headless-shell.exe", 0, 1), sp(9, 1, t, "notepad.exe", 0, 1)];
        let mut m = Measurement::new(Rules::builtin());
        let r = m.handle(&v, 0, &HashMap::new(), &[], 0.0, &mut c);
        assert!(!by(&r, 10).orphan, "30 s without a parent, not yet");
        let v2 = vec![sp(10, 9, t - 700 * S, "chrome-headless-shell.exe", 0, 1), sp(9, 1, t, "notepad.exe", 0, 1)];
        let mut m = Measurement::new(Rules::builtin());
        m.handle(&v2, 0, &HashMap::new(), &[], 0.0, &mut c);
        assert!(by(&m.handle(&v2, 0, &HashMap::new(), &[], 600.0, &mut c), 10).orphan, "reused parent pid = the parent is not alive");
    }

    #[test]
    fn orphan_age_counts_from_parent_exit() {
        // Regression: an old agent Chrome was an "orphan" right after its parent ended normally.
        let t = 134_000_000_000_000_000u64;
        let mut c = FakeCounter::default();
        c.data.insert(10, (Some(r"C:\home\me\.cache\puppeteer\x\chrome-headless-shell.exe".into()), Some("x".into())));
        c.data.insert(9, (Some(r"C:\Program Files\nodejs\node.exe".into()), Some("node agent.mjs".into())));
        let with_parent = vec![sp(9, 1, t - 4000 * S, "node.exe", 0, 1), sp(10, 9, t - 3600 * S, "chrome-headless-shell.exe", 0, 1)];
        let without = vec![sp(10, 9, t - 3600 * S, "chrome-headless-shell.exe", 0, 1), sp(4, 0, t, "System", 0, 1)];
        let mut m = Measurement::new(Rules::builtin());
        m.handle(&with_parent, 0, &HashMap::new(), &[], 0.0, &mut c);
        // The parent ended at 100 s; the process is an hour old.
        assert!(!by(&m.handle(&without, 0, &HashMap::new(), &[], 100.0, &mut c), 10).orphan);
        assert!(!by(&m.handle(&without, 0, &HashMap::new(), &[], 699.0, &mut c), 10).orphan, "9 minutes 59 s since the parent ended");
        assert!(by(&m.handle(&without, 0, &HashMap::new(), &[], 700.0, &mut c), 10).orphan, "10 minutes since the parent ended");
    }

    #[test]
    fn topaz_ffmpeg_and_orphaned_git_tools() {
        // Regression (blocking): ffmpeg from Topaz was Render and could be lowered and paused.
        let t = 134_000_000_000_000_000u64;
        let mut c = FakeCounter::default();
        c.data.insert(20, (Some(r"C:\Program Files\Topaz Labs LLC\Topaz Video AI\Topaz Video AI.exe".into()), Some("".into())));
        c.data.insert(21, (Some(r"C:\Program Files\Topaz Labs LLC\Topaz Video AI\ffmpeg.exe".into()), Some("ffmpeg -i x.mp4 -vf tvai_up y.mp4".into())));
        c.data.insert(30, (Some(r"C:\Program Files\Git\usr\bin\bash.exe".into()), Some("bash -c x".into())));
        c.data.insert(31, (Some(r"C:\Program Files\Git\usr\bin\sleep.exe".into()), Some("sleep 5".into())));
        let v = vec![
            sp(20, 1, t - 100 * S, "Topaz Video AI.exe", 0, 1),
            sp(21, 20, t - 50 * S, "ffmpeg.exe", 0, 1),
            sp(30, 999, t - 100 * S, "bash.exe", 0, 1),
            sp(31, 30, t - 90 * S, "sleep.exe", 0, 1),
        ];
        let mut m = Measurement::new(Rules::builtin());
        m.handle(&v, 0, &HashMap::new(), &[], 0.0, &mut c);
        let r = m.handle(&v, 0, &HashMap::new(), &[], 600.0, &mut c);
        let ff = by(&r, 21);
        assert_eq!(m.rules.groups[ff.group].id, "you", "ffmpeg of Topaz is the user's work");
        assert_eq!(ff.protection, Protection::Never, "a child of a creative app has the hard guard");
        assert!(!super::super::run::may_lower(&m.rules, ff) && !super::super::run::may_pause(&m.rules, ff));
        // Orphaned Git bash and its sleep: Orphans (only lowering, ending on click), not You.
        assert!(by(&r, 30).orphan && by(&r, 31).orphan);
        assert_eq!(m.rules.groups[by(&r, 30).group].id, "orphans");
    }

    #[test]
    fn processor_like_task_manager_and_vram_last() {
        let t = 134_000_000_000_000_000u64;
        let mut c = FakeCounter::default();
        c.data.insert(5, (Some(r"C:\ffmpeg\ffmpeg.exe".into()), Some("ffmpeg".into())));
        c.data.insert(6, (Some(r"C:\comfyui\python.exe".into()), Some("python main.py".into())));
        let mut m = Measurement::new(Rules::builtin());
        m.handle(&[sp(5, 1, t, "ffmpeg.exe", 1_000, 1), sp(6, 1, t, "python.exe", 0, 1)], 0, &HashMap::new(), &[], 0.0, &mut c);
        // System over 2 s on 16 threads: 320 000 000 (100 ns); ffmpeg used 80 000 000 = 25 % of the whole PC.
        let mut g = HashMap::new();
        g.insert(6u32, ProcessGpu { vram: 3 << 30, ..Default::default() });
        let r = m.handle(&[sp(5, 1, t, "ffmpeg.exe", 80_001_000, 1), sp(6, 1, t, "python.exe", 0, 1)], 320_000_000, &g, &[], 2.0, &mut c);
        assert!((by(&r, 5).cpu - 25.0).abs() < 0.01, "{}", by(&r, 5).cpu);
        assert_eq!(m.vram_last.as_ref().map(|n| n.en.as_str()), Some("ComfyUI"));
        // The process disappears: the cache is purged.
        m.handle(&[sp(5, 1, t, "ffmpeg.exe", 80_001_000, 1)], 1, &HashMap::new(), &[], 4.0, &mut c);
        assert_eq!(m.cache_size(), 1);
    }
}
