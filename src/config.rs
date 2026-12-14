// config.json in the data folder (or the file given with --config). Owned by the engine.
// Reading: a bad item gets its default value and a line in the report (--check-config); a corrupt file is renamed to
// config.corrupt.json (an older one is never overwritten) and defaults apply; a file that cannot be read (locked) is never
// overwritten, defaults apply in memory only. Saving merges into the file on disk, so keys this version does not know stay
// in their order, and nothing is saved when the file changed outside the app since it was loaded.
// The folder can be redirected with YIELDWREN_DIR (tests never write to the user's %APPDATA%).
use crate::json::{self, J};
use crate::state::Settings;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const APP_DIR: &str = "yieldwren";
pub const CONFIG_FILE: &str = "config.json";
pub const RULES_FILE: &str = "rules.json";
pub const CONFIG_VERSION: u64 = 1;
pub const DEFAULT_NOTE: &str = "yieldwren: game running, do not delete, released automatically";
/// Longest lock slot note (characters).
pub const NOTE_MAX: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loaded {
    Ok,
    New,
    Corrupt,
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LocalModels {
    pub enabled: bool,
    pub ollama_port: u16,
    pub comfyui_port: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Orphans {
    pub after_seconds: u64,
    /// Command line fragments (lowercase, with /) that make node.exe and python.exe orphan candidates.
    pub script_dirs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LockSlotsConfig {
    /// None = off.
    pub dir: Option<PathBuf>,
    pub count: u32,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MinuteLogConfig {
    pub enabled: bool,
    /// None = `minute-log` next to config.json.
    pub dir: Option<PathBuf>,
    pub days: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub language: String,
    pub start_with_windows: bool,
    pub start_offer_answered: bool,
    pub away_after_minutes: u32,
    pub present_seconds: u32,
    pub game_mode_auto: bool,
    pub vram_warn_percent: u32,
    pub vram_warn_mb: Option<u32>,
    pub rules_file: Option<String>,
    pub refuse_if_window_class: Vec<String>,
    pub local_models: LocalModels,
    pub orphans: Orphans,
    pub lock_slots: LockSlotsConfig,
    pub minute_log: MinuteLogConfig,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            language: "auto".into(),
            start_with_windows: false,
            start_offer_answered: false,
            away_after_minutes: 5,
            present_seconds: 120,
            game_mode_auto: true,
            vram_warn_percent: 85,
            vram_warn_mb: None,
            rules_file: None,
            refuse_if_window_class: Vec::new(),
            local_models: LocalModels { enabled: false, ollama_port: 11434, comfyui_port: 8188 },
            orphans: Orphans { after_seconds: 600, script_dirs: Vec::new() },
            lock_slots: LockSlotsConfig { dir: None, count: 3, note: DEFAULT_NOTE.into() },
            minute_log: MinuteLogConfig { enabled: false, dir: None, days: 7 },
        }
    }
}

/// Warning threshold in bytes: `mb` wins when given, otherwise `percent` of the card; 0 = card size unknown (no warning).
pub fn vram_threshold(card_bytes: u64, percent: u32, mb: Option<u32>) -> u64 {
    if let Some(m) = mb {
        return (m as u64) << 20;
    }
    if card_bytes == 0 {
        return 0;
    }
    card_bytes.saturating_mul(percent as u64) / 100
}

fn num(v: u64) -> J {
    J::Num(v as f64)
}

fn strs(v: &[String]) -> J {
    J::Arr(v.iter().map(|s| J::Str(s.clone())).collect())
}

fn opt_path(p: &Option<PathBuf>) -> J {
    p.as_ref().map(|p| J::Str(p.to_string_lossy().into_owned())).unwrap_or(J::Null)
}

fn obj(v: Vec<(&str, J)>) -> J {
    J::Obj(v.into_iter().map(|(k, x)| (k.to_string(), x)).collect())
}

/// Reads one item: missing = default without a report line, wrong type or out of range = default with a line.
struct Reader<'a> {
    bad: &'a mut Vec<String>,
}

impl Reader<'_> {
    fn boolean(&mut self, j: &J, key: &str, default: bool) -> bool {
        match j {
            J::Null => default,
            J::Bool(b) => *b,
            _ => {
                self.bad.push(format!("{key}: expected true or false"));
                default
            }
        }
    }

    fn int(&mut self, j: &J, key: &str, (lo, hi): (u64, u64), default: u64) -> u64 {
        match j {
            J::Null => default,
            _ => match j.u().filter(|v| (lo..=hi).contains(v)) {
                Some(v) => v,
                None => {
                    self.bad.push(format!("{key}: expected a whole number from {lo} to {hi}"));
                    default
                }
            },
        }
    }

    fn opt_int(&mut self, j: &J, key: &str, range: (u64, u64)) -> Option<u64> {
        match j {
            J::Null => None,
            _ => {
                let v = self.int(j, key, range, u64::MAX);
                (v != u64::MAX).then_some(v)
            }
        }
    }

    /// A folder or file path from the config: a network path (\\server\share, //server, \\?\UNC\) or a path with `..` is
    /// refused with a bad line (yieldwren never reaches another computer and the minute log deletes files in its folder).
    fn opt_path(&mut self, j: &J, key: &str) -> Option<String> {
        let s = self.opt_text(j, key)?;
        if is_network_path(&s) || has_parent_dir(&s) {
            self.bad.push(format!("{key}: a network path or a path with .. is not allowed"));
            return None;
        }
        Some(s)
    }

    fn opt_text(&mut self, j: &J, key: &str) -> Option<String> {
        match j {
            J::Null => None,
            J::Str(s) if !s.trim().is_empty() => Some(s.clone()),
            _ => {
                self.bad.push(format!("{key}: expected a text or null"));
                None
            }
        }
    }

    fn texts(&mut self, j: &J, key: &str) -> Vec<String> {
        match j {
            J::Null => Vec::new(),
            J::Arr(a) => {
                let mut out = Vec::new();
                for x in a {
                    match x.s().filter(|s| !s.trim().is_empty()) {
                        Some(s) => out.push(s.to_string()),
                        None => self.bad.push(format!("{key}: every item must be a text")),
                    }
                }
                out
            }
            _ => {
                self.bad.push(format!("{key}: expected a list of texts"));
                Vec::new()
            }
        }
    }

    fn object<'j>(&mut self, j: &'j J, key: &str) -> &'j J {
        match j {
            J::Null | J::Obj(_) => j,
            _ => {
                self.bad.push(format!("{key}: expected an object"));
                &J::Null
            }
        }
    }
}

impl Config {
    pub fn to_j(&self) -> J {
        obj(vec![
            ("version", num(CONFIG_VERSION)),
            ("language", J::Str(self.language.clone())),
            ("start_with_windows", J::Bool(self.start_with_windows)),
            ("start_offer_answered", J::Bool(self.start_offer_answered)),
            ("away_after_minutes", num(self.away_after_minutes as u64)),
            ("present_seconds", num(self.present_seconds as u64)),
            ("game_mode_auto", J::Bool(self.game_mode_auto)),
            ("vram_warn_percent", num(self.vram_warn_percent as u64)),
            ("vram_warn_mb", self.vram_warn_mb.map(|v| num(v as u64)).unwrap_or(J::Null)),
            ("rules_file", self.rules_file.clone().map(J::Str).unwrap_or(J::Null)),
            ("refuse_if_window_class", strs(&self.refuse_if_window_class)),
            (
                "local_models",
                obj(vec![
                    ("enabled", J::Bool(self.local_models.enabled)),
                    ("ollama_port", num(self.local_models.ollama_port as u64)),
                    ("comfyui_port", num(self.local_models.comfyui_port as u64)),
                ]),
            ),
            ("orphans", obj(vec![("after_seconds", num(self.orphans.after_seconds)), ("script_dirs", strs(&self.orphans.script_dirs))])),
            (
                "lock_slots",
                obj(vec![
                    ("dir", opt_path(&self.lock_slots.dir)),
                    ("count", num(self.lock_slots.count as u64)),
                    ("note", J::Str(self.lock_slots.note.clone())),
                ]),
            ),
            (
                "minute_log",
                obj(vec![("enabled", J::Bool(self.minute_log.enabled)), ("dir", opt_path(&self.minute_log.dir)), ("days", num(self.minute_log.days as u64))]),
            ),
        ])
    }

    pub fn to_json(&self) -> String {
        json::write(&self.to_j())
    }

    /// None = not a JSON object (the file is corrupt).
    pub fn from_json(t: &str) -> Option<Config> {
        Self::from_json_report(t).map(|(c, _)| c)
    }

    /// Config and the list of bad items (each got its default value). None = not a JSON object.
    pub fn from_json_report(t: &str) -> Option<(Config, Vec<String>)> {
        let j = json::parse(t.trim_start_matches('\u{FEFF}'))?;
        if !matches!(j, J::Obj(_)) {
            return None;
        }
        let d = Config::default();
        let mut bad = Vec::new();
        let mut r = Reader { bad: &mut bad };
        let version = j.get("version");
        if !version.is_null_handle() && version.u() != Some(CONFIG_VERSION) {
            r.bad.push(format!("version: expected {CONFIG_VERSION}, the file is read as version {CONFIG_VERSION}"));
        }
        let language = match j.get("language") {
            J::Null => d.language.clone(),
            J::Str(s) if matches!(s.as_str(), "auto" | "en" | "sk") => s.clone(),
            _ => {
                r.bad.push("language: expected \"auto\", \"en\" or \"sk\"".into());
                d.language.clone()
            }
        };
        let lm = r.object(j.get("local_models"), "local_models");
        let local_models = LocalModels {
            enabled: r.boolean(lm.get("enabled"), "local_models.enabled", d.local_models.enabled),
            ollama_port: r.int(lm.get("ollama_port"), "local_models.ollama_port", (1, 65_535), d.local_models.ollama_port as u64) as u16,
            comfyui_port: r.int(lm.get("comfyui_port"), "local_models.comfyui_port", (1, 65_535), d.local_models.comfyui_port as u64) as u16,
        };
        let o = r.object(j.get("orphans"), "orphans");
        let orphans = Orphans {
            after_seconds: r.int(o.get("after_seconds"), "orphans.after_seconds", (60, 86_400), d.orphans.after_seconds),
            script_dirs: r
                .texts(o.get("script_dirs"), "orphans.script_dirs")
                .into_iter()
                .map(|s| s.to_lowercase().replace('\\', "/"))
                .filter(|s| {
                    let ok = script_dir_ok(s);
                    if !ok {
                        r.bad.push(format!(
                            "orphans.script_dirs: {s:?} must name a folder, like \"/my-agents/\" (at least 3 letters or digits, / at both ends)"
                        ));
                    }
                    ok
                })
                .collect(),
        };
        let ls = r.object(j.get("lock_slots"), "lock_slots");
        let note = match ls.get("note") {
            J::Null => d.lock_slots.note.clone(),
            J::Str(s) if !s.trim().is_empty() && s.chars().count() <= NOTE_MAX && !s.contains(['\n', '\r']) => s.clone(),
            _ => {
                r.bad.push(format!("lock_slots.note: expected a text of 1 to {NOTE_MAX} characters on one line"));
                d.lock_slots.note.clone()
            }
        };
        let lock_slots = LockSlotsConfig {
            dir: r.opt_path(ls.get("dir"), "lock_slots.dir").map(PathBuf::from),
            count: r.int(ls.get("count"), "lock_slots.count", (1, 16), d.lock_slots.count as u64) as u32,
            note,
        };
        let ml = r.object(j.get("minute_log"), "minute_log");
        let minute_log = MinuteLogConfig {
            enabled: r.boolean(ml.get("enabled"), "minute_log.enabled", d.minute_log.enabled),
            dir: r.opt_path(ml.get("dir"), "minute_log.dir").map(PathBuf::from),
            days: r.int(ml.get("days"), "minute_log.days", (1, 90), d.minute_log.days as u64) as u32,
        };
        let c = Config {
            language,
            start_with_windows: r.boolean(j.get("start_with_windows"), "start_with_windows", d.start_with_windows),
            start_offer_answered: r.boolean(j.get("start_offer_answered"), "start_offer_answered", d.start_offer_answered),
            away_after_minutes: r.int(j.get("away_after_minutes"), "away_after_minutes", (1, 60), d.away_after_minutes as u64) as u32,
            present_seconds: r.int(j.get("present_seconds"), "present_seconds", (10, 600), d.present_seconds as u64) as u32,
            game_mode_auto: r.boolean(j.get("game_mode_auto"), "game_mode_auto", d.game_mode_auto),
            vram_warn_percent: r.int(j.get("vram_warn_percent"), "vram_warn_percent", (50, 98), d.vram_warn_percent as u64) as u32,
            vram_warn_mb: r.opt_int(j.get("vram_warn_mb"), "vram_warn_mb", (256, 65_536)).map(|v| v as u32),
            rules_file: r.opt_path(j.get("rules_file"), "rules_file"),
            refuse_if_window_class: r.texts(j.get("refuse_if_window_class"), "refuse_if_window_class"),
            local_models,
            orphans,
            lock_slots,
            minute_log,
        };
        Some((c, bad))
    }

    /// What the window shows and may change (`card_bytes` = size of the largest graphics card, 0 = unknown).
    pub fn settings(&self, card_bytes: u64) -> Settings {
        Settings {
            idle_minutes: self.away_after_minutes,
            seconds_at_pc: self.present_seconds,
            game_auto: self.game_mode_auto,
            start_with_windows: self.start_with_windows,
            vram_threshold_bytes: vram_threshold(card_bytes, self.vram_warn_percent, self.vram_warn_mb),
            language: self.language.clone(),
            start_offer_answered: self.start_offer_answered,
            local_models: self.local_models.enabled,
        }
    }

    /// Takes over only the keys the settings window may write (language, start with Windows, the offer, minutes,
    /// game mode by itself, local models); everything else stays as loaded. Values are clamped to their ranges.
    pub fn apply_settings(&mut self, s: &Settings) {
        if matches!(s.language.as_str(), "auto" | "en" | "sk") {
            self.language = s.language.clone();
        }
        self.start_with_windows = s.start_with_windows;
        self.start_offer_answered = s.start_offer_answered;
        self.away_after_minutes = s.idle_minutes.clamp(1, 60);
        self.game_mode_auto = s.game_auto;
        self.local_models.enabled = s.local_models;
    }

    /// Rules file: `rules_file` (relative to the config folder) or rules.json next to config.json.
    pub fn rules_path(&self, config_dir: &Path) -> PathBuf {
        match &self.rules_file {
            Some(f) => config_dir.join(f),
            None => config_dir.join(RULES_FILE),
        }
    }

    /// Minute log folder when enabled (None = off).
    pub fn minute_log_dir(&self, config_dir: &Path) -> Option<PathBuf> {
        if !self.minute_log.enabled {
            return None;
        }
        Some(self.minute_log.dir.clone().map(|d| config_dir.join(d)).unwrap_or_else(|| config_dir.join("minute-log")))
    }
}

/// `config.json` -> `config.corrupt.json`; an older corrupt file is never overwritten (`config.corrupt.1.json`, ...).
pub fn corrupt_path(path: &Path) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "config".into());
    let first = path.with_file_name(format!("{stem}.corrupt.json"));
    if !first.exists() {
        return first;
    }
    (1u32..10_000).map(|i| path.with_file_name(format!("{stem}.corrupt.{i}.json"))).find(|p| !p.exists()).unwrap_or(first)
}

/// Write through a temporary file with the process id, `sync_all` and rename (no half or empty file after a crash).
/// On any error the target stays as it was and the temporary file is removed.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(p) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(p)?;
    }
    let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!("{name}.{}.tmp", std::process::id()));
    let res = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// A network path: \\server\share, //server/share or \\?\UNC\server\share (a local \\?\C:\ path is not one). The config
/// refuses such paths, so yieldwren never opens a file on another computer.
pub fn is_network_path(s: &str) -> bool {
    let t = s.trim().replace('/', "\\");
    match t.strip_prefix("\\\\?\\").or_else(|| t.strip_prefix("\\\\.\\")) {
        Some(rest) => {
            let b = rest.as_bytes();
            !(b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        }
        None => t.starts_with("\\\\"),
    }
}

/// A path with a `..` part (refused for folders in the config).
pub fn has_parent_dir(s: &str) -> bool {
    s.split(['\\', '/']).any(|p| p.trim() == "..")
}

/// Ok(None) = no file, Err = it exists but cannot be read (or is larger than 1 MB).
fn read_file(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match crate::json::read_limited(path, crate::json::MAX_BYTES) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// A loaded config with what is needed to save it safely.
#[derive(Clone, Debug)]
pub struct Store {
    pub path: Option<PathBuf>,
    pub config: Config,
    pub loaded: Loaded,
    pub bad: Vec<String>,
    /// File bytes as last loaded or saved by the app (None = there was no file).
    seen: Option<Vec<u8>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SaveError {
    /// No data folder (neither APPDATA nor USERPROFILE): settings live in memory only.
    NoFolder,
    /// The file was not loaded cleanly (corrupt or unreadable at start): it is not overwritten.
    NotLoaded,
    /// config.json changed outside the app since it was loaded: nothing saved.
    ChangedOutside,
    Io(String),
}

impl Store {
    /// Loads the config. A corrupt file is renamed and defaults apply; an unreadable one stays and defaults apply in memory.
    pub fn load(path: Option<PathBuf>) -> Store {
        let Some(p) = path else {
            return Store { path: None, config: Config::default(), loaded: Loaded::New, bad: Vec::new(), seen: None };
        };
        let (config, loaded, bad, seen) = match read_file(&p) {
            Ok(None) => (Config::default(), Loaded::New, Vec::new(), None),
            Err(_) => (Config::default(), Loaded::Error, Vec::new(), None),
            Ok(Some(b)) => match std::str::from_utf8(&b).ok().and_then(Config::from_json_report) {
                Some((c, bad)) => (c, Loaded::Ok, bad, Some(b)),
                None => {
                    let _ = std::fs::rename(&p, corrupt_path(&p));
                    (Config::default(), Loaded::Corrupt, Vec::new(), None)
                }
            },
        };
        Store { path: Some(p), config, loaded, bad, seen }
    }

    /// Saves `self.config`, merged into the file on disk (unknown keys stay). Nothing is written when the file changed
    /// outside the app since it was loaded or saved, or when it could not be read at start.
    pub fn save(&mut self) -> Result<(), SaveError> {
        let Some(p) = self.path.clone() else { return Err(SaveError::NoFolder) };
        if self.loaded == Loaded::Error {
            return Err(SaveError::NotLoaded);
        }
        let now = read_file(&p).map_err(|e| SaveError::Io(e.to_string()))?;
        if now != self.seen {
            return Err(SaveError::ChangedOutside);
        }
        let new = self.config.to_j();
        let merged = match now.as_deref().and_then(|b| std::str::from_utf8(b).ok()).and_then(|t| json::parse(t.trim_start_matches('\u{FEFF}'))) {
            Some(old @ J::Obj(_)) => json::merge(&old, &new),
            _ => new,
        };
        let text = json::write(&merged);
        write_atomic(&p, &text).map_err(|e| SaveError::Io(e.to_string()))?;
        self.seen = Some(text.into_bytes());
        Ok(())
    }

    /// Folder of config.json (rules, journal and log go there). None = no data folder.
    pub fn dir(&self) -> Option<PathBuf> {
        self.path.as_ref().and_then(|p| p.parent().map(Path::to_path_buf))
    }

    /// A config held only in memory (observe mode): it was read without touching the file and is never saved.
    pub fn in_memory(config: Config) -> Store {
        Store { path: None, config, loaded: Loaded::Ok, bad: Vec::new(), seen: None }
    }
}

/// Reads the config without touching the file (no rename of a corrupt file): defaults when it is missing or corrupt.
/// For the read only modes (listing, --check-config).
pub fn read_only(path: Option<&Path>) -> Config {
    path.and_then(|p| crate::json::read_limited(p, crate::json::MAX_BYTES).ok())
        .and_then(|b| String::from_utf8(b).ok())
        .and_then(|t| Config::from_json(&t))
        .unwrap_or_default()
}

/// `--config <file>` given on the command line, made absolute (set once by main before anything else runs).
static CONFIG_OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

/// Sets the config file from `--config` (relative paths are taken from the current folder). Only the first call counts.
pub fn set_config_override(p: &Path) {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let _ = CONFIG_OVERRIDE.set(abs);
}

pub fn config_override() -> Option<PathBuf> {
    CONFIG_OVERRIDE.get().cloned()
}

/// `%APPDATA%\yieldwren`, without APPDATA `%USERPROFILE%\AppData\Roaming\yieldwren`, without both None
/// (the app then keeps its settings in memory only and writes nothing).
pub fn default_dir_from(appdata: Option<std::ffi::OsString>, userprofile: Option<std::ffi::OsString>) -> Option<PathBuf> {
    let base = appdata
        .filter(|a| !a.is_empty())
        .map(PathBuf::from)
        .or_else(|| userprofile.filter(|u| !u.is_empty()).map(|u| PathBuf::from(u).join("AppData").join("Roaming")))?;
    Some(base.join(APP_DIR))
}

/// Data folder: YIELDWREN_DIR (tests), else the folder of the --config file, else the default folder.
pub fn data_dir() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("YIELDWREN_DIR").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    if let Some(c) = config_override() {
        return c.parent().map(Path::to_path_buf);
    }
    default_dir_from(std::env::var_os("APPDATA"), std::env::var_os("USERPROFILE"))
}

/// Path of config.json: the --config file, else config.json in the data folder.
pub fn config_path() -> Option<PathBuf> {
    if std::env::var_os("YIELDWREN_DIR").is_none_or(|p| p.is_empty()) {
        if let Some(c) = config_override() {
            return Some(c);
        }
    }
    data_dir().map(|d| d.join(CONFIG_FILE))
}

/// A script folder fragment (lowercase, `/`) must name a folder: after an optional drive ("d:") it starts and ends with `/`
/// and has at least 3 letters or digits, so "/", "c:", "c:/" or "/a/" (which match almost every command line) are refused.
pub fn script_dir_ok(s: &str) -> bool {
    let b = s.as_bytes();
    let rest = if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' { &s[2..] } else { s };
    rest.len() >= 5 && rest.starts_with('/') && rest.ends_with('/') && rest.chars().filter(|c| c.is_alphanumeric()).count() >= 3
}

/// Report of `--check-config`: loaded values, bad items, the rules file and its bad items. Reads only, writes nothing.
/// Returns the lines and whether everything was fine. A config file that does not exist (the default one or one given with
/// `--config`) means the defaults, not an error; any other read error (a folder, no access, over the size limit) is an error.
pub fn check_report(path: &Path) -> (Vec<String>, bool) {
    let mut out = vec![format!("config: {}", path.display())];
    let text = match crate::json::read_limited(path, crate::json::MAX_BYTES) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        // config.json does not exist until the first saved setting: the app runs with the defaults and the rules file
        // next to it, so the check goes on with exactly that
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let name = path.file_name().map_or_else(|| CONFIG_FILE.to_string(), |n| n.to_string_lossy().into_owned());
            out.push(format!("{name} not found, defaults are used"));
            "{}".to_string()
        }
        Err(e) => {
            out.push(format!("error: cannot read the file: {e}"));
            return (out, false);
        }
    };
    let Some((c, bad)) = Config::from_json_report(&text) else {
        out.push("error: not a JSON object".into());
        return (out, false);
    };
    out.push(format!("language: {}", c.language));
    out.push(format!("start_with_windows: {}", c.start_with_windows));
    out.push(format!("away_after_minutes: {}", c.away_after_minutes));
    out.push(format!("present_seconds: {}", c.present_seconds));
    out.push(format!("game_mode_auto: {}", c.game_mode_auto));
    match c.vram_warn_mb {
        Some(mb) => out.push(format!("vram warning: {mb} MB (vram_warn_mb)")),
        None => out.push(format!("vram warning: {} % of the largest graphics card", c.vram_warn_percent)),
    }
    out.push(format!("refuse_if_window_class: {}", c.refuse_if_window_class.len()));
    out.push(format!(
        "local_models: enabled={} ollama=127.0.0.1:{} comfyui=127.0.0.1:{}",
        c.local_models.enabled, c.local_models.ollama_port, c.local_models.comfyui_port
    ));
    out.push(format!("orphans: after_seconds={} script_dirs={} {:?}", c.orphans.after_seconds, c.orphans.script_dirs.len(), c.orphans.script_dirs));
    let dir = path.parent().unwrap_or(Path::new("."));
    let slots = match &c.lock_slots.dir {
        None => "off".to_string(),
        // the folder is never created by yieldwren: without it the slots do nothing
        Some(d) if dir.join(d).is_dir() => format!("on ({})", dir.join(d).display()),
        Some(d) => format!("off, the folder does not exist ({})", dir.join(d).display()),
    };
    out.push(format!("lock_slots: {slots} count={}", c.lock_slots.count));
    out.push(format!("minute_log: enabled={} days={}", c.minute_log.enabled, c.minute_log.days));
    out.push(format!("bad items: {}", bad.len()));
    for b in &bad {
        out.push(format!("  bad: {b}"));
    }
    let mut ok = bad.is_empty();
    let rp = c.rules_path(dir);
    let rules = crate::engine::rules::Rules::load(&rp);
    let source = if rules.from_file { rp.display().to_string() } else { "built in".to_string() };
    out.push(format!("rules: {source} ({} groups, {} rules)", rules.groups.len(), rules.rules.len()));
    out.push(format!("rule problems: {}", rules.problems.len()));
    for p in &rules.problems {
        out.push(format!("  problem: {p}"));
    }
    if rules.error.is_some() || !rules.problems.is_empty() {
        ok = false;
    }
    (out, ok)
}

#[cfg(test)]
pub(crate) fn test_dir(name: &str) -> PathBuf {
    let t = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("yieldwren-tests"));
    let d = t.join("test-data").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_design() {
        let c = Config::default();
        assert_eq!((c.away_after_minutes, c.present_seconds, c.game_mode_auto, c.start_with_windows), (5, 120, true, false));
        assert_eq!((c.vram_warn_percent, c.vram_warn_mb), (85, None));
        assert!(!c.local_models.enabled, "local models are off by default (no network)");
        assert!(!c.minute_log.enabled, "the minute log is off by default");
        assert!(c.lock_slots.dir.is_none(), "lock slots are off by default");
        assert!(c.refuse_if_window_class.is_empty());
        assert_eq!(Config::from_json("{}"), Some(Config::default()));
        assert_eq!(Config::from_json(&Config::default().to_json()), Some(Config::default()), "round trip of the defaults");
    }

    #[test]
    fn round_trip_of_every_key() {
        let c = Config {
            language: "sk".into(),
            start_with_windows: true,
            start_offer_answered: true,
            away_after_minutes: 12,
            present_seconds: 90,
            game_mode_auto: false,
            vram_warn_percent: 70,
            vram_warn_mb: Some(6800),
            rules_file: Some("my-rules.json".into()),
            refuse_if_window_class: vec!["OtherTool".into()],
            local_models: LocalModels { enabled: true, ollama_port: 1234, comfyui_port: 4321 },
            orphans: Orphans { after_seconds: 900, script_dirs: vec!["/work/scripts/".into()] },
            lock_slots: LockSlotsConfig { dir: Some(PathBuf::from(r"C:\queue\locks")), count: 2, note: "busy".into() },
            minute_log: MinuteLogConfig { enabled: true, dir: Some(PathBuf::from("log")), days: 30 },
        };
        let (back, bad) = Config::from_json_report(&c.to_json()).unwrap();
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(back, c);
    }

    #[test]
    fn every_range_below_above_and_wrong_type() {
        let cases: &[(&str, &str)] = &[
            ("away_after_minutes", "0"),
            ("away_after_minutes", "61"),
            ("away_after_minutes", "\"5\""),
            ("present_seconds", "9"),
            ("present_seconds", "601"),
            ("vram_warn_percent", "49"),
            ("vram_warn_percent", "99"),
            ("vram_warn_mb", "255"),
            ("vram_warn_mb", "65537"),
            ("vram_warn_mb", "true"),
            ("game_mode_auto", "1"),
            ("start_with_windows", "\"yes\""),
            ("language", "\"de\""),
            ("refuse_if_window_class", "\"x\""),
            ("refuse_if_window_class", "[1]"),
            ("rules_file", "5"),
            ("local_models", "true"),
        ];
        for (k, v) in cases {
            let (c, bad) = Config::from_json_report(&["{\"", k, "\": ", v, "}"].concat()).unwrap();
            assert_eq!(bad.len(), 1, "{k} = {v}: {bad:?}");
            assert!(bad[0].starts_with(k), "{bad:?}");
            assert_eq!(c, Config::default(), "{k} = {v} gives the default");
        }
        let nested: &[(&str, &str, &str)] = &[
            ("local_models", "ollama_port", "0"),
            ("local_models", "ollama_port", "65536"),
            ("local_models", "comfyui_port", "-1"),
            ("local_models", "enabled", "\"on\""),
            ("orphans", "after_seconds", "59"),
            ("orphans", "after_seconds", "86401"),
            ("lock_slots", "count", "0"),
            ("lock_slots", "count", "17"),
            ("lock_slots", "note", "\"a\\nb\""),
            ("lock_slots", "note", "\"\""),
            ("minute_log", "days", "0"),
            ("minute_log", "days", "91"),
        ];
        for (o, k, v) in nested {
            let (c, bad) = Config::from_json_report(&["{\"", o, "\": {\"", k, "\": ", v, "}}"].concat()).unwrap();
            assert_eq!(bad.len(), 1, "{o}.{k} = {v}: {bad:?}");
            assert_eq!(c, Config::default());
        }
        let long = format!("{{\"lock_slots\": {{\"note\": {}}}}}", json::string(&"n".repeat(NOTE_MAX + 1)));
        assert_eq!(Config::from_json_report(&long).unwrap().1.len(), 1, "note over 200 characters");
        let ok = format!("{{\"lock_slots\": {{\"note\": {}}}}}", json::string(&"n".repeat(NOTE_MAX)));
        assert!(Config::from_json_report(&ok).unwrap().1.is_empty());
        assert_eq!(Config::from_json("[1]"), None);
        assert_eq!(Config::from_json("\u{FEFF}{\"away_after_minutes\": 7}").unwrap().away_after_minutes, 7, "BOM");
    }

    #[test]
    fn vram_threshold_from_card_or_mb() {
        assert_eq!(vram_threshold(8 << 30, 85, None), 7_301_444_403, "85 % of 8 GiB");
        assert_eq!(vram_threshold(8 << 30, 85, Some(6800)), 6800 << 20, "vram_warn_mb wins over the percent");
        assert_eq!(vram_threshold(0, 85, None), 0, "unknown card size: no warning");
        assert_eq!(vram_threshold(0, 85, Some(6800)), 6800 << 20);
        let c = Config::from_json("{\"vram_warn_mb\": 6800}").unwrap();
        assert_eq!(c.settings(12 << 30).vram_threshold_bytes, 6800 << 20);
        assert_eq!(Config::default().settings(0).vram_threshold_bytes, 0, "card 0 B turns the warning off");
    }

    #[test]
    fn unknown_keys_stay_also_inside_known_objects() {
        let d = test_dir("config-unknown");
        let p = d.join(CONFIG_FILE);
        std::fs::write(
            &p,
            "{\"mine\": [1, 2], \"local_models\": {\"enabled\": false, \"my_note\": \"keep\", \"odd\": \"\\u0001 a \\ud83d\\ude00\"}, \
             \"big\": 12345678901234567890, \"away_after_minutes\": 9}",
        )
        .unwrap();
        let mut s = Store::load(Some(p.clone()));
        assert_eq!((s.loaded, s.config.away_after_minutes), (Loaded::Ok, 9));
        s.config.local_models.enabled = true;
        s.save().unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("\"big\": 12345678901234567890"), "a big integer is not rounded: {text}");
        let j = json::parse(&text).unwrap();
        assert_eq!(j.get("mine").arr().len(), 2);
        assert_eq!(j.get("local_models").get("my_note").s(), Some("keep"));
        assert_eq!(j.get("local_models").get("odd").s(), Some("\u{1} a \u{1F600}"), "control character and surrogate pair");
        assert!(j.get("local_models").get("enabled").as_bool());
        let J::Obj(keys) = &j else { panic!("object expected") };
        assert_eq!(keys[0].0, "mine", "order of the file is kept");
        assert!(std::fs::read_dir(&d).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp")), "no temporary file left");
    }

    /// A script folder that matches almost every command line ("/", "c:") is refused with a bad line, so a config from
    /// elsewhere cannot quietly turn every node.exe or python.exe into an orphan that End may stop.
    #[test]
    fn script_dirs_must_name_a_folder() {
        let t = r#"{"orphans": {"script_dirs": ["/", "c:", "c:/", "C:\\", "/a/", "//", "/ab/", "agents/", "/My-Agents/", "D:\\Work\\Scripts\\"]}}"#;
        let (c, bad) = Config::from_json_report(t).unwrap();
        assert_eq!(c.orphans.script_dirs, ["/my-agents/", "d:/work/scripts/"], "only real folder fragments stay: {bad:?}");
        assert_eq!(bad.iter().filter(|b| b.starts_with("orphans.script_dirs:")).count(), 8, "{bad:?}");
        assert!(script_dir_ok("/work/scripts/") && script_dir_ok("/my tools v2.0/"));
        let d = test_dir("config-script-dirs");
        let p = d.join(CONFIG_FILE);
        std::fs::write(&p, r#"{"orphans": {"script_dirs": ["/my-agents/", "/"]}}"#).unwrap();
        let (lines, ok) = check_report(&p);
        assert!(!ok && lines.iter().any(|l| l.contains("script_dirs=1") && l.contains("/my-agents/")), "{lines:?}");
    }

    /// A config saved with a byte order mark (common with Windows editors and PowerShell) keeps its unknown keys.
    #[test]
    fn a_file_with_a_bom_keeps_unknown_keys() {
        let d = test_dir("config-bom");
        let p = d.join(CONFIG_FILE);
        std::fs::write(&p, "\u{FEFF}{\"mine\": 1, \"away_after_minutes\": 9}").unwrap();
        let mut s = Store::load(Some(p.clone()));
        assert_eq!((s.loaded, s.config.away_after_minutes), (Loaded::Ok, 9));
        s.config.away_after_minutes = 10;
        s.save().unwrap();
        let j = json::parse(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(j.get("mine").n(), Some(1.0), "the unknown key stays");
        assert_eq!(j.get("away_after_minutes").n(), Some(10.0));
    }

    #[test]
    fn three_corrupt_files_in_a_row_keep_all_copies() {
        let d = test_dir("config-corrupt");
        let p = d.join(CONFIG_FILE);
        for (i, bad) in ["{\"away_after_minutes\": 3", "[1]", "\u{0}x"].iter().enumerate() {
            std::fs::write(&p, bad).unwrap();
            let s = Store::load(Some(p.clone()));
            assert_eq!((s.loaded, &s.config), (Loaded::Corrupt, &Config::default()), "corrupt {i}");
            assert!(!p.exists());
        }
        assert_eq!(std::fs::read_to_string(d.join("config.corrupt.json")).unwrap(), "{\"away_after_minutes\": 3");
        assert_eq!(std::fs::read_to_string(d.join("config.corrupt.1.json")).unwrap(), "[1]");
        assert_eq!(std::fs::read_to_string(d.join("config.corrupt.2.json")).unwrap(), "\u{0}x");
    }

    #[test]
    fn locked_file_is_never_overwritten() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = test_dir("config-locked");
        let p = d.join(CONFIG_FILE);
        std::fs::write(&p, "{\"away_after_minutes\": 9}").unwrap();
        let hold = std::fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();
        let mut s = Store::load(Some(p.clone()));
        assert_eq!((s.loaded, s.config.away_after_minutes), (Loaded::Error, 5), "defaults in memory only");
        assert_eq!(s.save(), Err(SaveError::NotLoaded));
        drop(hold);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "{\"away_after_minutes\": 9}");
    }

    #[test]
    fn change_outside_the_app_is_not_overwritten() {
        let d = test_dir("config-outside");
        let p = d.join(CONFIG_FILE);
        let mut s = Store::load(Some(p.clone()));
        assert_eq!(s.loaded, Loaded::New);
        s.config.away_after_minutes = 7;
        s.save().unwrap();
        std::fs::write(&p, "{\"away_after_minutes\": 30}").unwrap();
        s.config.away_after_minutes = 8;
        assert_eq!(s.save(), Err(SaveError::ChangedOutside));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "{\"away_after_minutes\": 30}", "the outside change stays");
        let mut s2 = Store::load(Some(p.clone()));
        s2.config.game_mode_auto = false;
        s2.save().unwrap();
        assert_eq!(Store::load(Some(p)).config.away_after_minutes, 30, "after loading again saving works");
    }

    #[test]
    fn no_folder_writes_nothing() {
        assert_eq!(default_dir_from(None, None), None);
        assert_eq!(default_dir_from(Some("".into()), Some("".into())), None);
        assert_eq!(default_dir_from(None, Some(r"C:\Home".into())), Some(PathBuf::from(r"C:\Home\AppData\Roaming\yieldwren")));
        assert_eq!(default_dir_from(Some(r"C:\Roam".into()), Some(r"C:\Home".into())), Some(PathBuf::from(r"C:\Roam\yieldwren")));
        let mut s = Store::load(None);
        assert_eq!(s.config, Config::default());
        assert_eq!(s.save(), Err(SaveError::NoFolder));
        assert_eq!(s.dir(), None);
    }

    #[test]
    fn data_dir_ends_with_app_name() {
        // YIELDWREN_DIR is set by the test runner; the default folder is checked through the pure function.
        let d = default_dir_from(Some(r"C:\Roam".into()), None).unwrap();
        assert!(d.ends_with("yieldwren"));
        assert_eq!(APP_DIR, "yieldwren");
    }

    #[test]
    fn relative_config_path_is_made_absolute() {
        let rel = Path::new("some-folder").join("my.json");
        let abs = std::path::absolute(&rel).unwrap();
        assert!(abs.is_absolute());
        assert!(abs.ends_with(&rel));
        assert_eq!(abs.parent().unwrap(), std::env::current_dir().unwrap().join("some-folder"));
    }

    #[test]
    fn settings_window_writes_only_its_keys() {
        let mut c = Config { vram_warn_mb: Some(6800), refuse_if_window_class: vec!["X".into()], ..Config::default() };
        let mut s = c.settings(8 << 30);
        s.idle_minutes = 99;
        s.game_auto = false;
        s.local_models = true;
        s.language = "xx".into();
        s.seconds_at_pc = 11;
        s.vram_threshold_bytes = 1;
        c.apply_settings(&s);
        assert_eq!(c.away_after_minutes, 60, "clamped");
        assert!(!c.game_mode_auto && c.local_models.enabled);
        assert_eq!(c.language, "auto", "an unknown language is ignored");
        assert_eq!((c.present_seconds, c.vram_warn_mb), (120, Some(6800)), "keys outside the window stay");
        assert_eq!(c.refuse_if_window_class, vec!["X".to_string()]);
    }

    #[test]
    fn check_report_lists_bad_items_and_rule_problems() {
        let d = test_dir("config-check");
        let p = d.join(CONFIG_FILE);
        std::fs::write(&p, "{\"away_after_minutes\": 0, \"rules_file\": \"r.json\"}").unwrap();
        std::fs::write(d.join("r.json"), r#"{"version":1,"groups":[{"id":"g"}],"rules":[{"group":"nobody"}]}"#).unwrap();
        let (lines, ok) = check_report(&p);
        assert!(!ok);
        assert!(lines.iter().any(|l| l.starts_with("  bad: away_after_minutes")), "{lines:?}");
        assert!(lines.iter().any(|l| l.starts_with("  problem: rule")), "{lines:?}");
        std::fs::write(&p, "{}").unwrap();
        let (lines, ok) = check_report(&p);
        assert!(ok, "{lines:?}");
        assert!(lines.iter().any(|l| l.starts_with("rules: built in")), "no rules.json next to it: built-in rules");
        std::fs::write(&p, "[1]").unwrap();
        assert!(!check_report(&p).1);
        assert!(p.exists(), "the check never renames a corrupt file");
    }

    /// Only a file that does not exist means the defaults: a folder in its place or a file over the size limit is an error,
    /// never "not found, defaults are used".
    #[test]
    fn check_report_other_read_errors_are_errors() {
        let d = test_dir("config-check-errors");
        let big = d.join("big.json");
        std::fs::write(&big, vec![b' '; crate::json::MAX_BYTES + 1]).unwrap();
        let (lines, ok) = check_report(&big);
        assert!(!ok && lines.iter().any(|l| l.starts_with("error: cannot read the file")), "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains("not found")), "{lines:?}");
        let folder = d.join("folder.json");
        std::fs::create_dir_all(&folder).unwrap();
        let (lines, ok) = check_report(&folder);
        assert!(!ok && lines.iter().any(|l| l.starts_with("error: cannot read the file")), "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains("not found")), "{lines:?}");
    }

    /// The rules workflow from the README: export rules.json next to a config.json that does not exist yet, then
    /// `--check-config` (with or without a file name). The defaults are used and rules.json is checked.
    #[test]
    fn check_report_without_a_config_checks_the_rules_next_to_it() {
        let d = test_dir("config-check-missing");
        let p = d.join(CONFIG_FILE);
        let (lines, ok) = check_report(&p);
        assert!(ok, "{lines:?}");
        assert!(lines.iter().any(|l| l == "config.json not found, defaults are used"), "{lines:?}");
        assert!(lines.iter().any(|l| l.starts_with("rules: built in")), "{lines:?}");
        std::fs::write(d.join("rules.json"), crate::engine::rules::BUILTIN).unwrap();
        let (lines, ok) = check_report(&p);
        assert!(ok, "{lines:?}");
        assert!(lines.iter().any(|l| l.starts_with("rules: ") && l.contains("rules.json")), "the exported rules are read: {lines:?}");
        std::fs::write(d.join("rules.json"), r#"{"version":1,"groups":[{"id":"g"}],"rules":[{"group":"nobody"}]}"#).unwrap();
        let (lines, ok) = check_report(&p);
        assert!(!ok && lines.iter().any(|l| l.starts_with("  problem: rule")), "a broken rules.json is still reported: {lines:?}");
        let (lines, _) = check_report(&d.join("my.json"));
        assert!(lines.iter().any(|l| l == "my.json not found, defaults are used"), "the line names the given file: {lines:?}");
        assert!(!p.exists() && !d.join("my.json").exists(), "the check creates nothing");
    }

    #[test]
    fn read_only_load_never_touches_the_file() {
        let d = test_dir("config-read-only");
        let p = d.join(CONFIG_FILE);
        std::fs::write(&p, "{\"away_after_minutes\": 3").unwrap();
        assert_eq!(read_only(Some(&p)), Config::default());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "{\"away_after_minutes\": 3", "a corrupt file stays as it is");
        std::fs::write(&p, "{\"away_after_minutes\": 3}").unwrap();
        assert_eq!(read_only(Some(&p)).away_after_minutes, 3);
        assert_eq!(read_only(None), Config::default());
    }

    #[test]
    fn first_save_creates_the_file_with_all_keys() {
        let d = test_dir("config-first");
        let p = d.join("sub").join(CONFIG_FILE);
        let mut s = Store::load(Some(p.clone()));
        assert_eq!(s.loaded, Loaded::New);
        s.save().unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        let (c, bad) = Config::from_json_report(&text).unwrap();
        assert!(bad.is_empty() && c == Config::default());
        for k in ["\"version\": 1", "\"local_models\"", "\"lock_slots\"", "\"minute_log\"", "\"refuse_if_window_class\": []"] {
            assert!(text.contains(k), "{k}");
        }
        s.save().unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), text, "saving twice gives the same file");
    }

    #[test]
    fn rules_and_minute_log_paths() {
        let dir = Path::new(r"C:\data");
        assert_eq!(Config::default().rules_path(dir), dir.join("rules.json"));
        let c = Config { rules_file: Some("other.json".into()), ..Config::default() };
        assert_eq!(c.rules_path(dir), dir.join("other.json"));
        assert_eq!(Config::default().minute_log_dir(dir), None, "off by default");
        let c = Config { minute_log: MinuteLogConfig { enabled: true, dir: None, days: 7 }, ..Config::default() };
        assert_eq!(c.minute_log_dir(dir), Some(dir.join("minute-log")));
    }

    /// Network paths and `..` are refused in every path of the config (a bad line, the default is used), so a config from
    /// elsewhere cannot point the minute log (which deletes old files) or the slots at another folder or computer.
    #[test]
    fn network_paths_and_parent_dirs_are_refused() {
        for bad in [r"\\server\share\logs", "//server/share/logs", r"\\?\UNC\server\share", r"..\..\..", r"logs\..\..\x", "../x"] {
            let v = json::string(bad);
            for t in [
                format!("{{\"minute_log\": {{\"enabled\": true, \"dir\": {v}}}}}"),
                format!("{{\"lock_slots\": {{\"dir\": {v}}}}}"),
                format!("{{\"rules_file\": {v}}}"),
            ] {
                let (c, report) = Config::from_json_report(&t).unwrap_or_else(|| panic!("{t}"));
                assert!(report.iter().any(|b| b.contains("network path or a path with ..")), "{t}: {report:?}");
                assert!(c.minute_log.dir.is_none() && c.lock_slots.dir.is_none() && c.rules_file.is_none(), "{t}");
            }
        }
        for good in [r"D:\logs\yieldwren", "minute-log", r"\\?\D:\logs"] {
            let t = format!("{{\"minute_log\": {{\"enabled\": true, \"dir\": {}}}}}", json::string(good));
            let (c, report) = Config::from_json_report(&t).unwrap();
            assert!(report.is_empty() && c.minute_log.dir.is_some(), "{good}: {report:?}");
        }
        assert!(is_network_path(r"\\nas\media") && is_network_path("//nas/media") && is_network_path(r"\\.\pipe\x"));
        assert!(!is_network_path(r"\\?\C:\x") && !is_network_path(r"C:\x") && !is_network_path("x"));
    }

    /// --check-config tells whether the slots folder exists (yieldwren never creates it, a missing folder means no slots).
    #[test]
    fn check_report_says_whether_the_slots_folder_exists() {
        let d = test_dir("config-check-slots");
        std::fs::create_dir_all(d.join("locks")).unwrap();
        let p = d.join("c.json");
        std::fs::write(&p, "{\"lock_slots\": {\"dir\": \"locks\"}}").unwrap();
        let (out, _) = check_report(&p);
        assert!(out.iter().any(|l| l.starts_with("lock_slots: on (")), "{out:?}");
        std::fs::write(&p, "{\"lock_slots\": {\"dir\": \"missing\"}}").unwrap();
        let (out, _) = check_report(&p);
        assert!(out.iter().any(|l| l.starts_with("lock_slots: off, the folder does not exist")), "{out:?}");
    }

    /// A file over the limit is refused without being read whole.
    #[test]
    fn big_files_are_not_read() {
        let d = test_dir("config-big");
        let p = d.join(CONFIG_FILE);
        std::fs::write(&p, vec![b' '; crate::json::MAX_BYTES + 10]).unwrap();
        assert!(crate::json::read_limited(&p, crate::json::MAX_BYTES).is_err());
        assert_eq!(read_only(Some(&p)), Config::default());
        let slot = d.join("slot-1.lock");
        std::fs::write(&slot, format!("12 1765000000 {}", "x".repeat(5000))).unwrap();
        assert_eq!(crate::engine::lock_slots::read_file(&slot), None, "a huge slot file is not a slot");
        std::fs::write(&slot, "12 1765000000 note").unwrap();
        assert_eq!(crate::engine::lock_slots::read_file(&slot).map(|x| x.0), Some(12));
    }
}
