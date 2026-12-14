// Engine modes on the command line (the window calls them from src/main.rs):
//   --list [--json] [--processes]   one measurement (read only): groups with numbers, VRAM, presence
//   --restore                         restores everything from the journal (priorities, own pauses, slots)
//   test write <pid> [crash]       real write on our own test process (yieldwren-testload.exe or
//                                   PING.EXE, a child of the caller or started from the test folder); --crash exits without
//                                   restoring (test of restore after a crash)
//   --check-config [file] [--check-processes <file>] [--json]   reads the config and rules (and made-up processes), changes nothing
//   --export-rules <file> [--force]  writes the built-in rules to the given file (an existing one only with --force)
// The listing has only exe and group names, never paths or command lines.
use super::measure::{self, Measurement};
use super::priorities::{self, Dimension, PriorityManager, RealWriter, Reason, Targets, Writer, DIMENSIONS, TARGETS_GAME, TARGETS_YOU};
use super::rules::{Input, Protection, Rules};
use super::run::{may_lower, may_pause};
use crate::ffi;
use crate::i18n::Lang;
use crate::json;
use std::collections::BTreeMap;

/// If the arguments contain engine modes, runs them and returns the exit code; otherwise None.
pub fn mode(args: &[String]) -> Option<i32> {
    let has = |m: &str| args.iter().any(|a| a == m);
    if has("--check-config") {
        return Some(check_config(args));
    }
    if let Some(i) = args.iter().position(|a| a == "--export-rules") {
        let Some(file) = args.get(i + 1).filter(|v| !v.starts_with("--")) else {
            eprintln!("usage: yieldwren --export-rules <file> [--force]");
            return Some(2);
        };
        return Some(export_rules(std::path::Path::new(file), has("--force")));
    }
    if has("--list") {
        return Some(list(has("--json"), has("--processes")));
    }
    if has("--restore") {
        return Some(refresh());
    }
    if let Some(i) = args.iter().position(|a| a == "--run-for") {
        let seconds = args.get(i + 1).and_then(|p| p.parse::<u64>().ok()).unwrap_or(30).clamp(1, 480);
        let commands = args.iter().position(|a| a == "--commands").and_then(|k| args.get(k + 1)).cloned().unwrap_or_default();
        return Some(run_for(seconds, &commands));
    }
    if let Some(i) = args.iter().position(|a| a == "--test-write") {
        let Some(pid) = args.get(i + 1).and_then(|p| p.parse::<u32>().ok()) else {
            eprintln!("usage: yieldwren --test-write <pid> [--crash]");
            return Some(2);
        };
        return Some(probe_write(pid, has("--crash")));
    }
    None
}

/// Which Task Manager number the processor value matches. Formula: processor time / (time x logical
/// processors), that is % Processor Time; measured in the same interval within 0.2 percentage points.
/// According to a Microsoft announcement of 28 Feb 2025, Task Manager uses it on the
/// Processes, Performance and Users tabs; the old number with turbo is the hidden CPU Utility column on the Details tab.
pub const PROCESSOR_SENTENCE: &str =
    "CPU is % Processor Time (like Task Manager since Windows 11 24H2), not % Processor Utility (the CPU Utility column on the Details tab shows more).";

/// Sums of one group in the listing: (processes, processor, ram, gpu, vram, lowerable, pausable, exe names).
type GroupSums = (u32, f32, u64, f32, u64, u32, u32, BTreeMap<String, u64>);

/// One read only measurement (two samples 1 s apart, so there are percentages).
pub fn list(as_json: bool, processes: bool) -> i32 {
    // Read only: the config is read without renaming a corrupt file, the rules from the config folder.
    let config_file = super::config_path();
    let c = crate::config::read_only(config_file.as_deref());
    let mut rules = match config_file.as_deref().and_then(std::path::Path::parent) {
        Some(d) => Rules::load(&c.rules_path(d)),
        None => Rules::builtin(),
    };
    if super::test_only() {
        rules.add_test();
    }
    let error = rules.error.clone();
    let mut m = Measurement::new(rules);
    m.orphan_after_s = c.orphans.after_seconds;
    m.script_dirs = c.orphans.script_dirs.clone();
    let t0 = std::time::Instant::now();
    m.measure_now(0.0, &[]);
    std::thread::sleep(std::time::Duration::from_millis(1000));
    let v = m.measure_now(1.0, &[]);
    let duration_ms = t0.elapsed().as_millis() as u64 - 1000;
    let p = &m.rules;
    let mut hk: BTreeMap<usize, GroupSums> = BTreeMap::new();
    for x in &v.processes {
        let e = hk.entry(x.group).or_default();
        e.0 += 1;
        e.1 += x.cpu;
        e.2 += x.ram;
        e.3 += x.g.percent;
        e.4 += x.g.vram;
        e.5 += may_lower(p, x) as u32;
        e.6 += may_pause(p, x) as u32;
        *e.7.entry(x.display.clone()).or_default() += x.ram;
    }
    let mut order: Vec<_> = hk.into_iter().collect();
    order.sort_by(|a, b| b.1 .2.cmp(&a.1 .2));
    let idle = ffi::idle_ms() / 1000;
    let locked = ffi::session_locked();
    let (my_ws, my_priv) = ffi::my_memory();
    if as_json {
        let mut o = String::from("{\n");
        o.push_str(&format!(
            "  \"process_count\": {},\n  \"measure_ms\": {duration_ms},\n  \"cpu_pc\": {},\n  \"gpu_pc\": {},\n  \"ram_pc\": {},\n  \"vram_used\": {},\n  \"vram_total\": {},\n  \"idle_windows_s\": {idle},\n  \"locked\": {locked},\n  \"rustdesk\": {},\n  \"media_streaming\": {},\n  \"fullscreen_window\": {},\n  \"own_private_bytes\": {my_priv},\n  \"rules_error\": {},\n  \"groups\": [",
            v.processes.len(),
            json::number(v.whole_cpu as f64),
            json::number(v.whole_gpu as f64),
            json::number(v.whole_ram as f64),
            v.card_used,
            ffi::card_vram(),
            v.rustdesk,
            v.media_transfer,
            v.window.is_some(),
            error.as_ref().map(|m| json::string(&m.text(Lang::En))).unwrap_or_else(|| "null".into())
        ));
        for (i, (k, e)) in order.iter().enumerate() {
            let mut names: Vec<_> = e.7.iter().collect();
            names.sort_by(|a, b| b.1.cmp(a.1));
            let names: Vec<String> = names.iter().take(5).map(|(n, _)| json::string(n)).collect();
            o.push_str(&format!(
                "{}\n    {{\"id\": {}, \"name\": {}, \"processes\": {}, \"cpu\": {}, \"ram\": {}, \"gpu\": {}, \"vram\": {}, \"lowerable\": {}, \"pausable\": {}, \"exe\": [{}]}}",
                if i > 0 { "," } else { "" },
                json::string(&p.groups[*k].id),
                json::string(&p.groups[*k].name.en),
                e.0,
                json::number(e.1 as f64),
                e.2,
                json::number(e.3.min(100.0) as f64),
                e.4,
                e.5,
                e.6,
                names.join(", ")
            ));
        }
        o.push_str("\n  ]");
        if processes {
            o.push_str(",\n  \"processes\": [");
            for (i, x) in v.processes.iter().enumerate() {
                o.push_str(&format!(
                    "{}\n    {{\"pid\": {}, \"ppid\": {}, \"exe\": {}, \"group\": {}, \"cpu\": {}, \"ram\": {}, \"gpu\": {}, \"vram\": {}}}",
                    if i > 0 { "," } else { "" },
                    x.id.0,
                    x.ppid,
                    json::string(&x.display),
                    json::string(&p.groups[x.group].id),
                    json::number(x.cpu as f64),
                    x.ram,
                    json::number(x.g.percent as f64),
                    x.g.vram
                ));
            }
            o.push_str("\n  ]");
        }
        o.push_str("\n}");
        println!("{o}");
        return 0;
    }
    println!("yieldwren: read only measurement ({} processes, measuring took {duration_ms} ms, own memory {} MB)", v.processes.len(), my_priv >> 20);
    println!(
        "Whole PC: CPU {:.0}%, GPU {:.0}%, RAM {:.0}%, VRAM {} of {} MB",
        v.whole_cpu,
        v.whole_gpu,
        v.whole_ram,
        v.card_used >> 20,
        ffi::card_vram() >> 20
    );
    println!(
        "Last input per Windows {idle} s ago (synthetic input counts too), session locked: {}, RustDesk: {}, media streaming: {}",
        yes_no(locked),
        yes_no(v.rustdesk),
        yes_no(v.media_transfer)
    );
    if let Some(c) = &error {
        println!("Warning: {}", c.text(Lang::En));
    }
    println!("{PROCESSOR_SENTENCE}");
    println!("{:<16} {:>7} {:>9} {:>9} {:>8} {:>9}  exe", "group", "procs", "CPU", "RAM MB", "GPU", "VRAM MB");
    for (k, e) in &order {
        let mut names: Vec<_> = e.7.iter().collect();
        names.sort_by(|a, b| b.1.cmp(a.1));
        let names: Vec<&str> = names.iter().take(4).map(|(n, _)| n.as_str()).collect();
        println!("{:<16} {:>7} {:>8.1}% {:>9} {:>7.0}% {:>9}  {}", p.groups[*k].name.en, e.0, e.1, e.2 >> 20, e.3.min(100.0), e.4 >> 20, names.join(", "));
    }
    let _ = my_ws;
    0
}

fn yes_no(b: bool) -> &'static str {
    if b {
        "yes"
    } else {
        "no"
    }
}

/// Sentence about the number of restored changes (counts real writes, not loaded entries).
pub fn restore_sentence(n: usize) -> String {
    match n {
        0 => "nothing needed restoring".to_string(),
        1 => "1 change restored".to_string(),
        _ => format!("{n} changes restored"),
    }
}

pub fn refresh() -> i32 {
    if super::engine_runs_elsewhere() {
        println!("yieldwren is running and restores from the journal itself when it quits; nothing is changed now.");
        return 4;
    }
    let n = priorities::emergency_restore();
    println!("Restore from the journal {}: {}.", super::journal_path().map(|p| p.display().to_string()).unwrap_or_default(), restore_sentence(n));
    0
}

/// Switches the exe knows (window and engine). Any other argument starting with "--" is refused with code 2, so that
/// a typo (for example "--lsit") never starts the real engine.
pub const KNOWN_SWITCHES: &[&str] = &[
    "--version",
    "--help",
    "--lang",
    "--demo-frame",
    "--tray",
    "--observe",
    "--write-icon",
    "--shortcut",
    "--snapshot-icons",
    "--snapshot",
    "--scene",
    "--scale",
    "--dark",
    "--light",
    "--demo",
    "--open",
    "--list",
    "--json",
    "--processes",
    "--restore",
    "--test-write",
    "--crash",
    "--run-for",
    "--commands",
    "--config",
    "--check-config",
    "--check-processes",
    "--export-rules",
    "--force",
];

/// Unknown switches in the arguments (without the program name).
pub fn unknown_switches(args: &[String]) -> Vec<String> {
    args.iter().skip(1).filter(|a| a.starts_with("--") && !KNOWN_SWITCHES.contains(&a.as_str())).cloned().collect()
}

/// Switches followed by a value (a word without dashes may stand only right after them).
const WITH_VALUE: &[&str] = &[
    "--write-icon",
    "--shortcut",
    "--snapshot-icons",
    "--snapshot",
    "--scene",
    "--scale",
    "--lang",
    "--demo-frame",
    "--test-write",
    "--run-for",
    "--commands",
    "--config",
    "--check-config",
    "--check-processes",
    "--export-rules",
];

/// Switches whose value must follow (a missing value or one starting with "--" is refused).
const VALUE_REQUIRED: &[&str] = &[
    "--write-icon",
    "--shortcut",
    "--snapshot-icons",
    "--snapshot",
    "--scene",
    "--scale",
    "--lang",
    "--demo-frame",
    "--commands",
    "--config",
    "--check-processes",
    "--export-rules",
];

/// Modes: at most one per run (two modes never run together, so a read only mode never meets a writing one).
const MODES: &[&str] = &[
    "--version",
    "--help",
    "--write-icon",
    "--shortcut",
    "--snapshot-icons",
    "--snapshot",
    "--demo",
    "--observe",
    "--list",
    "--restore",
    "--test-write",
    "--run-for",
    "--check-config",
    "--export-rules",
];

/// Modes that never read the config (demo data only): --config next to them is refused.
const WITHOUT_CONFIG: &[&str] = &["--version", "--help", "--write-icon", "--snapshot-icons", "--snapshot", "--demo"];

/// Scenes of the snapshot mode and the demo.
pub const SCENES: &[&str] = &["present", "away", "game", "settings", "vram", "offer"];

/// A switch valid only together with one of the modes (otherwise the exe would start the real engine with a window).
const LEN_S: &[(&str, &[&str])] = &[
    ("--open", &["--demo", "--observe"]),
    ("--tray", &["--demo", "--observe"]),
    ("--scene", &["--demo", "--snapshot"]),
    ("--lang", &["--demo", "--snapshot"]),
    ("--demo-frame", &["--snapshot"]),
    ("--scale", &["--snapshot"]),
    ("--dark", &["--demo", "--snapshot"]),
    ("--light", &["--demo", "--snapshot"]),
    ("--json", &["--list", "--check-config"]),
    ("--processes", &["--list"]),
    ("--crash", &["--test-write"]),
    ("--commands", &["--run-for"]),
    ("--check-processes", &["--check-config"]),
    ("--force", &["--export-rules", "--write-icon", "--shortcut", "--snapshot", "--snapshot-icons"]),
];

/// All argument errors (empty = fine). The real engine with a window runs only without arguments; an unknown
/// switch, a word without dashes (for example "list") and a switch without its mode (for example --open without
/// --demo) exit with code 2 before anything starts.
pub fn argument_errors(args: &[String]) -> Vec<String> {
    let mut out: Vec<String> = unknown_switches(args).into_iter().map(|a| format!("Unknown switch {a}.")).collect();
    let has = |m: &str| args.iter().any(|a| a == m);
    for (i, a) in args.iter().enumerate().skip(1) {
        if !a.starts_with("--") {
            let after_switch = args.get(i - 1).is_some_and(|p| WITH_VALUE.contains(&p.as_str())) && i > 1;
            if !after_switch {
                out.push(format!("Unknown argument {a} (switches start with two dashes)."));
            }
        }
    }
    for (p, modes_list) in LEN_S {
        if has(p) && !modes_list.iter().any(|r| has(r)) {
            out.push(format!("Switch {p} works only with {}.", modes_list.join(" or ")));
        }
    }
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).filter(|v| !v.starts_with("--"));
    if let Some(v) = value("--scene").filter(|v| !SCENES.contains(&v.as_str())) {
        out.push(format!("Unknown scene {v} (one of {}).", SCENES.join(", ")));
    }
    if let Some(v) = value("--lang").filter(|v| !matches!(v.as_str(), "en" | "sk")) {
        out.push(format!("Unknown language {v} (en or sk)."));
    }
    if let Some(v) = value("--demo-frame").filter(|v| !v.parse::<f32>().is_ok_and(|t| (0.0..=8.0).contains(&t))) {
        out.push(format!("--demo-frame needs seconds from 0 to 8, not {v}."));
    }
    if let Some(v) = value("--scale").filter(|v| !v.parse::<f32>().is_ok_and(|s| (0.5..=4.0).contains(&s))) {
        out.push(format!("--scale needs a number from 0.5 to 4, not {v}."));
    }
    for (i, a) in args.iter().enumerate().skip(1) {
        if VALUE_REQUIRED.contains(&a.as_str()) && args.get(i + 1).is_none_or(|v| v.starts_with("--")) {
            out.push(format!("Switch {a} needs a value."));
        }
    }
    let modes: Vec<&str> = MODES.iter().copied().filter(|m| has(m)).collect();
    if modes.len() > 1 {
        out.push(format!("Only one mode at a time: {}.", modes.join(", ")));
    }
    if let Some(v) = value("--config").filter(|v| crate::config::is_network_path(v)) {
        out.push(format!("--config needs a file on this PC, not a network path ({v})."));
    }
    if has("--config") {
        if let Some(m) = WITHOUT_CONFIG.iter().find(|m| has(m)) {
            out.push(format!("Switch --config does not go with {m} (it uses made-up data only)."));
        }
    }
    for m in MODES.iter().chain(["--config"].iter()) {
        if args.iter().filter(|a| a.as_str() == *m).count() > 1 {
            out.push(format!("Switch {m} is given twice."));
        }
    }
    out
}

/// May the normal mode (real engine with a window) start? Only without arguments; called only after all other
/// modes, so for example the icon switch without a value ends up here and is refused.
pub fn normal_mode_allowed(args: &[String]) -> bool {
    args.len() <= 1 || (args.len() == 3 && args[1] == "--config" && !args[2].starts_with("--"))
}

/// Do the arguments contain an engine mode on the command line (not the window)?
pub fn is_engine_mode(args: &[String]) -> bool {
    args.iter().any(|a| matches!(a.as_str(), "--list" | "--restore" | "--test-write" | "--run-for" | "--check-config" | "--export-rules"))
}

/// Every switch that writes a file the user names (--export-rules, --write-icon, --shortcut, --snapshot, --snapshot-icons)
/// overwrites an existing file only with --force. Some(message) = refused, nothing may be written.
pub fn refuse_overwrite(file: &std::path::Path, force: bool) -> Option<String> {
    (file.exists() && !force).then(|| format!("{} exists, nothing written (add --force to overwrite it).", file.display()))
}

/// `--export-rules <file>`: writes the built-in rules (a starting point for your own rules.json). Writes only that file and an
/// existing one only with --force.
pub fn export_rules(file: &std::path::Path, force: bool) -> i32 {
    if let Some(t) = refuse_overwrite(file, force) {
        eprintln!("{t}");
        return 1;
    }
    match crate::config::write_atomic(file, super::rules::BUILTIN) {
        Ok(()) => {
            println!("Built-in rules written to {}.", file.display());
            0
        }
        Err(e) => {
            eprintln!("Cannot write {}: {e}", file.display());
            1
        }
    }
}

/// One made-up process for --check-processes.
#[derive(Clone, Debug, PartialEq)]
pub struct FakeProcess {
    pub pid: u32,
    pub ppid: u32,
    pub created: u64,
    pub exe: String,
    pub path: Option<String>,
    pub cmd: Option<String>,
}

/// Made-up processes from JSON: `[{"pid", "ppid", "created", "exe", "path", "cmd"}]` (path and cmd may be null).
pub fn fake_processes(t: &str) -> Option<Vec<FakeProcess>> {
    let j = json::parse(t.trim_start_matches('\u{FEFF}'))?;
    let json::J::Arr(items) = &j else { return None };
    let mut out = Vec::new();
    for p in items {
        out.push(FakeProcess {
            pid: p.get("pid").u()? as u32,
            ppid: p.get("ppid").u().unwrap_or(0) as u32,
            created: p.get("created").exact().unwrap_or(0),
            exe: p.get("exe").s()?.to_string(),
            path: p.get("path").s().map(String::from),
            cmd: p.get("cmd").s().map(String::from),
        });
    }
    Some(out)
}

/// What the engine would decide for one process (classification and hard guard), without any system call.
#[derive(Clone, Debug, PartialEq)]
pub struct Decision {
    pub pid: u32,
    pub exe: String,
    pub group: String,
    pub protection: Protection,
    pub may_lower: bool,
    pub may_pause: bool,
}

/// Classifies made-up processes exactly like the engine does (oldest first, parent before child, the same `classify` and the same
/// hard guard). `my_pid` is the pid treated as our own (0 = none of them).
pub fn decide(rules: &Rules, processes: &[FakeProcess], my_pid: u32) -> Vec<Decision> {
    let mut order: Vec<&FakeProcess> = processes.iter().filter(|p| p.pid != 0).collect();
    order.sort_by_key(|p| (p.created, p.pid));
    let by_pid: std::collections::HashMap<u32, &FakeProcess> = processes.iter().map(|p| (p.pid, p)).collect();
    let mut done: std::collections::HashMap<u32, (String, usize)> = std::collections::HashMap::new();
    let mut out = Vec::new();
    for p in order {
        let exe = p.exe.to_lowercase();
        let path = p.path.as_ref().map(|c| c.to_lowercase().replace('/', "\\"));
        let cmd = p.cmd.as_ref().map(|c| c.to_lowercase().replace('\\', "/"));
        let mut ancestors: Vec<(String, usize)> = Vec::new();
        let mut cur = by_pid.get(&p.ppid).copied().filter(|r| r.created <= p.created && r.pid != p.pid);
        for _ in 0..32 {
            let Some(a) = cur else { break };
            let Some(x) = done.get(&a.pid) else { break };
            ancestors.push(x.clone());
            cur = by_pid.get(&a.ppid).copied().filter(|r| r.created <= a.created && r.pid != a.pid);
        }
        let parent = ancestors.first().map(|(e, k)| (e.as_str(), *k));
        let v = Input { exe: &exe, path: path.as_deref(), cmd: cmd.as_deref(), parent, ancestors: &ancestors };
        let z = rules.classify(&v);
        let protection = measure::protection_for(p.pid, &exe, path.as_deref(), &ancestors, &rules.never_exe, my_pid);
        done.insert(p.pid, (exe.clone(), z.group));
        out.push(Decision {
            pid: p.pid,
            exe,
            group: rules.groups[z.group].id.clone(),
            protection,
            may_lower: rules.may_lower(&z, protection),
            may_pause: rules.may_pause(&z, protection),
        });
    }
    out
}

fn protection_text(o: Protection) -> &'static str {
    match o {
        Protection::Never => "never",
        Protection::NoPause => "no_pause",
        Protection::Free => "free",
    }
}

/// `--check-config [file] [--check-processes <file>] [--json]`. Reads only; exit code 0 = everything fine, 1 = problems, 2 = bad input.
pub fn check_config(args: &[String]) -> i32 {
    let after = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).filter(|v| !v.starts_with("--")).cloned();
    let given = after("--check-config");
    let file = match given.clone().map(std::path::PathBuf::from).or_else(super::config_path) {
        Some(f) => std::path::absolute(&f).unwrap_or(f),
        None => {
            eprintln!("No data folder (neither APPDATA nor USERPROFILE) and no file given.");
            return 2;
        }
    };
    let as_json = args.iter().any(|a| a == "--json");
    // without a file name the default config.json is checked; it may not exist yet (the app then runs with the defaults)
    let (lines, mut ok) = crate::config::check_report(&file);
    let c = crate::config::read_only(Some(&file));
    let rules = Rules::load(&c.rules_path(file.parent().unwrap_or(std::path::Path::new("."))));
    let mut decisions = Vec::new();
    if let Some(pf) = after("--check-processes") {
        let Some(ps) = crate::json::read_limited(std::path::Path::new(&pf), crate::json::MAX_BYTES)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|t| fake_processes(&t))
        else {
            eprintln!("{pf}: expected a JSON array of {{pid, ppid, created, exe, path, cmd}}.");
            return 2;
        };
        decisions = decide(&rules, &ps, 0);
    }
    if as_json {
        let mut o = String::from("{\n");
        o.push_str(&format!("  \"config\": {},\n  \"ok\": {ok},\n  \"report\": [", json::string(&file.to_string_lossy())));
        o.push_str(&lines.iter().map(|l| json::string(l)).collect::<Vec<_>>().join(", "));
        o.push_str("],\n  \"processes\": [");
        for (i, d) in decisions.iter().enumerate() {
            o.push_str(&format!(
                "{}\n    {{\"pid\": {}, \"exe\": {}, \"group\": {}, \"protection\": {}, \"may_lower\": {}, \"may_pause\": {}}}",
                if i > 0 { "," } else { "" },
                d.pid,
                json::string(&d.exe),
                json::string(&d.group),
                json::string(protection_text(d.protection)),
                d.may_lower,
                d.may_pause
            ));
        }
        o.push_str(if decisions.is_empty() { "]\n}" } else { "\n  ]\n}" });
        println!("{o}");
    } else {
        for l in &lines {
            println!("{l}");
        }
        for d in &decisions {
            println!(
                "process {} {} -> {} protection={} may_lower={} may_pause={}",
                d.pid,
                d.exe,
                d.group,
                protection_text(d.protection),
                d.may_lower,
                d.may_pause
            );
        }
    }
    ok &= !lines.iter().any(|l| l.starts_with("error:"));
    if ok {
        0
    } else {
        1
    }
}

fn values(z: &mut dyn Writer, id: priorities::Id) -> String {
    DIMENSIONS
        .iter()
        .map(|&r| format!("{}={}", r.key(), z.read(id, r).map(|v| format!("{v:#x}")).unwrap_or_else(|e| format!("{e:?}"))))
        .collect::<Vec<_>>()
        .join(" ")
}

/// May the test write mode write to this process? exe yieldwren-testload.exe or ping.exe and (a child of the caller or of
/// this process, or an exe in the test folder). Pure logic.
pub fn test_target(exe: &str, path: &str, ppid: u32, ja: u32, my_parent: u32) -> bool {
    let exe_ok = exe == "yieldwren-testload.exe" || exe == "ping.exe";
    let origin = ppid == ja || (my_parent != 0 && ppid == my_parent) || path.starts_with(&super::test_prefix());
    exe_ok && origin
}

pub fn probe_write(pid: u32, pad: bool) -> i32 {
    let ja = ffi::my_pid();
    let mut collect = ffi::ProcessCollector::new();
    let all = collect.take();
    let my_parent = all.iter().find(|p| p.pid == ja).map(|p| p.ppid).unwrap_or(0);
    let Some(target) = all.iter().find(|p| p.pid == pid) else {
        eprintln!("Process {pid} is not running.");
        return 2;
    };
    let id = (target.pid, target.created);
    let path = ffi::open_verified(pid, target.created, ffi::PROCESS_QUERY_LIMITED_INFORMATION)
        .ok()
        .and_then(|h| ffi::process_path(&h))
        .unwrap_or_default()
        .to_lowercase();
    let exe = path.rsplit('\\').next().unwrap_or("").to_string();
    if !test_target(&exe, &path, target.ppid, ja, my_parent) {
        eprintln!("Refused: process {pid} ({}) is not a test process started by the caller or from %TEMP%\\yieldwren\\test.", target.name);
        return 2;
    }
    if std::env::var_os("YIELDWREN_DIR").is_none() {
        // A test never writes to the user's %APPDATA%.
        std::env::set_var("YIELDWREN_DIR", super::test_folder().join("test-write"));
    }
    if super::engine_runs_elsewhere() {
        eprintln!("A yieldwren engine runs with this journal, the test write does not run now.");
        return 4;
    }
    let journal = super::journal_path();
    println!("TEST pid={pid} exe={} journal={}", target.name, journal.as_ref().map(|p| p.display().to_string()).unwrap_or_default());
    let mut z = RealWriter::new(true);
    z.allowed.push(id);
    let mut s = PriorityManager::new(journal);
    let _g = priorities::lock_write();
    let originals = values(&mut z, id);
    println!("ORIGINAL {originals}");
    let mut ok = true;
    // A dimension that cannot be read (GPU of a process without a D3D device returns STATUS_INVALID_PARAMETER) is
    // not verified; the test prints it.
    let readable: Vec<Dimension> = DIMENSIONS.iter().copied().filter(|&r| z.read(id, r).is_ok()).collect();
    println!("READABLE {}", readable.iter().map(|r| r.key()).collect::<Vec<_>>().join(","));
    let step = |s: &mut PriorityManager, z: &mut RealWriter, name: &str, c: Targets| -> bool {
        s.adjust(z, id, &target.name, "test", c);
        let h = values(z, id);
        let expected: Vec<String> = readable.iter().filter_map(|&r| c.target(r).map(|v| format!("{}={v:#x}", r.key()))).collect();
        let matches = expected.iter().all(|o| h.split(' ').any(|x| x == o));
        println!("{name} {h} {}", if matches { "OK" } else { "MISMATCH" });
        matches
    };
    ok &= step(&mut s, &mut z, "PRESENT", TARGETS_YOU.with_memory());
    ok &= step(&mut s, &mut z, "GAME", TARGETS_GAME.with_memory());
    let paused_flag = |id: priorities::Id| ffi::ProcessCollector::new().take().into_iter().find(|p| p.pid == id.0 && p.created == id.1).map(|p| p.paused_flag);
    let p_ok = s.pause(&mut z, id, &target.name, "test", Reason::Test);
    let state = paused_flag(id);
    println!("PAUSE {} threads_suspended={:?}", if p_ok { "OK" } else { "FAILED" }, state);
    ok &= p_ok && state == Some(true);
    if pad {
        println!("CRASH exiting without restoring, the journal stays on disk");
        std::process::exit(3);
    }
    s.resume(&mut z, id);
    let state = paused_flag(id);
    println!("RESUME threads_suspended={state:?}");
    ok &= state == Some(false);
    s.restore(&mut z, id);
    let at_end = values(&mut z, id);
    let matches = at_end == originals;
    println!("RESTORED {at_end} {}", if matches { "OK" } else { "MISMATCH" });
    ok &= matches && s.entries.is_empty();
    // A write to a process that is not a test process must be refused inside the writer too.
    let foreign = all.iter().find(|p| p.name.eq_ignore_ascii_case("explorer.exe")).map(|p| (p.pid, p.created));
    if let Some(c) = foreign {
        let mut z2 = RealWriter::new(true);
        let refused = z2.write(c, Dimension::Cpu, ffi::IDLE_PRIORITY_CLASS as i32) == Err(ffi::Error::Forbidden);
        println!("FOREIGN_WRITE_REFUSED {}", if refused { "OK" } else { "FAILED" });
        ok &= refused;
    }
    println!("RESULT {}", if ok { "OK" } else { "ERROR" });
    if ok {
        0
    } else {
        1
    }
}

/// Command from the list "second:command" (game on, game off, pause=id, resume=id, free, end=id, panel open, quit).
pub fn command_from_text(t: &str) -> Option<(f64, crate::state::Command)> {
    use crate::state::Command;
    let (s, p) = t.trim().split_once(':')?;
    let s: f64 = s.trim().parse().ok()?;
    let (name, arg) = p.split_once('=').map(|(a, b)| (a, Some(b.to_string()))).unwrap_or((p, None));
    let command = match (name, arg) {
        ("game1", None) => Command::GameMode(true),
        ("game0", None) => Command::GameMode(false),
        ("pause", Some(a)) => Command::Pause(a),
        ("resume", Some(a)) => Command::Resume(a),
        ("end", Some(a)) => Command::End(a, None),
        ("free", None) => Command::FreeVram,
        ("open1", None) => Command::PanelOpen(true),
        ("open0", None) => Command::PanelOpen(false),
        ("quit", None) => Command::Quit,
        _ => return None,
    };
    Some((s, command))
}

/// The whole engine thread without a window for the given number of seconds, ONLY in test mode (YIELDWREN_TEST_ONLY=1: writes only to
/// yieldwren-testload.exe and PING.EXE from the test folder, slots only in YIELDWREN_LOCKS, Ollama and ComfyUI only on
/// YIELDWREN_OLLAMA_PORT and YIELDWREN_COMFYUI_PORT). Window commands by time, one line after each snapshot. At the end Quit
/// and waiting for the thread.
pub fn run_for(seconds: u64, commands: &str) -> i32 {
    use crate::state::Command;
    if !super::test_only() || std::env::var_os("YIELDWREN_DIR").is_none() {
        eprintln!("--run-for works only with YIELDWREN_TEST_ONLY=1 and YIELDWREN_DIR (a test never changes real processes).");
        return 2;
    }
    if super::engine_runs_elsewhere() {
        eprintln!("A yieldwren engine already runs with this journal, a second one does not start.");
        return 4;
    }
    let mut plan: Vec<(f64, Command)> = Vec::new();
    for c in commands.split(',').filter(|c| !c.trim().is_empty()) {
        match command_from_text(c) {
            Some(x) => plan.push(x),
            None => {
                eprintln!("Unknown command {c}");
                return 2;
            }
        }
    }
    plan.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (tx_notify, rx_notify) = std::sync::mpsc::channel::<()>();
    let tx_notify = std::sync::Mutex::new(tx_notify);
    let (link, thread) = super::start(Box::new(move || {
        if let Ok(t) = tx_notify.lock() {
            let _ = t.send(());
        }
    }));
    let start = std::time::Instant::now();
    let mut last_one = 0u64;
    let mut quit_sent = false;
    while start.elapsed().as_secs() < seconds && !quit_sent {
        let _ = rx_notify.recv_timeout(std::time::Duration::from_millis(200));
        let t = start.elapsed().as_secs_f64();
        while plan.first().is_some_and(|p| p.0 <= t) {
            let (_, p) = plan.remove(0);
            println!("COMMAND t={t:.1} {p:?}");
            quit_sent |= p == Command::Quit;
            let _ = link.commands.send(p);
        }
        let s = link.snapshot.lock().map(|g| g.clone()).ok();
        if let Some(s) = s {
            if s.version != last_one && s.version != 0 {
                last_one = s.version;
                let render: Vec<String> = s
                    .groups
                    .iter()
                    .filter(|p| p.id == "renders" || p.id == "render")
                    .map(|p| {
                        format!(
                            "render(processes={} lowered={} paused={} can_pause={} under_slot={})",
                            p.process_count, p.lowered_flag, p.paused_flag, p.can_pause, p.under_slot_holder
                        )
                    })
                    .collect();
                println!(
                    "SNAPSHOT t={t:.1} version={} mode={:?} manual={} idle={} slots={} vram_warning={} streaming={} pc_points={} {} error={:?}",
                    s.version,
                    s.mode,
                    s.game_manual,
                    s.idle_s,
                    s.taken_slots,
                    s.vram_warning,
                    s.media_transfer,
                    s.whole_pc.processor.len(),
                    render.join(" "),
                    s.error
                );
            }
        }
    }
    if !quit_sent {
        let _ = link.commands.send(Command::Quit);
    }
    let ok = thread.join().is_ok();
    let s = link.snapshot.lock().map(|g| g.clone()).ok();
    println!("END thread_finished={ok} closing={:?}", s.map(|x| x.closing));
    let (ws, private) = ffi::my_memory();
    println!("MEMORY working_set={} private={}", ws, private);
    let cpu = ffi::open(ffi::my_pid(), ffi::PROCESS_QUERY_LIMITED_INFORMATION).ok().and_then(|h| ffi::processor_time(&h)).unwrap_or(0);
    let s = start.elapsed().as_secs_f64().max(0.001);
    println!("CPU time_ms={} one_core_percent={:.3}", cpu / 10_000, cpu as f64 / 1e7 / s * 100.0);
    if ok {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_from_text() {
        use crate::state::Command;
        assert_eq!(command_from_text("20:game1"), Some((20.0, Command::GameMode(true))));
        assert_eq!(command_from_text(" 25.5:pause=renders"), Some((25.5, Command::Pause("renders".into()))));
        assert_eq!(command_from_text("3:end=orphans"), Some((3.0, Command::End("orphans".into(), None))));
        assert_eq!(command_from_text("x:game1"), None);
        assert_eq!(command_from_text("3:delete"), None);
    }

    #[test]
    fn test_target_only_own() {
        let ja = 100;
        let parent = 50;
        assert!(test_target("yieldwren-testload.exe", r"c:\build\release\yieldwren-testload.exe", ja, ja, parent));
        assert!(test_target("ping.exe", r"c:\windows\system32\ping.exe", parent, ja, parent), "ping started by the same script");
        assert!(test_target("ping.exe", &format!("{}ping.exe", crate::engine::test_prefix()), 7, ja, parent));
        assert!(!test_target("ping.exe", r"c:\windows\system32\ping.exe", 7, ja, parent), "not a foreign ping");
        assert!(!test_target("ffmpeg.exe", &format!("{}ffmpeg.exe", crate::engine::test_prefix()), ja, ja, parent), "never another exe");
        assert!(!test_target("yieldwren-testload.exe", r"c:\x\yieldwren-testload.exe", 7, ja, parent), "foreign parent and a path outside the test folder");
        assert!(!test_target("ping.exe", r"c:\windows\system32\ping.exe", 0, ja, 0), "a zero parent does not count");
    }

    #[test]
    fn restore_sentence_counts() {
        assert_eq!(restore_sentence(0), "nothing needed restoring");
        assert_eq!(restore_sentence(1), "1 change restored");
        assert_eq!(restore_sentence(3), "3 changes restored");
    }

    #[test]
    fn unknown_switches_are_refused_and_run_is_engine_mode() {
        let a = |v: &[&str]| -> Vec<String> { v.iter().map(|s| s.to_string()).collect() };
        assert!(unknown_switches(&a(&["yieldwren", "--list", "--json"])).is_empty());
        assert_eq!(unknown_switches(&a(&["yieldwren", "--vypsi"])), vec!["--vypsi".to_string()], "a typo never starts the engine");
        assert!(unknown_switches(&a(&["yieldwren", "--snapshot", "x.bmp", "--scene", "game"])).is_empty(), "values without -- are fine");
        assert!(is_engine_mode(&a(&["yieldwren", "--run-for", "30"])), "--run-for is an engine mode on the command line");
        assert!(!is_engine_mode(&a(&["yieldwren", "--demo"])));
    }

    #[test]
    fn switch_without_mode_and_bare_word_do_not_start_engine() {
        // Regression: the open or scene switch without the demo switch, the json, crash and commands switches and a bare word used to start the real
        // engine with a window.
        let a = |v: &[&str]| -> Vec<String> { v.iter().map(|s| s.to_string()).collect() };
        for bad in [
            &["yieldwren", "--open"][..],
            &["yieldwren", "--scene", "game"],
            &["yieldwren", "--json"],
            &["yieldwren", "--crash"],
            &["yieldwren", "--commands", "1:game1"],
            &["yieldwren", "--scale", "2"],
            &["yieldwren", "--dark"],
            &["yieldwren", "vypis"],
            &["yieldwren", "obnov"],
            &["yieldwren", "--demo", "game"],
        ] {
            let x = a(bad);
            assert!(!argument_errors(&x).is_empty() || !normal_mode_allowed(&x), "{bad:?} must be refused");
            assert!(!argument_errors(&x).is_empty(), "{bad:?} is refused by the argument check already");
        }
        for good in [
            &["yieldwren"][..],
            &["yieldwren", "--demo", "--open", "--scene", "game", "--dark"],
            &["yieldwren", "--snapshot", "x.bmp", "--scene", "away", "--scale", "2", "--light"],
            &["yieldwren", "--list", "--json", "--processes"],
            &["yieldwren", "--test-write", "123", "--crash"],
            &["yieldwren", "--run-for", "30", "--commands", "15:game1"],
            &["yieldwren", "--write-icon", "D:\\x.ico"],
        ] {
            assert!(argument_errors(&a(good)).is_empty(), "{good:?}: {:?}", argument_errors(&a(good)));
        }
        assert!(normal_mode_allowed(&a(&["yieldwren"])));
        assert!(!normal_mode_allowed(&a(&["yieldwren", "--write-icon"])), "--write-icon without a value never starts the engine");
    }

    #[test]
    fn mode_without_switches_nothing() {
        assert_eq!(mode(&["yieldwren".into()]), None);
        assert_eq!(mode(&["yieldwren".into(), "--test-write".into(), "x".into()]), Some(2));
    }

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn real_mode_only_without_arguments_or_with_config() {
        assert!(normal_mode_allowed(&a(&["yieldwren", "--config", "c:\\x\\my.json"])));
        assert!(argument_errors(&a(&["yieldwren", "--config", "my.json"])).is_empty());
        for unc in [r"\\server\share\c.json", "//server/share/c.json", r"\\?\UNC\server\share\c.json"] {
            assert!(!argument_errors(&a(&["yieldwren", "--config", unc])).is_empty(), "a network config is refused: {unc}");
        }
        assert!(argument_errors(&a(&["yieldwren", "--config", r"\\?\C:\x\c.json"])).is_empty(), "a long local path is fine");
        assert!(!normal_mode_allowed(&a(&["yieldwren", "--config"])), "--config without a value");
        assert!(!argument_errors(&a(&["yieldwren", "--config"])).is_empty());
        assert!(!argument_errors(&a(&["yieldwren", "--config", "--list"])).is_empty(), "a value starting with -- is refused");
        assert!(!normal_mode_allowed(&a(&["yieldwren", "--config", "a.json", "--json"])));
        assert!(!argument_errors(&a(&["yieldwren", "--config", "a.json", "--config", "b.json"])).is_empty(), "twice");
        assert!(argument_errors(&a(&["yieldwren", "--list", "--config", "a.json"])).is_empty(), "listing with a config");
        assert!(argument_errors(&a(&["yieldwren", "--restore", "--config", "a.json"])).is_empty(), "restore with the journal of a config");
        for m in ["--demo", "--snapshot-icons", "--write-icon"] {
            let mut v = vec!["yieldwren", m];
            if m != "--demo" {
                v.push("x.bmp");
            }
            v.extend(["--config", "a.json"]);
            assert!(!argument_errors(&a(&v)).is_empty(), "{m} uses made-up data only, --config is refused");
        }
    }

    #[test]
    fn demo_and_snapshot_never_meet_a_writing_switch() {
        let writing: &[&[&str]] =
            &[&["--restore"], &["--test-write", "5"], &["--run-for", "5"], &["--write-icon", "x.ico"], &["--shortcut", "x.lnk"], &["--export-rules", "x.json"]];
        let read_only: &[&[&str]] = &[&["--demo"], &["--snapshot", "x.bmp"], &["--snapshot-icons", "x.bmp"], &["--list"], &["--check-config", "c.json"]];
        for w in writing {
            for r in read_only {
                for order in [true, false] {
                    let mut v = vec!["yieldwren"];
                    if order {
                        v.extend(r.iter());
                        v.extend(w.iter());
                    } else {
                        v.extend(w.iter());
                        v.extend(r.iter());
                    }
                    assert!(!argument_errors(&a(&v)).is_empty(), "{v:?} must exit with code 2");
                }
            }
        }
        assert!(argument_errors(&a(&["yieldwren", "--check-config", "c.json", "--check-processes", "p.json", "--json"])).is_empty());
        assert!(argument_errors(&a(&["yieldwren", "--check-config", "--json"])).is_empty(), "the file is optional");
        assert!(!argument_errors(&a(&["yieldwren", "--check-processes", "p.json"])).is_empty(), "only with --check-config");
        assert!(!argument_errors(&a(&["yieldwren", "--force"])).is_empty(), "only with --export-rules");
        assert!(!argument_errors(&a(&["yieldwren", "--export-rules"])).is_empty(), "needs a file");
        assert!(is_engine_mode(&a(&["yieldwren", "--check-config"])) && is_engine_mode(&a(&["yieldwren", "--export-rules", "x"])));
    }

    #[test]
    fn export_rules_never_overwrites_without_force() {
        let d = crate::config::test_dir("export-rules");
        let f = d.join("rules.json");
        assert_eq!(export_rules(&f, false), 0);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), super::super::rules::BUILTIN);
        std::fs::write(&f, "mine").unwrap();
        assert_eq!(export_rules(&f, false), 1);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "mine", "an existing file stays");
        assert_eq!(export_rules(&f, true), 0);
        assert!(Rules::from_text(&std::fs::read_to_string(&f).unwrap()).is_some(), "the exported rules load again");
    }

    /// The README workflow at the call site: `--export-rules <dir>/rules.json`, then `--check-config <dir>/config.json`
    /// while that config.json does not exist yet: exit code 0 with valid rules, 1 with broken rules, 1 for a file over the
    /// size limit (never "not found, defaults are used"). Nothing is created.
    #[test]
    fn check_config_with_a_missing_given_file_checks_the_rules_next_to_it() {
        let d = crate::config::test_dir("check-config-given");
        let cfg = d.join("config.json");
        let args = |p: &std::path::Path| a(&["yieldwren", "--check-config", &p.to_string_lossy()]);
        assert_eq!(export_rules(&d.join("rules.json"), false), 0);
        assert_eq!(check_config(&args(&cfg)), 0, "a missing config.json means the defaults");
        assert!(!cfg.exists(), "the check creates nothing");
        std::fs::write(d.join("rules.json"), r#"{"version":1,"groups":[{"id":"g"}],"rules":[{"group":"nobody"}]}"#).unwrap();
        assert_eq!(check_config(&args(&cfg)), 1, "the rules.json next to it is checked");
        let big = d.join("big.json");
        std::fs::write(&big, vec![b' '; crate::json::MAX_BYTES + 1]).unwrap();
        assert_eq!(check_config(&args(&big)), 1, "a file over the size limit is an error");
    }

    /// --write-icon, --shortcut, --snapshot and --snapshot-icons follow the same rule: an existing file only with --force.
    #[test]
    fn every_file_writing_switch_needs_force_to_overwrite() {
        let d = crate::config::test_dir("refuse-overwrite");
        let f = d.join("config.json");
        assert!(refuse_overwrite(&f, false).is_none(), "a new file may be written");
        std::fs::write(&f, "mine").unwrap();
        assert!(refuse_overwrite(&f, false).is_some_and(|t| t.contains("--force")));
        assert!(refuse_overwrite(&f, true).is_none());
        let main = include_str!("../main.rs").replace("\r\n", "\n");
        for switch in ["--write-icon", "--shortcut", "--snapshot-icons", "--snapshot"] {
            let open = ["value(&args, \"", switch, "\") {"].concat();
            let from = main.find(&open).unwrap_or_else(|| panic!("branch {switch} in main.rs"));
            let branch = &main[from..from + main[from..].find("\n        return;").unwrap()];
            let check = branch.find("check_overwrite(").unwrap_or_else(|| panic!("{switch} writes without the overwrite check"));
            assert!(branch[check..].contains("has(\"--force\")"), "{switch}");
            for write in ["fs::write", "shortcut::create", "snapshot_bmp", "icon_snapshot("] {
                if let Some(w) = branch.find(write) {
                    assert!(check < w, "{switch}: the check must come before {write}");
                }
            }
            assert!(argument_errors(&a(&["yieldwren", switch, "x", "--force"])).is_empty(), "{switch} accepts --force");
        }
    }

    #[test]
    fn decisions_for_made_up_processes_match_the_engine() {
        let t = r#"[
            {"pid": 10, "ppid": 1, "created": 100, "exe": "claude.exe", "path": "C:\\apps\\npm\\claude.exe", "cmd": "claude -p x"},
            {"pid": 11, "ppid": 10, "created": 101, "exe": "ffmpeg.exe", "path": "C:\\ffmpeg\\ffmpeg.exe", "cmd": "ffmpeg -i a b"},
            {"pid": 12, "ppid": 10, "created": 102, "exe": "firefox.exe", "path": "C:\\Program Files\\Mozilla Firefox\\firefox.exe", "cmd": ""},
            {"pid": 13, "ppid": 1, "created": 50, "exe": "Topaz Video AI.exe", "path": "C:\\Program Files\\Topaz\\Topaz Video AI.exe", "cmd": ""},
            {"pid": 14, "ppid": 13, "created": 60, "exe": "ffmpeg.exe", "path": "C:\\Program Files\\Topaz\\ffmpeg.exe", "cmd": "ffmpeg"},
            {"pid": 15, "ppid": 1, "created": 70, "exe": "x.exe", "path": null, "cmd": null}
        ]"#;
        let ps = fake_processes(t).unwrap();
        assert_eq!(ps.len(), 6);
        let d = decide(&Rules::builtin(), &ps, 0);
        let by = |pid: u32| d.iter().find(|x| x.pid == pid).unwrap().clone();
        assert_eq!((by(10).group.as_str(), by(10).protection, by(10).may_lower, by(10).may_pause), ("ai_agents", Protection::NoPause, true, false));
        assert_eq!((by(11).group.as_str(), by(11).may_lower, by(11).may_pause), ("renders", true, true));
        assert_eq!((by(12).group.as_str(), by(12).protection), ("you", Protection::Never));
        assert_eq!((by(14).protection, by(14).may_lower), (Protection::Never, false), "a child of a creative app");
        assert_eq!((by(15).group.as_str(), by(15).protection), ("system", Protection::Never), "unreadable");
        assert_eq!(d.iter().map(|x| x.pid).collect::<Vec<_>>(), vec![13, 14, 15, 10, 11, 12], "oldest first");
        assert!(fake_processes("{}").is_none() && fake_processes("[{\"exe\": \"a.exe\"}]").is_none(), "pid is required");
    }
}
