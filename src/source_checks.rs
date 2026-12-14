// Automatic check of recurring patterns (a manual review was not enough). The tests go through all
// source files and documents, not only selected texts:
// - no dash (em dash or en dash) in code, user texts or documents; in README and `STAV.md` no hyphen
//   between spaces outside code in backticks;
// - JSON is built only via json::string: a string put between quotes directly via format! is allowed only for known
//   numeric or fixed journal keys;
// - the journal and the minute log handle names with quotes, backslashes and line breaks.
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn files(d: &Path, suffix: &str, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(d).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, suffix, out);
        } else if p.extension().is_some_and(|x| x == suffix) {
            out.push(p);
        }
    }
}

fn sources() -> Vec<PathBuf> {
    let mut v = Vec::new();
    files(&root().join("src"), "rs", &mut v);
    files(&root().join("src"), "json", &mut v);
    assert!(v.len() >= 25, "found only {} source files", v.len());
    v
}

fn documents() -> Vec<PathBuf> {
    ["README.md", "STAV.md", "ROZHRANIE.md", "NAVRH.md"].iter().map(|m| root().join(m)).filter(|p| p.exists()).collect()
}

/// Line without the parts in backticks (code and paths in documents).
fn without_code(r: &str) -> String {
    r.split('`').enumerate().filter(|(i, _)| i % 2 == 0).map(|(_, s)| s).collect::<Vec<_>>().join(" ")
}

#[test]
fn no_dash_in_sources_or_documents() {
    let mut bad = Vec::new();
    for p in sources().into_iter().chain(documents()) {
        let t = std::fs::read_to_string(&p).unwrap();
        for (i, r) in t.lines().enumerate() {
            if r.contains('\u{2013}') || r.contains('\u{2014}') {
                bad.push(format!("{}:{}", p.display(), i + 1));
            }
        }
    }
    assert!(bad.is_empty(), "em dash or en dash: {bad:?}");
}

#[test]
fn readme_and_status_without_spaced_hyphen() {
    let mut bad = Vec::new();
    for m in ["README.md", "STAV.md"] {
        let p = root().join(m);
        let Ok(t) = std::fs::read_to_string(&p) else { continue };
        let mut in_block = false;
        for (i, r) in t.lines().enumerate() {
            if r.trim_start().starts_with("```") {
                in_block = !in_block;
                continue;
            }
            if !in_block && without_code(r).contains(" - ") {
                bad.push(format!("{m}:{}", i + 1));
            }
        }
    }
    assert!(bad.is_empty(), "a hyphen used as a dash: {bad:?}");
}

#[test]
fn json_is_built_only_via_string() {
    // A value put in quotes directly by format! would not escape quotes or backslashes. Only two places in the journal are allowed:
    // the dimension key from a fixed list (Dimension::key) and the creation time (a number as text, so it is not rounded above 2^53).
    let allowed = ["changes.push_str(&format!(\", \\\"{}\\\": {t}\", dim.key()));", "\\\"created\\\": \\\"{}\\\""];
    let mut bad = Vec::new();
    for p in sources() {
        if p.file_name().is_some_and(|m| m == "source_checks.rs") {
            continue;
        }
        let t = std::fs::read_to_string(&p).unwrap();
        for (i, r) in t.lines().enumerate() {
            if inserts_into_quotes(r) && !allowed.iter().any(|x| r.contains(x)) {
                bad.push(format!("{}:{}: {}", p.display(), i + 1, r.trim()));
            }
        }
    }
    assert!(bad.is_empty(), "a JSON string without json::string: {bad:?}");
    // Check of the check: the pattern really catches a direct insert and does not catch json::string.
    assert!(inserts_into_quotes(r#"format!("{{\"exe\": \"{}\"}}", name)"#));
    assert!(inserts_into_quotes(r#"format!("{{\"exe\": \"{name}\"}}")"#));
    assert!(!inserts_into_quotes(r#"format!("{{\"exe\": {}}}", json::string(name))"#));
    assert!(!without_code("a `x - y` b").contains(" - ") && without_code("a - b").contains(" - "));
}

/// The source line puts a value from format! directly between escaped quotes (\"{...}\").
fn inserts_into_quotes(r: &str) -> bool {
    let mut remainder = r;
    while let Some(a) = remainder.find("\\\"{") {
        let after_part = &remainder[a + 3..];
        if after_part.find('}').is_some_and(|b| after_part[b + 1..].starts_with("\\\"")) {
            return true;
        }
        remainder = after_part;
    }
    false
}

/// Libraries the app may link (`#[link(name = ...)]`) or load by name (`"x.dll"`); none of them does networking.
const ALLOWED_LIBRARIES: [&str; 13] =
    ["kernel32", "wtsapi32", "ntdll", "user32", "pdh", "advapi32", "gdi32", "dwmapi", "shell32", "dxva2", "shcore", "ole32", "d3d11"];

/// Problems with network code in one source text (lowercase compare, test modules included): a socket type or a Windows
/// network library by name, a foreign function with a socket name (`fn connect(` without `self`), a `#[link]` or a
/// `"x.dll"` outside ALLOWED_LIBRARIES. The names are built from pieces so this file passes too.
fn network_problems(text: &str) -> Vec<String> {
    let t = text.to_lowercase();
    let names = [
        ["std", "::net"].concat(),
        ["tcp", "stream"].concat(),
        ["tcp", "listener"].concat(),
        ["udp", "socket"].concat(),
        ["to", "socketaddrs"].concat(),
        ["ws2", "_32"].concat(),
        ["win", "http"].concat(),
        ["inter", "net"].concat(),
        ["win", "inet"].concat(),
        ["urldownload", "to"].concat(),
        ["wsa", "startup"].concat(),
        ["wsa", "socket"].concat(),
        ["ms", "wsock"].concat(),
    ];
    let mut bad: Vec<String> = names.iter().filter(|n| t.contains(n.as_str())).cloned().collect();
    for f in ["connect", "socket", "send", "sendto", "recv", "recvfrom", "bind", "listen", "accept", "getaddrinfo", "gethostbyname"] {
        let needle = format!("fn {f}(");
        let mut rest = t.as_str();
        while let Some(a) = rest.find(&needle) {
            let after = rest[a + needle.len()..].trim_start();
            if !(after.starts_with("&self") || after.starts_with("&mut self") || after.starts_with("self") || after.starts_with("mut self")) {
                bad.push(needle.clone());
            }
            rest = &rest[a + needle.len()..];
        }
    }
    let mut rest = t.as_str();
    while let Some(a) = rest.find("#[link(") {
        let attr = &rest[a..rest[a..].find(']').map_or(rest.len(), |b| a + b)];
        let lib = attr.split('"').nth(1).unwrap_or("").trim_end_matches(".dll");
        if !ALLOWED_LIBRARIES.contains(&lib) {
            bad.push(attr.to_string());
        }
        rest = &rest[a + 7..];
    }
    for part in t.split('"').skip(1).step_by(2) {
        if let Some(lib) = part.strip_suffix(".dll") {
            if !ALLOWED_LIBRARIES.contains(&lib) {
                bad.push(part.to_string());
            }
        }
    }
    bad
}

/// "Network only to 127.0.0.1": every network API lives in engine/local_http.rs, which accepts only 127.0.0.1. No other
/// source file (test modules included, without regard to letter case) may name a socket type, a Windows network library or
/// a socket function, or link a library outside ALLOWED_LIBRARIES.
#[test]
fn network_code_lives_only_in_local_http() {
    let mut bad = Vec::new();
    for p in sources() {
        let name = p.file_name().and_then(|m| m.to_str()).unwrap_or("");
        if name == "local_http.rs" || name == "source_checks.rs" {
            continue;
        }
        for n in network_problems(&std::fs::read_to_string(&p).unwrap()) {
            bad.push(format!("{}: {n}", p.display()));
        }
    }
    assert!(bad.is_empty(), "network code outside engine/local_http.rs: {bad:?}");
    let http = std::fs::read_to_string(root().join("src").join("engine").join("local_http.rs")).unwrap();
    assert!(!network_problems(&http).is_empty(), "the check looks at the right file");
    // Check of the check: the bypasses found by the review round 3 are caught.
    let lib = ["Ws2", "_32"].concat();
    let connect = ["con", "nect"].concat();
    assert!(!network_problems(&format!("#[link(name = \"{lib}\")]\nextern \"system\" {{ fn {connect}(s: usize) -> i32; }}")).is_empty());
    assert!(!network_problems(&format!("#[link(name = \"{}\")]\nextern \"system\" {{ fn x(); }}", "netapi32")).is_empty());
    assert!(!network_problems(&format!("extern \"system\" {{ fn {connect}(s: usize, a: *const u8, n: i32) -> i32; }}")).is_empty());
    assert!(!network_problems(&format!("#[cfg(test)]\nmod tests {{}}\nuse {}{}::{}{};", "std", "::net", "Tcp", "Stream")).is_empty());
    assert!(!network_problems(&format!("let m = LoadLibraryW(ws(\"{}.dll\").as_ptr());", "iphlpapi")).is_empty());
    assert!(network_problems("fn send(&self, p: Command) {}\n#[link(name = \"user32\")]\nlet m = ws(\"gdi32.dll\");").is_empty());
}

/// The crash safeguards restore from the journal: the panic hook and the Ctrl+C or console close handler both call
/// emergency_restore, and the real engine installs them.
#[test]
fn crash_safeguards_call_emergency_restore() {
    let m = std::fs::read_to_string(root().join("src").join("engine").join("mod.rs")).unwrap().replace("\r\n", "\n");
    let restore = "priorities::emergency_restore();";
    let ctrl = &m[m.find("fn ctrl_handler(").expect("ctrl_handler")..];
    let ctrl = &ctrl[..ctrl.find("\n}\n").unwrap()];
    assert!(ctrl.contains(restore), "ctrl_handler: {ctrl}");
    let hook = &m[m.find("std::panic::set_hook(").expect("panic hook")..];
    let hook = &hook[..hook.find("}));").unwrap()];
    assert!(hook.contains(restore), "panic hook: {hook}");
    assert!(m.contains("set_ctrl_handler(ctrl_handler)"));
    let run = std::fs::read_to_string(root().join("src").join("engine").join("run.rs")).unwrap().replace("\r\n", "\n");
    let start = &run[run.find("pub fn start_with(").unwrap()..run.find("pub fn engine_loop(").unwrap()];
    assert!(start.contains("super::install_safeguards();"), "the real engine installs the safeguards");
}

#[test]
fn journal_handles_names_with_quotes_slashes_and_newlines() {
    use crate::engine::journal;
    use crate::engine::priorities::{Entry, SlotEntry};
    let bad_name = "a\"b\\c\nd\u{0}e.exe";
    let mut m = std::collections::BTreeMap::new();
    m.insert((7u32, 9u64), Entry { exe: bad_name.into(), group: "render\"x".into(), paused: 1, ..Default::default() });
    let lock_slots = vec![SlotEntry { file: PathBuf::from("C:\\queue\\lo\"cks\\slot-1.lock"), pid: 5, epoch: 1, epoch_before: 1, note: "n".into() }];
    let t = journal::to_json(&m, &lock_slots);
    let back = journal::from_json(&t).expect("valid JSON");
    assert_eq!(back.bad, 0);
    assert_eq!(back.processes[&(7, 9)].exe, bad_name);
    assert_eq!(back.processes[&(7, 9)].group, "render\"x");
    assert_eq!(back.lock_slots, lock_slots);
}
