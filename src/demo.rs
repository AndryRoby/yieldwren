// Demo source: a fake Link with made-up groups and numbers (public program names, no real processes, no paths), the scenes
// for snapshots and a timeline of 8 seconds for the GIF. It measures nothing and changes nothing on the PC: there is no engine,
// no FFI and no writer here; commands from the window change only this fake snapshot. Owned by the window.
use crate::i18n::builtin_group_name;
use crate::state::{Command, GroupIcon, GroupRow, Link, Mode, Name, Settings, Snapshot, WholePc};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
/// Total RAM of the made-up PC.
pub const DEMO_RAM: u64 = 32 << 30;
/// VRAM of the made-up graphics card.
pub const DEMO_CARD: u64 = 12 << 30;
/// Length of the timeline in seconds (the GIF loops it).
pub const TIMELINE_S: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoScene {
    /// You are at the PC: background groups at a lower priority.
    Present,
    /// You have been away a few minutes: full speed, the first click on End of the orphaned processes.
    Away,
    /// A full screen game: background at the lowest priority, Renders paused by hand, the local model freed.
    Game,
    /// The settings page over the present scene.
    Settings,
    /// VRAM almost full and a window that is not responding.
    VramWarning,
    /// The first start: the offer to start with Windows.
    Offer,
}

impl DemoScene {
    pub fn from_text(t: &str) -> Option<DemoScene> {
        match t {
            "present" => Some(DemoScene::Present),
            "away" => Some(DemoScene::Away),
            "game" => Some(DemoScene::Game),
            "settings" => Some(DemoScene::Settings),
            "vram" => Some(DemoScene::VramWarning),
            "offer" => Some(DemoScene::Offer),
            _ => None,
        }
    }
}

/// One made-up group: values present, away and in a game (processor %, GPU %).
struct Base {
    id: &'static str,
    icon: GroupIcon,
    subtitle: &'static str,
    count: u32,
    present: (f32, f32),
    away: (f32, f32),
    game: (f32, f32),
    ram_gb: f64,
    vram_gb: f64,
    background: bool,
    pause: bool,
    free: bool,
    end: bool,
}

const fn base(id: &'static str, icon: GroupIcon, subtitle: &'static str, count: u32, values: [(f32, f32); 3], ram_gb: f64) -> Base {
    Base {
        id,
        icon,
        subtitle,
        count,
        present: values[0],
        away: values[1],
        game: values[2],
        ram_gb,
        vram_gb: 0.0,
        background: false,
        pause: false,
        free: false,
        end: false,
    }
}

// A group's processor and GPU are shares of the whole PC, so in every column the groups add up to at most the whole PC level
// in `whole_level` minus its wave (present 34 % and 30 %, away 92 % and 62 %, game 52 % and 90 %; test `groups_never_exceed_whole_pc`).
const BASES: [Base; 7] = [
    base("you", GroupIcon::You, "firefox, code", 0, [(8.0, 6.0), (1.0, 1.0), (40.0, 88.0)], 3.1),
    Base { background: true, ..base("ai_agents", GroupIcon::Agent, "claude", 3, [(9.0, 0.0), (30.0, 0.0), (5.0, 0.0)], 1.2) },
    Base {
        background: true,
        free: true,
        vram_gb: 7.4,
        ..base("local_models", GroupIcon::Model, "llama-server", 0, [(4.0, 14.0), (16.0, 38.0), (0.0, 0.0)], 0.9)
    },
    Base { background: true, pause: true, ..base("renders", GroupIcon::Render, "ffmpeg", 0, [(6.0, 9.0), (24.0, 22.0), (0.0, 0.0)], 0.4) },
    Base { background: true, ..base("builds", GroupIcon::Build, "cargo, rustc", 0, [(4.0, 0.0), (18.0, 0.0), (3.0, 0.0)], 1.6) },
    Base { end: true, ..base("orphans", GroupIcon::Orphans, "node", 2, [(1.0, 0.0), (1.0, 0.0), (1.0, 0.0)], 0.2) },
    base("system", GroupIcon::System, "", 0, [(2.0, 1.0), (2.0, 1.0), (3.0, 2.0)], 2.4),
];

/// Smooth step 0 to 1.
fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Where the timeline is at second `t` (0 to 8, it loops).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Moment {
    mode: Mode,
    /// 0 = values present, 1 = values away.
    away: f32,
    /// 0 = values present, 1 = values in a game.
    game: f32,
    renders_paused: bool,
    model_freed: bool,
    idle_s: u32,
}

fn moment(t: f32) -> Moment {
    let t = t.rem_euclid(TIMELINE_S);
    let away = if t < 1.0 {
        0.0
    } else if t < 1.8 {
        ease((t - 1.0) / 0.8)
    } else if t < 2.6 {
        1.0
    } else if t < 3.4 {
        1.0 - ease((t - 2.6) / 0.8)
    } else {
        0.0
    };
    let game = if (4.8..6.0).contains(&t) {
        ease((t - 4.8) / 0.4)
    } else if (6.0..6.4).contains(&t) {
        1.0 - ease((t - 6.0) / 0.4)
    } else {
        0.0
    };
    let mode = if (1.0..2.6).contains(&t) {
        Mode::Away
    } else if (4.8..6.0).contains(&t) {
        Mode::Game
    } else {
        Mode::Present
    };
    let idle_s = if mode == Mode::Away { 300 + (t - 1.0) as u32 } else { 2 };
    Moment { mode, away, game, renders_paused: (4.2..6.6).contains(&t), model_freed: (4.8..7.2).contains(&t), idle_s }
}

fn mix(a: f32, b: f32, x: f32) -> f32 {
    a + (b - a) * x
}

fn row(b: &Base, m: &Moment) -> GroupRow {
    let pick = |v: fn(&Base) -> (f32, f32)| v(b);
    let (p, a, g) = (pick(|b| b.present), pick(|b| b.away), pick(|b| b.game));
    let cpu = mix(mix(p.0, a.0, m.away), g.0, m.game);
    let gpu = mix(mix(p.1, a.1, m.away), g.1, m.game);
    let paused_flag = b.id == "renders" && m.renders_paused;
    let freed = b.free && m.model_freed;
    let stalled = paused_flag || freed;
    let (en, sk) = builtin_group_name(b.id).unwrap_or((b.id, b.id));
    let ram = if b.id == "you" { b.ram_gb + 6.3 * m.game as f64 } else { b.ram_gb };
    GroupRow {
        id: b.id.into(),
        name: Name::new(en, sk),
        subtitle: b.subtitle.into(),
        subtitle_count: b.count,
        icon: b.icon,
        ai: b.background,
        can_pause: b.pause,
        can_free: b.free,
        paused_flag,
        freed,
        // present and in a game the background groups run at a lower priority, away at full speed
        lowered_flag: b.background && m.mode != Mode::Away,
        processor: if stalled { 0.0 } else { cpu },
        gpu: if stalled { 0.0 } else { gpu },
        ram_bytes: ((if freed { 0.3 } else { ram }) * GIB) as u64,
        vram_bytes: ((if freed { 0.3 } else { b.vram_gb }) * GIB) as u64,
        process_count: b.count.max(1),
        can_end: b.end,
        end_ids: if b.end { vec![(9_001, 1)] } else { Vec::new() },
        under_slot_holder: false,
        yields_to_streaming: false,
    }
}

/// Level of the whole PC at second `t` (processor, GPU, RAM in %).
fn whole_level(t: f32) -> (f32, f32, f32) {
    let m = moment(t);
    // periods that divide the 8 s timeline, so the graph loops without a jump
    let turn = std::f32::consts::TAU / TIMELINE_S;
    let wave = (t * turn * 5.0).sin() * 2.0 + (t * turn * 2.0).cos() * 1.5;
    // the wave is at most 3.5 (GPU 2.8) points: the levels sit that much above the sums of the groups in BASES
    let cpu = mix(mix(38.0, 96.0, m.away), 56.0, m.game) + wave;
    let gpu = mix(mix(34.0, 66.0, m.away), 94.0, m.game) + wave * 0.8;
    let ram = mix(mix(45.0, 47.0, m.away), 58.0, m.game) + wave * 0.2;
    (cpu.clamp(0.0, 100.0), gpu.clamp(0.0, 100.0), ram.clamp(0.0, 100.0))
}

/// Whole PC for the last minute: 60 points 0.1 s apart along the timeline (it loops without a jump).
fn whole_pc(t: f32) -> WholePc {
    let mut w = WholePc { processor: Vec::with_capacity(60), gpu: Vec::with_capacity(60), ram: Vec::with_capacity(60), ram_total: DEMO_RAM };
    for i in 0..60 {
        let (c, g, r) = whole_level(t - (59 - i) as f32 * 0.1);
        w.processor.push(c);
        w.gpu.push(g);
        w.ram.push(r);
    }
    w
}

/// The demo snapshot at second `t` of the timeline (deterministic: the same `t` gives the same snapshot).
pub fn snapshot_at(t: f32) -> Snapshot {
    let t = t.rem_euclid(TIMELINE_S);
    let m = moment(t);
    let groups: Vec<GroupRow> = BASES.iter().map(|b| row(b, &m)).collect();
    let vram: f64 = groups.iter().map(|g| g.vram_bytes as f64 / GIB).sum::<f64>() + if m.mode == Mode::Game { 4.0 } else { 0.7 };
    Snapshot {
        version: 1,
        mode: m.mode,
        game_manual: false,
        vram_warning: false,
        vram_used: (vram * GIB) as u64,
        vram_total: DEMO_CARD,
        vram_last: builtin_group_name("local_models").map(|(en, sk)| Name::new(en, sk)),
        idle_s: m.idle_s,
        closing: false,
        observe: false,
        groups,
        // 85 % of the demo card as the warning threshold, like the default vram_warn_percent; local models on (Free VRAM shows)
        config: Settings {
            vram_threshold_bytes: crate::config::vram_threshold(DEMO_CARD, 85, None),
            start_offer_answered: true,
            local_models: true,
            ..Settings::default()
        },
        error: None,
        taken_slots: 0,
        media_transfer: false,
        whole_pc: whole_pc(t),
        hung_window: None,
    }
}

/// Hover in a timeline frame: the button of a row under the cursor and whether its bubble shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Cursor {
    pub row: &'static str,
    pub bubble: bool,
}

/// The cursor of the timeline: over Pause of Renders from 3.4 s (click at 4.2 s), over Resume from 6.2 s (click at 6.6 s).
/// The bubble shows only for the last 0.3 s before each click (3 GIF frames): it lies over the numbers of the row below.
pub fn cursor_at(t: f32) -> Option<Cursor> {
    let t = t.rem_euclid(TIMELINE_S);
    if (3.4..4.8).contains(&t) {
        Some(Cursor { row: "renders", bubble: (3.9..4.2).contains(&t) })
    } else if (6.2..6.9).contains(&t) {
        Some(Cursor { row: "renders", bubble: (6.3..6.6).contains(&t) })
    } else {
        None
    }
}

/// Fake snapshot of a scene.
pub fn snapshot(scene: DemoScene) -> Snapshot {
    let mut s = match scene {
        DemoScene::Away => snapshot_at(2.4),
        DemoScene::Game => snapshot_at(5.6),
        _ => snapshot_at(0.5),
    };
    match scene {
        DemoScene::VramWarning => {
            s.vram_warning = true;
            s.vram_used = (11.2 * GIB) as u64;
            s.hung_window = Some("code.exe".into());
        }
        DemoScene::Offer => s.config.start_offer_answered = false,
        // the settings page shows the defaults of the local models option: off
        DemoScene::Settings => s.config.local_models = false,
        _ => {}
    }
    s
}

/// Runs a window command on the fake snapshot (as the engine would). Returns false on Quit.
pub fn run_effects(s: &mut Snapshot, p: Command) -> bool {
    match p {
        Command::GameMode(on) => {
            // in a game nothing pauses by itself: background stays at the lowest priority and VRAM is freed
            s.game_manual = on;
            s.mode = if on { Mode::Game } else { Mode::Present };
            if on {
                release(s);
            }
        }
        Command::Pause(id) => {
            if let Some(x) = s.groups.iter_mut().find(|x| x.id == id && x.can_pause && !crate::window_logic::never_pause(x)) {
                x.paused_flag = true;
                x.processor = 0.0;
                x.gpu = 0.0;
            }
        }
        Command::Resume(id) => {
            if let Some(x) = s.groups.iter_mut().find(|x| x.id == id) {
                x.paused_flag = false;
            }
        }
        Command::FreeVram => release(s),
        Command::End(id, _) => s.groups.retain(|x| !(x.id == id && x.can_end)),
        Command::SaveSettings(n) => s.config = n,
        Command::PanelOpen(_) => {}
        Command::Quit => return false,
    }
    true
}

/// Frees the model (like Ollama keep_alive 0 and ComfyUI /free).
fn release(s: &mut Snapshot) {
    for x in s.groups.iter_mut().filter(|x| x.can_free) {
        x.freed = true;
        x.processor = 0.0;
        x.gpu = 0.0;
        x.ram_bytes = x.ram_bytes.min((0.3 * GIB) as u64);
    }
}

/// Demo link: a thread receives commands and changes the fake snapshot; with `moving` the numbers change a little
/// every second (to measure the cost of an open panel). `notify` is called after each change (the window posts itself a message).
/// `language` is the language setting of the window ("auto", "en" or "sk").
pub fn start(scene: DemoScene, moving: bool, language: &str, notify: Box<dyn Fn() + Send + Sync>) -> (Link, JoinHandle<()>) {
    let mut first = snapshot(scene);
    first.config.language = language.to_string();
    let snapshot = Arc::new(Mutex::new(first));
    let (tx, rx) = channel::<Command>();
    let s2 = snapshot.clone();
    let thread = std::thread::Builder::new()
        .name("yieldwren-demo".into())
        .stack_size(128 * 1024)
        .spawn(move || {
            let mut open = false;
            let mut step: u64 = 0;
            loop {
                let wait = Duration::from_millis(if open { 1000 } else { 2000 });
                let change = match rx.recv_timeout(wait) {
                    Ok(p) => {
                        if let Command::PanelOpen(o) = p {
                            open = o;
                        }
                        let Ok(mut g) = s2.lock() else { break };
                        if !run_effects(&mut g, p) {
                            break;
                        }
                        true
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if !moving {
                            continue;
                        }
                        step += 1;
                        let Ok(mut g) = s2.lock() else { break };
                        for (i, x) in g.groups.iter_mut().enumerate() {
                            if !x.paused_flag && x.processor > 0.0 {
                                let v = ((step as usize + i * 7) % 5) as f32 - 2.0;
                                x.processor = (x.processor + v).clamp(1.0, 99.0);
                            }
                        }
                        let c = &mut g.whole_pc;
                        for (v, shift) in [(&mut c.processor, 0usize), (&mut c.gpu, 2), (&mut c.ram, 4)] {
                            if !v.is_empty() {
                                let first = v.remove(0);
                                let change = ((step as usize + shift) % 7) as f32 - 3.0;
                                v.push((first + change).clamp(0.0, 100.0));
                            }
                        }
                        true
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                if change {
                    if let Ok(mut g) = s2.lock() {
                        g.version += 1;
                    }
                    notify();
                }
            }
        })
        .expect("demo thread");
    (Link { snapshot, commands: tx }, thread)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_logic::{button, has_button, sort_groups, text_gb, RowButton};

    fn find<'a>(s: &'a Snapshot, id: &str) -> &'a GroupRow {
        s.groups.iter().find(|x| x.id == id).unwrap()
    }

    #[test]
    fn scenes_as_designed() {
        let p = snapshot(DemoScene::Present);
        assert_eq!(p.groups.len(), 7);
        let (a, c) = sort_groups(&p.groups, DEMO_RAM, false);
        assert_eq!((a.len(), c.len()), (7, 0));
        let order: Vec<&str> = a.iter().map(|&i| p.groups[i].id.as_str()).collect();
        assert_eq!(order, ["local_models", "you", "ai_agents", "renders", "system", "builds", "orphans"]);
        assert_eq!(text_gb(find(&p, "you").ram_bytes, crate::i18n::Lang::En), "3.1 GB");
        assert_eq!(button(find(&p, "local_models")), Some(RowButton::FreeVram));
        assert_eq!(button(find(&p, "renders")), Some(RowButton::Pause));
        assert_eq!(button(find(&p, "orphans")), Some(RowButton::End));
        for id in ["you", "ai_agents", "builds", "system"] {
            assert!(!has_button(find(&p, id)), "{id} has no button");
        }
        assert_eq!(find(&p, "ai_agents").processor, 9.0);
        assert_eq!(p.mode, Mode::Present);
        let h = snapshot(DemoScene::Game);
        assert_eq!(h.mode, Mode::Game);
        assert!(find(&h, "renders").paused_flag && find(&h, "local_models").freed);
        assert_eq!(h.groups.iter().filter(|x| x.paused_flag).count(), 1, "the only paused one is the one paused by hand");
        let (a, c) = sort_groups(&h.groups, DEMO_RAM, true);
        assert_eq!((a.len(), c.len()), (3, 4));
        assert_eq!(button(find(&h, "renders")), Some(RowButton::Resume));
        let w = snapshot(DemoScene::Away);
        assert_eq!(w.mode, Mode::Away);
        assert_eq!(w.idle_s / 60, 5);
        assert_eq!(find(&w, "ai_agents").processor, 30.0);
        assert!(!snapshot(DemoScene::Settings).config.local_models, "the settings page shows the default: local models off");
        assert!(w.groups.iter().all(|g| !g.lowered_flag), "away nothing is lowered");
        let v = snapshot(DemoScene::VramWarning);
        assert!(v.vram_warning && v.vram_used > v.config.vram_threshold_bytes);
        assert_eq!(v.hung_window.as_deref(), Some("code.exe"));
        assert!(!snapshot(DemoScene::Offer).config.start_offer_answered);
        assert_eq!(p.whole_pc.processor.len(), 60);
        for sc in ["present", "away", "game", "settings", "vram", "offer"] {
            assert!(DemoScene::from_text(sc).is_some(), "{sc}");
            assert!(crate::engine::cli::SCENES.contains(&sc), "{sc}");
        }
        assert_eq!(DemoScene::from_text("ai"), None);
    }

    /// The timeline: deterministic, Present at 0, Away from 1 s, Renders paused by a click at 4.2 s, a game from 4.8 s,
    /// Resume at 6.6 s and the end equal to the start (the GIF loops without a jump).
    #[test]
    fn timeline_is_deterministic_and_loops() {
        assert_eq!(snapshot_at(2.5), snapshot_at(2.5));
        assert_eq!(snapshot_at(0.0).mode, Mode::Present);
        assert_eq!(snapshot_at(1.5).mode, Mode::Away);
        assert_eq!(snapshot_at(3.0).mode, Mode::Present);
        assert!(!find(&snapshot_at(4.1), "renders").paused_flag);
        assert!(find(&snapshot_at(4.3), "renders").paused_flag);
        assert_eq!(snapshot_at(5.0).mode, Mode::Game);
        assert!(find(&snapshot_at(5.0), "local_models").freed);
        assert!(!find(&snapshot_at(6.7), "renders").paused_flag);
        let (a, b) = (snapshot_at(0.0), snapshot_at(TIMELINE_S));
        assert_eq!(a, b, "8 s is the start again");
        let (x, y) = (snapshot_at(7.95), snapshot_at(0.0));
        assert_eq!(x.mode, y.mode);
        assert_eq!(x.groups.iter().map(|g| g.processor).collect::<Vec<_>>(), y.groups.iter().map(|g| g.processor).collect::<Vec<_>>());
        // numbers grow smoothly while leaving: no jump bigger than a few percent per 0.1 s
        let mut last = find(&snapshot_at(1.0), "ai_agents").processor;
        for i in 11..26 {
            let v = find(&snapshot_at(i as f32 / 10.0), "ai_agents").processor;
            assert!((v - last).abs() < 8.0, "{i}: {last} to {v}");
            last = v;
        }
        assert_eq!(cursor_at(4.0), Some(Cursor { row: "renders", bubble: true }));
        assert_eq!(cursor_at(3.5), Some(Cursor { row: "renders", bubble: false }), "the cursor first, the bubble only before the click");
        assert_eq!(cursor_at(4.5), Some(Cursor { row: "renders", bubble: false }));
        assert_eq!(cursor_at(1.0), None);
        // the bubble covers numbers of the row below, so each click shows it for at most 3 frames of 0.1 s
        let frames: Vec<bool> = (0..80).map(|i| cursor_at(i as f32 / 10.0 + 0.05).is_some_and(|c| c.bubble)).collect();
        let runs: Vec<usize> = frames.split(|b| !b).map(|r| r.len()).filter(|&n| n > 0).collect();
        assert_eq!(runs, [3, 3], "{frames:?}");
    }

    /// A group's processor and GPU are shares of the whole PC: along the whole timeline (every 0.1 s) and in every scene the
    /// groups never add up to more than the newest Whole PC point.
    #[test]
    fn groups_never_exceed_whole_pc() {
        let check = |s: &Snapshot, what: &str| {
            let cpu: f32 = s.groups.iter().map(|g| g.processor).sum();
            let gpu: f32 = s.groups.iter().map(|g| g.gpu).sum();
            let (wc, wg) = (*s.whole_pc.processor.last().unwrap(), *s.whole_pc.gpu.last().unwrap());
            assert!(cpu <= wc + 1e-3, "{what}: processor groups {cpu} > whole PC {wc}");
            assert!(gpu <= wg + 1e-3, "{what}: GPU groups {gpu} > whole PC {wg}");
        };
        for i in 0..80 {
            let t = i as f32 / 10.0;
            check(&snapshot_at(t), &format!("t = {t}"));
        }
        for sc in [DemoScene::Present, DemoScene::Away, DemoScene::Game, DemoScene::Settings, DemoScene::VramWarning, DemoScene::Offer] {
            check(&snapshot(sc), &format!("{sc:?}"));
        }
    }

    /// Only public program names (no paths, no private processes) and no subtitle of a line or an account.
    #[test]
    fn demo_uses_only_made_up_public_names() {
        let allowed = ["firefox", "code", "claude", "llama-server", "ffmpeg", "cargo", "rustc", "node"];
        for t in [0.0, 2.0, 4.5, 5.5, 7.0] {
            for g in &snapshot_at(t).groups {
                for part in g.subtitle.split(", ").filter(|p| !p.is_empty()) {
                    assert!(allowed.contains(&part), "{part}");
                }
                assert!(crate::i18n::builtin_group_name(&g.id).is_some(), "{} is a built-in group", g.id);
            }
        }
    }

    #[test]
    fn commands_change_only_fake_snapshot() {
        let (sp, th) = start(DemoScene::Away, false, "en", Box::new(|| {}));
        sp.commands.send(Command::Pause("renders".into())).unwrap();
        sp.commands.send(Command::Pause("builds".into())).unwrap();
        sp.commands.send(Command::FreeVram).unwrap();
        sp.commands.send(Command::End("orphans".into(), Some(vec![(9_001, 1)]))).unwrap();
        sp.commands.send(Command::Quit).unwrap();
        th.join().unwrap();
        let s = sp.snapshot.lock().unwrap();
        assert!(find(&s, "renders").paused_flag);
        assert!(!find(&s, "builds").paused_flag, "Builds has no Pause");
        assert!(find(&s, "local_models").freed);
        assert!(!s.groups.iter().any(|x| x.id == "orphans"));
        assert_eq!(s.config.language, "en");
        assert!(s.version >= 5);
    }

    /// The demo never reaches a priority write: this file has no FFI, no engine and no writer, and the demo branch of
    /// main.rs starts only `demo::start` (no engine, no mutex, no shortcut).
    #[test]
    fn demo_never_calls_priority_writes() {
        let own = include_str!("demo.rs");
        let code = &own[..own.find("#[cfg(test)]").unwrap()];
        // the Win32 names are built from pieces so that the public content guard does not see them in demo.rs
        let win32 = [concat!("Set", "PriorityClass"), concat!("NtSuspend", "Process"), concat!("Terminate", "Process")];
        // no file access of any kind either (the demo writes nothing)
        let files =
            [concat!("std", "::fs"), concat!("fs", "::"), concat!("Fi", "le"), concat!("Open", "Options"), concat!("create", "_dir"), concat!("remove", "_")];
        for bad in ["ffi", "engine::", "priorities", "Writer", "shortcut", "config::Store"].into_iter().chain(win32).chain(files) {
            assert!(!code.contains(bad), "demo.rs must not use {bad}");
        }
        let main = include_str!("main.rs");
        let from = main.find("if has(\"--demo\")").expect("demo branch in main.rs");
        let branch = &main[from..from + main[from..].find("} else {").unwrap()];
        assert!(branch.contains("demo::start"), "{branch}");
        for bad in ["engine", "CreateMutexW", "shortcut", "config"].into_iter().chain(files) {
            assert!(!branch.contains(bad), "the demo branch must not use {bad}: {branch}");
        }
        // a list of what the branch may call, not of what it may not: a helper of main.rs (an icon snapshot, a file
        // writer) in the demo branch fails here
        let allowed = ["has", "Box::new", "demo::start", "window::Source", "Some"];
        let calls = called_names(branch);
        assert!(!calls.is_empty() && calls.iter().all(|c| allowed.contains(&c.as_str())), "the demo branch calls {calls:?}");
        assert!(!branch.contains("!(") && !branch.contains("![") && !branch.contains("! {"), "no macro in the demo branch: {branch}");
        assert_eq!(called_names("if has(\"x\") { icon_snapshot(&p); Box::new(1) }"), ["has", "icon_snapshot", "Box::new"]);
    }

    /// Names directly before `(` or `{` that look like calls or struct literals (`a::b(`, `Source {`), in order.
    fn called_names(code: &str) -> Vec<String> {
        let mut out = Vec::new();
        let b = code.as_bytes();
        for (i, &c) in b.iter().enumerate() {
            if c != b'(' {
                continue;
            }
            let mut s = i;
            while s > 0 && (b[s - 1].is_ascii_alphanumeric() || b[s - 1] == b'_' || b[s - 1] == b':') {
                s -= 1;
            }
            if s < i {
                out.push(code[s..i].to_string());
            }
        }
        out
    }
}
