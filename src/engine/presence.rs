// User presence only from real input. A mouse jiggler (synthetic mouse moves) may run on the PC and
// resets GetLastInputInfo, hence an own thread with a message loop and WH_MOUSE_LL and WH_KEYBOARD_LL hooks: a hook only
// writes the time into an atomic variable and calls CallNextHookEx at once; events with LLMHF_INJECTED and LLKHF_INJECTED (also
// LOWER_IL_INJECTED) are ignored. A locked session (Win+L) = away at once. An active RustDesk connection = present (its
// input is synthetic, but it is the user remotely). Full screen video is handled by the state machine (full screen window).
use crate::ffi;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// Tick (GetTickCount64, ms) of the last real input; 0 = none since start.
static LAST_INPUT: AtomicU64 = AtomicU64::new(0);
/// Tick of the last event the hook saw (synthetic too) or of the last hook install: it tells
/// a hook that Windows silently removed.
static LAST_EVENT: AtomicU64 = AtomicU64::new(0);
/// Number of ignored synthetic events (only for listing and tests).
static SYNTHETIC: AtomicU64 = AtomicU64::new(0);
/// Number of hook reinstalls (listing and tests).
static REINSTALLS: AtomicU64 = AtomicU64::new(0);
/// Id of the hook thread (0 = not running).
static THREAD: AtomicU32 = AtomicU32::new(0);
/// Message to the hook thread: uninstall and install the hooks again (WM_APP + 7).
const WM_REINSTALL: u32 = 0x8000 + 7;
/// A hook is dead when Windows reports input (GetLastInputInfo) at least this many ms after the last event the hook saw.
/// Windows removes an LL hook without notice if the procedure does not answer within LowLevelHooksTimeout (documentation of
/// LowLevelMouseProc); the thread with the loop stays alive, so hooks_running() alone is not enough.
pub const HOOK_SILENCE_MS: u64 = 30_000;

/// Is the mouse event real (not SendInput, a mouse jiggler, remote desktop)?
pub fn real_mouse(flags: u32) -> bool {
    flags & (ffi::LLMHF_INJECTED | ffi::LLMHF_LOWER_IL_INJECTED) == 0
}

pub fn real_keyboard(flags: u32) -> bool {
    flags & (ffi::LLKHF_INJECTED | ffi::LLKHF_LOWER_IL_INJECTED) == 0
}

/// Handles one hook event (called by the hook procedure, tests call it directly).
pub fn event(kind: i32, flags: u32, tick: u64) {
    LAST_EVENT.fetch_max(tick.max(1), Ordering::Relaxed);
    let actual = if kind == ffi::WH_MOUSE_LL { real_mouse(flags) } else { real_keyboard(flags) };
    if actual {
        LAST_INPUT.store(tick.max(1), Ordering::Relaxed);
    } else {
        SYNTHETIC.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn last_input() -> u64 {
    LAST_INPUT.load(Ordering::Relaxed)
}

pub fn synthetic_events() -> u64 {
    SYNTHETIC.load(Ordering::Relaxed)
}

/// Sets the time of the last input (app start: the user just started it or signed in).
pub fn start_pos(tick: u64) {
    let _ = LAST_INPUT.compare_exchange(0, tick.max(1), Ordering::Relaxed, Ordering::Relaxed);
}

unsafe extern "system" fn mouse_hook(code: i32, w: usize, l: isize) -> isize {
    if code == 0 {
        event(ffi::WH_MOUSE_LL, ffi::event_flags(ffi::WH_MOUSE_LL, l), ffi::tick_ms());
    }
    ffi::next_hook(code, w, l)
}

unsafe extern "system" fn keyboard_hook(code: i32, w: usize, l: isize) -> isize {
    if code == 0 {
        event(ffi::WH_KEYBOARD_LL, ffi::event_flags(ffi::WH_KEYBOARD_LL, l), ffi::tick_ms());
    }
    ffi::next_hook(code, w, l)
}

/// Starts the hook thread (once). Returns false if the hooks could not be installed (the engine then uses GetLastInputInfo
/// and writes it to Snapshot.error). The thread has the highest thread priority (only our own thread), so the hook
/// procedure answers in time even on a fully loaded PC.
pub fn start_hooks() -> bool {
    if THREAD.load(Ordering::SeqCst) != 0 {
        return true;
    }
    let (tx, rx) = std::sync::mpsc::channel::<bool>();
    let h = std::thread::Builder::new().name("yieldwren-input".into()).stack_size(64 * 1024).spawn(move || {
        ffi::set_thread_priority(ffi::THREAD_PRIORITY_TIME_CRITICAL);
        let mut m = ffi::install_hook(ffi::WH_MOUSE_LL, mouse_hook);
        let mut k = ffi::install_hook(ffi::WH_KEYBOARD_LL, keyboard_hook);
        let ok = m.is_some() && k.is_some();
        if ok {
            LAST_EVENT.fetch_max(ffi::tick_ms(), Ordering::Relaxed);
            THREAD.store(ffi::my_thread(), Ordering::SeqCst);
        }
        let _ = tx.send(ok);
        if ok {
            ffi::message_loop_s(&mut |message| {
                if message == WM_REINSTALL {
                    // The old ones first (Windows may have removed them already, UnhookWindowsHookEx then just fails), then new ones.
                    drop(m.take());
                    drop(k.take());
                    m = ffi::install_hook(ffi::WH_MOUSE_LL, mouse_hook);
                    k = ffi::install_hook(ffi::WH_KEYBOARD_LL, keyboard_hook);
                    LAST_EVENT.fetch_max(ffi::tick_ms(), Ordering::Relaxed);
                    REINSTALLS.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
        drop(m);
        drop(k);
        THREAD.store(0, Ordering::SeqCst);
    });
    h.is_ok() && rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap_or(false)
}

/// Asks the hook thread to reinstall (Windows silently removed a hook).
pub fn reinstall_hooks() -> bool {
    let v = THREAD.load(Ordering::SeqCst);
    v != 0 && ffi::send_to_thread(v, WM_REINSTALL)
}

pub fn last_hook_event() -> u64 {
    LAST_EVENT.load(Ordering::Relaxed)
}

pub fn reinstalls() -> u64 {
    REINSTALLS.load(Ordering::Relaxed)
}

/// Is the hook dead? Windows saw input (synthetic too) at least HOOK_SILENCE_MS after the last hook event (pure logic).
pub fn hook_dead(windows_input_tick: u64, last_event: u64) -> bool {
    last_event > 0 && windows_input_tick > last_event + HOOK_SILENCE_MS
}

/// Idle time with a hook health check (pure logic). Returns (seconds, reinstall hooks). With a dead hook
/// the GetLastInputInfo fallback is used: it counts mouse jigglers too, so the user looks present (the safe side) until the hook
/// sees events again.
pub fn idle_with_health(now_tick: u64, last_item: u64, last_event: u64, hooks: bool, fallback_ms: u64) -> (u32, bool) {
    if hooks && hook_dead(now_tick.saturating_sub(fallback_ms), last_event) {
        return (idle_s(now_tick, last_item, false, fallback_ms), true);
    }
    (idle_s(now_tick, last_item, hooks, fallback_ms), false)
}

/// Stops the hook thread (on Quit); the hooks are uninstalled in their thread.
pub fn stop_hooks() {
    let v = THREAD.load(Ordering::SeqCst);
    if v != 0 {
        ffi::quit_loop(v);
    }
}

pub fn hooks_running() -> bool {
    THREAD.load(Ordering::SeqCst) != 0
}

/// Idle seconds from real input. Without hooks the GetLastInputInfo fallback (counts mouse jigglers too).
pub fn idle_s(now_tick: u64, last_item: u64, hooks: bool, fallback_ms: u64) -> u32 {
    let ms = if hooks && last_item > 0 { now_tick.saturating_sub(last_item) } else { fallback_ms };
    (ms / 1000).min(u32::MAX as u64) as u32
}

/// Active RustDesk connection: a rustdesk.exe process with the --cm argument (connection manager, runs only during a connection),
/// found only by reading the command line in memory (never stored).
pub fn rustdesk_connection(exe: &str, cmd: Option<&str>) -> bool {
    exe == "rustdesk.exe" && cmd.is_some_and(|c| c.split_whitespace().any(|a| a == "--cm" || a.starts_with("--cm=")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_events_do_not_count() {
        // Tests run in parallel: tick far above normal values, only this group is compared.
        let t0 = 9_000_000_000u64;
        event(ffi::WH_MOUSE_LL, 0, t0);
        assert_eq!(last_input(), t0);
        let synthetic = synthetic_events();
        // A mouse jiggler (SendInput) and input from a lower integrity process: nothing.
        event(ffi::WH_MOUSE_LL, ffi::LLMHF_INJECTED, t0 + 1000);
        event(ffi::WH_MOUSE_LL, ffi::LLMHF_LOWER_IL_INJECTED | ffi::LLMHF_INJECTED, t0 + 2000);
        event(ffi::WH_KEYBOARD_LL, ffi::LLKHF_INJECTED, t0 + 3000);
        assert_eq!(last_input(), t0, "synthetic input does not move the time");
        assert!(synthetic_events() >= synthetic + 3);
        // Real keyboard (flags LLKHF_EXTENDED 0x01 and ALTDOWN 0x20 do not matter).
        event(ffi::WH_KEYBOARD_LL, 0x21, t0 + 4000);
        assert_eq!(last_input(), t0 + 4000);
        assert!(!real_keyboard(ffi::LLKHF_LOWER_IL_INJECTED));
        assert!(real_mouse(0x00));
    }

    #[test]
    fn idle_from_hooks_and_fallback() {
        assert_eq!(idle_s(100_000, 40_000, true, 5), 60);
        assert_eq!(idle_s(100_000, 0, true, 7_000), 7, "no input since the start: the fallback");
        assert_eq!(idle_s(100_000, 40_000, false, 2_500), 2, "without hooks GetLastInputInfo");
    }

    #[test]
    fn silently_removed_hook_is_detected_and_fallback_used() {
        // Regression: the hook disappeared, the last real input stayed old and idle time grew while the user was working.
        let t = 10_000_000u64;
        // The hook last saw an event 10 min ago, real input too; Windows reports input 1 s ago.
        let (s, reinstall) = idle_with_health(t, t - 600_000, t - 600_000, true, 1_000);
        assert!(reinstall, "a dead hook: reinstall");
        assert_eq!(s, 1, "fallback GetLastInputInfo, the user is at the PC");
        // Healthy hook: saw a mouse jiggler (synthetic event) 2 s ago, real input 10 min ago; Windows reports 2 s.
        let (s, reinstall) = idle_with_health(t, t - 600_000, t - 2_000, true, 2_000);
        assert!(!reinstall);
        assert_eq!(s, 600, "a mouse jiggler does not reset idle time");
        // Border 30 s and hooks off.
        assert!(!hook_dead(t, t - HOOK_SILENCE_MS));
        assert!(hook_dead(t, t - HOOK_SILENCE_MS - 1));
        assert_eq!(idle_with_health(t, t - 600_000, t - 600_000, false, 3_000), (3, false));
    }

    #[test]
    fn rustdesk_only_when_connected() {
        assert!(rustdesk_connection("rustdesk.exe", Some("\"c:\\program files\\rustdesk\\rustdesk.exe\" --cm")));
        assert!(!rustdesk_connection("rustdesk.exe", Some("rustdesk.exe --tray")));
        assert!(!rustdesk_connection("rustdesk.exe", Some("rustdesk.exe --service")));
        assert!(!rustdesk_connection("rustdesk.exe", None), "an unreadable service is not a connection");
        assert!(!rustdesk_connection("firefox.exe", Some("--cm")));
    }
}
