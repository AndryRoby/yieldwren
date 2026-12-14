// Test process for real writes (priority, pause) on our own processes only, never on foreign ones.
// Spins the processor in the given number of threads and exits by itself after the given number of seconds.
//
// usage: yieldwren-testload [--sekund 60] [--vlakna 1] [--zataz 100] [--grafika]
//        --zataz: percent of time a thread spins (it sleeps the rest), default 100
//        --grafika: creates a D3D11 device (test of the D3DKMT GPU priority)
use std::time::{Duration, Instant};

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(name: *const u16) -> *mut std::ffi::c_void;
    fn GetProcAddress(module: *mut std::ffi::c_void, name: *const u8) -> *const std::ffi::c_void;
}

type D3d11CreateDevice = unsafe extern "system" fn(
    *mut std::ffi::c_void,
    u32,
    *mut std::ffi::c_void,
    u32,
    *const u32,
    u32,
    u32,
    *mut *mut std::ffi::c_void,
    *mut u32,
    *mut *mut std::ffi::c_void,
) -> i32;

/// Creates a hardware D3D11 device so the process has a context in the GPU kernel (the D3DKMT GPU priority can be
/// read and set only for a process with a device). The device is held until the process exits.
fn d3d_device() -> bool {
    let name: Vec<u16> = "d3d11.dll".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let m = LoadLibraryW(name.as_ptr());
        if m.is_null() {
            return false;
        }
        let f = GetProcAddress(m, c"D3D11CreateDevice".as_ptr().cast());
        if f.is_null() {
            return false;
        }
        let f: D3d11CreateDevice = std::mem::transmute(f);
        let mut dev = std::ptr::null_mut();
        let mut ctx = std::ptr::null_mut();
        let mut level = 0u32;
        // D3D_DRIVER_TYPE_HARDWARE = 1, D3D11_SDK_VERSION = 7
        let hr = f(std::ptr::null_mut(), 1, std::ptr::null_mut(), 0, std::ptr::null(), 0, 7, &mut dev, &mut level, &mut ctx);
        hr >= 0 && !dev.is_null()
    }
}

fn value(args: &[String], name: &str, defaults: u64) -> u64 {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(defaults)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // yieldwren-testload with the engine switch plus a listing, restore or test write mode: engine modes in a console exe
    // (for tests without a window; the main exe calls them the same way via yieldwren::engine::cli::mode).
    if args.iter().any(|a| a == "--engine") {
        let code = yieldwren::engine::cli::mode(&args).unwrap_or_else(|| {
            eprintln!("usage: yieldwren-testload --engine --list [--json] [--processes] | --restore | --test-write <pid> [--crash]");
            2
        });
        std::process::exit(code);
    }
    let seconds = value(&args, "--sekund", 60).clamp(1, 3600);
    let threads = value(&args, "--vlakna", 1).clamp(1, 64);
    let load_score = value(&args, "--zataz", 100).clamp(1, 100);
    let gpu = args.iter().any(|a| a == "--grafika") && d3d_device();
    println!("yieldwren-testload pid={} sekund={seconds} vlakna={threads} zataz={load_score} grafika={gpu}", std::process::id());
    let finish = Instant::now() + Duration::from_secs(seconds);
    let threads: Vec<_> = (0..threads)
        .map(|_| {
            std::thread::spawn(move || {
                let mut x: u64 = 1;
                while Instant::now() < finish {
                    let round = Instant::now();
                    while round.elapsed() < Duration::from_millis(load_score) {
                        for _ in 0..10_000 {
                            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                        }
                        std::hint::black_box(x);
                    }
                    if load_score < 100 {
                        std::thread::sleep(Duration::from_millis(100 - load_score));
                    }
                }
                x
            })
        })
        .collect();
    for v in threads {
        let _ = v.join();
    }
}
