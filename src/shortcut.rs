// Shortcut file via COM (IShellLinkW and IPersistFile) without crates.
// The "Start with Windows" switch creates or deletes only %APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup\yieldwren.lnk
// (no registry); the shortcut points to the full path of the running exe. Unit tests never change the real Startup folder.
// Owned by the window.
use crate::ffi_window::*;
use std::ffi::c_void;
use std::path::{Path, PathBuf};

const CLSID_SHELL_LINK: GUID = GUID { d1: 0x0002_1401, d2: 0, d3: 0, d4: [0xC0, 0, 0, 0, 0, 0, 0, 0x46] };
const IID_ISHELL_LINK_W: GUID = GUID { d1: 0x0002_14F9, d2: 0, d3: 0, d4: [0xC0, 0, 0, 0, 0, 0, 0, 0x46] };
const IID_IPERSIST_FILE: GUID = GUID { d1: 0x0000_010B, d2: 0, d3: 0, d4: [0xC0, 0, 0, 0, 0, 0, 0, 0x46] };

pub const SHORTCUT_NAME: &str = "yieldwren.lnk";
pub const DESCRIPTION: &str = "yieldwren: you first, background work when you step away";

/// Function from the virtual method table of a COM object.
unsafe fn method(obj: *mut c_void, i: usize) -> *const c_void {
    let vt = *(obj as *const *const *const c_void);
    *vt.add(i)
}

unsafe fn release(obj: *mut c_void) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(method(obj, 2));
        f(obj);
    }
}

/// The Startup folder (APPDATA, without it USERPROFILE\AppData\Roaming; None without both).
pub fn startup_dir() -> Option<PathBuf> {
    let a = std::env::var_os("APPDATA")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").filter(|p| !p.is_empty()).map(|u| PathBuf::from(u).join("AppData").join("Roaming")))?;
    Some(a.join(r"Microsoft\Windows\Start Menu\Programs\Startup"))
}

pub fn startup_shortcut() -> Option<PathBuf> {
    startup_dir().map(|d| d.join(SHORTCUT_NAME))
}

/// State of Start with Windows for `exe`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartState {
    /// yieldwren.lnk exists and points to this exe.
    On,
    /// No yieldwren.lnk.
    Off,
    /// yieldwren.lnk exists but points elsewhere (the exe moved) or cannot be read.
    Partial,
}

fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
    norm(a) == norm(b)
}

/// State of yieldwren.lnk in the folder `dir` for `exe`.
pub fn state_in(dir: &Path, exe: &Path) -> StartState {
    let lnk = dir.join(SHORTCUT_NAME);
    if !lnk.exists() {
        return StartState::Off;
    }
    match read_target(&lnk) {
        Some(t) if same_path(&t, exe) => StartState::On,
        _ => StartState::Partial,
    }
}

/// State in the real Startup folder.
pub fn state(exe: &Path) -> StartState {
    startup_dir().map(|d| state_in(&d, exe)).unwrap_or(StartState::Off)
}

/// Creates shortcut `lnk` to `target` (working folder = folder of the target, icon `icon` if it exists).
pub fn create(shortcut: &Path, target: &Path, icon: Option<&Path>, caption: &str) -> Result<(), String> {
    unsafe {
        let init = CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED);
        let res = (|| {
            let mut sl: *mut c_void = std::ptr::null_mut();
            let hr = CoCreateInstance(&CLSID_SHELL_LINK, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, &IID_ISHELL_LINK_W, &mut sl);
            if hr < 0 || sl.is_null() {
                return Err(format!("CoCreateInstance(ShellLink) 0x{hr:08X}"));
            }
            let set = |i: usize, t: &[u16]| -> i32 {
                let f: unsafe extern "system" fn(*mut c_void, *const u16) -> i32 = std::mem::transmute(method(sl, i));
                f(sl, t.as_ptr())
            };
            let mut hr = set(20, &w(target.as_os_str()));
            if let Some(d) = target.parent() {
                hr = hr.min(set(9, &w(d.as_os_str())));
            }
            hr = hr.min(set(7, &ws(caption)));
            if let Some(i) = icon.filter(|p| p.exists()) {
                let f: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32 = std::mem::transmute(method(sl, 17));
                hr = hr.min(f(sl, w(i.as_os_str()).as_ptr(), 0));
            }
            if hr < 0 {
                release(sl);
                return Err(format!("IShellLinkW 0x{hr:08X}"));
            }
            let mut pf: *mut c_void = std::ptr::null_mut();
            let qi: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 = std::mem::transmute(method(sl, 0));
            let hr = qi(sl, &IID_IPERSIST_FILE, &mut pf);
            if hr < 0 || pf.is_null() {
                release(sl);
                return Err(format!("IPersistFile 0x{hr:08X}"));
            }
            let save: unsafe extern "system" fn(*mut c_void, *const u16, BOOL) -> i32 = std::mem::transmute(method(pf, 6));
            let hr = save(pf, w(shortcut.as_os_str()).as_ptr(), 1);
            release(pf);
            release(sl);
            if hr < 0 {
                return Err(format!("IPersistFile::Save 0x{hr:08X}"));
            }
            Ok(())
        })();
        if init >= 0 {
            CoUninitialize();
        }
        res
    }
}

/// Reads the target of a shortcut (IShellLinkW::GetPath after IPersistFile::Load). None = not a readable shortcut.
pub fn read_target(shortcut: &Path) -> Option<PathBuf> {
    unsafe {
        let init = CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED);
        let res = (|| {
            let mut sl: *mut c_void = std::ptr::null_mut();
            let hr = CoCreateInstance(&CLSID_SHELL_LINK, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, &IID_ISHELL_LINK_W, &mut sl);
            if hr < 0 || sl.is_null() {
                return None;
            }
            let mut pf: *mut c_void = std::ptr::null_mut();
            let qi: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 = std::mem::transmute(method(sl, 0));
            if qi(sl, &IID_IPERSIST_FILE, &mut pf) < 0 || pf.is_null() {
                release(sl);
                return None;
            }
            let load: unsafe extern "system" fn(*mut c_void, *const u16, u32) -> i32 = std::mem::transmute(method(pf, 5));
            let hr = load(pf, w(shortcut.as_os_str()).as_ptr(), 0);
            let mut out = None;
            if hr >= 0 {
                let mut buf = [0u16; 1024];
                let get: unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut c_void, u32) -> i32 = std::mem::transmute(method(sl, 3));
                if get(sl, buf.as_mut_ptr(), buf.len() as i32, std::ptr::null_mut(), 0) >= 0 {
                    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    if n > 0 {
                        out = Some(PathBuf::from(String::from_utf16_lossy(&buf[..n])));
                    }
                }
            }
            release(pf);
            release(sl);
            out
        })();
        if init >= 0 {
            CoUninitialize();
        }
        res
    }
}

/// Start with Windows in the folder `dir`: on creates (or repairs) yieldwren.lnk pointing to `exe`, off deletes only yieldwren.lnk.
pub fn set_in(dir: &Path, enable: bool, exe: &Path) -> Result<(), String> {
    let shortcut = dir.join(SHORTCUT_NAME);
    if enable {
        let icon = exe.with_file_name("yieldwren.ico");
        create(&shortcut, exe, Some(&icon), DESCRIPTION)
    } else if shortcut.exists() {
        std::fs::remove_file(&shortcut).map_err(|e| e.to_string())
    } else {
        Ok(())
    }
}

/// Start with Windows in the real Startup folder for the running exe. Unit tests never change it.
pub fn set_start_with_windows(enable: bool, exe: &Path) -> Result<(), String> {
    if cfg!(test) {
        return Err("unit tests never change the Startup folder".into());
    }
    let dir = startup_dir().ok_or("no Startup folder (neither APPDATA nor USERPROFILE)")?;
    set_in(&dir, enable, exe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_via_com_into_test_dir() {
        let d = std::env::temp_dir().join("yieldwren").join("test").join("window-tests").join("lnk");
        std::fs::create_dir_all(&d).unwrap();
        let shortcut = d.join(SHORTCUT_NAME);
        let target = PathBuf::from(r"C:\Windows\System32\notepad.exe");
        create(&shortcut, &target, None, "yieldwren: test").unwrap();
        let b = std::fs::read(&shortcut).unwrap();
        assert_eq!(&b[0..4], &[0x4C, 0, 0, 0], ".lnk header");
        let t: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert!(String::from_utf16_lossy(&t).contains("notepad.exe") || String::from_utf8_lossy(&b).contains("notepad.exe"));
        assert_eq!(read_target(&shortcut).map(|p| p.to_string_lossy().to_lowercase()), Some(target.to_string_lossy().to_lowercase()));
        let _ = std::fs::remove_file(&shortcut);
        assert!(startup_shortcut().unwrap().ends_with(r"Start Menu\Programs\Startup\yieldwren.lnk"));
    }

    /// On, break the shortcut, on again (repaired), off: the shortcut is gone. Only in a test folder.
    #[test]
    fn start_with_windows_on_partial_on_off() {
        let d = std::env::temp_dir().join("yieldwren").join("test").join("window-tests").join("startup");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let exe = PathBuf::from(r"C:\Windows\System32\notepad.exe");
        assert_eq!(state_in(&d, &exe), StartState::Off);
        set_in(&d, true, &exe).unwrap();
        assert_eq!(state_in(&d, &exe), StartState::On);
        // The exe moved (the shortcut points elsewhere): Partial.
        create(&d.join(SHORTCUT_NAME), Path::new(r"C:\Windows\System32\calc.exe"), None, DESCRIPTION).unwrap();
        assert_eq!(state_in(&d, &exe), StartState::Partial);
        std::fs::write(d.join(SHORTCUT_NAME), "not a shortcut").unwrap();
        assert_eq!(state_in(&d, &exe), StartState::Partial, "an unreadable shortcut");
        set_in(&d, true, &exe).unwrap();
        assert_eq!(state_in(&d, &exe), StartState::On, "turning on again repairs it");
        set_in(&d, false, &exe).unwrap();
        assert_eq!(state_in(&d, &exe), StartState::Off);
        assert!(!d.join(SHORTCUT_NAME).exists(), "the shortcut is gone");
        set_in(&d, false, &exe).unwrap();
        // The real Startup folder is never touched by unit tests.
        assert!(set_start_with_windows(true, &exe).is_err());
    }
}
