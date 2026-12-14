// yieldwren: a guard for the PC in the tray. When you are at the PC, you get
// priority; when you step away, AI runs at full speed. The command line, the log and errors are English only;
// the full list of switches is USAGE below (and engine::cli::KNOWN_SWITCHES). An unknown switch exits with code 2
// before anything starts.
#![windows_subsystem = "windows"]

use std::path::Path;
use yieldwren::{demo, draw, ffi_window as ffi, shortcut, window};

const USAGE: &str = "yieldwren: you get priority at the PC, background work runs full speed when you step away.

usage:
  yieldwren [--config <file>]          tray app with the real engine (single instance; a second start opens the panel)
  yieldwren --demo [--tray] [--open] [--scene <s>] [--lang en|sk] [--light|--dark]
                                       made-up processes and groups; changes nothing on the PC
  yieldwren --observe [--tray] [--open] [--config <file>]
                                       measures and shows what it would do, changes nothing (try it first)
  yieldwren --snapshot <file.bmp> [--scene <s>] [--lang en|sk] [--light|--dark] [--scale 2] [--demo-frame <seconds>]
                                       the demo panel drawn into a BMP without a window
  yieldwren --snapshot-icons <file.bmp>  the tray icons (4 states, 16 to 32 px) scaled 4x
  yieldwren --list [--json] [--processes] [--config <file>]
                                       one read only measurement: groups, numbers, VRAM
  yieldwren --check-config [<file>] [--check-processes <file>] [--json]
                                       reads the config and the rules, changes nothing
  yieldwren --export-rules <file> [--force]
                                       writes the built-in rules as a starting point for your own rules.json
  yieldwren --restore [--config <file>]
                                       restores every priority and pause from the journal (refused while the app runs)
  yieldwren --write-icon <file.ico> | --shortcut <file.lnk>
  --force                              lets --export-rules, --write-icon, --shortcut, --snapshot and --snapshot-icons
                                       overwrite an existing file
  yieldwren --version | --help

scenes: present, away, game, settings, vram, offer
exit codes: 0 fine, 1 problems, 2 bad arguments (nothing was started), 4 refused because the app is running";

fn value(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

/// Strip of tray icons scaled 4x (nearest neighbour) into a BMP: rows dark and light taskbar, columns 4 states x 4 sizes.
fn icon_snapshot(path: &str) -> std::io::Result<String> {
    let sizes = [16, 20, 24, 32];
    let z = 4;
    let cell = 32 * z + 16;
    let (w, h) = (cell * (sizes.len() * 4) as i32, cell * 2);
    let mut px = vec![0u32; (w * h) as usize];
    for (row, light) in [false, true].iter().enumerate() {
        let background = if *light { 0xEE_EE_EE } else { 0x20_20_20 };
        let accent = if *light { 0x00_5F_B8 } else { 0x4C_C2_FF };
        for y in 0..cell {
            for x in 0..w {
                px[((row as i32 * cell + y) * w + x) as usize] = background;
            }
        }
        for (is_set, &state) in draw::ALL_STATES.iter().enumerate() {
            for (vi, &s) in sizes.iter().enumerate() {
                let ic = draw::tray_pixels(state, s, *light, accent);
                let x0 = (is_set * sizes.len() + vi) as i32 * cell + 8;
                let y0 = row as i32 * cell + 8;
                for y in 0..s * z {
                    for x in 0..s * z {
                        let p = ic[((y / z) * s + x / z) as usize];
                        let a = (p >> 24) as f32 / 255.0;
                        px[((y0 + y) * w + x0 + x) as usize] = draw::mix(background, p & 0xFF_FF_FF, a);
                    }
                }
            }
        }
    }
    let bgra: Vec<u32> = px.iter().map(|c| c | 0xFF00_0000).collect();
    draw::save_bmp(Path::new(path), &bgra, w, h)?;
    Ok(format!("{w} x {h} px"))
}

/// Source for the normal mode: the real engine (yieldwren::engine::start). The engine thread ends after
/// Command::Quit and restores everything before that; the window waits for it on exit.
fn engine_source(notify: window::Notice) -> window::Source {
    let (link, thread) = yieldwren::engine::start(notify);
    window::Source { link, thread: Some(thread) }
}

fn error(t: &str) -> ! {
    eprintln!("{t}");
    std::process::exit(1);
}

/// An existing output file is overwritten only with --force (the same rule as --export-rules).
fn check_overwrite(path: &str, force: bool) {
    if let Some(t) = yieldwren::engine::cli::refuse_overwrite(Path::new(path), force) {
        error(&t);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let has = |m: &str| args.iter().any(|a| a == m);
    let errors = yieldwren::engine::cli::argument_errors(&args);
    if !errors.is_empty() {
        // A typo, a word without dashes or a switch without its mode never starts the real engine with a window.
        ffi::parent_console();
        eprintln!("{} Nothing was started. See yieldwren --help.", errors.join(" "));
        std::process::exit(2);
    }
    if has("--version") {
        ffi::parent_console();
        println!("yieldwren {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if has("--help") {
        ffi::parent_console();
        println!("{USAGE}");
        return;
    }
    // --config <file>: config.json elsewhere (rules, journal and log go to its folder); set before anything reads the config.
    if let Some(c) = value(&args, "--config") {
        yieldwren::config::set_config_override(Path::new(&c));
    }
    if let Some(output) = value(&args, "--write-icon") {
        ffi::parent_console();
        check_overwrite(&output, has("--force"));
        match std::fs::write(&output, draw::ico_file(&[16, 20, 24, 32, 48, 64, 256])) {
            Ok(()) => println!("Icon {output}"),
            Err(e) => error(&format!("The icon cannot be written: {e}")),
        }
        return;
    }
    if let Some(path) = value(&args, "--shortcut") {
        // shortcut to this exe with the icon yieldwren.ico next to it (no PowerShell)
        ffi::parent_console();
        check_overwrite(&path, has("--force"));
        let exe = std::env::current_exe().unwrap_or_default();
        let icon = exe.with_file_name("yieldwren.ico");
        match shortcut::create(Path::new(&path), &exe, Some(&icon), shortcut::DESCRIPTION) {
            Ok(()) => println!("Shortcut {path} to {}", exe.display()),
            Err(e) => error(&format!("The shortcut {path} cannot be created: {e}")),
        }
        return;
    }
    if let Some(c) = value(&args, "--snapshot-icons") {
        ffi::parent_console();
        check_overwrite(&c, has("--force"));
        match icon_snapshot(&c) {
            Ok(t) => println!("Icons {c} ({t})"),
            Err(e) => error(&format!("The icons cannot be saved: {e}")),
        }
        return;
    }
    let dark = if has("--dark") {
        Some(true)
    } else if has("--light") {
        Some(false)
    } else {
        None
    };
    // The scene and the language were checked by argument_errors; demo and snapshot never read the config.
    let scene = value(&args, "--scene").and_then(|t| demo::DemoScene::from_text(&t)).unwrap_or(demo::DemoScene::Present);
    let language = value(&args, "--lang").unwrap_or_else(|| "auto".into());
    if let Some(c) = value(&args, "--snapshot") {
        ffi::parent_console();
        check_overwrite(&c, has("--force"));
        let scale = value(&args, "--scale").and_then(|v| v.parse::<f32>().ok()).unwrap_or(2.0);
        let frame = value(&args, "--demo-frame").and_then(|v| v.parse::<f32>().ok());
        let dark = dark.unwrap_or_else(|| !ffi::light_theme());
        match window::snapshot_bmp(Path::new(&c), scene, dark, scale, &language, frame) {
            Ok(t) => println!("Snapshot {c} ({t})"),
            Err(e) => error(&format!("The snapshot failed: {e}")),
        }
        return;
    }
    if yieldwren::engine::cli::is_engine_mode(&args) {
        // engine modes on the command line: listing is read only, restore from the journal, writes only on a
        // test process, --run-for only in test mode; never continues to the window with the real engine
        ffi::parent_console();
        std::process::exit(yieldwren::engine::cli::mode(&args).unwrap_or(2));
    }
    let v = if has("--observe") {
        // the real measuring and classifying with an engine that never changes anything (ObserveWriter, no journal)
        let tray = has("--tray");
        let m = unsafe { ffi::CreateMutexW(std::ptr::null(), 0, ffi::ws("Local\\yieldwren-observe").as_ptr()) };
        if m != 0 && unsafe { ffi::GetLastError() } == ffi::ERROR_ALREADY_EXISTS {
            ffi::parent_console();
            eprintln!("yieldwren --observe is running already.");
            std::process::exit(4);
        }
        window::Options {
            run_kind: window::RunKind::Observe { tray, open: has("--open") || !tray },
            dark,
            source: Box::new(|notify| {
                let (link, thread) = yieldwren::engine::run::start_with(true, notify);
                window::Source { link, thread: Some(thread) }
            }),
        }
    } else if has("--demo") {
        let tray = has("--tray");
        window::Options {
            run_kind: window::RunKind::Demo { tray, open: has("--open") || !tray },
            dark,
            source: Box::new(move |notify| {
                let (link, thread) = demo::start(scene, tray, &language, notify);
                window::Source { link, thread: Some(thread) }
            }),
        }
    } else {
        // real engine with a window only without arguments (for example the icon switch without a value ends up here and is refused)
        if !yieldwren::engine::cli::normal_mode_allowed(&args) {
            ffi::parent_console();
            eprintln!("Incomplete arguments {}. Nothing was started.", args[1..].join(" "));
            std::process::exit(2);
        }
        // single instance: a second start only opens the panel of the first
        let m = unsafe { ffi::CreateMutexW(std::ptr::null(), 0, ffi::ws("Local\\yieldwren").as_ptr()) };
        if m != 0 && unsafe { ffi::GetLastError() } == ffi::ERROR_ALREADY_EXISTS {
            window::show_running();
            return;
        }
        window::Options { run_kind: window::RunKind::Normal, dark, source: Box::new(engine_source) }
    };
    std::process::exit(window::run(v));
}
