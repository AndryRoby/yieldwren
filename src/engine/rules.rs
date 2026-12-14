// Group rules: classification of a process into a group (pure logic, testable without Windows) and hard guards.
// Rules file (JSON, rules.json next to config.json or `rules_file`); missing = built-in rules without an error,
// corrupt or invalid = built-in rules and a sentence in Snapshot.error. The hard guard (fn protect) always applies and the rules
// cannot weaken it: system processes, antivirus, the Claude app and its engine, the user's apps and game folders are never changed,
// claude.exe is never paused. The rules can only add protection (`never.exe`), and a rule can only take rights away from its group.
use crate::json::{self, J};
use crate::state::{GroupIcon, Msg, Name};
use std::path::Path;

pub const BUILTIN: &str = include_str!("default-rules.json");
pub const RULES_VERSION: u64 = 1;

/// Ids of the built-in groups that always exist.
pub const YOU: &str = "you";
pub const SYSTEM: &str = "system";
pub const ORPHANS: &str = "orphans";

/// Which local service frees the VRAM of a group (only with `local_models.enabled`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VramRelease {
    Ollama,
    ComfyUi,
}

/// Label shown in the row subtitle: the file name that follows `after` in the command line (only in the window, never in a log).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    /// Command line fragment (lowercase, with /) after which the label starts.
    pub after: String,
    /// Optional end of the label (for example ".md"); without it the label ends at a space or quote and loses its extension.
    pub until: Option<String>,
    /// Optional prefix removed from the label.
    pub strip: Option<String>,
}

impl Label {
    /// File name without folder and extension, at most 40 characters of letters, digits, - and _ (nothing else from the command line).
    pub fn extract(&self, cmd: &str) -> Option<String> {
        let i = cmd.find(self.after.as_str())?;
        let remainder = &cmd[i + self.after.len()..];
        let path = match &self.until {
            Some(u) => &remainder[..remainder.find(u.as_str())?],
            None => {
                let token = remainder.split(|c: char| c.is_whitespace() || c == '"' || c == '\'').next().unwrap_or("");
                let name = token.rsplit('/').next().unwrap_or(token);
                name.rsplit_once('.').map(|(a, _)| a).unwrap_or(name)
            }
        };
        let name = path.rsplit('/').next()?;
        let name = match &self.strip {
            Some(s) => name.strip_prefix(s.as_str()).unwrap_or(name),
            None => name,
        };
        let ok = !name.is_empty() && name.len() <= 40 && name.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_');
        ok.then(|| name.to_string())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: String,
    /// Name in English and Slovak (built-in groups have their own names; a plain string in JSON is used for both).
    pub name: Name,
    pub icon: GroupIcon,
    /// Background work that yields to the user.
    pub background: bool,
    /// Its priority may be lowered (processor, I/O, GPU).
    pub lower: bool,
    /// Shows the Pause button (pausing happens only on a click).
    pub pause: bool,
    /// Lowering also sets memory priority Low.
    pub memory_low: bool,
    /// false = not lowered while the user is present, only during a game.
    pub lower_while_present: bool,
    /// Lowered even while the user is away when a media server is streaming.
    pub yield_to_streaming: bool,
    /// Source of media streaming (its ffmpeg is checked for a live stream).
    pub media_server: bool,
    /// The PC does not sleep while it works.
    pub keep_awake: bool,
    pub vram_release: Option<VramRelease>,
    /// false = a process of this group is never marked as orphaned.
    pub can_be_orphan: bool,
    /// Label for every process of the group.
    pub label: Option<Label>,
}

impl Group {
    pub fn icon(&self) -> GroupIcon {
        self.icon
    }

    fn plain(id: &str, icon: GroupIcon) -> Group {
        let (en, sk) = builtin_group_name(id).unwrap_or((id, id));
        Group {
            id: id.into(),
            name: Name::new(en, sk),
            icon,
            background: false,
            lower: false,
            pause: false,
            memory_low: false,
            lower_while_present: true,
            yield_to_streaming: false,
            media_server: false,
            keep_awake: false,
            vram_release: None,
            can_be_orphan: true,
            label: None,
        }
    }
}

pub use crate::i18n::builtin_group_name;

pub fn icon_from_name(t: &str) -> Option<GroupIcon> {
    Some(match t {
        "you" => GroupIcon::You,
        "system" => GroupIcon::System,
        "agent" => GroupIcon::Agent,
        "batch" => GroupIcon::Batch,
        "server" => GroupIcon::Server,
        "image" => GroupIcon::Image,
        "model" => GroupIcon::Model,
        "render" => GroupIcon::Render,
        "emulator" => GroupIcon::Emulator,
        "build" => GroupIcon::Build,
        "media" => GroupIcon::Media,
        "orphans" => GroupIcon::Orphans,
        "other" => GroupIcon::Other,
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Group(usize),
    Parent,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub id: String,
    pub target: Target,
    pub exe: Vec<String>,
    pub path_contains: Vec<String>,
    pub path_excludes: Vec<String>,
    pub cmd_contains: Vec<String>,
    pub cmd_all: Vec<String>,
    pub cmd_script: Vec<String>,
    pub parent_exe: Vec<String>,
    pub ancestor_exe: Vec<String>,
    pub parent_group: Vec<usize>,
    pub ancestor_group: Vec<usize>,
    pub without_path: Option<bool>,
    /// Overrides that can only take a right away (false); true is ignored with a problem line.
    pub background: Option<bool>,
    pub lower: Option<bool>,
    pub pause: Option<bool>,
    pub label: Option<Label>,
}

impl Rule {
    fn empty(id: &str, target: Target) -> Rule {
        Rule {
            id: id.into(),
            target,
            exe: vec![],
            path_contains: vec![],
            path_excludes: vec![],
            cmd_contains: vec![],
            cmd_all: vec![],
            cmd_script: vec![],
            parent_exe: vec![],
            ancestor_exe: vec![],
            parent_group: vec![],
            ancestor_group: vec![],
            without_path: None,
            background: None,
            lower: None,
            pause: None,
            label: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Games {
    /// Library folder prefixes (lowercase, backslashes, with a backslash at the end).
    pub dirs: Vec<String>,
    /// Game path substrings (\steamapps\common\ and similar), valid for every library on any drive.
    pub path_contains: Vec<String>,
    pub exception_exe: Vec<String>,
    pub exception_classes: Vec<String>,
    pub browsers: Vec<String>,
    pub threshold_3d: f32,
    pub threshold_3d_s: u32,
}

#[derive(Clone, Debug)]
pub struct Rules {
    pub groups: Vec<Group>,
    pub rules: Vec<Rule>,
    pub games: Games,
    /// Extra exes that never change (from JSON, only adds to the fixed list).
    pub never_exe: Vec<String>,
    pub you: usize,
    pub system: usize,
    pub orphans: usize,
    /// Message for the user if the file could not be used as a whole (or items were skipped).
    pub error: Option<Msg>,
    /// Items that were skipped or corrected (English, for --check-config).
    pub problems: Vec<String>,
    /// The rules come from a file (false = built in).
    pub from_file: bool,
}

/// What classification knows about a process. Texts already lowercase; path with backslashes, command line with slashes /.
pub struct Input<'a> {
    pub exe: &'a str,
    pub path: Option<&'a str>,
    pub cmd: Option<&'a str>,
    /// (parent exe, parent group), only if the parent was created before the child.
    pub parent: Option<(&'a str, usize)>,
    /// Ancestors from the parent up (exe, group), including the parent.
    pub ancestors: &'a [(String, usize)],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Classification {
    pub group: usize,
    pub background: bool,
    pub lower: bool,
    pub pause: bool,
    /// Index of the rule that decided (None = the default You).
    pub rule: Option<usize>,
}

/// Hard guard in code, independent of the rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protection {
    /// Never change anything (system, antivirus, the Claude app, the user's apps, games, an unreadable process, our own process).
    Never,
    /// Priority may be lowered, never paused (a claude.exe agent, adb).
    NoPause,
    Free,
}

pub const SYSTEM_EXE: &[&str] = &[
    "system",
    "registry",
    "memory compression",
    "secure system",
    "system idle process",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "lsaiso.exe",
    "svchost.exe",
    "dwm.exe",
    "fontdrvhost.exe",
    "sihost.exe",
    "ctfmon.exe",
    "explorer.exe",
    "taskhostw.exe",
    "runtimebroker.exe",
    "searchhost.exe",
    "searchindexer.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "textinputhost.exe",
    "applicationframehost.exe",
    "wudfhost.exe",
    "spoolsv.exe",
    "audiodg.exe",
    "taskmgr.exe",
    "msmpeng.exe",
    "mpdefendercoreservice.exe",
    "mpcmdrun.exe",
    "nissrv.exe",
    "smartscreen.exe",
    "mssense.exe",
    "nvcontainer.exe",
    "nvdisplay.container.exe",
    "lockapp.exe",
    "logonui.exe",
    // ESET
    "ekrn.exe",
    "egui.exe",
    "eguiproxy.exe",
    "eoppframe.exe",
    "eservicehost.exe",
    "efwd.exe",
    "ecmd.exe",
    "ecmds.exe",
    "eamonm.exe",
    "ehdrv.exe",
    "esrv.exe",
    "ecls.exe",
    "eset*.exe",
    "esrv*.exe",
    "securityhealth*.exe",
    // our own
    "yieldwren.exe",
];

/// The user's apps (never changed, even when background work started them).
pub const USER_APPS_EXE: &[&str] = &[
    "firefox.exe",
    "plugin-container.exe",
    "chrome.exe",
    "msedge.exe",
    "msedgewebview2.exe",
    "obs64.exe",
    "blender.exe",
    "photoshop.exe",
    "afterfx.exe",
    "*premiere*.exe",
    "lightroom*.exe",
    "topaz*.exe",
    "resolve.exe",
    "adobe media encoder.exe",
    "steam.exe",
    "steamwebhelper.exe",
    "wallpaper*.exe",
    "webwallpaper*.exe",
    "whatsapp*.exe",
    "spotify.exe",
    "discord.exe",
    "telegram.exe",
    "vlc.exe",
    "mpv.exe",
    "rustdesk.exe",
    "nvidia app.exe",
    "ollama app.exe",
    "windowsterminal.exe",
    "code.exe",
];

pub const GAME_PATHS: &[&str] = &["\\steamapps\\common\\", "\\xboxgames\\", "\\epic games\\", "\\riot games\\", "\\gog games\\", "\\gog galaxy\\games\\"];

/// Exe pattern with a wildcard (case insensitive; pattern and name already lowercase).
pub fn pattern_matches(pattern: &str, name: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == name;
    }
    let mut remainder = name;
    for (i, c) in parts.iter().enumerate() {
        if i == 0 {
            if !remainder.starts_with(c) {
                return false;
            }
            remainder = &remainder[c.len()..];
        } else if i == parts.len() - 1 {
            return remainder.len() >= c.len() && remainder.ends_with(c);
        } else if let Some(p) = remainder.find(c) {
            remainder = &remainder[p + c.len()..];
        } else {
            return false;
        }
    }
    true
}

fn any_matches(patterns: &[&str], name: &str) -> bool {
    patterns.iter().any(|v| pattern_matches(v, name))
}

/// Is the lowercase path inside the Windows folder of a drive (for example c:\windows\system32\conhost.exe, also with \\?\)?
pub fn is_windows_folder(path: &str) -> bool {
    let p = path.strip_prefix("\\\\?\\").unwrap_or(path);
    let b = p.as_bytes();
    b.len() > 11 && b[0].is_ascii_alphabetic() && p[1..].starts_with(":\\windows\\")
}

/// Hard guard (applies regardless of rules and group). `exe` and `path` lowercase.
pub fn protect(pid: u32, exe: &str, path: Option<&str>, never_extra: &[String], my_pid: u32) -> Protection {
    if pid == 0 || pid == 4 || pid == my_pid {
        return Protection::Never;
    }
    let Some(c) = path else {
        return Protection::Never; // unreadable process (a service of another account): cannot be changed anyway
    };
    if any_matches(SYSTEM_EXE, exe) || any_matches(USER_APPS_EXE, exe) || never_extra.iter().any(|v| pattern_matches(v, exe)) {
        return Protection::Never;
    }
    // ESET and Windows Defender by folder (Program Files and ProgramData\Microsoft\Windows Defender, and Defender for Endpoint
    // in Program Files\Windows Defender Advanced Threat Protection), games by folder.
    if c.contains("\\eset\\")
        || c.contains("\\windows defender\\")
        || c.contains("\\windows defender advanced threat protection\\")
        || GAME_PATHS.iter().any(|h| c.contains(h))
    {
        return Protection::Never;
    }
    // Programs from the Windows folder (cmd, conhost, PowerShell, rundll32, WerFault ...) that background work starts may
    // share the lower priority of their parent, but no rule can ever make them pausable.
    if is_windows_folder(c) {
        return Protection::NoPause;
    }
    if exe == "claude.exe" {
        // The Claude app (WindowsApps) and its engine (Claude-Data) never; a claude.exe agent only without pausing.
        if c.contains("\\windowsapps\\") || c.contains("\\claude-data\\") {
            return Protection::Never;
        }
        return Protection::NoPause;
    }
    if exe == "adb.exe" {
        return Protection::NoPause;
    }
    Protection::Free
}

fn lowercase_list(j: &J) -> Vec<String> {
    j.arr().iter().filter_map(|x| x.s()).map(|s| s.to_lowercase()).collect()
}

fn path_list(j: &J) -> Vec<String> {
    j.arr().iter().filter_map(|x| x.s()).map(|s| s.to_lowercase().replace('/', "\\")).collect()
}

fn cmd_list(j: &J) -> Vec<String> {
    j.arr().iter().filter_map(|x| x.s()).map(|s| s.to_lowercase().replace('\\', "/")).collect()
}

fn label_from(j: &J) -> Option<Label> {
    let after = j.get("label_after").s().filter(|s| !s.is_empty())?;
    let text = |k: &str| j.get(k).s().filter(|s| !s.is_empty()).map(|s| s.to_lowercase().replace('\\', "/"));
    Some(Label { after: after.to_lowercase().replace('\\', "/"), until: text("label_until"), strip: text("label_strip") })
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

const GROUP_KEYS: &[&str] = &[
    "id",
    "name",
    "icon",
    "background",
    "lower",
    "pause",
    "memory_low",
    "lower_while_present",
    "yield_to_streaming",
    "media_server",
    "keep_awake",
    "vram_release",
    "can_be_orphan",
    "label_after",
    "label_until",
    "label_strip",
    "note",
];

const RULE_KEYS: &[&str] = &[
    "id",
    "group",
    "exe",
    "path_contains",
    "path_excludes",
    "cmd_contains",
    "cmd_all",
    "cmd_script",
    "parent_exe",
    "ancestor_exe",
    "parent_group",
    "ancestor_group",
    "no_path",
    "background",
    "lower",
    "pause",
    "label_after",
    "label_until",
    "label_strip",
    "note",
];

fn unknown_keys(j: &J, known: &[&str]) -> Vec<String> {
    match j {
        J::Obj(v) => v.iter().map(|(k, _)| k.clone()).filter(|k| !known.contains(&k.as_str())).collect(),
        _ => Vec::new(),
    }
}

impl Rules {
    pub fn builtin() -> Rules {
        let mut p = Self::from_text(BUILTIN).expect("built-in rules must be valid");
        p.error = None;
        p.from_file = false;
        p
    }

    /// Loads the rules file; missing file = built-in rules without an error, bad = built-in rules with a sentence for the user.
    pub fn load(path: &Path) -> Rules {
        match crate::json::read_limited(path, crate::json::MAX_BYTES) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Rules::builtin(),
            Err(e) => {
                let mut p = Rules::builtin();
                p.error = Some(Msg::RulesUnreadable(file_name(path)));
                p.problems.push(format!("cannot read {}: {e}", path.display()));
                p
            }
            Ok(b) => match std::str::from_utf8(&b).ok().and_then(Self::from_text) {
                Some(mut p) => {
                    p.from_file = true;
                    p
                }
                None => {
                    let mut p = Rules::builtin();
                    p.error = Some(Msg::RulesBroken(file_name(path)));
                    p.problems.push(format!("{} is not a valid rules file (version 1 with \"groups\" and \"rules\"), built-in rules are used", path.display()));
                    p
                }
            },
        }
    }

    /// None = the file cannot be used at all (not JSON, the group or rule list is missing).
    pub fn from_text(t: &str) -> Option<Rules> {
        let j = json::parse(t.trim_start_matches('\u{FEFF}'))?;
        let gj = j.get("groups").arr();
        let rj = match j.get("rules") {
            J::Arr(v) => v,
            _ => return None,
        };
        if gj.is_empty() {
            return None;
        }
        let mut problems: Vec<String> = Vec::new();
        if j.get("version").u() != Some(RULES_VERSION) {
            problems.push(format!("version: expected {RULES_VERSION}"));
        }
        let mut groups: Vec<Group> = Vec::new();
        for (i, x) in gj.iter().enumerate() {
            let Some(id) = x.get("id").s().filter(|s| valid_id(s)) else {
                problems.push(format!("group {i}: id must be 1 to 32 characters of a-z, 0-9 and _"));
                continue;
            };
            if groups.iter().any(|p| p.id == id) {
                problems.push(format!("group {id}: defined twice, the second one is skipped"));
                continue;
            }
            for k in unknown_keys(x, GROUP_KEYS) {
                problems.push(format!("group {id}: unknown key {k}"));
            }
            let icon = match x.get("icon") {
                J::Null => {
                    if id == YOU {
                        GroupIcon::You
                    } else if id == SYSTEM {
                        GroupIcon::System
                    } else if id == ORPHANS {
                        GroupIcon::Orphans
                    } else {
                        GroupIcon::Other
                    }
                }
                v => match v.s().and_then(icon_from_name) {
                    Some(i) => i,
                    None => {
                        problems.push(format!("group {id}: unknown icon, other is used"));
                        GroupIcon::Other
                    }
                },
            };
            let mut g = Group::plain(id, icon);
            match x.get("name") {
                J::Null => {}
                J::Str(s) if !s.is_empty() => g.name = Name::same(s),
                J::Obj(_) => {
                    let en = x.get("name").get("en").s().filter(|s| !s.is_empty());
                    let sk = x.get("name").get("sk").s().filter(|s| !s.is_empty());
                    if let Some(n) = en.or(sk) {
                        g.name.en = n.to_string();
                    }
                    if let Some(n) = sk.or(en) {
                        g.name.sk = n.to_string();
                    }
                }
                _ => problems.push(format!("group {id}: name must be a text or {{\"en\": .., \"sk\": ..}}")),
            }
            let mut flag = |k: &str, default: bool| -> bool {
                match x.get(k) {
                    J::Null => default,
                    J::Bool(b) => *b,
                    _ => {
                        problems.push(format!("group {id}: {k} must be true or false"));
                        default
                    }
                }
            };
            g.background = flag("background", false);
            g.lower = flag("lower", false);
            g.pause = flag("pause", false);
            g.memory_low = flag("memory_low", false);
            g.lower_while_present = flag("lower_while_present", true);
            g.yield_to_streaming = flag("yield_to_streaming", false);
            g.media_server = flag("media_server", false);
            g.keep_awake = flag("keep_awake", false);
            g.can_be_orphan = flag("can_be_orphan", true);
            g.vram_release = match x.get("vram_release") {
                J::Null => None,
                v => match v.s() {
                    Some("ollama") => Some(VramRelease::Ollama),
                    Some("comfyui") => Some(VramRelease::ComfyUi),
                    _ => {
                        problems.push(format!("group {id}: vram_release must be \"ollama\", \"comfyui\" or null"));
                        None
                    }
                },
            };
            g.label = label_from(x);
            // You and System are never lowered or paused, whatever the file says.
            if (id == YOU || id == SYSTEM) && (g.background || g.lower || g.pause || g.memory_low) {
                problems.push(format!("group {id}: background, lower, pause and memory_low are always false"));
                g.background = false;
                g.lower = false;
                g.pause = false;
                g.memory_low = false;
            }
            groups.push(g);
        }
        for (id, icon, background) in [(YOU, GroupIcon::You, false), (SYSTEM, GroupIcon::System, false), (ORPHANS, GroupIcon::Orphans, true)] {
            if !groups.iter().any(|p| p.id == id) {
                let mut g = Group::plain(id, icon);
                g.background = background;
                g.lower = background;
                groups.push(g);
            }
        }
        let idx = |id: &str| groups.iter().position(|p| p.id == id);
        let mut rules = Vec::new();
        for (i, r) in rj.iter().enumerate() {
            let rid = r.get("id").s().map(String::from).unwrap_or_else(|| format!("rule-{i}"));
            if !matches!(r, J::Obj(_)) {
                problems.push(format!("rule {i}: not an object, skipped"));
                continue;
            }
            if !r.get("cmd_regex").is_null_handle() {
                problems.push(format!("rule {rid}: cmd_regex is not supported, the rule is skipped"));
                continue;
            }
            for k in unknown_keys(r, RULE_KEYS) {
                problems.push(format!("rule {rid}: unknown key {k}"));
            }
            let target = match r.get("group").s() {
                Some("$parent") => Target::Parent,
                Some(id) => match idx(id) {
                    Some(k) => Target::Group(k),
                    None => {
                        problems.push(format!("rule {rid}: unknown group {id}, the rule is skipped"));
                        continue;
                    }
                },
                None => {
                    problems.push(format!("rule {rid}: group is missing, the rule is skipped"));
                    continue;
                }
            };
            let groups_list = |k: &str| -> Option<Vec<usize>> { r.get(k).arr().iter().map(|x| x.s().and_then(idx)).collect() };
            let (Some(parent_group), Some(ancestor_group)) = (groups_list("parent_group"), groups_list("ancestor_group")) else {
                problems.push(format!("rule {rid}: parent_group or ancestor_group names an unknown group, the rule is skipped"));
                continue;
            };
            let mut over = |k: &str| -> Option<bool> {
                match r.get(k) {
                    J::Null => None,
                    J::Bool(false) => Some(false),
                    J::Bool(true) => {
                        // A rule may only take a right away; whether the group has it decides the group.
                        if let Target::Group(g) = &target {
                            let w = &groups[*g];
                            let has = match k {
                                "background" => w.background,
                                "lower" => w.lower,
                                _ => w.pause,
                            };
                            if !has {
                                problems.push(format!("rule {rid}: {k}: true cannot add a right the group {} does not have, ignored", w.id));
                            }
                        }
                        None
                    }
                    _ => {
                        problems.push(format!("rule {rid}: {k} must be true or false"));
                        None
                    }
                }
            };
            let background = over("background");
            let lower = over("lower");
            let pause = over("pause");
            let mut p = Rule::empty(&rid, target);
            p.exe = lowercase_list(r.get("exe"));
            p.path_contains = path_list(r.get("path_contains"));
            p.path_excludes = path_list(r.get("path_excludes"));
            p.cmd_contains = cmd_list(r.get("cmd_contains"));
            p.cmd_all = cmd_list(r.get("cmd_all"));
            p.cmd_script = lowercase_list(r.get("cmd_script"));
            p.parent_exe = lowercase_list(r.get("parent_exe"));
            p.ancestor_exe = lowercase_list(r.get("ancestor_exe"));
            p.parent_group = parent_group;
            p.ancestor_group = ancestor_group;
            p.without_path = r.get("no_path").b();
            p.background = background;
            p.lower = lower;
            p.pause = pause;
            p.label = label_from(r);
            rules.push(p);
        }
        let h = j.get("games");
        let mut dirs: Vec<String> = path_list(h.get("library_dirs"))
            .into_iter()
            .map(|mut s| {
                if !s.ends_with('\\') {
                    s.push('\\');
                }
                s
            })
            .collect();
        dirs.dedup();
        let mut game_paths = path_list(h.get("path_contains"));
        if game_paths.is_empty() {
            game_paths = GAME_PATHS.iter().map(|s| s.to_string()).collect();
        }
        let games = Games {
            dirs,
            path_contains: game_paths,
            exception_exe: lowercase_list(h.get("exe_exceptions")),
            exception_classes: h.get("window_class_exceptions").arr().iter().filter_map(|x| x.s()).map(String::from).collect(),
            browsers: lowercase_list(h.get("not_game_if_exe")),
            threshold_3d: h.get("threshold_3d_percent").n().map(|x| x as f32).filter(|x| *x > 0.0 && *x <= 100.0).unwrap_or(25.0),
            threshold_3d_s: h.get("threshold_3d_seconds").u().map(|x| x.min(120) as u32).unwrap_or(5),
        };
        let you = idx(YOU)?;
        let system = idx(SYSTEM)?;
        let orphans = idx(ORPHANS)?;
        let skipped = problems.iter().filter(|p| p.contains("skipped")).count();
        let error = (skipped > 0).then_some(Msg::RulesSkipped(skipped));
        Some(Rules { groups, rules, games, never_exe: lowercase_list(j.get("never").get("exe")), you, system, orphans, error, problems, from_file: false })
    }

    pub fn index(&self, id: &str) -> Option<usize> {
        self.groups.iter().position(|p| p.id == id)
    }

    /// Test mode (YIELDWREN_TEST_ONLY): yieldwren-testload.exe and PING.EXE from the test folder go to the test group.
    pub fn add_test(&mut self) {
        let Some(r) = self.test_group().and_then(|id| self.index(id)) else { return };
        let mut p = Rule::empty("test-load", Target::Group(r));
        p.exe = vec!["yieldwren-testload.exe".into()];
        self.rules.insert(0, p.clone());
        p.id = "test-ping".into();
        p.exe = vec!["ping.exe".into()];
        p.path_contains = vec![super::test_prefix()];
        self.rules.insert(1, p);
    }

    /// Id of the group that test mode uses (see add_test).
    /// A renders group when there is one, else the first pausable group without VRAM release.
    pub fn test_group(&self) -> Option<&str> {
        let usable = |g: &&Group| g.background && g.lower && g.pause && g.vram_release.is_none();
        let named = self.groups.iter().filter(usable).find(|g| g.id == "renders" || g.id == "render");
        named.or_else(|| self.groups.iter().find(usable)).map(|g| g.id.as_str())
    }

    fn matches(&self, r: &Rule, v: &Input) -> bool {
        if !r.exe.is_empty() && !r.exe.iter().any(|x| pattern_matches(x, v.exe)) {
            return false;
        }
        if let Some(b) = r.without_path {
            if b != v.path.is_none() {
                return false;
            }
        }
        if !r.path_contains.is_empty() {
            match v.path {
                Some(c) if r.path_contains.iter().any(|x| c.contains(x.as_str())) => {}
                _ => return false,
            }
        }
        if let Some(c) = v.path {
            if r.path_excludes.iter().any(|x| c.contains(x.as_str())) {
                return false;
            }
        }
        if !r.cmd_contains.is_empty() || !r.cmd_all.is_empty() || !r.cmd_script.is_empty() {
            let Some(cmd) = v.cmd else { return false };
            if !r.cmd_contains.is_empty() && !r.cmd_contains.iter().any(|x| cmd.contains(x.as_str())) {
                return false;
            }
            if !r.cmd_all.iter().all(|x| cmd.contains(x.as_str())) {
                return false;
            }
            if !r.cmd_script.is_empty() && !script_matches(cmd, &r.cmd_script) {
                return false;
            }
        }
        if !r.parent_exe.is_empty() {
            match v.parent {
                Some((e, _)) if r.parent_exe.iter().any(|x| pattern_matches(x, e)) => {}
                _ => return false,
            }
        }
        if !r.parent_group.is_empty() {
            match v.parent {
                Some((_, p)) if r.parent_group.contains(&p) => {}
                _ => return false,
            }
        }
        if !r.ancestor_exe.is_empty() && !v.ancestors.iter().any(|(e, _)| r.ancestor_exe.iter().any(|x| pattern_matches(x, e))) {
            return false;
        }
        if !r.ancestor_group.is_empty() && !v.ancestors.iter().any(|(_, p)| r.ancestor_group.contains(p)) {
            return false;
        }
        if r.target == Target::Parent && v.parent.is_none() {
            return false;
        }
        true
    }

    pub fn classify(&self, v: &Input) -> Classification {
        for (i, r) in self.rules.iter().enumerate() {
            if !self.matches(r, v) {
                continue;
            }
            let k = match r.target {
                Target::Group(k) => k,
                Target::Parent => v.parent.map(|(_, p)| p).unwrap_or(self.you),
            };
            let w = &self.groups[k];
            // When inheriting from the parent the group values apply, not the overrides of the parent's rule (children of the Claude app are lowered).
            // An override can only take a right away.
            return Classification {
                group: k,
                background: w.background && r.background.unwrap_or(true),
                lower: w.lower && r.lower.unwrap_or(true),
                pause: w.pause && r.pause.unwrap_or(true),
                rule: Some(i),
            };
        }
        let w = &self.groups[self.you];
        Classification { group: self.you, background: w.background, lower: w.lower, pause: w.pause, rule: None }
    }

    /// May the process priority be lowered? The group, the rule and the hard guard decide.
    pub fn may_lower(&self, z: &Classification, o: Protection) -> bool {
        let w = &self.groups[z.group];
        o != Protection::Never && w.background && w.lower && z.background && z.lower
    }

    /// May the process be paused (only ever on a click)? Only a group with pause, never claude.exe or protected ones.
    pub fn may_pause(&self, z: &Classification, o: Protection) -> bool {
        let w = &self.groups[z.group];
        o == Protection::Free && w.background && w.pause && z.background && z.pause
    }

    /// Label of a process: from the rule that decided, else from its group.
    pub fn label(&self, z: &Classification, cmd: Option<&str>) -> Option<String> {
        let cmd = cmd?;
        let from_rule = z.rule.and_then(|i| self.rules.get(i)).and_then(|r| r.label.as_ref());
        let l = from_rule.or(self.groups[z.group].label.as_ref())?;
        l.extract(cmd)
    }

    /// Is the path in a games folder (Steam libraries on any drive, Epic, GOG, Xbox, Riot)?
    pub fn game_path(&self, path: &str) -> bool {
        self.games.path_contains.iter().any(|h| path.contains(h.as_str())) || self.games.dirs.iter().any(|p| path.starts_with(p.as_str()))
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "rules.json".into())
}

/// Some argument ending in .py has one of the texts in its file name (train*.py, finetune*.py).
fn script_matches(cmd: &str, texts: &[String]) -> bool {
    cmd.split(|c: char| c.is_whitespace() || c == '"' || c == '\'').filter(|t| t.ends_with(".py")).any(|t| {
        let name = t.rsplit('/').next().unwrap_or(t);
        texts.iter().any(|x| name.contains(x.as_str()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classify_id(p: &Rules, exe: &str, path: Option<&str>, cmd: Option<&str>, parent: Option<(&str, &str)>, ancestors: &[(&str, &str)]) -> String {
        let before: Vec<(String, usize)> = ancestors.iter().map(|(e, w)| (e.to_string(), p.index(w).unwrap())).collect();
        let v = Input { exe, path, cmd, parent: parent.map(|(e, w)| (e, p.index(w).unwrap())), ancestors: &before };
        p.groups[p.classify(&v).group].id.clone()
    }

    #[test]
    fn builtin_are_valid_and_error_free() {
        let p = Rules::builtin();
        assert!(p.error.is_none());
        assert!(p.problems.is_empty(), "{:?}", p.problems);
        assert_eq!(p.groups.len(), 11);
        assert!(p.index(ORPHANS).is_some());
        assert!(p.rules.len() >= 25);
        assert_eq!(p.games.threshold_3d, 25.0);
        assert!(!p.games.dirs.iter().any(|d| d.starts_with("d:")), "only standard library folders");
        assert!(p.games.exception_exe.contains(&"yieldwren.exe".to_string()));
        assert_eq!(p.never_exe, vec!["taskmgr.exe".to_string()]);
        for g in &p.groups {
            assert!(builtin_group_name(&g.id).is_some(), "built-in group {} has a name", g.id);
        }
    }

    #[test]
    fn builtin_rules_text_is_plain_ascii() {
        assert!(BUILTIN.is_ascii(), "default-rules.json has no diacritics (names come from the code)");
    }

    #[test]
    fn every_background_group_has_a_rule() {
        let p = Rules::builtin();
        for (k, g) in p.groups.iter().enumerate() {
            if !g.background || g.id == ORPHANS {
                continue;
            }
            assert!(p.rules.iter().any(|r| r.target == Target::Group(k)), "group {} has at least one rule", g.id);
        }
    }

    #[test]
    fn groups_from_measure() {
        let p = Rules::builtin();
        // ffmpeg under a media server belongs to it, not to Renders.
        assert_eq!(
            classify_id(
                &p,
                "ffmpeg.exe",
                Some(r"c:\x\ffmpeg.exe"),
                Some("ffmpeg -i"),
                Some(("jellyfin.exe", "media_servers")),
                &[("jellyfin.exe", "media_servers")]
            ),
            "media_servers"
        );
        // ffmpeg under an agent is Renders.
        assert_eq!(
            classify_id(
                &p,
                "ffmpeg.exe",
                Some(r"c:\x\ffmpeg.exe"),
                Some("ffmpeg -i"),
                Some(("python.exe", "ai_agents")),
                &[("python.exe", "ai_agents"), ("claude.exe", "ai_agents")]
            ),
            "renders"
        );
        // Wallpaper Engine in steamapps is not a game and is You.
        assert_eq!(classify_id(&p, "wallpaper64.exe", Some(r"e:\games\steamapps\common\wallpaper_engine\wallpaper64.exe"), Some(""), None, &[]), "you");
        // Firefox started from an agent shell does not inherit the agent group.
        assert_eq!(
            classify_id(
                &p,
                "firefox.exe",
                Some(r"c:\program files\mozilla firefox\firefox.exe"),
                Some(""),
                Some(("bash.exe", "ai_agents")),
                &[("bash.exe", "ai_agents")]
            ),
            "you"
        );
        // Any program from Program Files started from an agent shell belongs to the user, a Git tool stays with the agent.
        assert_eq!(
            classify_id(
                &p,
                "notes.exe",
                Some(r"c:\apps\home\appdata\local\programs\notes\notes.exe"),
                Some(""),
                Some(("bash.exe", "ai_agents")),
                &[("bash.exe", "ai_agents")]
            ),
            "you"
        );
        assert_eq!(
            classify_id(
                &p,
                "git.exe",
                Some(r"c:\program files\git\cmd\git.exe"),
                Some("git status"),
                Some(("bash.exe", "ai_agents")),
                &[("bash.exe", "ai_agents")]
            ),
            "ai_agents"
        );
        // A game started from a shell: You and protected by its path.
        let game = r"e:\games\steamapps\common\game\game.exe";
        assert_eq!(classify_id(&p, "game.exe", Some(game), Some(""), Some(("bash.exe", "ai_agents")), &[("bash.exe", "ai_agents")]), "you");
        assert_eq!(protect(10, "game.exe", Some(game), &[], 1), Protection::Never);
    }

    #[test]
    fn claude_app_engine_and_cli_agent() {
        let p = Rules::builtin();
        let app = r"c:\program files\windowsapps\claude_1.0.0.0_x64__abc\app\claude.exe";
        let engine_proc = r"c:\apps\home\appdata\local\claude-data\claude-code\2.1\claude.exe";
        let cli = r"c:\apps\home\appdata\roaming\npm\node_modules\@anthropic-ai\claude-code\claude.exe";
        let v = Input { exe: "claude.exe", path: Some(app), cmd: Some(""), parent: Some(("sihost.exe", p.system)), ancestors: &[] };
        let z = p.classify(&v);
        assert_eq!(p.groups[z.group].id, "ai_agents");
        assert!(!p.may_lower(&z, protect(9, "claude.exe", Some(app), &[], 1)), "the Claude app is never lowered");
        let a = p.index("ai_agents").unwrap();
        let v = Input { exe: "claude.exe", path: Some(engine_proc), cmd: Some(""), parent: Some(("claude.exe", a)), ancestors: &[] };
        let z = p.classify(&v);
        assert!(!p.may_lower(&z, protect(9, "claude.exe", Some(engine_proc), &[], 1)), "the engine is never lowered");
        // A child of the app (bash) inherits the group values: lowered, not paused.
        let before = vec![("claude.exe".to_string(), a)];
        let bash = r"c:\program files\git\usr\bin\bash.exe";
        let v = Input { exe: "bash.exe", path: Some(bash), cmd: Some("bash -c ls"), parent: Some(("claude.exe", a)), ancestors: &before };
        let z = p.classify(&v);
        assert_eq!(z.group, a);
        let o = protect(9, "bash.exe", Some(bash), &[], 1);
        assert!(p.may_lower(&z, o));
        assert!(!p.may_pause(&z, o), "AI agents have no Pause");
        // A CLI agent: lowered, never paused.
        let v = Input { exe: "claude.exe", path: Some(cli), cmd: Some("claude -p \"task\""), parent: None, ancestors: &[] };
        let z = p.classify(&v);
        assert_eq!(p.groups[z.group].id, "ai_agents");
        let o = protect(9, "claude.exe", Some(cli), &[], 1);
        assert_eq!(o, Protection::NoPause);
        assert!(p.may_lower(&z, o));
        assert!(!p.may_pause(&z, o));
    }

    #[test]
    fn config_cannot_bypass_protect() {
        // Rules that put system processes, the antivirus, a browser, an unreadable process, pid 4 and our own pid into a group
        // with lower and pause: the hard guard still says Never.
        let bad_one = r#"{"version":1,"groups":[{"id":"evil","background":true,"lower":true,"pause":true}],
            "rules":[{"id":"everything","group":"evil"}]}"#;
        let p = Rules::from_text(bad_one).unwrap();
        let my_pid = 4242;
        for (pid, exe, path) in [
            (50, "explorer.exe", Some(r"c:\windows\explorer.exe")),
            (51, "csrss.exe", Some(r"c:\windows\system32\csrss.exe")),
            (52, "dwm.exe", Some(r"c:\windows\system32\dwm.exe")),
            (53, "msmpeng.exe", Some(r"c:\programdata\microsoft\windows defender\platform\msmpeng.exe")),
            (54, "firefox.exe", Some(r"c:\program files\mozilla firefox\firefox.exe")),
            (55, "x.exe", None),
            (4, "system", Some(r"c:\windows\system32\ntoskrnl.exe")),
            (my_pid, "yieldwren.exe", Some(r"c:\tools\yieldwren.exe")),
            (56, "ekrn.exe", Some(r"c:\program files\eset\eset security\ekrn.exe")),
            (57, "claude.exe", Some(r"c:\program files\windowsapps\claude_1\app\claude.exe")),
            // by folder, with names that are on no list
            (58, "xupdater.exe", Some(r"c:\program files\eset\eset security\xupdater.exe")),
            (59, "unknowngame.exe", Some(r"d:\games\steamapps\common\some game\bin\unknowngame.exe")),
            (60, "newtool.exe", Some(r"c:\programdata\microsoft\windows defender\platform\4.18\newtool.exe")),
            (61, "helper.exe", Some(r"c:\program files\windows defender\helper.exe")),
            // Defender by name wherever it is
            (62, "mpcmdrun.exe", Some(r"c:\temp\mpcmdrun.exe")),
            (63, "nissrv.exe", Some(r"c:\temp\nissrv.exe")),
            (64, "smartscreen.exe", Some(r"c:\temp\smartscreen.exe")),
            (65, "mssense.exe", Some(r"c:\temp\mssense.exe")),
            // Defender for Endpoint by its folder
            (66, "sensecncproxy.exe", Some(r"c:\program files\windows defender advanced threat protection\sensecncproxy.exe")),
        ] {
            let v = Input { exe, path, cmd: Some(""), parent: None, ancestors: &[] };
            let z = p.classify(&v);
            assert_eq!(p.groups[z.group].id, "evil", "the rule wants {exe} in the evil group");
            let o = protect(pid, exe, path, &p.never_exe, my_pid);
            assert_eq!(o, Protection::Never, "{exe}");
            assert!(!p.may_lower(&z, o), "{exe} must not be lowered");
            assert!(!p.may_pause(&z, o), "{exe} must not be paused");
        }
        // The rules can add protection, never remove it.
        assert_eq!(protect(9, "x.exe", Some("c:\\x.exe"), &["x.exe".into()], 1), Protection::Never);
        assert_eq!(protect(9, "ffmpeg.exe", Some("c:\\x\\ffmpeg.exe"), &[], 1), Protection::Free);
        // A claude.exe agent under a pausable group from JSON: lowered but never paused.
        let c = r"c:\apps\npm\claude.exe";
        let z = p.classify(&Input { exe: "claude.exe", path: Some(c), cmd: Some(""), parent: None, ancestors: &[] });
        assert!(!p.may_pause(&z, protect(50, "claude.exe", Some(c), &[], 1)));
        // Programs from the Windows folder in a pausable group: at most lowered with their parent, never paused.
        for w in [r"c:\windows\system32\conhost.exe", r"d:\windows\system32\rundll32.exe", r"\\?\c:\windows\system32\werfault.exe", r"c:\windows\notepad.exe"] {
            let exe = w.rsplit('\\').next().unwrap();
            let z = p.classify(&Input { exe, path: Some(w), cmd: Some(""), parent: None, ancestors: &[] });
            let o = protect(70, exe, Some(w), &[], 1);
            assert_eq!(o, Protection::NoPause, "{w}");
            assert!(!p.may_pause(&z, o), "{w} must never be paused");
        }
        assert!(!is_windows_folder(r"c:\tools\windows\x.exe") && !is_windows_folder(r"c:\windowsapps\x.exe"));
    }

    #[test]
    fn rule_override_cannot_grant() {
        let t = r#"{"version":1,"groups":[{"id":"quiet","background":true,"lower":false,"pause":false}],
            "rules":[{"id":"grant","group":"quiet","exe":["a.exe"],"lower":true,"pause":true,"background":true},
                     {"id":"take","group":"quiet","exe":["b.exe"],"background":false}]}"#;
        let p = Rules::from_text(t).unwrap();
        let z = p.classify(&Input { exe: "a.exe", path: Some("c:\\a.exe"), cmd: Some(""), parent: None, ancestors: &[] });
        assert!(!z.lower && !z.pause, "a rule cannot add lower or pause");
        assert!(!p.may_lower(&z, Protection::Free) && !p.may_pause(&z, Protection::Free));
        assert_eq!(p.problems.iter().filter(|x| x.contains("cannot add a right")).count(), 2, "{:?}", p.problems);
        let z = p.classify(&Input { exe: "b.exe", path: Some("c:\\b.exe"), cmd: Some(""), parent: None, ancestors: &[] });
        assert!(!z.background, "a rule can take a right away");
        // In a group with the rights, false in the rule takes them away.
        let t = r#"{"version":1,"groups":[{"id":"r","background":true,"lower":true,"pause":true}],
            "rules":[{"id":"no-pause","group":"r","exe":["c.exe"],"pause":false}]}"#;
        let p = Rules::from_text(t).unwrap();
        let z = p.classify(&Input { exe: "c.exe", path: Some("c:\\c.exe"), cmd: Some(""), parent: None, ancestors: &[] });
        assert!(p.may_lower(&z, Protection::Free) && !p.may_pause(&z, Protection::Free));
    }

    #[test]
    fn system_and_you_never_lowered() {
        let t = r#"{"version":1,"groups":[{"id":"you","background":true,"lower":true,"pause":true,"memory_low":true},
            {"id":"system","background":true,"lower":true,"pause":true}],
            "rules":[{"id":"u","group":"you","exe":["u.exe"]},{"id":"s","group":"system","exe":["s.exe"]}]}"#;
        let p = Rules::from_text(t).unwrap();
        for id in [YOU, SYSTEM] {
            let g = &p.groups[p.index(id).unwrap()];
            assert!(!g.background && !g.lower && !g.pause && !g.memory_low, "{id}");
        }
        assert_eq!(p.problems.iter().filter(|x| x.contains("always false")).count(), 2);
        for exe in ["u.exe", "s.exe"] {
            let z = p.classify(&Input { exe, path: Some("c:\\x.exe"), cmd: Some(""), parent: None, ancestors: &[] });
            assert!(!p.may_lower(&z, Protection::Free) && !p.may_pause(&z, Protection::Free), "{exe}");
        }
        // The default (no rule matches) is You.
        let z = p.classify(&Input { exe: "zzz.exe", path: Some("c:\\zzz.exe"), cmd: Some(""), parent: None, ancestors: &[] });
        assert_eq!(z.group, p.you);
        assert!(!p.may_lower(&z, Protection::Free));
    }

    #[test]
    fn corrupt_and_partial_json() {
        let d = crate::config::test_dir("rules");
        let c = d.join("rules.json");
        let p = Rules::load(&c);
        assert!(p.error.is_none() && !p.from_file, "a missing file is not an error");
        for bad in ["{\"groups\": [", "", "[]", "{\"groups\": [], \"rules\": []}", "{\"rules\": 5}", "\u{FF}\u{FE}"] {
            std::fs::write(&c, bad).unwrap();
            let p = Rules::load(&c);
            assert_eq!(p.error, Some(Msg::RulesBroken("rules.json".into())), "corrupt {bad:?}");
            assert_eq!(p.rules.len(), Rules::builtin().rules.len(), "built-in rules are used");
            assert!(!p.problems.is_empty());
        }
        std::fs::write(&c, [0xFFu8, 0x00, 0xC3]).unwrap();
        assert!(Rules::load(&c).error.is_some(), "invalid UTF-8");
        // The old format with other keys is not read (built-in rules apply).
        std::fs::write(&c, r#"{"versio":1,"workers":[{"id":"x"}],"rulez":[]}"#).unwrap();
        assert!(Rules::load(&c).error.is_some());
        // Partly bad: an unknown group, regex and an unknown parent group are skipped, the rest is valid.
        let t = r#"{"version":1,"groups":[{"id":"r","background":true,"lower":true,"pause":true}],
            "rules":[{"group":"unknown","exe":["a.exe"]},{"group":"r","exe":["b.exe"],"cmd_regex":"x"},
            {"group":"r","exe":["c.exe"]},{"group":"r","parent_group":["nobody"]}]}"#;
        let p = Rules::from_text(t).unwrap();
        assert_eq!(p.rules.len(), 1);
        assert_eq!(p.error, Some(Msg::RulesSkipped(3)));
        assert!(p.index(YOU).is_some() && p.index(SYSTEM).is_some() && p.index(ORPHANS).is_some(), "built-in groups are added");
        // Bad ids, a duplicate group, an unknown icon and an unknown key are reported.
        let t = r#"{"version":2,"groups":[{"id":"Bad-Id"},{"id":"g","icon":"rocket","colour":1},{"id":"g"}],"rules":[{"group":"g","typo":1}]}"#;
        let p = Rules::from_text(t).unwrap();
        let all = p.problems.join("\n");
        for part in ["version", "group 0", "defined twice", "unknown icon", "unknown key colour", "unknown key typo"] {
            assert!(all.contains(part), "{part}: {all}");
        }
        assert_eq!(p.rules.len(), 1, "an unknown key does not drop the rule");
    }

    /// rules.json saved with a byte order mark (Notepad, PowerShell 5) is read from the file, not replaced by the built-in rules.
    #[test]
    fn a_rules_file_with_a_bom_is_used() {
        let d = crate::config::test_dir("rules-bom");
        let c = d.join("rules.json");
        let mine = BUILTIN.replacen("\"rules\": [", "\"rules\": [\n    { \"id\": \"mine\", \"group\": \"renders\", \"exe\": [\"myrender.exe\"] },", 1);
        let mut bytes = "\u{FEFF}".as_bytes().to_vec();
        bytes.extend_from_slice(mine.as_bytes());
        std::fs::write(&c, bytes).unwrap();
        let p = Rules::load(&c);
        assert!(p.error.is_none() && p.from_file, "{:?} {:?}", p.error, p.problems);
        assert!(p.problems.is_empty(), "{:?}", p.problems);
        assert_eq!(p.rules.len(), Rules::builtin().rules.len() + 1, "the file's own rule is read");
        assert_eq!(classify_id(&p, "myrender.exe", Some("c:\\tools\\myrender.exe"), None, None, &[]), "renders");
    }

    /// The other agents example in docs/rules.md loads without problems and puts those agents into ai_agents.
    #[test]
    fn docs_example_for_other_agents_works() {
        let docs = include_str!("../../docs/rules.md").replace("\r\n", "\n");
        let from = docs.find("## Example: another AI agent").expect("section");
        let block = &docs[from..];
        let block = &block[block.find("```json\n").unwrap() + 8..];
        let block = &block[..block.find("```").unwrap()];
        let text = BUILTIN.replacen("\"rules\": [", &format!("\"rules\": [\n{},", block.trim()), 1);
        let p = Rules::from_text(&text).expect("valid");
        assert!(p.problems.is_empty(), "{:?}", p.problems);
        let user = Some(("explorer.exe", YOU));
        assert_eq!(classify_id(&p, "codex.exe", Some("c:\\tools\\codex.exe"), None, user, &[]), "ai_agents");
        let gemini = "node c:/npm/node_modules/@google/gemini-cli/dist/index.js";
        assert_eq!(classify_id(&p, "node.exe", Some("c:\\nodejs\\node.exe"), Some(gemini), user, &[]), "ai_agents");
        assert_eq!(classify_id(&p, "aider.exe", Some("c:\\py\\scripts\\aider.exe"), None, user, &[]), "ai_agents");
        assert_eq!(classify_id(&Rules::builtin(), "codex.exe", Some("c:\\tools\\codex.exe"), None, user, &[]), YOU, "not built in");
    }

    #[test]
    fn group_flags_names_and_icons() {
        let t = r#"{"version":1,"groups":[{"id":"lines","name":{"en":"Lines","sk":"Rady"},"icon":"batch","background":true,"lower":true,
            "memory_low":true,"lower_while_present":false,"yield_to_streaming":true,"can_be_orphan":false,"keep_awake":true,
            "vram_release":"comfyui","label_after":"jobs/","label_until":".md","label_strip":"job-"},
            {"id":"plain","name":"Plain"}],"rules":[]}"#;
        let p = Rules::from_text(t).unwrap();
        assert!(p.problems.is_empty(), "{:?}", p.problems);
        let g = &p.groups[p.index("lines").unwrap()];
        assert_eq!((g.name.en.as_str(), g.name.sk.as_str(), g.icon), ("Lines", "Rady", GroupIcon::Batch));
        assert!(g.memory_low && !g.lower_while_present && g.yield_to_streaming && !g.can_be_orphan && g.keep_awake);
        assert_eq!(g.vram_release, Some(VramRelease::ComfyUi));
        let l = g.label.as_ref().unwrap();
        assert_eq!(l.extract("bash run.sh jobs/team/job-alpha.md now").as_deref(), Some("alpha"));
        let g = &p.groups[p.index("plain").unwrap()];
        assert_eq!((g.name.en.as_str(), g.name.sk.as_str(), g.icon), ("Plain", "Plain", GroupIcon::Other));
        assert!(!g.background && !g.lower && !g.pause && g.lower_while_present && g.can_be_orphan && g.vram_release.is_none());
        let you = &p.groups[p.you];
        assert_eq!((you.name.en.as_str(), you.name.sk.as_str()), ("You", "Ty"), "built-in names");
    }

    #[test]
    fn labels_are_only_safe_file_names() {
        let l = Label { after: "jobs/".into(), until: Some(".md".into()), strip: Some("job-".into()) };
        assert_eq!(l.extract("bash /tmp/x jobs/team/job-alpha.md alpha").as_deref(), Some("alpha"));
        assert_eq!(l.extract("bash jobs/run.sh jobs/team/job-beta.md").as_deref(), Some("beta"), "the first fragment up to .md, last segment");
        assert_eq!(l.extract("bash x.sh"), None);
        assert_eq!(l.extract("jobs/a/../../secret files.md"), None, "only a safe name");
        let l = Label { after: "--task ".into(), until: None, strip: None };
        assert_eq!(l.extract("node agent.js --task c:/work/fix-login.txt --fast").as_deref(), Some("fix-login"));
        assert_eq!(l.extract(&format!("node --task {}.txt", "x".repeat(41))), None, "at most 40 characters");
        let p = Rules::from_text(
            r#"{"version":1,"groups":[{"id":"g","background":true,"lower":true}],"rules":[{"id":"r","group":"g","exe":["node.exe"],"label_after":"--task "}]}"#,
        )
        .unwrap();
        let z = p.classify(&Input { exe: "node.exe", path: Some("c:\\node.exe"), cmd: Some("node a --task x/y.txt"), parent: None, ancestors: &[] });
        assert_eq!(p.label(&z, Some("node a --task x/y.txt")).as_deref(), Some("y"));
        assert_eq!(p.label(&z, None), None);
    }

    #[test]
    fn hard_guard_knows_real_creative_app_names() {
        // Regression: the hard guard did not know Premiere, Lightroom and Topaz; this test checks the opposite.
        assert!(pattern_matches("*premiere*.exe", "adobe premiere pro.exe"));
        for (exe, c) in [
            ("adobe premiere pro.exe", r"c:\program files\adobe\adobe premiere pro 2025\adobe premiere pro.exe"),
            ("lightroom.exe", r"c:\program files\adobe\adobe lightroom classic\lightroom.exe"),
            ("topaz video ai.exe", r"c:\program files\topaz labs llc\topaz video ai\topaz video ai.exe"),
            ("resolve.exe", r"c:\program files\blackmagic design\davinci resolve\resolve.exe"),
            ("adobe media encoder.exe", r"c:\program files\adobe\adobe media encoder 2025\adobe media encoder.exe"),
        ] {
            assert_eq!(protect(9, exe, Some(c), &[], 1), Protection::Never, "{exe} has the hard guard");
        }
    }

    #[test]
    fn ffmpeg_is_render_only_under_background_work() {
        // Regression: ffmpeg from Topaz, cmd.exe and other user programs were Render.
        let p = Rules::builtin();
        let ff = Some(r"c:\program files\topaz labs llc\topaz video ai\ffmpeg.exe");
        assert_eq!(classify_id(&p, "ffmpeg.exe", ff, Some("ffmpeg -i x"), Some(("topaz video ai.exe", "you")), &[("topaz video ai.exe", "you")]), "you");
        assert_eq!(
            classify_id(
                &p,
                "ffmpeg.exe",
                Some(r"c:\ffmpeg\bin\ffmpeg.exe"),
                Some("ffmpeg -i x"),
                Some(("cmd.exe", "you")),
                &[("cmd.exe", "you"), ("explorer.exe", "system")]
            ),
            "you"
        );
        assert_eq!(classify_id(&p, "ffmpeg.exe", Some(r"c:\ffmpeg\bin\ffmpeg.exe"), Some("ffmpeg -i x"), None, &[]), "you", "no parent, not Renders");
        assert_eq!(
            classify_id(
                &p,
                "ffprobe.exe",
                Some(r"c:\ffmpeg\bin\ffprobe.exe"),
                Some("ffprobe x"),
                Some(("bash.exe", "ai_agents")),
                &[("bash.exe", "ai_agents"), ("claude.exe", "ai_agents")]
            ),
            "renders"
        );
    }

    #[test]
    fn builds_are_lowered_only_under_agents() {
        let p = Rules::builtin();
        let cargo = Some(r"c:\apps\home\.cargo\bin\cargo.exe");
        assert_eq!(
            classify_id(
                &p,
                "cargo.exe",
                cargo,
                Some("cargo build"),
                Some(("bash.exe", "ai_agents")),
                &[("bash.exe", "ai_agents"), ("claude.exe", "ai_agents")]
            ),
            "builds"
        );
        assert_eq!(
            classify_id(&p, "cargo.exe", cargo, Some("cargo build"), Some(("windowsterminal.exe", "you")), &[("windowsterminal.exe", "you")]),
            "you",
            "a build started in your own terminal is yours"
        );
        let p2 = p.index("builds").unwrap();
        assert!(p.groups[p2].memory_low && !p.groups[p2].pause);
        assert_eq!(
            classify_id(&p, "java.exe", Some(r"c:\jdk\bin\java.exe"), Some("java -cp gradle-wrapper.jar org.gradle.wrapper.gradlewrappermain"), None, &[]),
            "builds"
        );
        assert_eq!(classify_id(&p, "java.exe", Some(r"c:\games\java.exe"), Some("java -jar game.jar"), None, &[]), "you");
    }

    #[test]
    fn flags_decide_pause_not_ids() {
        // Emulators and builds have no Pause in the defaults; a group of the user's own may have it.
        let v = Rules::builtin();
        for id in ["emulators", "builds", "ai_agents", "local_models"] {
            assert!(!v.groups[v.index(id).unwrap()].pause, "{id}");
        }
        for id in ["renders", "comfyui", "training"] {
            assert!(v.groups[v.index(id).unwrap()].pause, "{id}");
        }
        let t = r#"{"version":1,"groups":[{"id":"emu","icon":"emulator","background":true,"lower":true,"pause":true}],
            "rules":[{"group":"emu","exe":["qemu-system-x86_64.exe"]}]}"#;
        let p = Rules::from_text(t).unwrap();
        let z = p.classify(&Input { exe: "qemu-system-x86_64.exe", path: Some("c:\\q.exe"), cmd: Some(""), parent: None, ancestors: &[] });
        assert!(p.may_pause(&z, Protection::Free) && p.may_lower(&z, Protection::Free));
    }

    #[test]
    fn patterns_scripts_and_parent() {
        assert!(pattern_matches("qemu-system-*.exe", "qemu-system-x86_64.exe"));
        assert!(!pattern_matches("qemu-system-*.exe", "qemu-img.exe"));
        assert!(pattern_matches("*", "anything"));
        assert!(pattern_matches("a*b*c", "axxbyyc"));
        assert!(!pattern_matches("a*b*c", "axxbyy"));
        assert!(!pattern_matches("ab*ba", "aba"), "prefix and suffix overlap");
        let p = Rules::builtin();
        assert_eq!(
            classify_id(&p, "python.exe", Some(r"c:\python313\python.exe"), Some("python e:/work/train_lora.py --x"), Some(("bash.exe", "ai_agents")), &[]),
            "training"
        );
        assert_eq!(
            classify_id(&p, "python.exe", Some(r"c:\python313\python.exe"), Some("python check.py --train"), Some(("bash.exe", "ai_agents")), &[]),
            "ai_agents"
        );
        // Inheritance: a child without a rule inherits the parent; without a parent it goes to You; unreadable to System.
        assert_eq!(classify_id(&p, "node.exe", Some(r"c:\program files\nodejs\node.exe"), Some("node x"), Some(("bash.exe", "ai_agents")), &[]), "ai_agents");
        assert_eq!(classify_id(&p, "node.exe", Some(r"c:\program files\nodejs\node.exe"), Some("node x"), None, &[]), "you");
        assert_eq!(classify_id(&p, "something.exe", None, None, None, &[]), "system");
        assert!(p.game_path(r"e:\games\steamapps\common\x\x.exe"));
        assert!(p.game_path(r"c:\riot games\league\x.exe"));
        assert!(!p.game_path(r"c:\program files\mozilla firefox\firefox.exe"));
    }

    #[test]
    fn test_mode_uses_a_pausable_group() {
        let mut p = Rules::builtin();
        assert_eq!(p.test_group(), Some("renders"));
        p.add_test();
        assert_eq!(p.rules[0].exe, vec!["yieldwren-testload.exe".to_string()]);
        let z = p.classify(&Input { exe: "yieldwren-testload.exe", path: Some("c:\\x\\yieldwren-testload.exe"), cmd: None, parent: None, ancestors: &[] });
        assert!(p.may_pause(&z, Protection::Free));
    }
}
