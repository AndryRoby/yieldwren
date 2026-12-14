// The engine: measuring, group rules, presence, mode state machine, priorities,
// manual pause, lock slots during games, freeing GPU memory, journal and restore after a crash.
// The public interface for the window and the command line is this module and `state`.
pub mod cli;
pub mod gpu;
pub mod journal;
pub mod local_http;
pub mod lock_slots;
pub mod measure;
pub mod minute_log;
pub mod modes;
pub mod presence;
pub mod priorities;
pub mod rules;
pub mod run;

pub use run::start;

use std::path::PathBuf;

/// Test mode (YIELDWREN_TEST_ONLY=1): writes only to yieldwren-testload.exe and PING.EXE from the test folder,
/// no real slots, Ollama or ComfyUI.
pub fn test_only() -> bool {
    std::env::var("YIELDWREN_TEST_ONLY").is_ok_and(|v| v == "1")
}

/// Folder of config, rules, journal and log: YIELDWREN_DIR, in test mode without it a test subfolder, otherwise the folder
/// of the --config file or %APPDATA%\yieldwren. None = no data folder (settings in memory only, nothing is written).
pub fn data_dir() -> Option<PathBuf> {
    if std::env::var_os("YIELDWREN_DIR").is_none_or(|p| p.is_empty()) && test_only() {
        return Some(test_folder().join("test-mode"));
    }
    crate::config::data_dir()
}

/// config.json the engine uses: in test mode always the one in the test folder, otherwise --config or the data folder.
pub fn config_path() -> Option<PathBuf> {
    if test_only() {
        return data_dir().map(|d| d.join(crate::config::CONFIG_FILE));
    }
    crate::config::config_path()
}

/// One line into log.txt in the data folder (rotated to log.1.txt at 64 kB). Only exe names, group ids and error codes go here.
pub fn log_line(text: &str) {
    use std::io::Write;
    if cfg!(test) {
        return; // unit tests never write a log
    }
    let Some(d) = data_dir() else { return };
    let c = d.join("log.txt");
    if std::fs::metadata(&c).map(|m| m.len() > 64 * 1024).unwrap_or(false) {
        let _ = std::fs::rename(&c, d.join("log.1.txt"));
    }
    if std::fs::create_dir_all(&d).is_err() {
        return;
    }
    let t = crate::ffi::local_time();
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&c) {
        let _ = writeln!(f, "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {text}", t.year, t.month, t.day, t.hour, t.minute, t.second_unit);
    }
}

/// Test folder %TEMP%\yieldwren\test (derived from std::env::temp_dir(), never a fixed drive).
pub fn test_folder() -> PathBuf {
    std::env::temp_dir().join("yieldwren").join("test")
}

/// Test folder as a process path prefix: lowercase, with backslashes and one at the end.
pub fn test_prefix() -> String {
    let mut t = test_folder().to_string_lossy().replace('/', "\\").to_lowercase();
    if !t.ends_with('\\') {
        t.push('\\');
    }
    t
}

pub fn journal_path() -> Option<PathBuf> {
    data_dir().map(|d| d.join("journal.json"))
}

/// Engine mutex name for the given journal folder: a running engine holds it, the restore and test write modes with the same journal
/// refuse then (two processes never change the same processes at once).
pub fn mutex_name() -> String {
    let p = data_dir().map(|d| d.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in p.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("Local\\yieldwren-engine-{h:016x}")
}

/// Is an engine with this journal running in another process?
pub fn engine_runs_elsewhere() -> bool {
    crate::ffi::named_mutex(&mutex_name()).is_some_and(|(_, existed)| existed)
}

unsafe extern "system" fn ctrl_handler(_event: u32) -> ffi_bool {
    priorities::emergency_restore();
    0 // the next handler (the default one) ends the process
}

#[allow(non_camel_case_types)]
type ffi_bool = crate::ffi::BOOL;

/// Safeguards on a crash: panic hook (called before exit even with panic = abort) and Ctrl+C or console close.
/// Both restore everything from the journal (priorities, own pauses, slots). WM_ENDSESSION is handled by the window via Command::Quit.
pub fn install_safeguards() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            previous(info);
            priorities::emergency_restore();
        }));
        crate::ffi::set_ctrl_handler(ctrl_handler);
    });
}
