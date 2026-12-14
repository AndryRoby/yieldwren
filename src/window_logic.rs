// Pure panel logic (no Win32, with tests): icon toggle with a 300 ms guard, panel position above the taskbar,
// layout and height by the number of groups (with scrolling), settings layout, sorting by load, texts
// (state sentence, tip, game mode subtitle, numbers), icon choice by state and one notice per VRAM crossing.
// PanelToggle, panel_position and icon_size are shared with other small tools of the same family, tests included.
// Owned by the window.
use crate::draw::TrayState;
use crate::i18n::{join_list, minutes, text, tf, Lang, T};
use crate::state::{GroupRow, Mode, Snapshot};

// --- Toggling the panel by clicking the icon ---

/// A panel closed by focus loss less than this many ms ago: a click on the icon does not open it again (the same click
/// took its focus first).
pub const GUARD_MS: u64 = 300;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum IconClick {
    Show,
    Hide,
    Nothing,
}

/// Toggling the panel by clicking the tray icon.
#[derive(Debug, Default, Clone, Copy)]
pub struct PanelToggle {
    hidden_by_focus: Option<u64>,
    /// Time the button was pressed on the icon (WM_LBUTTONDOWN from the tray); the decision uses it, not the release.
    pressed: Option<u64>,
}

impl PanelToggle {
    /// Button pressed on the icon (slow click: the panel loses focus on press, not on release).
    pub fn press_event(&mut self, now_ms: u64) {
        self.pressed = Some(now_ms);
    }
    /// The panel lost focus; `was_visible` = the focus loss just hid it (it was not hidden before).
    pub fn focus_lost(&mut self, was_visible: bool, now_ms: u64) {
        if was_visible {
            self.hidden_by_focus = Some(now_ms);
        }
    }
    /// Click on the icon: visible hides, otherwise shows, except a click within 300 ms after a close by focus loss.
    pub fn click(&mut self, is_visible: bool, now_ms: u64) -> IconClick {
        let click_ms = match self.pressed.take() {
            Some(s) if s <= now_ms && now_ms - s <= 5_000 => s,
            _ => now_ms,
        };
        if is_visible {
            self.hidden_by_focus = None;
            return IconClick::Hide;
        }
        match self.hidden_by_focus.take() {
            Some(t) if click_ms.saturating_sub(t) < GUARD_MS => IconClick::Nothing,
            _ => IconClick::Show,
        }
    }
}

// --- Panel position ---

/// Rectangle (left, top, right, bottom edge) in physical pixels.
pub type Rect = (i32, i32, i32, i32);

fn inside(a: Rect, b: Rect) -> bool {
    a.0 < a.2 && a.1 < a.3 && a.0 >= b.0 && a.1 >= b.1 && a.2 <= b.2 && a.3 <= b.3
}

/// Position of a `w` x `h` panel by the taskbar: above the icon, the right edge of the panel at the right edge of the icon (never past the right
/// edge of the work area), `border` (12 px x scale) from the taskbar. If the icon is not on the taskbar (hidden under ^) or its
/// position cannot be found, the bottom right corner of the work area of the monitor with the taskbar.
pub fn panel_position(icon: Option<Rect>, tray: Option<Rect>, work: Rect, w: i32, h: i32, border: i32) -> (i32, i32) {
    let corner = (work.2 - border - w, work.3 - border - h);
    let (Some(i), Some(l)) = (icon, tray) else { return corner };
    if !inside(i, l) {
        return corner;
    }
    let (x, y) = if l.1 >= work.3 - 1 {
        (i.2 - w, l.1.min(work.3) - border - h)
    } else if l.3 <= work.1 + 1 {
        (i.2 - w, l.3.max(work.1) + border)
    } else if l.2 <= work.0 + 1 {
        (l.2.max(work.0) + border, i.3 - h)
    } else if l.0 >= work.2 - 1 {
        (l.0.min(work.2) - border - w, i.3 - h)
    } else {
        return corner;
    };
    (x.max(work.0 + border).min(corner.0), y.max(work.1 + border).min(corner.1))
}

/// Tray icon size (px) at the taskbar DPI, when GetSystemMetricsForDpi returns nothing.
pub fn icon_size(dpi: u32) -> i32 {
    ((16 * dpi.max(96)) as f32 / 96.0).round() as i32
}

// --- Panel layout (units px at 100 % DPI) ---

pub const PW: f32 = 380.0;
/// State header 13 to 73, Game mode field 83 to 135, line 143, groups section 152 to 180.
pub const HEADER_Y: f32 = 13.0;
pub const FIELD_Y: f32 = 83.0;
pub const FIELD_H: f32 = 52.0;
pub const LINE_Y: f32 = 143.0;
pub const SECTION_Y: f32 = 152.0;
pub const SECTION_H: f32 = 28.0;
pub const ROWS_Y: f32 = 180.0;
pub const ROW_H: f32 = 44.0;
pub const INDENT: f32 = 8.0;
pub const FOOTER_H: f32 = 48.0;
/// Height without rows: 13 + 60 + 10 + 52 + 17 + 28 + 8 + 48 + 1.
pub const BASE_H: f32 = 237.0;

/// Whole PC row at the top below the state: heading 77 to 93 (on the right the hung window tag), three
/// cells Processor, GPU, RAM with a value 95 to 111 and a graph for a minute 113 to 129. Everything below the header (the
/// Game mode field, the list, the footer) shifts by 54 px.
pub const WHOLE_PC_H: f32 = 54.0;
pub const WHOLE_PC_Y: f32 = 77.0;

/// Layout of the group list: `active_rows` rows, below them the "waiting while you play" section with `waiting_rows` rows.
/// The list scrolls by pixels; the header, the Game mode field, the Whole PC row and the footer stay.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub active_rows: usize,
    pub waiting_rows: usize,
    /// Height of the visible part of the list (px at 100 %).
    pub list_h: f32,
    /// Height of the fixed Whole PC row above the list (0 when the engine sent nothing).
    pub up: f32,
}

impl Layout {
    /// `max_h`: the largest panel height (work area minus 2 x 12).
    pub fn new(active_rows: usize, waiting_rows: usize, max_h: f32) -> Layout {
        Layout::with_upper(active_rows, waiting_rows, 0.0, max_h)
    }
    /// Like `new`, with a fixed row of height `up` above the list (the Whole PC row).
    pub fn with_upper(active_rows: usize, waiting_rows: usize, up: f32, max_h: f32) -> Layout {
        let mut r = Layout { active_rows, waiting_rows, list_h: 0.0, up };
        let content = r.content_h();
        r.list_h = content.min((max_h - BASE_H - up).max(ROW_H)).max(0.0);
        r
    }
    /// y of the first list row in the panel.
    pub fn rows_y(&self) -> f32 {
        ROWS_Y + self.up
    }
    /// Height of the whole list (rows and the "waiting while you play" heading).
    pub fn content_h(&self) -> f32 {
        ROW_H * (self.active_rows + self.waiting_rows) as f32 + if self.waiting_rows > 0 { SECTION_H } else { 0.0 }
    }
    /// y of the "waiting while you play" heading in the list content (from the start of the rows, without scrolling).
    pub fn waiting_section_y(&self) -> f32 {
        ROW_H * self.active_rows as f32
    }
    /// y of row `i` (active 0.., then waiting) in the list content.
    pub fn row_y(&self, i: usize) -> f32 {
        let y = ROW_H * i as f32;
        if i >= self.active_rows && self.waiting_rows > 0 {
            y + SECTION_H
        } else {
            y
        }
    }
    pub fn footer_y(&self) -> f32 {
        self.rows_y() + self.list_h + INDENT
    }
    pub fn height(&self) -> f32 {
        self.footer_y() + FOOTER_H + 1.0
    }
    pub fn scrolling(&self) -> bool {
        self.content_h() > self.list_h + 0.5
    }
    pub fn max_scroll(&self) -> f32 {
        (self.content_h() - self.list_h).max(0.0)
    }
    /// Index of the row under panel point `y` at scroll `shift` (None above, below the list or on the section heading).
    pub fn row_at(&self, y: f32, shift: f32) -> Option<usize> {
        let r0 = self.rows_y();
        if y < r0 || y >= r0 + self.list_h {
            return None;
        }
        let v = y - r0 + shift;
        let n = self.active_rows + self.waiting_rows;
        (0..n).find(|&i| v >= self.row_y(i) && v < self.row_y(i) + ROW_H)
    }
}

/// List scroll after a wheel turn: one notch = one row, clamped to the range.
pub fn wheel_scroll(shift: f32, notches: i32, max: f32) -> f32 {
    (shift - notches as f32 * ROW_H).clamp(0.0, max.max(0.0))
}

// --- Settings layout ---

pub const SETTINGS_HEADER_H: f32 = 36.0;
/// Settings rows: away minutes, game mode by itself, start with Windows, local models, language.
pub const SETTINGS_ROWS: usize = 5;

/// Settings rows: (subtitle text height in lines); a row has at least 60 px, padding 8 at top and bottom.
pub fn settings_row_height(subtitle_rows: usize) -> f32 {
    (8.0 + 18.0 + 16.0 * subtitle_rows as f32 + 8.0).max(60.0)
}

/// Heights of settings rows and of the lock row by the number of subtitle lines; returns (row y, lock y, footer y).
pub fn settings_layout(subtitles: &[usize], lock_rows: usize) -> (Vec<f32>, f32, f32) {
    let mut y = HEADER_Y + SETTINGS_HEADER_H;
    let mut ys = Vec::with_capacity(subtitles.len());
    for &p in subtitles {
        ys.push(y);
        y += settings_row_height(p) + 1.0;
    }
    let lock_y = y;
    y += 12.0 + 16.0 * lock_rows as f32 + 12.0;
    (ys, lock_y, y)
}

/// Range of the minutes dial and its step.
pub const MINUTES_MIN: u32 = 1;
pub const MINUTES_MAX: u32 = 60;

pub fn change_minutes(m: u32, step: i32) -> u32 {
    (m as i64 + step as i64).clamp(MINUTES_MIN as i64, MINUTES_MAX as i64) as u32
}

/// Language choices in the settings row (segments Auto, EN, SK) and the config value of each.
pub const LANGUAGE_CHOICES: [&str; 3] = ["auto", "en", "sk"];

/// Index of the selected language segment (anything unknown = Auto).
pub fn language_index(setting: &str) -> usize {
    LANGUAGE_CHOICES.iter().position(|c| *c == setting).unwrap_or(0)
}

/// Subtitle of the language row: the full name of the choice.
pub fn language_subtitle(setting: &str, lang: Lang) -> &'static str {
    text(
        lang,
        match language_index(setting) {
            1 => T::LangEn,
            2 => T::LangSk,
            _ => T::LangAuto,
        },
    )
}

// --- Start with Windows offer (first start) ---

/// Offer box below the header: 77 to 173; everything below it shifts by OFFER_SHIFT.
pub const OFFER_Y: f32 = 77.0;
pub const OFFER_H: f32 = 96.0;
pub const OFFER_SHIFT: f32 = 106.0;

/// The one time offer shows until it is answered (yes or not now) and never when start with Windows is on already.
pub fn show_offer(s: &Snapshot) -> bool {
    !s.config.start_offer_answered && !s.config.start_with_windows && !s.closing && !s.observe
}

/// Height of the fixed part between the header and the Game mode field (offer and Whole PC row).
pub fn upper_height(s: &Snapshot) -> f32 {
    (if show_offer(s) { OFFER_SHIFT } else { 0.0 }) + if show_whole_pc(s) { WHOLE_PC_H } else { 0.0 }
}

// --- Sorting and numbers ---

pub const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// Window language of a snapshot (the language setting; "auto" follows Windows).
pub fn lang(s: &Snapshot) -> Lang {
    crate::i18n::resolve(&s.config.language)
}

/// Group load: max(processor %, GPU %, RAM / total RAM x 100).
pub fn load_score(p: &GroupRow, ram_total: u64) -> f32 {
    let ram = if ram_total > 0 { (p.ram_bytes as f64 / ram_total as f64 * 100.0) as f32 } else { 0.0 };
    p.processor.max(p.gpu).max(ram)
}

/// Belongs to the bottom section: a manually paused or freed model always, in a game also an AI group at the lowest
/// priority (in a game nothing pauses by itself, AI goes to the lowest priority).
pub fn pending(p: &GroupRow, game: bool) -> bool {
    p.paused_flag || p.freed || (game && p.ai && p.lowered_flag && !p.can_end)
}

/// Heading of the bottom section: in a game "waits while you play", otherwise only manually paused ones.
pub fn waiting_heading(game: bool, lang: Lang) -> &'static str {
    text(lang, if game { T::WaitsWhilePlaying } else { T::PausedTitle })
}

/// Row order: active by load descending (on a tie by id), then the waiting ones the same way.
/// Returns (indexes of active, indexes of waiting).
pub fn sort_groups(pr: &[GroupRow], ram_total: u64, game: bool) -> (Vec<usize>, Vec<usize>) {
    let mut a: Vec<usize> = (0..pr.len()).filter(|&i| !pending(&pr[i], game)).collect();
    let mut c: Vec<usize> = (0..pr.len()).filter(|&i| pending(&pr[i], game)).collect();
    let ord = |x: &usize, y: &usize| {
        load_score(&pr[*y], ram_total).partial_cmp(&load_score(&pr[*x], ram_total)).unwrap_or(std::cmp::Ordering::Equal).then_with(|| pr[*x].id.cmp(&pr[*y].id))
    };
    a.sort_by(ord);
    // among waiting first those running at the lowest priority, then paused and freed
    let stalled = |i: &usize| pr[*i].paused_flag || pr[*i].freed;
    c.sort_by(|x, y| stalled(x).cmp(&stalled(y)).then_with(|| ord(x, y)));
    (a, c)
}

/// While the cursor is over the panel the order stays: the old order by id, new ones at the end of their section,
/// vanished ones drop out. A group that moved between active and waiting moves at once.
pub fn order_with_freeze(old_values: &[String], pr: &[GroupRow], fresh: (Vec<usize>, Vec<usize>)) -> (Vec<usize>, Vec<usize>) {
    let reorder = |bucket: Vec<usize>| {
        let mut v: Vec<usize> = old_values.iter().filter_map(|id| bucket.iter().copied().find(|&i| &pr[i].id == id)).collect();
        for i in bucket {
            if !v.contains(&i) {
                v.push(i);
            }
        }
        v
    };
    (reorder(fresh.0), reorder(fresh.1))
}

/// "27%" or "27 %": whole percent.
pub fn text_percent(v: f32, lang: Lang) -> String {
    crate::i18n::percent(lang, v)
}

/// "37.2 GB" or "37,2 GB": one decimal place (GB like Task Manager, 1024^3 B).
pub fn text_gb(b: u64, lang: Lang) -> String {
    format!("{} GB", crate::i18n::decimal(lang, b as f64 / GB))
}

/// "6.2 of 8 GB" or "6,2 z 8 GB".
pub fn vram_text(taken: u64, total: u64, lang: Lang) -> String {
    crate::i18n::amount_of(lang, taken as f64 / GB, total as f64 / GB)
}

/// The number is zero (drawn in text3 and without a bar fill).
pub fn is_zero_percent(v: f32) -> bool {
    v.round() <= 0.0
}

pub fn is_zero_gb(b: u64) -> bool {
    (b as f64 / GB * 10.0).round() <= 0.0
}

/// Bar fill width: fraction 0 to 1 of the width, a non-zero value at least 4 px, zero without a fill.
pub fn fill_width(fraction: f32, width: f32, zero: bool) -> f32 {
    if zero || fraction <= 0.0 {
        return 0.0;
    }
    (fraction.min(1.0) * width).max(4.0).min(width)
}

// --- State, icon, texts ---

/// Icon by state: the VRAM warning wins over the mode.
pub fn tray_state(s: &Snapshot) -> TrayState {
    if s.vram_warning {
        return TrayState::VramWarning;
    }
    match s.mode {
        Mode::Away => TrayState::Away,
        Mode::Present => TrayState::Present,
        Mode::Game => TrayState::Game,
    }
}

pub fn state_heading(st: TrayState, lang: Lang) -> &'static str {
    text(
        lang,
        match st {
            TrayState::Away => T::TitleAway,
            TrayState::Present => T::TitlePresent,
            TrayState::Game => T::TitleGame,
            TrayState::VramWarning => T::TitleVram,
        },
    )
}

/// Number of paused groups without a freed model.
pub fn paused_count(s: &Snapshot) -> usize {
    s.groups.iter().filter(|p| p.paused_flag && !p.freed).count()
}

pub fn model_freed(s: &Snapshot) -> bool {
    s.groups.iter().any(|p| p.freed)
}

/// State sentence for the header: by the icon state, the minutes setting, taken slots,
/// freed GPU memory, media transfer and the name for VRAM.
pub fn state_sentence(s: &Snapshot, lang: Lang) -> String {
    if s.closing {
        return text(lang, T::Closing).into();
    }
    match tray_state(s) {
        TrayState::Present => tf(lang, T::SentencePresent, &[&minutes(lang, s.config.idle_minutes)]),
        TrayState::Away => {
            let m = minutes(lang, (s.idle_s / 60).max(1));
            let yielding: Vec<&str> = s.groups.iter().filter(|g| g.yields_to_streaming).map(|g| g.name.get(lang)).collect();
            if s.media_transfer && !yielding.is_empty() {
                tf(lang, T::SentenceAwayStreaming, &[&m, &join_list(lang, &yielding)])
            } else {
                tf(lang, T::SentenceAway, &[&m])
            }
        }
        TrayState::Game => {
            let mut parts = vec![text(lang, T::GameLowest)];
            if s.taken_slots > 0 {
                parts.push(text(lang, T::GameSlotsHeld));
            }
            if model_freed(s) {
                parts.push(text(lang, T::GameVramFreed));
            }
            format!("{} {}.", text(lang, T::GamePrefix), join_list(lang, &parts))
        }
        TrayState::VramWarning => match &s.vram_last {
            Some(m) if !m.get(lang).is_empty() => tf(lang, T::SentenceVram, &[m.get(lang)]),
            _ => text(lang, T::SentenceVramNoName).into(),
        },
    }
}

/// Header text under the heading: a message of the engine wins (drawn in the error colour), in the observe mode the banner
/// "nothing is changed", otherwise the state sentence.
pub fn header_text(s: &Snapshot, lang: Lang) -> (String, bool) {
    match &s.error {
        Some(m) if !s.closing => (m.text(lang), true),
        _ if s.observe && !s.closing => (format!("{}. {}", text(lang, T::ObserveBanner), state_sentence(s, lang)), false),
        _ => (state_sentence(s, lang), false),
    }
}

/// Text by the tray icon (NIF_TIP, at most 127 characters); the demo and the observe mode mark themselves.
pub fn tip_text(s: &Snapshot, lang: Lang, demo: bool) -> String {
    let t = match tray_state(s) {
        TrayState::Present => text(lang, T::TipPresent).to_string(),
        TrayState::Away => text(lang, T::TipAway).to_string(),
        TrayState::Game => text(lang, T::TipGame).to_string(),
        TrayState::VramWarning => tf(lang, T::TipVram, &[&vram_text(s.vram_used, s.vram_total, lang)]),
    };
    if demo {
        tf(lang, T::TipDemo, &[t.trim_start_matches("yieldwren: ")])
    } else if s.observe {
        tf(lang, T::TipObserve, &[t.trim_start_matches("yieldwren: ")])
    } else {
        t
    }
}

/// Game mode is on (a game runs or turned on manually).
pub fn game_on(s: &Snapshot) -> bool {
    s.mode == Mode::Game || s.game_manual
}

/// Subtitle of the Game mode field.
pub fn game_subtitle(s: &Snapshot, lang: Lang) -> &'static str {
    let key = if game_on(s) {
        if s.game_manual {
            T::GameManual
        } else {
            T::GameAutoOn
        }
    } else if s.config.game_auto {
        T::GameAutoReady
    } else {
        T::GameOff
    };
    text(lang, key)
}

/// Button by a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowButton {
    /// Manual pause (Command::Pause), only on click.
    Pause,
    /// A manually paused one resumes (Command::Resume).
    Resume,
    /// Local model and ComfyUI: free GPU memory (Command::FreeVram).
    FreeVram,
    /// Orphaned processes: end with a second click (Command::End).
    End,
}

/// A row that never shows Pause even when its group may pause: a process under a foreign lock slot (the group flags decide the rest).
pub fn never_pause(p: &GroupRow) -> bool {
    p.under_slot_holder
}

/// Row button: Orphans End, a paused one always Resume (Local model and ComfyUI too),
/// Local model and ComfyUI Free (a freed one nothing; free, not sleep), otherwise Pause only
/// for a group that may pause and is not under a foreign lock slot. You and System have nothing.
pub fn button(p: &GroupRow) -> Option<RowButton> {
    if p.can_end {
        return Some(RowButton::End);
    }
    if p.paused_flag {
        return Some(RowButton::Resume);
    }
    if p.freed {
        return None;
    }
    if p.can_free {
        return Some(RowButton::FreeVram);
    }
    if p.can_pause && !never_pause(p) {
        return Some(RowButton::Pause);
    }
    None
}

pub fn has_button(p: &GroupRow) -> bool {
    button(p).is_some()
}

/// Bubble over a group button; `confirming` = the first click on End happened, the second is awaited; `game` = game
/// mode (a pause during a game is resumed by itself after the game, engine `resume_reason(Reason::Game)`).
pub fn bubble_text(p: &GroupRow, confirming: bool, game: bool, lang: Lang) -> String {
    let name = p.name.get(lang);
    match button(p) {
        Some(RowButton::FreeVram) => text(lang, T::BubbleFreeVram).into(),
        Some(RowButton::Resume) => tf(lang, T::BubbleResume, &[name]),
        Some(RowButton::End) if confirming => text(lang, T::BubbleEndConfirm).into(),
        Some(RowButton::End) => text(lang, T::BubbleEnd).into(),
        _ if game => tf(lang, T::BubblePauseGame, &[name]),
        _ => tf(lang, T::BubblePause, &[name]),
    }
}

/// Row subtitle: a freed one "freed from memory", a manually paused one "paused", in a game an AI group at
/// the lowest priority "lowest priority", otherwise the names from the engine (with the process count).
pub fn row_subtitle(p: &GroupRow, game: bool, lang: Lang) -> String {
    if p.freed {
        text(lang, T::RowFreed).into()
    } else if p.paused_flag {
        text(lang, T::RowPaused).into()
    } else if pending(p, game) {
        text(lang, T::RowLowest).into()
    } else if p.subtitle_count > 0 {
        format!("{}, {}", p.subtitle, crate::i18n::processes(lang, p.subtitle_count))
    } else {
        p.subtitle.clone()
    }
}

/// End only on click with a confirming second click on the same button within 4 s.
pub const CONFIRM_MS: u64 = 4_000;

/// (pid, creation time) of the processes End would end.
pub type EndIds = Vec<(u32, u64)>;

#[derive(Debug, Default, Clone)]
pub struct EndConfirm {
    /// Group id, time of the first click and the processes seen at that click.
    waiting: Option<(String, u64, EndIds)>,
}

impl EndConfirm {
    /// Click on End for `id` with the processes End would end now: the first click returns None (waits for confirmation and keeps
    /// that list), the second within 4 s returns the list from the first click (send Command::End with it).
    pub fn click(&mut self, id: &str, ids: &[(u32, u64)], now_ms: u64) -> Option<Vec<(u32, u64)>> {
        match self.waiting.take() {
            Some((c, t, seen)) if c == id && now_ms.saturating_sub(t) <= CONFIRM_MS => Some(seen),
            _ => {
                self.waiting = Some((id.to_string(), now_ms, ids.to_vec()));
                None
            }
        }
    }
    /// Does button `id` wait for the second click (drawn red with the confirmation text)?
    pub fn waits_for(&self, id: &str, now_ms: u64) -> bool {
        matches!(&self.waiting, Some((c, t, _)) if c == id && now_ms.saturating_sub(*t) <= CONFIRM_MS)
    }
    /// Cancel (panel closed, Esc, click elsewhere).
    pub fn cancel(&mut self) {
        self.waiting = None;
    }
}

// --- Whole PC ---

/// Last value of the graph (0 when there is nothing).
pub fn last_one(v: &[f32]) -> f32 {
    v.last().copied().unwrap_or(0.0)
}

/// Heights of the graph columns for a minute in pixels: `w_px` columns, at most 60 points (newest on the right), 100 % = `h_px`.
/// Fewer points are drawn from the right edge (the graph fills from the right like in Task Manager).
pub fn graph_columns(values: &[f32], w_px: i32, h_px: i32) -> Vec<i32> {
    let v = &values[values.len().saturating_sub(60)..];
    let w = w_px.max(0) as usize;
    let empty = 60 - v.len();
    (0..w)
        .map(|c| {
            let slot = c * 60 / w.max(1);
            if slot < empty {
                0
            } else {
                (v[slot - empty].clamp(0.0, 100.0) / 100.0 * h_px as f32).round() as i32
            }
        })
        .collect()
}

/// The Whole PC row is drawn when the engine sent at least one point or the foreground window is not responding.
pub fn show_whole_pc(s: &Snapshot) -> bool {
    !s.whole_pc.processor.is_empty() || s.hung_window.is_some()
}

/// Subtitle of the Whole PC row: a hung foreground window wins (drawn in `error`), otherwise RAM.
pub fn whole_pc_subtitle(s: &Snapshot, lang: Lang) -> (String, bool) {
    if let Some(exe) = &s.hung_window {
        return (tf(lang, T::WholePcHung, &[exe]), true);
    }
    let ram = s.whole_pc.ram_total;
    if ram > 0 {
        let used_mem = (last_one(&s.whole_pc.ram) as f64 / 100.0 * ram as f64) as u64;
        (tf(lang, T::WholePcRam, &[&vram_text(used_mem, ram, lang)]), false)
    } else {
        (text(lang, T::WholePcLastMinute).into(), false)
    }
}

/// Windows notification for VRAM: once per threshold crossing, again only after dropping below the threshold.
#[derive(Debug, Default, Clone, Copy)]
pub struct VramNotice {
    notified: bool,
}

impl VramNotice {
    /// Returns true when the notification should show (the first measurement above the threshold after a drop).
    pub fn change(&mut self, warning: bool) -> bool {
        let show = warning && !self.notified;
        self.notified = warning;
        show
    }
}

/// Notification text: (heading, text); the app honestly warns, it does not protect against a driver crash.
pub fn vram_notice(s: &Snapshot, lang: Lang) -> (String, String) {
    let value = vram_text(s.vram_used, s.vram_total, lang);
    let first = match &s.vram_last {
        Some(m) if !m.get(lang).is_empty() => tf(lang, T::VramNoticeLast, &[&value, m.get(lang)]),
        _ => tf(lang, T::VramNoticeValue, &[&value]),
    };
    (text(lang, T::VramNoticeTitle).into(), format!("{first} {}", text(lang, T::VramNoticeFooter)))
}

/// Text without dashes (em dash, en dash, nor a hyphen between spaces).
pub fn without_dashes(t: &str) -> bool {
    !t.contains('\u{2014}') && !t.contains('\u{2013}') && !t.contains(" - ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{GroupIcon, Name, Settings};

    const EN: Lang = Lang::En;
    const SK: Lang = Lang::Sk;

    #[test]
    fn icon_click_toggles() {
        let mut p = PanelToggle::default();
        assert_eq!(p.click(false, 1_000), IconClick::Show, "show");
        assert_eq!(p.click(true, 3_000), IconClick::Hide, "hide");
        assert_eq!(p.click(false, 3_050), IconClick::Show, "show again (hidden by a click, not by focus)");
    }

    /// Order 1: a click on the taskbar first takes the panel's focus (it hides), then the click on the icon comes.
    #[test]
    fn guard_300_ms_focus_before_click() {
        let mut p = PanelToggle::default();
        p.focus_lost(true, 10_000);
        assert_eq!(p.click(false, 10_299), IconClick::Nothing, "299 ms: the same click does not open the panel");
        assert_eq!(p.click(false, 10_400), IconClick::Show, "the next click does");
        let mut p = PanelToggle::default();
        p.focus_lost(true, 10_000);
        assert_eq!(p.click(false, 10_300), IconClick::Show, "300 ms: a new click already");
        let mut p = PanelToggle::default();
        p.focus_lost(false, 10_000);
        assert_eq!(p.click(false, 10_100), IconClick::Show, "focus loss of a hidden panel records nothing");
        // slow click: press and focus loss at 1000, release at 1450
        let mut p = PanelToggle::default();
        p.press_event(1_000);
        p.focus_lost(true, 1_000);
        assert_eq!(p.click(false, 1_450), IconClick::Nothing);
    }

    /// Order 2: the click on the icon comes while the panel is still visible; focus loss only after hiding.
    #[test]
    fn guard_300_ms_click_before_focus() {
        let mut p = PanelToggle::default();
        assert_eq!(p.click(true, 20_000), IconClick::Hide);
        p.focus_lost(false, 20_005);
        assert_eq!(p.click(false, 20_299), IconClick::Show, "hidden by a click: the next click shows it at once");
        let mut p = PanelToggle::default();
        p.focus_lost(true, 30_000);
        assert_eq!(p.click(true, 30_100), IconClick::Hide);
        assert_eq!(p.click(false, 30_200), IconClick::Show);
    }

    /// Position above the taskbar at the bottom, top, left, right, icon under ^ and scale 150 % and 200 %.
    #[test]
    fn panel_position_for_taskbar_positions_and_dpi() {
        let work = (0, 0, 2560, 1392);
        let tray = (0, 1392, 2560, 1440);
        let icon = (2180, 1392, 2212, 1440);
        assert_eq!(panel_position(Some(icon), Some(tray), work, 380, 721, 12), (2212 - 380, 1392 - 12 - 721));
        // icon at the right edge: never past the right edge
        assert_eq!(panel_position(Some((2528, 1392, 2560, 1440)), Some(tray), work, 380, 721, 12), (2560 - 12 - 380, 1392 - 12 - 721));
        // icon under ^ or unknown: bottom right corner of the work area
        let corner = (2560 - 12 - 380, 1392 - 12 - 721);
        assert_eq!(panel_position(Some((2300, 1300, 2332, 1340)), Some(tray), work, 380, 721, 12), corner);
        assert_eq!(panel_position(None, None, work, 380, 721, 12), corner);
        // taskbar at the top: panel below the taskbar, border from the taskbar
        let work_h = (0, 48, 2560, 1440);
        assert_eq!(panel_position(Some((2180, 0, 2212, 48)), Some((0, 0, 2560, 48)), work_h, 380, 721, 12), (2212 - 380, 48 + 12));
        // taskbar left and right: next to the taskbar, bottom edge at the bottom edge of the icon
        let work_l = (62, 0, 2560, 1440);
        assert_eq!(panel_position(Some((0, 1300, 62, 1340)), Some((0, 0, 62, 1440)), work_l, 380, 721, 12), (62 + 12, 1340 - 721));
        let work_r = (0, 0, 2498, 1440);
        assert_eq!(panel_position(Some((2498, 1300, 2560, 1340)), Some((2498, 0, 2560, 1440)), work_r, 380, 721, 12), (2498 - 12 - 380, 1340 - 721));
        // scale 150 %: 570 x 1082, border 18
        let work15 = (0, 0, 2560, 1368);
        let tray15 = (0, 1368, 2560, 1440);
        assert_eq!(panel_position(Some((2190, 1368, 2238, 1440)), Some(tray15), work15, 570, 1082, 18), (2238 - 570, 1368 - 18 - 1082));
        // scale 200 % on 4K: 760 x 1442, border 24
        let work20 = (0, 0, 3840, 2064);
        let tray20 = (0, 2064, 3840, 2160);
        assert_eq!(panel_position(Some((3300, 2064, 3364, 2160)), Some(tray20), work20, 760, 1442, 24), (3364 - 760, 2064 - 24 - 1442));
        assert_eq!(icon_size(96), 16);
        assert_eq!(icon_size(120), 20);
        assert_eq!(icon_size(144), 24);
        assert_eq!(icon_size(192), 32);
    }

    /// Height: 11 rows 721 px, 6 + 5 waiting 749 px, scrolling on a small area.
    #[test]
    fn layout_and_height_by_group_count() {
        let r = Layout::new(11, 0, 2000.0);
        assert_eq!(r.height(), 721.0);
        assert_eq!(r.footer_y(), 672.0);
        assert!(!r.scrolling());
        let h = Layout::new(6, 5, 2000.0);
        assert_eq!(h.height(), 749.0);
        assert_eq!(h.waiting_section_y(), 264.0);
        assert_eq!(h.row_y(5), 220.0);
        assert_eq!(h.row_y(6), 6.0 * 44.0 + 28.0);
        // each group adds 44 px
        assert_eq!(Layout::new(12, 0, 2000.0).height(), 765.0);
        assert_eq!(Layout::new(0, 0, 2000.0).height(), 237.0);
        // small screen: a part fits, the rest scrolls, the panel is not taller than max
        let m = Layout::new(11, 5, 600.0);
        assert!(m.height() <= 600.0, "{}", m.height());
        assert!(m.scrolling());
        assert_eq!(m.max_scroll(), m.content_h() - m.list_h);
        assert_eq!(wheel_scroll(0.0, -1, m.max_scroll()), 44.0);
        assert_eq!(wheel_scroll(0.0, 1, m.max_scroll()), 0.0);
        assert_eq!(wheel_scroll(0.0, -100, m.max_scroll()), m.max_scroll());
        // at least one row even on a very small area
        assert_eq!(Layout::new(5, 0, 100.0).list_h, 44.0);
        // row under the cursor: the section heading is not a row
        assert_eq!(h.row_at(180.0, 0.0), Some(0));
        assert_eq!(h.row_at(180.0 + 264.0 + 10.0, 0.0), None);
        assert_eq!(h.row_at(180.0 + 264.0 + 28.0, 0.0), Some(6));
        assert_eq!(h.row_at(179.0, 0.0), None);
        assert_eq!(h.row_at(180.0, 44.0), Some(1));
    }

    /// Settings: rows by subtitle lines, then the lock row and the footer.
    #[test]
    fn settings_layout_rows() {
        let (ys, yz, yp) = super::settings_layout(&[2, 2, 1], 2);
        assert_eq!(ys, [49.0, 116.0, 183.0]);
        assert_eq!(yz, 244.0);
        assert_eq!(yp, 300.0);
        assert_eq!(yp + FOOTER_H + 1.0, 349.0);
        let (ys, yz, _) = super::settings_layout(&[1; SETTINGS_ROWS], 2);
        assert_eq!(ys.len(), SETTINGS_ROWS);
        assert_eq!(ys[4], 49.0 + 4.0 * 61.0);
        assert_eq!(yz, 49.0 + 5.0 * 61.0);
        assert_eq!(change_minutes(5, 1), 6);
        assert_eq!(change_minutes(1, -1), 1);
        assert_eq!(change_minutes(60, 1), 60);
        assert_eq!(change_minutes(5, -10), 1);
        assert_eq!(language_index("sk"), 2);
        assert_eq!(language_index("xx"), 0);
        assert_eq!(language_subtitle("en", SK), "English");
        assert_eq!(language_subtitle("auto", EN), "Automatic (Windows)");
    }

    fn pr(id: &str, name: &str, cpu: f32, gpu: f32, ram_gb: f64) -> GroupRow {
        GroupRow {
            id: id.into(),
            name: Name::same(name),
            subtitle: String::new(),
            subtitle_count: 0,
            icon: GroupIcon::Other,
            ai: true,
            can_pause: true,
            can_free: false,
            paused_flag: false,
            freed: false,
            lowered_flag: false,
            processor: cpu,
            gpu,
            ram_bytes: (ram_gb * GB) as u64,
            vram_bytes: 0,
            process_count: 1,
            can_end: false,
            end_ids: Vec::new(),
            under_slot_holder: false,
            yields_to_streaming: false,
        }
    }

    fn snapshot(mode: Mode, groups: Vec<GroupRow>) -> Snapshot {
        Snapshot {
            version: 1,
            mode,
            game_manual: false,
            vram_warning: false,
            vram_used: (6.2 * GB) as u64,
            vram_total: (8.0 * GB) as u64,
            vram_last: None,
            idle_s: 0,
            closing: false,
            observe: false,
            groups,
            config: Settings { start_offer_answered: true, ..Settings::default() },
            error: None,
            taken_slots: 0,
            media_transfer: false,
            whole_pc: Default::default(),
            hung_window: None,
        }
    }

    /// Sorting by load max(processor, GPU, RAM %), on a tie by id; waiting at the end.
    #[test]
    fn sort_by_load() {
        let ram = (64.0 * GB) as u64;
        let mut v = vec![
            pr("you", "You", 9.0, 6.0, 19.6),
            pr("model", "Local models", 1.0, 0.0, 37.2),
            pr("render", "Renders", 27.0, 14.0, 0.9),
            pr("a", "Server", 0.0, 0.0, 0.0),
            pr("b", "Comfy", 0.0, 0.0, 0.0),
        ];
        v.push(GroupRow { paused_flag: true, ..pr("emu", "Emulators", 0.0, 0.0, 3.2) });
        v.push(GroupRow { freed: true, ..pr("m2", "Model", 0.0, 0.0, 0.4) });
        let (a, c) = sort_groups(&v, ram, false);
        let names: Vec<&str> = a.iter().map(|&i| v[i].name.en.as_str()).collect();
        assert_eq!(names, ["Local models", "You", "Renders", "Server", "Comfy"]);
        let names_c: Vec<&str> = c.iter().map(|&i| v[i].name.en.as_str()).collect();
        assert_eq!(names_c, ["Emulators", "Model"]);
        // in a game: running at the lowest priority before paused ones, even with a smaller load
        let mut h = v.clone();
        h[2].lowered_flag = true;
        let (_, c) = sort_groups(&h, ram, true);
        let names_h: Vec<&str> = c.iter().map(|&i| h[i].name.en.as_str()).collect();
        assert_eq!(names_h, ["Renders", "Emulators", "Model"]);
        // 37.2 GB of 64 GB is 58 %
        assert!((load_score(&v[1], ram) - 58.1).abs() < 0.1);
        // freezing under the cursor: the old order stays, a new one at the end, a move to waiting at once
        let old_values: Vec<String> = ["you", "render", "model", "a", "b"].iter().map(|s| s.to_string()).collect();
        let (after_part, _) = order_with_freeze(&old_values, &v, sort_groups(&v, ram, false));
        let names_z: Vec<&str> = after_part.iter().map(|&i| v[i].id.as_str()).collect();
        assert_eq!(names_z, ["you", "render", "model", "a", "b"]);
    }

    #[test]
    fn numbers_and_bars() {
        assert_eq!(text_percent(27.4, SK), "27 %");
        assert_eq!(text_percent(27.4, EN), "27%");
        assert_eq!(text_percent(0.3, SK), "0 %");
        assert_eq!(text_gb((37.2 * GB) as u64, SK), "37,2 GB");
        assert_eq!(text_gb((37.2 * GB) as u64, EN), "37.2 GB");
        assert_eq!(text_gb((0.3 * GB) as u64, SK), "0,3 GB");
        assert_eq!(vram_text((6.2 * GB) as u64, (8.0 * GB) as u64, SK), "6,2 z 8 GB");
        assert_eq!(vram_text((6.2 * GB) as u64, (8.0 * GB) as u64, EN), "6.2 of 8 GB");
        assert_eq!(vram_text((7.6 * GB) as u64, (8.0 * GB) as u64 - 5_000_000, SK), "7,6 z 8 GB");
        assert!(is_zero_percent(0.4) && !is_zero_percent(0.6));
        assert_eq!(fill_width(0.0, 42.0, true), 0.0);
        assert_eq!(fill_width(0.01, 42.0, false), 4.0);
        assert_eq!(fill_width(0.5, 42.0, false), 21.0);
        assert_eq!(fill_width(1.5, 42.0, false), 42.0);
    }

    /// Icon by state: the VRAM warning wins over every mode.
    #[test]
    fn icon_choice_vram_wins() {
        let mut s = snapshot(Mode::Present, vec![]);
        assert_eq!(tray_state(&s), TrayState::Present);
        s.mode = Mode::Away;
        assert_eq!(tray_state(&s), TrayState::Away);
        s.mode = Mode::Game;
        assert_eq!(tray_state(&s), TrayState::Game);
        for r in [Mode::Away, Mode::Present, Mode::Game] {
            s.mode = r;
            s.vram_warning = true;
            assert_eq!(tray_state(&s), TrayState::VramWarning, "{r:?}");
        }
    }

    #[test]
    fn sentences_tips_and_subtitles() {
        let mut s = snapshot(Mode::Present, vec![]);
        assert_eq!(state_sentence(&s, EN), "Background work runs slower, full speed 5 minutes after you leave the PC.");
        s.config.idle_minutes = 3;
        s.config.idle_minutes = 1;
        assert!(state_sentence(&s, EN).contains("full speed 1 minute after"));
        assert_eq!(tip_text(&s, EN, false), "yieldwren: You have priority");
        assert_eq!(tip_text(&s, EN, true), "yieldwren (demo): You have priority");
        s.config.game_auto = false;
        assert_eq!(game_subtitle(&s, EN), "turn it on with this switch");
        s.game_manual = true;
        s.mode = Mode::Away;
        s.game_manual = false;
        s.idle_s = 12 * 60 + 30;
        assert_eq!(state_sentence(&s, EN), "You have been away 12 minutes, background work runs at full speed.");
        assert_eq!(tip_text(&s, SK, false), "yieldwren: AI naplno");
        // a game: nothing pauses by itself, AI at the lowest priority, slots and freed memory
        let mut v: Vec<GroupRow> = (0..4).map(|i| GroupRow { lowered_flag: true, ..pr(&format!("p{i}"), "X", 0.0, 0.0, 1.0) }).collect();
        v.push(GroupRow { freed: true, can_free: true, can_pause: false, ..pr("model", "Local models", 0.0, 0.0, 0.4) });
        let mut h = snapshot(Mode::Game, v);
        h.taken_slots = 3;
        assert_eq!(state_sentence(&h, EN), "You are playing. Background work runs at the lowest priority, queued heavy jobs wait and VRAM is freed.");
        h.taken_slots = 0;
        h.groups.truncate(1);
        h.taken_slots = 2;
        // Away during a media transfer
        let mut a = snapshot(Mode::Away, vec![]);
        a.idle_s = 600;
        a.media_transfer = true;
        a.groups = vec![
            GroupRow { yields_to_streaming: true, name: Name::same("Jobs"), ..pr("a", "", 1.0, 0.0, 1.0) },
            pr("b", "Renders", 1.0, 0.0, 1.0),
            GroupRow { yields_to_streaming: true, ..pr("c", "Server", 1.0, 0.0, 1.0) },
        ];
        assert_eq!(state_sentence(&a, EN), "You have been away 10 minutes, full speed, only Jobs and Server yield to media streaming.");
        // VRAM: group name in the tip, sentence and notification; the notification honestly as a notification
        h.vram_warning = true;
        h.vram_used = (7.6 * GB) as u64;
        h.vram_last = Some(Name::same("ComfyUI"));
        assert_eq!(tip_text(&h, EN, false), "yieldwren: VRAM 7.6 of 8 GB");
        for lang in [EN, SK] {
            let (heading, text) = vram_notice(&h, lang);
            assert!(text.encode_utf16().count() < 256 && heading.encode_utf16().count() < 64, "szInfo holds at most 255 characters");
        }
        let (heading, text) = vram_notice(&h, EN);
        assert_eq!(heading, "VRAM is almost full");
        assert_eq!(text, "7.6 of 8 GB, last taken by ComfyUI. It is only a warning, you can free memory in the yieldwren panel.");
        // bubble and subtitle
        let mut r = pr("render", "Renders", 1.0, 0.0, 1.0);
        r.name = Name::same("Renders");
        assert_eq!(bubble_text(&r, false, false, EN), "Pause Renders");
        // Regression: a pause in a game is resumed by itself after the game, the bubble says so.
        assert_eq!(bubble_text(&r, false, true, EN), "Pause Renders, resumes by itself after the game");
        r.paused_flag = true;
        let mut m = GroupRow { can_pause: false, can_free: true, ..pr("model", "Local models", 0.0, 0.0, 37.0) };
        assert_eq!(bubble_text(&m, false, false, EN), "Free the VRAM of the model and ComfyUI");
        m.freed = true;
        let z = GroupRow { lowered_flag: true, subtitle: "ffmpeg".into(), ..pr("render", "Renders", 1.0, 0.0, 1.0) };
        assert_eq!(row_subtitle(&z, true, EN), "lowest priority");
        assert_eq!(row_subtitle(&z, false, EN), "ffmpeg");
        let n = GroupRow { subtitle: "node".into(), subtitle_count: 3, ..pr("orphans", "Orphaned", 1.0, 0.0, 1.0) };
        assert_eq!(row_subtitle(&n, false, EN), "node, 3 processes");
        assert_eq!(row_subtitle(&n, false, SK), "node, 3 procesy");
    }

    /// The engine message wins over the state sentence in the header and is worded in the window language.
    #[test]
    fn header_shows_engine_message() {
        let mut s = snapshot(Mode::Present, vec![]);
        assert!(!header_text(&s, EN).1);
        s.error = Some(crate::state::Msg::OtherTool("X".into()));
        assert_eq!(header_text(&s, EN), ("Another priority tool is running (X), yieldwren changes nothing.".to_string(), true));
        s.closing = true;
        assert_eq!(header_text(&s, EN), ("yieldwren is quitting, every priority is back.".to_string(), false));
        s.closing = false;
        s.error = None;
        s.observe = true;
        assert!(header_text(&s, EN).0.starts_with("Observe only: nothing is changed. Background work runs slower"));
        assert_eq!(tip_text(&s, EN, false), "yieldwren (observe): You have priority");
    }

    /// The offer shows once: not after an answer, not when start with Windows is on; it shifts the content below.
    #[test]
    fn start_offer_once() {
        let mut s = snapshot(Mode::Present, vec![]);
        assert!(!show_offer(&s));
        s.config.start_offer_answered = false;
        assert!(show_offer(&s));
        assert_eq!(upper_height(&s), OFFER_SHIFT);
        s.whole_pc.processor = vec![1.0];
        assert_eq!(upper_height(&s), OFFER_SHIFT + WHOLE_PC_H);
        s.config.start_with_windows = true;
        assert!(!show_offer(&s));
    }

    /// Buttons: no Pause for a group without pause and under a foreign slot, Free for
    /// the model and ComfyUI, End only for Orphans, You and System nothing.
    #[test]
    fn buttons_as_designed() {
        let with_icon = |icon: GroupIcon| GroupRow { icon, ..pr("x", "X", 1.0, 0.0, 1.0) };
        assert_eq!(button(&with_icon(GroupIcon::Render)), Some(RowButton::Pause));
        assert_eq!(button(&GroupRow { can_pause: false, ..with_icon(GroupIcon::Emulator) }), None, "a group without pause has no button");
        assert_eq!(button(&with_icon(GroupIcon::Build)), Some(RowButton::Pause), "the icon does not decide, the flags do");
        let line = GroupRow { under_slot_holder: true, ..with_icon(GroupIcon::Batch) };
        assert_eq!(button(&line), None, "never under a foreign job queue slot");
        assert_eq!(button(&GroupRow { under_slot_holder: false, ..line.clone() }), Some(RowButton::Pause));
        // a manually paused one can always be released, even if it moved under a slot meanwhile
        assert_eq!(button(&GroupRow { paused_flag: true, ..line }), Some(RowButton::Resume));
        for icon in [GroupIcon::Model, GroupIcon::Image] {
            let m = GroupRow { can_free: true, can_pause: false, ..with_icon(icon) };
            assert_eq!(button(&m), Some(RowButton::FreeVram));
            assert_eq!(button(&GroupRow { freed: true, ..m }), None);
        }
        let op = GroupRow { can_end: true, can_pause: false, ai: false, ..with_icon(GroupIcon::Orphans) };
        assert_eq!(button(&op), Some(RowButton::End));
        assert_eq!(bubble_text(&op, true, false, EN), "Click again to end the processes");
        // End nowhere else
        for icon in [GroupIcon::Render, GroupIcon::Batch, GroupIcon::You, GroupIcon::Agent] {
            assert_ne!(button(&with_icon(icon)), Some(RowButton::End));
        }
        for icon in [GroupIcon::You, GroupIcon::Agent, GroupIcon::Media, GroupIcon::System] {
            let p = GroupRow { ai: false, can_pause: false, ..with_icon(icon) };
            assert_eq!(button(&p), None, "{icon:?}");
        }
        // in a game AI at the lowest priority belongs to "waits while you play", outside a game not; Orphans never
        let z = GroupRow { lowered_flag: true, ..with_icon(GroupIcon::Render) };
        assert!(pending(&z, true) && !pending(&z, false));
        assert!(!pending(&GroupRow { lowered_flag: true, ai: true, ..op.clone() }, true));
        assert_eq!(waiting_heading(false, EN), "Paused");
    }

    #[test]
    fn paused_always_has_resume() {
        // Regression: Free and "freed" won over paused, Local model and ComfyUI would
        // never get Resume.
        let with_icon = |icon: GroupIcon| GroupRow { icon, ..pr("x", "X", 1.0, 0.0, 1.0) };
        for icon in [GroupIcon::Model, GroupIcon::Image, GroupIcon::Render, GroupIcon::Emulator, GroupIcon::Build] {
            for freed in [false, true] {
                let p = GroupRow { paused_flag: true, freed, can_free: true, ..with_icon(icon) };
                assert_eq!(button(&p), Some(RowButton::Resume), "{icon:?} freed {freed}");
            }
        }
    }

    /// The Pause bubble names exactly the group of the row in both languages, and only rows with the Pause button have it
    /// (regression: a text promised Pause for ComfyUI too, which always has only Free).
    #[test]
    fn pause_text_matches_button() {
        let cases = [
            (GroupIcon::Render, true, false, Some(RowButton::Pause)),
            (GroupIcon::Image, true, true, Some(RowButton::FreeVram)),
            (GroupIcon::Model, false, true, Some(RowButton::FreeVram)),
            (GroupIcon::Emulator, false, false, None),
            (GroupIcon::Build, false, false, None),
        ];
        for (icon, pause_ok, free_ok, expected) in cases {
            let p = GroupRow { icon, can_pause: pause_ok, can_free: free_ok, name: Name::new("Group", "Grupa"), ..pr("x", "", 1.0, 0.0, 1.0) };
            assert_eq!(button(&p), expected, "{icon:?}");
            if expected.is_none() {
                continue;
            }
            for lang in [EN, SK] {
                let b = bubble_text(&p, false, false, lang);
                let pause_word = text(lang, T::BubblePause).replace(" {0}", "");
                assert_eq!(b.starts_with(&pause_word), expected == Some(RowButton::Pause), "{icon:?} {b}");
                if expected == Some(RowButton::Pause) {
                    assert!(b.ends_with(p.name.get(lang)), "{b}");
                }
            }
        }
    }

    /// End only with a second click on the same button within 4 s.
    #[test]
    fn end_with_confirmation() {
        let mut p = EndConfirm::default();
        let (seen, later) = ([(7, 70)], [(7, 70), (8, 80)]);
        assert_eq!(p.click("orphans", &seen, 1_000), None, "the first click ends nothing");
        assert!(p.waits_for("orphans", 1_500));
        // A process that appeared between the two clicks is not in the list the engine gets.
        assert_eq!(p.click("orphans", &later, 2_000), Some(seen.to_vec()), "the second click ends what the first click saw");
        assert!(!p.waits_for("orphans", 2_100), "after ending from the start again");
        assert_eq!(p.click("orphans", &seen, 10_000), None);
        assert_eq!(p.click("orphans", &later, 14_001), None, "after 4 s it is a first click again");
        assert_eq!(p.click("orphans", &seen, 14_500), Some(later.to_vec()));
        assert_eq!(p.click("a", &[], 20_000), None);
        assert_eq!(p.click("b", &[], 20_100), None, "another button does not confirm");
        p.cancel();
        assert!(!p.waits_for("b", 20_200));
    }

    /// Whole PC: graph columns from the right, 100 % at the top, at most 60 points; the row only with data; a hung window wins.
    #[test]
    fn whole_pc_graph_and_subtitle() {
        let g = graph_columns(&[0.0, 50.0, 100.0], 60, 10);
        assert_eq!(g.len(), 60);
        assert_eq!(&g[57..], &[0, 5, 10]);
        assert!(g[..57].iter().all(|&v| v == 0));
        let long_one: Vec<f32> = (0..90).map(|i| i as f32).collect();
        let g = graph_columns(&long_one, 120, 100);
        assert_eq!((g[0], g[1], g[119]), (30, 30, 89), "the oldest of the last 60 on the left, the newest on the right");
        assert!(graph_columns(&[], 10, 10).iter().all(|&v| v == 0));
        let mut s = snapshot(Mode::Present, vec![]);
        assert!(!show_whole_pc(&s));
        s.whole_pc.processor = vec![10.0, 20.0];
        s.whole_pc.ram = vec![50.0];
        s.whole_pc.ram_total = (64.0 * GB) as u64;
        assert!(show_whole_pc(&s));
        assert_eq!(whole_pc_subtitle(&s, SK), ("RAM 32,0 z 64 GB".to_string(), false));
        assert_eq!(whole_pc_subtitle(&s, EN), ("RAM 32.0 of 64 GB".to_string(), false));
        s.hung_window = Some("game.exe".into());
        assert_eq!(whole_pc_subtitle(&s, EN), ("game.exe is not responding".to_string(), true));
        let r = Layout::with_upper(11, 0, WHOLE_PC_H, 2000.0);
        assert_eq!(r.rows_y(), 234.0);
        assert_eq!(r.height(), 775.0);
        assert_eq!(r.row_at(234.0, 0.0), Some(0));
        assert_eq!(r.row_at(230.0, 0.0), None);
    }

    #[test]
    fn vram_notice_once_per_crossing() {
        let mut p = VramNotice::default();
        assert!(!p.change(false));
        assert!(p.change(true), "the first crossing");
        assert!(!p.change(true), "not again until it drops");
        assert!(!p.change(false));
        assert!(p.change(true), "again after a drop");
    }

    /// Composed texts without dashes in both languages: sentences of all states, tips, subtitles, notification.
    #[test]
    fn texts_without_dashes() {
        let mut texts: Vec<String> = Vec::new();
        let mut v: Vec<GroupRow> = (0..6).map(|i| GroupRow { paused_flag: i % 2 == 0, ..pr(&format!("p{i}"), "Renders", 0.0, 0.0, 1.0) }).collect();
        v.push(GroupRow { freed: true, can_free: true, ..pr("model", "Local models", 0.0, 0.0, 0.4) });
        for lang in [EN, SK] {
            for r in [Mode::Away, Mode::Present, Mode::Game] {
                for vram in [false, true] {
                    for manual in [false, true] {
                        let mut s = snapshot(r, v.clone());
                        s.vram_warning = vram;
                        s.game_manual = manual;
                        s.vram_last = Some(Name::same("ComfyUI"));
                        texts.push(state_sentence(&s, lang));
                        texts.push(tip_text(&s, lang, false));
                        texts.push(tip_text(&s, lang, true));
                        texts.push(game_subtitle(&s, lang).into());
                        let (a, b) = vram_notice(&s, lang);
                        texts.push(a);
                        texts.push(b);
                        texts.push(state_heading(tray_state(&s), lang).into());
                    }
                }
            }
            for p in &v {
                for x in [false, true] {
                    texts.push(bubble_text(p, x, false, lang));
                    texts.push(bubble_text(p, x, true, lang));
                    texts.push(row_subtitle(p, x, lang));
                }
            }
            let op = GroupRow { can_end: true, ..pr("orphans", "Orphaned", 0.0, 0.0, 1.0) };
            texts.push(bubble_text(&op, false, false, lang));
            texts.push(bubble_text(&op, true, false, lang));
            let mut s = snapshot(Mode::Game, v.clone());
            for lock_slots in [0, 3] {
                s.taken_slots = lock_slots;
                texts.push(state_sentence(&s, lang));
            }
            s.mode = Mode::Away;
            s.media_transfer = true;
            texts.push(state_sentence(&s, lang));
            s.hung_window = Some("game.exe".into());
            texts.push(whole_pc_subtitle(&s, lang).0);
            texts.push(waiting_heading(false, lang).into());
            texts.push(waiting_heading(true, lang).into());
        }
        for t in &texts {
            assert!(without_dashes(t), "dash in a text: {t}");
            assert!(t.encode_utf16().count() < 128 || !t.starts_with("yieldwren"), "tip longer than 127 characters: {t}");
        }
        assert!(!without_dashes("a \u{2013} b") && !without_dashes("a \u{2014} b") && !without_dashes("a - b"));
    }
}
