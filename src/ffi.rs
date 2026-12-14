// FFI of the engine: kernel32, ntdll, pdh, gdi32 (D3DKMT), user32 (input, foreground), advapi32 (registry). Owned by the engine.
// Rules: every HANDLE is in the RAII wrapper `Handle` (Drop closes it), even on error. A process is always opened with the least
// rights for the operation and its creation time is verified before each write (pids are reused), see `open_verified`.
// Struct layouts (x64) were measured on Windows and checked against the Windows documentation.
#![allow(non_snake_case, clippy::upper_case_acronyms, clashing_extern_declarations)]

use std::ffi::c_void;

pub type HANDLE = *mut c_void;
pub type HWND = *mut c_void;
pub type BOOL = i32;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
struct MONITORINFO {
    cb: u32,
    rc_monitor: RECT,
    rc_work: RECT,
    flags: u32,
}

#[repr(C)]
struct LASTINPUTINFO {
    cb: u32,
    time: u32,
}

#[repr(C)]
struct MEMORYSTATUSEX {
    len: u32,
    load: u32,
    total_phys: u64,
    avail_phys: u64,
    total_page: u64,
    avail_page: u64,
    total_virt: u64,
    avail_virt: u64,
    avail_ext: u64,
}

#[repr(C)]
#[derive(Default)]
struct PROCESS_MEMORY_COUNTERS_EX {
    cb: u32,
    page_faults: u32,
    peak_ws: usize,
    ws: usize,
    q1: usize,
    q2: usize,
    q3: usize,
    q4: usize,
    pagefile: usize,
    peak_pagefile: usize,
    private: usize,
}

pub const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
pub const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
pub const PROCESS_SET_INFORMATION: u32 = 0x0200;
pub const PROCESS_SUSPEND_RESUME: u32 = 0x0800;
pub const PROCESS_TERMINATE: u32 = 0x0001;

/// Memory priority (SetProcessInformation, ProcessMemoryPriority = 0): 1 Very low, 2 Low, 3 Medium, 4 Below normal,
/// 5 Normal.
const PROCESS_MEMORY_PRIORITY: i32 = 0;
pub const MEM_VERY_LOW: u32 = 1;
pub const MEM_LOW: u32 = 2;
pub const MEM_NORMAL: u32 = 5;

/// SetThreadExecutionState.
pub const ES_CONTINUOUS: u32 = 0x8000_0000;
pub const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;

/// Processor priority classes (SetPriorityClass).
pub const IDLE_PRIORITY_CLASS: u32 = 0x40;
pub const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
pub const NORMAL_PRIORITY_CLASS: u32 = 0x20;
pub const ABOVE_NORMAL_PRIORITY_CLASS: u32 = 0x8000;
pub const HIGH_PRIORITY_CLASS: u32 = 0x80;
pub const REALTIME_PRIORITY_CLASS: u32 = 0x100;

/// I/O priority (NtSetInformationProcess, class ProcessIoPriority = 33): 0 Very Low, 1 Low, 2 Normal, 3 High.
pub const PROCESS_IO_PRIORITY: u32 = 33;
pub const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
pub const IO_VERY_LOW: u32 = 0;
pub const IO_LOW: u32 = 1;
pub const IO_NORMAL: u32 = 2;

/// D3DKMT_SCHEDULINGPRIORITYCLASS: 0 IDLE, 1 BELOW_NORMAL, 2 NORMAL, 3 ABOVE_NORMAL, 4 HIGH, 5 REALTIME.
pub const GPU_IDLE: i32 = 0;
pub const GPU_BELOW_NORMAL: i32 = 1;
pub const GPU_NORMAL: i32 = 2;

const STILL_ACTIVE: u32 = 259;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC0000004u32 as i32;
const STATUS_BUFFER_TOO_SMALL: i32 = 0xC0000023u32 as i32;
const SYSTEM_PROCESS_INFORMATION: u32 = 5;

#[link(name = "kernel32")]
extern "system" {
    /// Language of the Windows user interface (read only); the window language follows it unless the config says otherwise.
    pub fn GetUserDefaultUILanguage() -> u16;
    fn CloseHandle(h: HANDLE) -> BOOL;
    fn OpenProcess(access: u32, inherit: BOOL, pid: u32) -> HANDLE;
    fn GetProcessTimes(h: HANDLE, created: *mut u64, finish: *mut u64, engine: *mut u64, user: *mut u64) -> BOOL;
    fn GetExitCodeProcess(h: HANDLE, code: *mut u32) -> BOOL;
    fn QueryFullProcessImageNameW(h: HANDLE, flags: u32, buf: *mut u16, n: *mut u32) -> BOOL;
    fn K32GetProcessMemoryInfo(h: HANDLE, c: *mut PROCESS_MEMORY_COUNTERS_EX, cb: u32) -> BOOL;
    fn GetSystemTimes(idle: *mut u64, engine: *mut u64, user: *mut u64) -> BOOL;
    fn GetTickCount64() -> u64;
    fn SetPriorityClass(h: HANDLE, class: u32) -> BOOL;
    fn GetPriorityClass(h: HANDLE) -> u32;
    fn GetLastError() -> u32;
    fn GetCurrentProcess() -> HANDLE;
    fn GetCurrentProcessId() -> u32;
    fn GetCurrentThreadId() -> u32;
    fn GlobalMemoryStatusEx(m: *mut MEMORYSTATUSEX) -> BOOL;
    fn LoadLibraryW(name: *const u16) -> HANDLE;
    fn GetProcAddress(module: HANDLE, name: *const u8) -> *const c_void;
    fn SetConsoleCtrlHandler(f: Option<unsafe extern "system" fn(u32) -> BOOL>, to_add: BOOL) -> BOOL;
    fn TerminateProcess(h: HANDLE, code: u32) -> BOOL;
    fn GetProcessInformation(h: HANDLE, class: i32, info: *mut c_void, n: u32) -> BOOL;
    fn SetProcessInformation(h: HANDLE, class: i32, info: *const c_void, n: u32) -> BOOL;
    fn SetThreadExecutionState(f: u32) -> u32;
    fn GetLocalTime(t: *mut SYSTEMTIME);
    fn GetModuleHandleW(name: *const u16) -> HANDLE;
    fn CreateMutexW(attributes: *const c_void, owner: BOOL, name: *const u16) -> HANDLE;
    fn SetThreadPriority(h: HANDLE, priority: i32) -> BOOL;
    fn GetCurrentThread() -> HANDLE;
    fn SetFileInformationByHandle(h: HANDLE, class: i32, info: *const c_void, n: u32) -> BOOL;
}

#[link(name = "wtsapi32")]
extern "system" {
    fn WTSQuerySessionInformationW(server: HANDLE, session: u32, class: i32, buf: *mut *mut c_void, n: *mut u32) -> BOOL;
    fn WTSFreeMemory(p: *mut c_void);
}

/// Named mutex (Local\...): Some((handle, already existed)). The handle holds the mutex while it lives (Drop closes it).
pub fn named_mutex(name: &str) -> Option<(Handle, bool)> {
    let w = ws(name);
    let h = unsafe { CreateMutexW(std::ptr::null(), 0, w.as_ptr()) };
    if h.is_null() {
        return None;
    }
    let existed = last_error() == 183; // ERROR_ALREADY_EXISTS
    Some((Handle(h), existed))
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct SYSTEMTIME {
    pub year: u16,
    pub month: u16,
    pub weekday: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second_unit: u16,
    pub ms: u16,
}

#[repr(C)]
struct MSG {
    hwnd: HWND,
    message: u32,
    wparam: usize,
    lparam: isize,
    timestamp: u32,
    x: i32,
    y: i32,
    private: u32,
}

pub type HookProc = unsafe extern "system" fn(i32, usize, isize) -> isize;

#[link(name = "ntdll")]
extern "system" {
    fn NtQuerySystemInformation(class: u32, buf: *mut c_void, n: u32, restored: *mut u32) -> i32;
    fn NtQueryInformationProcess(h: HANDLE, class: u32, buf: *mut c_void, n: u32, restored: *mut u32) -> i32;
    fn NtSetInformationProcess(h: HANDLE, class: u32, buf: *const c_void, n: u32) -> i32;
    fn NtSuspendProcess(h: HANDLE) -> i32;
    fn NtResumeProcess(h: HANDLE) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn GetLastInputInfo(l: *mut LASTINPUTINFO) -> BOOL;
    fn GetForegroundWindow() -> HWND;
    fn GetWindowThreadProcessId(h: HWND, pid: *mut u32) -> u32;
    fn MonitorFromWindow(h: HWND, flags: u32) -> HANDLE;
    fn GetMonitorInfoW(m: HANDLE, mi: *mut MONITORINFO) -> BOOL;
    fn GetWindowRect(h: HWND, r: *mut RECT) -> BOOL;
    fn GetClassNameW(h: HWND, buf: *mut u16, n: i32) -> i32;
    fn IsWindowVisible(h: HWND) -> BOOL;
    fn IsHungAppWindow(h: HWND) -> BOOL;
    fn SetWindowsHookExW(id: i32, f: HookProc, module: HANDLE, thread: u32) -> HANDLE;
    fn UnhookWindowsHookEx(h: HANDLE) -> BOOL;
    fn CallNextHookEx(h: HANDLE, code: i32, w: usize, l: isize) -> isize;
    fn GetMessageW(m: *mut MSG, hwnd: HWND, from: u32, after: u32) -> BOOL;
    fn PostThreadMessageW(thread: u32, message: u32, w: usize, l: isize) -> BOOL;
    fn OpenInputDesktop(flags: u32, inherit: BOOL, access: u32) -> HANDLE;
    fn CloseDesktop(h: HANDLE) -> BOOL;
    fn GetUserObjectInformationW(h: HANDLE, index: i32, info: *mut c_void, n: u32, needed: *mut u32) -> BOOL;
}

#[link(name = "pdh")]
extern "system" {
    fn PdhOpenQueryW(source: *const u16, user: usize, q: *mut isize) -> u32;
    fn PdhAddEnglishCounterW(q: isize, path: *const u16, user: usize, c: *mut isize) -> u32;
    fn PdhCollectQueryData(q: isize) -> u32;
    fn PdhGetFormattedCounterArrayW(c: isize, format: u32, size: *mut u32, count: *mut u32, buf: *mut u8) -> u32;
    fn PdhCloseQuery(q: isize) -> u32;
}

#[link(name = "advapi32")]
extern "system" {
    fn RegGetValueW(k: isize, sub: *const u16, value: *const u16, flags: u32, kind_str: *mut u32, data: *mut c_void, n: *mut u32) -> i32;
}

pub fn ws(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn z_utf16(b: &[u16]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf16_lossy(&b[..n])
}

pub fn last_error() -> u32 {
    unsafe { GetLastError() }
}

pub fn my_pid() -> u32 {
    unsafe { GetCurrentProcessId() }
}

pub fn my_thread() -> u32 {
    unsafe { GetCurrentThreadId() }
}

pub fn tick_ms() -> u64 {
    unsafe { GetTickCount64() }
}

// ---------------------------------------------------------------- RAII handle

/// Owned HANDLE; Drop closes it. A null or INVALID_HANDLE_VALUE one is never created (the constructor returns an error).
pub struct Handle(HANDLE);

impl Handle {
    pub fn raw_one(&self) -> HANDLE {
        self.0
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

/// Why an operation on a process could not be done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The process no longer runs or the pid belongs to another process (other creation time). Nothing changed.
    Gone,
    /// Windows refused (GetLastError code or NTSTATUS).
    Refused(u32),
    /// Test mode or a safeguard: this process is not written to.
    Forbidden,
}

pub fn open(pid: u32, rights: u32) -> Result<Handle, Error> {
    let h = unsafe { OpenProcess(rights, 0, pid) };
    if h.is_null() {
        let e = last_error();
        // 87 = invalid parameter: the pid no longer exists.
        return Err(if e == 87 { Error::Gone } else { Error::Refused(e) });
    }
    Ok(Handle(h))
}

pub fn creation_time(h: &Handle) -> Option<u64> {
    let (mut c, mut e, mut k, mut u) = (0u64, 0u64, 0u64, 0u64);
    (unsafe { GetProcessTimes(h.0, &mut c, &mut e, &mut k, &mut u) } != 0).then_some(c)
}

/// Processor time of a process (kernel + user) in 100 ns.
pub fn processor_time(h: &Handle) -> Option<u64> {
    let (mut c, mut e, mut k, mut u) = (0u64, 0u64, 0u64, 0u64);
    (unsafe { GetProcessTimes(h.0, &mut c, &mut e, &mut k, &mut u) } != 0).then_some(k + u)
}

pub fn alive(h: &Handle) -> bool {
    let mut code = 0u32;
    unsafe { GetExitCodeProcess(h.0, &mut code) != 0 && code == STILL_ACTIVE }
}

/// Does a process with this pid run? Like alive() of the lock client: access denied (5) means the process exists.
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    match open(pid, PROCESS_QUERY_LIMITED_INFORMATION) {
        Ok(h) => alive(&h),
        Err(Error::Refused(5)) => true,
        Err(_) => false,
    }
}

/// Opens a process and verifies it is still the same one (same creation time, running). On a mismatch Error::Gone and the handle is
/// closed at once (Drop). PROCESS_QUERY_LIMITED_INFORMATION is always added, because without it the creation time cannot be read.
pub fn open_verified(pid: u32, created: u64, rights: u32) -> Result<Handle, Error> {
    let h = open(pid, rights | PROCESS_QUERY_LIMITED_INFORMATION)?;
    match creation_time(&h) {
        Some(c) if c == created && alive(&h) => Ok(h),
        _ => Err(Error::Gone),
    }
}

pub fn process_path(h: &Handle) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    loop {
        let mut n = buf.len() as u32;
        if unsafe { QueryFullProcessImageNameW(h.0, 0, buf.as_mut_ptr(), &mut n) } != 0 {
            return Some(String::from_utf16_lossy(&buf[..n as usize]));
        }
        if last_error() != 122 || buf.len() >= 32768 {
            return None;
        }
        buf.resize(32768, 0);
    }
}

/// Command line of another process (NtQueryInformationProcess, class 60). The caller may only compare it, never store it.
pub fn command_line(h: &Handle) -> Option<String> {
    let mut buf = vec![0u64; 512]; // 4 kB, aligned to 8 (UNICODE_STRING with a pointer)
    for _ in 0..3 {
        let mut ret = 0u32;
        let st = unsafe { NtQueryInformationProcess(h.0, PROCESS_COMMAND_LINE_INFORMATION, buf.as_mut_ptr() as *mut c_void, (buf.len() * 8) as u32, &mut ret) };
        if st == STATUS_INFO_LENGTH_MISMATCH || st == STATUS_BUFFER_TOO_SMALL {
            if ret as usize > 1 << 20 {
                return None;
            }
            buf.resize((ret as usize).div_ceil(8) + 1, 0);
            continue;
        }
        if st < 0 {
            return None;
        }
        // UNICODE_STRING: Length u16, MaximumLength u16, (alignment 4), Buffer pointer at offset 8.
        let base = buf.as_ptr() as *const u8;
        let length = unsafe { std::ptr::read_unaligned(base as *const u16) } as usize / 2;
        let ptr = unsafe { std::ptr::read_unaligned(base.add(8) as *const *const u16) };
        if ptr.is_null() || length == 0 {
            return Some(String::new());
        }
        // Buffer points into our buffer; we verify it lies inside it.
        let begin = base as usize;
        let end_pos = begin + buf.len() * 8;
        let p = ptr as usize;
        if p < begin || p + length * 2 > end_pos {
            return None;
        }
        let s = unsafe { std::slice::from_raw_parts(ptr, length) };
        return Some(String::from_utf16_lossy(s));
    }
    None
}

// ---------------------------------------------------------------- process list

/// One process from NtQuerySystemInformation (without opening the process).
#[derive(Clone, Debug, Default)]
pub struct RawProcess {
    pub pid: u32,
    pub ppid: u32,
    pub created: u64,
    /// UserTime + KernelTime in 100 ns.
    pub cpu_time: u64,
    /// Private working set (the Memory column in Task Manager).
    pub ram: u64,
    pub name: String,
    pub threads_n: u32,
    /// All threads wait with the reason Suspended (state 5, reason 5).
    pub paused_flag: bool,
    /// Number of threads waiting with the reason Suspended. Restore after a crash resumes when there is at least one (a thread added
    /// from outside, for example by a debugger, would otherwise defeat the "all" test and the process would stay stopped forever).
    pub paused_threads: u32,
}

/// Snapshot of all processes. The buffer is kept and reused (grows only when needed), so each cycle does not allocate.
pub struct ProcessCollector {
    buf: Vec<u64>,
}

impl Default for ProcessCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessCollector {
    pub fn new() -> Self {
        ProcessCollector { buf: Vec::new() }
    }

    pub fn take(&mut self) -> Vec<RawProcess> {
        if self.buf.is_empty() {
            self.buf = vec![0u64; 128 * 1024]; // 1 MB
        }
        for _ in 0..6 {
            let mut ret = 0u32;
            let n = (self.buf.len() * 8) as u32;
            let st = unsafe { NtQuerySystemInformation(SYSTEM_PROCESS_INFORMATION, self.buf.as_mut_ptr() as *mut c_void, n, &mut ret) };
            if st == STATUS_INFO_LENGTH_MISMATCH {
                let fresh = (ret as usize).max(n as usize) * 3 / 2 / 8 + 1024;
                if fresh > 64 << 20 {
                    return Vec::new();
                }
                self.buf = vec![0u64; fresh];
                continue;
            }
            if st < 0 {
                return Vec::new();
            }
            let length = (ret as usize).min(self.buf.len() * 8);
            let bytes = unsafe { std::slice::from_raw_parts(self.buf.as_ptr() as *const u8, self.buf.len() * 8) };
            return parse_spi(&bytes[..length.max(0)], bytes.as_ptr() as usize);
        }
        Vec::new()
    }

    /// Releases the buffer (panel closed for long, saves memory). The next sample creates it again.
    pub fn release(&mut self) {
        self.buf = Vec::new();
    }
}

fn read<T: Copy>(b: &[u8], o: usize) -> Option<T> {
    if o + std::mem::size_of::<T>() > b.len() {
        return None;
    }
    Some(unsafe { std::ptr::read_unaligned(b.as_ptr().add(o) as *const T) })
}

/// Parses the SYSTEM_PROCESS_INFORMATION array (x64): NextEntryOffset 0, NumberOfThreads 4, WorkingSetPrivateSize 8,
/// CreateTime 32, UserTime 40, KernelTime 48, ImageName 56 (Length 56, Buffer 64), UniqueProcessId 80,
/// InheritedFromUniqueProcessId 88; after the struct (256 B) a SYSTEM_THREAD_INFORMATION array of 80 B each (ThreadState 68,
/// WaitReason 72). `base_addr` is the address of the buffer start, so the name pointer can be checked against the buffer.
pub fn parse_spi(b: &[u8], base_addr: usize) -> Vec<RawProcess> {
    let mut out = Vec::with_capacity(512);
    let mut o = 0usize;
    while let Some(next) = read::<u32>(b, o) {
        let threads_n = read::<u32>(b, o + 4).unwrap_or(0);
        let ram = read::<i64>(b, o + 8).unwrap_or(0).max(0) as u64;
        let created = read::<i64>(b, o + 32).unwrap_or(0).max(0) as u64;
        let user = read::<i64>(b, o + 40).unwrap_or(0).max(0) as u64;
        let kernel = read::<i64>(b, o + 48).unwrap_or(0).max(0) as u64;
        let mlen = read::<u16>(b, o + 56).unwrap_or(0) as usize;
        let mptr = read::<usize>(b, o + 64).unwrap_or(0);
        let pid = read::<usize>(b, o + 80).unwrap_or(0) as u32;
        let ppid = read::<usize>(b, o + 88).unwrap_or(0) as u32;
        let name = if mptr >= base_addr && mptr + mlen <= base_addr + b.len() && mlen > 0 {
            let z = mptr - base_addr;
            let u: Vec<u16> = (0..mlen / 2).filter_map(|i| read::<u16>(b, z + i * 2)).collect();
            String::from_utf16_lossy(&u)
        } else if pid == 0 {
            "System Idle Process".into()
        } else {
            String::new()
        };
        let mut paused = 0u32;
        for t in 0..threads_n as usize {
            let to = o + 256 + t * 80;
            let state = read::<u32>(b, to + 68).unwrap_or(0);
            let reason = read::<u32>(b, to + 72).unwrap_or(0);
            if state == 5 && reason == 5 {
                paused += 1;
            }
        }
        out.push(RawProcess {
            pid,
            ppid,
            created,
            cpu_time: user + kernel,
            ram,
            name,
            threads_n,
            paused_flag: threads_n > 0 && paused == threads_n,
            paused_threads: paused,
        });
        if next == 0 {
            break;
        }
        o += next as usize;
        if o >= b.len() {
            break;
        }
    }
    out
}

// ---------------------------------------------------------------- system

/// (idle, kernel including idle, user) in 100 ns.
pub fn system_times() -> Option<(u64, u64, u64)> {
    let (mut i, mut k, mut u) = (0u64, 0u64, 0u64);
    (unsafe { GetSystemTimes(&mut i, &mut k, &mut u) } != 0).then_some((i, k, u))
}

pub fn ram_total() -> u64 {
    ram_total_and_free().0
}

/// (total, free) physical RAM in bytes.
pub fn ram_total_and_free() -> (u64, u64) {
    let mut m = MEMORYSTATUSEX {
        len: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        load: 0,
        total_phys: 0,
        avail_phys: 0,
        total_page: 0,
        avail_page: 0,
        total_virt: 0,
        avail_virt: 0,
        avail_ext: 0,
    };
    if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 {
        (m.total_phys, m.avail_phys)
    } else {
        (0, 0)
    }
}

pub fn local_time() -> SYSTEMTIME {
    let mut t = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut t) };
    t
}

/// Sets the thread state (ES_CONTINUOUS | ES_SYSTEM_REQUIRED = the PC does not sleep while the thread lives; ES_CONTINUOUS alone = clears it).
pub fn execution_state(flags: u32) -> bool {
    unsafe { SetThreadExecutionState(flags) != 0 }
}

/// WTS_SESSIONSTATE_LOCK and WTS_SESSIONSTATE_UNLOCK in SessionFlags (Windows 8 and newer).
pub const WTS_LOCKED: i32 = 0;
pub const WTS_UNLOCKED: i32 = 1;

/// SessionFlags of the current session from WTSQuerySessionInformationW(WTSSessionInfoEx = 25). WTSINFOEXW: Level at offset 0,
/// WTSINFOEX_LEVEL1_W from offset 8 (aligned to LARGE_INTEGER): SessionId 8, SessionState 12, SessionFlags 16.
/// Verified only by reading on Windows 11: Level 1, SessionId 1 the same
/// as ProcessIdToSessionId, WinStationName "Console" at offset 20, SessionFlags 1 on the unlocked "Default" desktop.
pub fn wts_session_flags() -> Option<i32> {
    let mut buf: *mut c_void = std::ptr::null_mut();
    let mut n = 0u32;
    let ok = unsafe { WTSQuerySessionInformationW(std::ptr::null_mut(), 0xFFFF_FFFF, 25, &mut buf, &mut n) } != 0;
    if !ok || buf.is_null() {
        return None;
    }
    let r = if n >= 20 {
        let level = unsafe { std::ptr::read_unaligned(buf as *const u32) };
        let f = unsafe { std::ptr::read_unaligned((buf as *const u8).add(16) as *const i32) };
        (level == 1).then_some(f)
    } else {
        None
    };
    unsafe { WTSFreeMemory(buf) };
    r
}

/// Lock decision (pure logic): WTS says exactly whether the session is locked (Win+L). A secure desktop without
/// a lock is a UAC prompt and that is not leaving. Only when WTS does not work, the desktop decides.
pub fn locked_from(wts: Option<i32>, desktop_other: bool) -> bool {
    match wts {
        Some(WTS_LOCKED) => true,
        Some(WTS_UNLOCKED) => false,
        _ => desktop_other,
    }
}

/// Is the input desktop other than "Default" (lock screen or the UAC secure desktop), or can it not be opened?
/// The desktop handle is always closed.
pub fn desktop_other() -> bool {
    const DESKTOP_READOBJECTS: u32 = 0x0001;
    const UOI_NAME: i32 = 2;
    let h = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) };
    if h.is_null() {
        return true;
    }
    let mut buf = [0u16; 64];
    let mut n = 0u32;
    let ok = unsafe { GetUserObjectInformationW(h, UOI_NAME, buf.as_mut_ptr() as *mut c_void, (buf.len() * 2) as u32, &mut n) } != 0;
    unsafe {
        CloseDesktop(h);
    }
    ok && !z_utf16(&buf).eq_ignore_ascii_case("Default")
}

/// Is the session locked (Win+L)? By WTS; a UAC prompt does not count as locked.
pub fn session_locked() -> bool {
    let wts = wts_session_flags();
    locked_from(wts, wts.is_none() && desktop_other())
}

/// Priority of the current thread (only our own thread, for example the input hook thread).
pub fn set_thread_priority(priority: i32) -> bool {
    unsafe { SetThreadPriority(GetCurrentThread(), priority) != 0 }
}

pub const THREAD_PRIORITY_TIME_CRITICAL: i32 = 15;

/// Deletes an open file via its handle (FileDispositionInfo = 4). A file opened without sharing cannot be replaced by another
/// between the content check and the delete, so exactly the file whose content we read is deleted.
pub fn delete_via_handle(f: &std::fs::File) -> bool {
    use std::os::windows::io::AsRawHandle;
    let to_delete: u8 = 1;
    unsafe { SetFileInformationByHandle(f.as_raw_handle() as HANDLE, 4, &to_delete as *const u8 as *const c_void, 1) != 0 }
}

// ---------------------------------------------------------------- input hooks (own thread with a message loop)

pub const WH_KEYBOARD_LL: i32 = 13;
pub const WH_MOUSE_LL: i32 = 14;
/// Flags of synthetic input (SendInput, a mouse jiggler, remote desktop).
pub const LLMHF_INJECTED: u32 = 0x01;
pub const LLMHF_LOWER_IL_INJECTED: u32 = 0x02;
pub const LLKHF_INJECTED: u32 = 0x10;
pub const LLKHF_LOWER_IL_INJECTED: u32 = 0x02;
const WM_QUIT: u32 = 0x0012;

/// Installed hook; Drop uninstalls it (only from the thread that installed it).
pub struct Hook(HANDLE);

impl Drop for Hook {
    fn drop(&mut self) {
        unsafe {
            UnhookWindowsHookEx(self.0);
        }
    }
}

pub fn install_hook(kind: i32, f: HookProc) -> Option<Hook> {
    let h = unsafe { SetWindowsHookExW(kind, f, GetModuleHandleW(std::ptr::null()), 0) };
    (!h.is_null()).then_some(Hook(h))
}

/// Continues the hook chain (the hook always calls it, even for an ignored event).
///
/// # Safety
/// Call only from a hook procedure with its arguments.
pub unsafe fn next_hook(code: i32, w: usize, l: isize) -> isize {
    CallNextHookEx(std::ptr::null_mut(), code, w, l)
}

/// Message loop of a thread (LL hooks need the thread to pump messages). Ends after WM_QUIT (`quit_loop`).
pub fn message_loop() {
    message_loop_s(&mut |_| {});
}

/// Message loop that hands each thread message (without a window) to `f` (for example a request to reinstall the hooks).
pub fn message_loop_s(f: &mut dyn FnMut(u32)) {
    let mut m = MSG { hwnd: std::ptr::null_mut(), message: 0, wparam: 0, lparam: 0, timestamp: 0, x: 0, y: 0, private: 0 };
    while unsafe { GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) } > 0 {
        if m.hwnd.is_null() {
            f(m.message);
        }
    }
}

pub fn quit_loop(thread: u32) -> bool {
    unsafe { PostThreadMessageW(thread, WM_QUIT, 0, 0) != 0 }
}

pub fn send_to_thread(thread: u32, message: u32) -> bool {
    unsafe { PostThreadMessageW(thread, message, 0, 0) != 0 }
}

/// Flags from MSLLHOOKSTRUCT (pt 8 B, mouseData 4 B, flags at offset 12) and KBDLLHOOKSTRUCT (vkCode, scanCode,
/// flags at offset 8).
///
/// # Safety
/// `l` must be the lParam of a hook procedure of the given kind.
pub unsafe fn event_flags(kind: i32, l: isize) -> u32 {
    if l == 0 {
        return 0;
    }
    let o = if kind == WH_MOUSE_LL { 12 } else { 8 };
    std::ptr::read_unaligned((l as *const u8).add(o) as *const u32)
}

/// (working set, private bytes) of our own process.
pub fn my_memory() -> (u64, u64) {
    let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } != 0 {
        (c.ws as u64, c.private as u64)
    } else {
        (0, 0)
    }
}

/// Milliseconds since the last input (mouse, keyboard).
pub fn idle_ms() -> u64 {
    let mut l = LASTINPUTINFO { cb: 8, time: 0 };
    if unsafe { GetLastInputInfo(&mut l) } == 0 {
        return 0;
    }
    // dwTime is a 32-bit tick; the difference with the lower 32 bits of GetTickCount64 survives the wraparound after 49 days.
    (tick_ms() as u32).wrapping_sub(l.time) as u64
}

/// Foreground window: pid, class and whether it covers its whole monitor (monitor from GetMonitorInfo, negative coordinates too).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Foreground {
    pub pid: u32,
    pub class: String,
    pub window: RECT,
    pub monitor: RECT,
    pub fullscreen: bool,
    /// The window is not responding (IsHungAppWindow).
    pub hung: bool,
}

pub fn foreground() -> Option<Foreground> {
    unsafe {
        let h = GetForegroundWindow();
        if h.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, &mut pid);
        let mut buf = [0u16; 128];
        let n = GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
        let class = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
        let mut window = RECT::default();
        GetWindowRect(h, &mut window);
        let m = MonitorFromWindow(h, 2); // MONITOR_DEFAULTTONEAREST
        let mut mi = MONITORINFO { cb: std::mem::size_of::<MONITORINFO>() as u32, rc_monitor: RECT::default(), rc_work: RECT::default(), flags: 0 };
        let mon_ok = !m.is_null() && GetMonitorInfoW(m, &mut mi) != 0;
        let is_visible = IsWindowVisible(h) != 0;
        let via = mon_ok && is_visible && covers(&window, &mi.rc_monitor);
        let hung = IsHungAppWindow(h) != 0;
        Some(Foreground { pid, class, window, monitor: mi.rc_monitor, fullscreen: via, hung })
    }
}

/// The window covers the whole monitor (a maximized window with the taskbar does not, it covers only the work area).
pub fn covers(window: &RECT, mon: &RECT) -> bool {
    mon.right > mon.left && mon.bottom > mon.top && window.left <= mon.left && window.top <= mon.top && window.right >= mon.right && window.bottom >= mon.bottom
}

/// Total VRAM of the graphics card with the most memory from the registry (HardwareInformation.qwMemorySize), 0 if unknown.
pub fn card_vram() -> u64 {
    const HKLM: isize = 0x80000002u32 as i32 as isize;
    let mut best = 0u64;
    for i in 0..10 {
        let sub = ws(&format!(r"SYSTEM\CurrentControlSet\Control\Class\{{4d36e968-e325-11ce-bfc1-08002be10318}}\{i:04}"));
        let hours = ws("HardwareInformation.qwMemorySize");
        let mut v = [0u8; 16];
        let mut n = v.len() as u32;
        let mut kind_str = 0u32;
        // RRF_RT_ANY = 0xFFFF; the value is REG_QWORD or REG_BINARY with 8 bytes.
        let r = unsafe { RegGetValueW(HKLM, sub.as_ptr(), hours.as_ptr(), 0xFFFF, &mut kind_str, v.as_mut_ptr() as *mut c_void, &mut n) };
        if r == 0 && n >= 8 {
            best = best.max(u64::from_le_bytes(v[..8].try_into().unwrap()));
        } else if r == 0 && n == 4 {
            best = best.max(u32::from_le_bytes(v[..4].try_into().unwrap()) as u64);
        }
    }
    best
}

// ---------------------------------------------------------------- priorities and pausing (only via a verified handle)

pub fn cpu_priority(h: &Handle) -> Result<u32, Error> {
    let p = unsafe { GetPriorityClass(h.0) };
    if p == 0 {
        Err(Error::Refused(last_error()))
    } else {
        Ok(p)
    }
}

pub fn set_cpu_priority(h: &Handle, class: u32) -> Result<(), Error> {
    if unsafe { SetPriorityClass(h.0, class) } == 0 {
        Err(Error::Refused(last_error()))
    } else {
        Ok(())
    }
}

pub fn io_priority(h: &Handle) -> Result<u32, Error> {
    let mut v = 0u32;
    let mut ret = 0u32;
    let st = unsafe { NtQueryInformationProcess(h.0, PROCESS_IO_PRIORITY, &mut v as *mut u32 as *mut c_void, 4, &mut ret) };
    if st < 0 {
        Err(Error::Refused(st as u32))
    } else {
        Ok(v)
    }
}

pub fn set_io_priority(h: &Handle, v: u32) -> Result<(), Error> {
    let st = unsafe { NtSetInformationProcess(h.0, PROCESS_IO_PRIORITY, &v as *const u32 as *const c_void, 4) };
    if st < 0 {
        Err(Error::Refused(st as u32))
    } else {
        Ok(())
    }
}

type D3dGet = unsafe extern "system" fn(HANDLE, *mut i32) -> i32;
type D3dSet = unsafe extern "system" fn(HANDLE, i32) -> i32;

fn d3dkmt() -> Option<(D3dGet, D3dSet)> {
    use std::sync::OnceLock;
    static F: OnceLock<Option<(usize, usize)>> = OnceLock::new();
    let (g, s) = (*F.get_or_init(|| unsafe {
        let m = LoadLibraryW(ws("gdi32.dll").as_ptr());
        if m.is_null() {
            return None;
        }
        let g = GetProcAddress(m, c"D3DKMTGetProcessSchedulingPriorityClass".as_ptr().cast());
        let s = GetProcAddress(m, c"D3DKMTSetProcessSchedulingPriorityClass".as_ptr().cast());
        (!g.is_null() && !s.is_null()).then_some((g as usize, s as usize))
    }))?;
    Some(unsafe { (std::mem::transmute::<usize, D3dGet>(g), std::mem::transmute::<usize, D3dSet>(s)) })
}

pub fn gpu_priority(h: &Handle) -> Result<i32, Error> {
    let (g, _) = d3dkmt().ok_or(Error::Refused(127))?;
    let mut v = 0i32;
    let st = unsafe { g(h.0, &mut v) };
    if st < 0 {
        Err(Error::Refused(st as u32))
    } else {
        Ok(v)
    }
}

pub fn set_gpu_priority(h: &Handle, v: i32) -> Result<(), Error> {
    let (_, s) = d3dkmt().ok_or(Error::Refused(127))?;
    let st = unsafe { s(h.0, v) };
    if st < 0 {
        Err(Error::Refused(st as u32))
    } else {
        Ok(())
    }
}

pub fn pause(h: &Handle) -> Result<(), Error> {
    let st = unsafe { NtSuspendProcess(h.0) };
    if st < 0 {
        Err(Error::Refused(st as u32))
    } else {
        Ok(())
    }
}

pub fn resume(h: &Handle) -> Result<(), Error> {
    let st = unsafe { NtResumeProcess(h.0) };
    if st < 0 {
        Err(Error::Refused(st as u32))
    } else {
        Ok(())
    }
}

pub fn memory_priority(h: &Handle) -> Result<u32, Error> {
    let mut v = 0u32;
    if unsafe { GetProcessInformation(h.0, PROCESS_MEMORY_PRIORITY, &mut v as *mut u32 as *mut c_void, 4) } == 0 {
        Err(Error::Refused(last_error()))
    } else {
        Ok(v)
    }
}

pub fn set_memory_priority(h: &Handle, v: u32) -> Result<(), Error> {
    if unsafe { SetProcessInformation(h.0, PROCESS_MEMORY_PRIORITY, &v as *const u32 as *const c_void, 4) } == 0 {
        Err(Error::Refused(last_error()))
    } else {
        Ok(())
    }
}

/// Ends a process (only the Orphans group on the user's click, handle verified by creation time).
pub fn end_process(h: &Handle) -> Result<(), Error> {
    if unsafe { TerminateProcess(h.0, 1) } == 0 {
        Err(Error::Refused(last_error()))
    } else {
        Ok(())
    }
}

pub fn set_ctrl_handler(f: unsafe extern "system" fn(u32) -> BOOL) -> bool {
    unsafe { SetConsoleCtrlHandler(Some(f), 1) != 0 }
}

// ---------------------------------------------------------------- PDH

/// One PDH query with wildcard counters (instances expand on every sample). Drop closes the query
/// (PdhCloseQuery closes the counters too).
pub struct Pdh {
    q: isize,
    counters: Vec<isize>,
    buf: Vec<u64>,
}

impl Drop for Pdh {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.q);
        }
    }
}

const PDH_MORE_DATA: u32 = 0x800007D2;
const PDH_FMT_DOUBLE: u32 = 0x0000_0200;
const PDH_FMT_NOCAP100: u32 = 0x0000_8000;

impl Pdh {
    /// Opens a query with the given English counter paths. A counter that cannot be added stays 0 (empty array).
    pub fn open(paths: &[&str]) -> Option<Pdh> {
        let mut q = 0isize;
        if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut q) } != 0 {
            return None;
        }
        let mut p = Pdh { q, counters: Vec::new(), buf: Vec::new() };
        for c in paths {
            let mut h = 0isize;
            let w = ws(c);
            if unsafe { PdhAddEnglishCounterW(q, w.as_ptr(), 0, &mut h) } != 0 {
                h = 0;
            }
            p.counters.push(h);
        }
        Some(p)
    }

    pub fn collect(&mut self) -> bool {
        unsafe { PdhCollectQueryData(self.q) == 0 }
    }

    /// Array (instance name, value) of counter `i`. Invalid items (CStatus other than 0 or 1) are skipped.
    pub fn field(&mut self, i: usize) -> Vec<(String, f64)> {
        let c = match self.counters.get(i) {
            Some(&c) if c != 0 => c,
            _ => return Vec::new(),
        };
        let fmt = PDH_FMT_DOUBLE | PDH_FMT_NOCAP100;
        for _ in 0..4 {
            let mut size = (self.buf.len() * 8) as u32;
            let mut count = 0u32;
            let ptr = if self.buf.is_empty() { std::ptr::null_mut() } else { self.buf.as_mut_ptr() as *mut u8 };
            let st = unsafe { PdhGetFormattedCounterArrayW(c, fmt, &mut size, &mut count, ptr) };
            if st == PDH_MORE_DATA {
                self.buf = vec![0u64; (size as usize).div_ceil(8) + 64];
                continue;
            }
            if st != 0 {
                return Vec::new();
            }
            let base = self.buf.as_ptr() as *const u8;
            let begin = base as usize;
            let end_pos = begin + self.buf.len() * 8;
            let mut out = Vec::with_capacity(count as usize);
            for k in 0..count as usize {
                // PDH_FMT_COUNTERVALUE_ITEM_W: szName 8, CStatus 4, padding 4, value 8 = 24 B.
                let o = k * 24;
                if begin + o + 24 > end_pos {
                    break;
                }
                let name_l = unsafe { std::ptr::read_unaligned(base.add(o) as *const *const u16) };
                let state = unsafe { std::ptr::read_unaligned(base.add(o + 8) as *const u32) };
                let hours = unsafe { std::ptr::read_unaligned(base.add(o + 16) as *const f64) };
                if name_l.is_null() || state > 1 {
                    continue;
                }
                let p = name_l as usize;
                if p < begin || p >= end_pos {
                    continue;
                }
                let max = (end_pos - p) / 2;
                let s = unsafe { std::slice::from_raw_parts(name_l, max) };
                out.push((z_utf16(s), hours));
            }
            return out;
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn struct_sizes() {
        assert_eq!(std::mem::size_of::<MONITORINFO>(), 40);
        assert_eq!(std::mem::size_of::<MEMORYSTATUSEX>(), 64);
        assert_eq!(std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>(), 80);
        assert_eq!(std::mem::size_of::<MSG>(), 48);
        assert_eq!(std::mem::size_of::<SYSTEMTIME>(), 16);
    }

    #[test]
    fn flags_from_hook_structs() {
        // MSLLHOOKSTRUCT: pt (8), mouseData (4), flags (4) at offset 12; KBDLLHOOKSTRUCT: flags at offset 8.
        let mouse: [u32; 6] = [10, 20, 0, LLMHF_INJECTED, 0, 0];
        let key: [u32; 6] = [0x41, 0x1E, LLKHF_INJECTED, 0, 0, 0];
        unsafe {
            assert_eq!(event_flags(WH_MOUSE_LL, mouse.as_ptr() as isize), LLMHF_INJECTED);
            assert_eq!(event_flags(WH_KEYBOARD_LL, key.as_ptr() as isize), LLKHF_INJECTED);
            assert_eq!(event_flags(WH_MOUSE_LL, 0), 0);
        }
    }

    #[test]
    fn named_mutex_detects_second_instance() {
        let name = format!("Local\\yieldwren-test-mutex-{}", my_pid());
        let (a, existed) = named_mutex(&name).unwrap();
        assert!(!existed);
        let (b, existed) = named_mutex(&name).unwrap();
        assert!(existed, "the second open sees the running engine");
        drop(a);
        drop(b);
        let (_c, existed) = named_mutex(&name).unwrap();
        assert!(!existed, "after closing all handles the mutex is gone");
    }

    #[test]
    fn reading_memory_priority_of_own_process() {
        let h = open(my_pid(), PROCESS_QUERY_LIMITED_INFORMATION).unwrap();
        let p = memory_priority(&h).unwrap();
        assert!((1..=5).contains(&p), "memory priority {p}");
        assert!(pid_alive(my_pid()));
        assert!(!pid_alive(0xFFFF_FFF0));
    }

    #[test]
    fn monitor_coverage_with_negative_coordinates() {
        let prim = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let up = RECT { left: 0, top: -1440, right: 2560, bottom: 0 };
        let left = RECT { left: -1440, top: -1261, right: -288, bottom: 787 };
        // A maximized Firefox (-8, -8, 2568, 1400) does not cover the monitor (taskbar).
        assert!(!covers(&RECT { left: -8, top: -8, right: 2568, bottom: 1400 }, &prim));
        assert!(covers(&prim, &prim));
        assert!(covers(&RECT { left: 0, top: -1440, right: 2560, bottom: 0 }, &up));
        assert!(covers(&RECT { left: -1440, top: -1261, right: -288, bottom: 787 }, &left));
        assert!(!covers(&RECT { left: -1439, top: -1261, right: -288, bottom: 787 }, &left));
        assert!(!covers(&prim, &RECT::default()), "an empty monitor never covers");
    }

    #[test]
    fn parse_spi_of_synthetic_snapshot() {
        // Two items: the first with a name and two suspended threads, the second without a name (pid 0).
        let mut b = vec![0u8; 256 + 2 * 80 + 64 + 256];
        let base_addr = b.as_ptr() as usize;
        let name: Vec<u16> = "ffmpeg.exe".encode_utf16().collect();
        let mo = 256 + 160;
        for (i, c) in name.iter().enumerate() {
            b[mo + i * 2..mo + i * 2 + 2].copy_from_slice(&c.to_le_bytes());
        }
        let second = (256 + 160 + 32) as u32;
        b[0..4].copy_from_slice(&second.to_le_bytes());
        b[4..8].copy_from_slice(&2u32.to_le_bytes());
        b[8..16].copy_from_slice(&5000i64.to_le_bytes());
        b[32..40].copy_from_slice(&777i64.to_le_bytes());
        b[40..48].copy_from_slice(&10i64.to_le_bytes());
        b[48..56].copy_from_slice(&5i64.to_le_bytes());
        b[56..58].copy_from_slice(&((name.len() * 2) as u16).to_le_bytes());
        b[64..72].copy_from_slice(&(base_addr + mo).to_le_bytes());
        b[80..88].copy_from_slice(&1234usize.to_le_bytes());
        b[88..96].copy_from_slice(&99usize.to_le_bytes());
        for t in 0..2 {
            let to = 256 + t * 80;
            b[to + 68..to + 72].copy_from_slice(&5u32.to_le_bytes());
            b[to + 72..to + 76].copy_from_slice(&5u32.to_le_bytes());
        }
        let v = parse_spi(&b, base_addr);
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].pid, v[0].ppid, v[0].created, v[0].cpu_time, v[0].ram), (1234, 99, 777, 15, 5000));
        assert_eq!(v[0].name, "ffmpeg.exe");
        assert!(v[0].paused_flag);
        assert_eq!(v[0].paused_threads, 2);
        assert_eq!(v[1].pid, 0);
        assert!(!v[1].paused_flag, "a process without threads is not paused");
        // One thread added from outside runs: "all suspended" no longer holds, but the suspended thread remains and restore
        // after a crash must see it.
        b[256 + 80 + 68..256 + 80 + 72].copy_from_slice(&2u32.to_le_bytes());
        let v = parse_spi(&b, base_addr);
        assert!(!v[0].paused_flag);
        assert_eq!(v[0].paused_threads, 1);
    }

    #[test]
    fn lock_by_wts_and_uac_prompt() {
        assert!(locked_from(Some(WTS_LOCKED), false), "Win+L");
        assert!(!locked_from(Some(WTS_UNLOCKED), true), "the secure UAC desktop without a lock is not leaving");
        assert!(locked_from(None, true), "bez WTS rozhoduje plocha");
        assert!(!locked_from(None, false));
        // This session (tests run on an unlocked PC): WTS answers with a valid value.
        assert!(matches!(wts_session_flags(), Some(WTS_LOCKED) | Some(WTS_UNLOCKED)));
    }

    #[test]
    fn opening_missing_pid_is_gone_without_leak() {
        // pid 0xFFFFFFF0 does not exist: OpenProcess returns error 87, nothing is opened.
        assert!(matches!(open_verified(0xFFFF_FFF0, 1, PROCESS_QUERY_LIMITED_INFORMATION), Err(Error::Gone)));
        // Our own process with a wrong creation time: Gone (pid reused).
        assert_eq!(open_verified(my_pid(), 1, 0).err(), Some(Error::Gone));
        let h = open(my_pid(), PROCESS_QUERY_LIMITED_INFORMATION).unwrap();
        let v = creation_time(&h).unwrap();
        drop(h);
        assert!(open_verified(my_pid(), v, 0).is_ok());
    }
}
