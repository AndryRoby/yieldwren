// Contract between the engine and the window, written first so both could be built in parallel.
// The engine runs in its own thread, after each measurement it writes a new Snapshot and calls notify (the window posts itself WM_APP).
// The window never changes processes itself; it sends a Command to the engine. All writes to processes are done by the single engine thread
// (no two threads change the same process). This contract changes only by adding fields, never by renaming.

pub use crate::i18n::{Lang, Msg};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The user is away: AI runs at full speed, nothing is lowered.
    Away,
    /// The user is at the PC: AI groups get lower priority (processor, disk, GPU).
    Present,
    /// A full screen game (automatic or manual): allowed groups paused, local model freed.
    Game,
}

/// Group icon in the panel (the `icon` key of a group in the rules: you, system, agent, batch, server, image, model,
/// render, emulator, build, media, orphans, other).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupIcon {
    You,
    Media,
    Agent,
    Batch,
    Server,
    Image,
    Model,
    Render,
    Emulator,
    Build,
    System,
    Other,
    /// Orphaned processes; End only on click.
    Orphans,
}

/// A name in both window languages (built-in groups from i18n, own groups from the rules file).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Name {
    pub en: String,
    pub sk: String,
}

impl Name {
    pub fn new(en: &str, sk: &str) -> Name {
        Name { en: en.into(), sk: sk.into() }
    }
    /// The same text in both languages (exe names, labels).
    pub fn same(t: &str) -> Name {
        Name::new(t, t)
    }
    pub fn get(&self, lang: Lang) -> &str {
        match lang {
            Lang::En => &self.en,
            Lang::Sk => &self.sk,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GroupRow {
    /// Stable ID from the rules (e.g. "renders").
    pub id: String,
    /// Name shown to the user (e.g. "Local models").
    pub name: Name,
    /// Subtitle from the engine without words of a language: exe names or labels (e.g. "ffmpeg", "firefox, code").
    pub subtitle: String,
    /// > 0: the subtitle is one exe name and the group has this many processes ("node, 3 processes", worded by the window).
    pub subtitle_count: u32,
    pub icon: GroupIcon,
    /// AI group (its priority may be lowered while the user is at the PC).
    pub ai: bool,
    /// Has the Pause and Resume button (at least one of its processes is on the list allowed to pause).
    pub can_pause: bool,
    /// Local model: instead of pausing it can be freed from memory (Ollama keep_alive 0).
    pub can_free: bool,
    pub paused_flag: bool,
    pub freed: bool,
    /// Has lowered priority right now.
    pub lowered_flag: bool,
    /// Percent of the whole processor (0 to 100, like Task Manager).
    pub processor: f32,
    /// GPU percent (0 to 100, maximum over engine types like Task Manager).
    pub gpu: f32,
    pub ram_bytes: u64,
    pub vram_bytes: u64,
    pub process_count: u32,
    /// The Orphans group has an End button (only on the user's click).
    pub can_end: bool,
    /// (pid, creation time) of the processes End would end right now; the window keeps the list from the first click and
    /// the engine ends only those (a process that appeared between the two clicks is not ended).
    pub end_ids: Vec<(u32, u64)>,
    /// A process under the slot of a running agent job is never paused (the Pause button is disabled).
    pub under_slot_holder: bool,
    /// The group yields to media streaming even while the user is away (`yield_to_streaming`); named in the header sentence.
    pub yields_to_streaming: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Minutes without input after which the user "left" and AI runs at full speed (default 5).
    pub idle_minutes: u32,
    /// Seconds since the last input during which the user is "at the PC" (default 120).
    pub seconds_at_pc: u32,
    /// Game mode turns on by itself for a full screen game (default yes).
    pub game_auto: bool,
    /// Start with Windows (default no; the Startup shortcut is made by the window or the installer).
    pub start_with_windows: bool,
    /// Effective VRAM warning threshold in bytes (from `vram_warn_mb`, or `vram_warn_percent` of the largest graphics card).
    /// 0 = the card size is unknown and the warning is off. It is a warning, not a protection against a crash.
    pub vram_threshold_bytes: u64,
    /// Language setting: "auto", "en" or "sk".
    pub language: String,
    /// The one time offer "Start with Windows?" was answered (yes or not now).
    pub start_offer_answered: bool,
    /// Local models integration (Free VRAM through Ollama and ComfyUI on 127.0.0.1); off = no network at all.
    pub local_models: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            idle_minutes: 5,
            seconds_at_pc: 120,
            game_auto: true,
            start_with_windows: false,
            vram_threshold_bytes: 0,
            language: "auto".into(),
            start_offer_answered: false,
            local_models: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    /// Grows with each measurement; the window draws only a newer one.
    pub version: u64,
    pub mode: Mode,
    /// Game mode turned on manually in the panel.
    pub game_manual: bool,
    /// VRAM warning (used above the threshold); the icon is red regardless of the mode.
    pub vram_warning: bool,
    pub vram_used: u64,
    pub vram_total: u64,
    /// Name of the group that took VRAM last (for the warning).
    pub vram_last: Option<Name>,
    /// Seconds since the last input.
    pub idle_s: u32,
    /// The engine finished and restored everything (the last snapshot before the window closes).
    pub closing: bool,
    /// Observe mode: the engine measures and decides but never changes anything (the panel shows a banner).
    pub observe: bool,
    /// Sorted by load; paused and freed at the end.
    pub groups: Vec<GroupRow>,
    pub config: Settings,
    /// Measuring or write error for the user (e.g. corrupt rules, defaults were used); worded by the window.
    pub error: Option<Msg>,
    /// Number of lock slots (slot-N.lock in the locks folder) that yieldwren holds during a game.
    pub taken_slots: u32,
    /// An ErsatzTV or Jellyfin transfer (HLS) is running; groups with yield_to_streaming are lowered even while the user is away.
    pub media_transfer: bool,
    /// Whole PC for the last minute (at most 60 points, oldest first), percent 0 to 100.
    pub whole_pc: WholePc,
    /// Exe name of the foreground window that is not responding (IsHungAppWindow), otherwise None.
    pub hung_window: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WholePc {
    pub processor: Vec<f32>,
    pub gpu: Vec<f32>,
    pub ram: Vec<f32>,
    pub ram_total: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Turn manual game mode on or off.
    GameMode(bool),
    /// Pause the allowed processes of a group (by id).
    Pause(String),
    Resume(String),
    /// Free GPU memory: Ollama keep_alive 0 and ComfyUI POST /free.
    FreeVram,
    /// End processes of the Orphans group (only on the user's click): the (pid, creation time) list the user saw at the first
    /// click. None only from the scripted test mode (every orphan that may be ended now).
    End(String, Option<Vec<(u32, u64)>>),
    /// Panel open (measuring once a second) or closed (once every 2 s).
    PanelOpen(bool),
    SaveSettings(Settings),
    /// Quit: the engine restores all priorities, resumes the paused ones and ends the thread.
    Quit,
}

/// Link between the window and the engine (or the demo source for snapshots).
#[derive(Clone)]
pub struct Link {
    pub snapshot: Arc<Mutex<Snapshot>>,
    pub commands: Sender<Command>,
}
