// Windows of the app: a hidden main window (tray icon, notification, messages from the engine) and the panel by the icon
// (state header, Game mode field, groups with numbers and bars, the "waiting while you play" section, a footer with GPU
// memory and a gear, settings in the same panel). Draws with GDI into its own bitmap (draw.rs).
// Base shared with other small tools (300 ms toggle, position, Effect outside the state borrow, memory trimming).
//
// The window never changes processes itself: it sends a Command to the engine (state.rs). After each measurement the engine writes a Snapshot and calls
// notify; the window posts itself WM_APP and draws the newer version. A click changes the look at once (held for 2 s or until confirmed
// by the engine), then the engine wins. Quit and WM_ENDSESSION send Command::Quit and wait until the engine thread ends
// (it restores priorities and resumes paused processes).
//
// Reentrancy: functions to which Windows sends a message synchronously (ShowWindow, SetForegroundWindow, SetWindowPos,
// TrackPopupMenu, DestroyWindow) are called only after the App state is released (Effect), never during a borrow.
// Owned by the window.
use crate::demo::{self, DemoScene, DEMO_RAM};
use crate::draw::{self, icon_font, mix, Bounds, Canvas, Font, TrayState};
use crate::ffi_window::*;
use crate::i18n::{text, tf, Lang, T};
use crate::shortcut;
use crate::state::{Command, GroupIcon, GroupRow, Link, Mode, Settings, Snapshot};
use crate::window_logic::*;
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::thread::JoinHandle;

const WM_TRAY: u32 = WM_APP + 1;
/// Second start: show the panel of the first instance.
pub const WM_APP_SHOW: u32 = WM_APP + 2;
/// The engine wrote a new snapshot.
pub const WM_APP_SNAPSHOT: u32 = WM_APP + 3;

const T_REFRESH: usize = 1;
/// Once, 3 s after the panel closes: trim the working set.
const T_TRIM: usize = 2;
/// Once, 500 ms over a button: bubble.
const T_BUBBLE: usize = 3;
const REFRESH_OPEN_MS: u32 = 1000;
const REFRESH_CLOSED_MS: u32 = 2000;
/// An own change (click) is held for this many ms or until the engine confirms it.
const HOLD_MS: u64 = 2000;

pub const CLASS: &str = "Yieldwren";
const TITLE: &str = "yieldwren";

const G_GEAR: &str = "\u{E713}";
const G_BACK: &str = "\u{E72B}";
const G_GAMEPAD: &str = "\u{E7FC}";
const G_CHIP: &str = "\u{E950}";
const G_PAUSE: &str = "\u{E769}";
/// Free GPU memory: the eject glyph (triangle over a line), not a pause (free, not
/// sleep) nor the Upload arrow, which looked like upload.
const G_FREE: &str = "\u{F847}";
const G_PLAY: &str = "\u{E768}";
const G_STOPWATCH: &str = "\u{E916}";
const G_POWER: &str = "\u{E7E8}";
const G_LOCK: &str = "\u{E72E}";
const G_GLOBE: &str = "\u{E774}";
const Z_MINUS: &str = "\u{E738}";
const Z_PLUS: &str = "\u{E710}";
/// End (Orphans).
const G_CANCEL: &str = "\u{E711}";
/// Warning for a hung window.
const G_WARNING: &str = "\u{E7BA}";
/// Fixed Whole PC row: cells (x) Processor, GPU, RAM, width 106.
const PC_CELLS: [f32; 3] = [19.0, 137.0, 255.0];
const PC_CELL_W: f32 = 106.0;
/// End waits for the second click at most this many ms (then the button returns).
const T_CONFIRM: usize = 4;

/// Segoe Fluent Icons glyph for a group.
pub fn group_glyph(i: GroupIcon) -> &'static str {
    match i {
        GroupIcon::You => "\u{E77B}",
        GroupIcon::Media => "\u{E8B2}",
        GroupIcon::Agent => "\u{E8BD}",
        GroupIcon::Batch => "\u{E756}",
        GroupIcon::Server => "\u{E90F}",
        GroupIcon::Image => "\u{EB9F}",
        GroupIcon::Model => "\u{E99A}",
        GroupIcon::Render => "\u{E714}",
        GroupIcon::Emulator => "\u{E8EA}",
        GroupIcon::Build => "\u{E943}",
        GroupIcon::System => "\u{E770}",
        GroupIcon::Other => "\u{E9F5}",
        GroupIcon::Orphans => "\u{E74D}",
    }
}

/// Snapshot scene (snapshot mode and the demo).
pub use crate::demo::DemoScene as Scene;

/// How the window runs.
#[derive(Clone, Debug, PartialEq)]
pub enum RunKind {
    /// The real app: single instance, Startup shortcut, Windows notification.
    Normal,
    /// Demo instance: own window classes (does not clash with the real one), nothing is written, no engine.
    /// `tray` = a tray icon like the real app (measuring); without it the panel stays open until Esc and closes the demo.
    /// `open` = the panel shows right after start.
    Demo { tray: bool, open: bool },
    /// Observe mode: the real measuring with an engine that never changes anything; own window classes, writes only log.txt.
    /// `tray` and `open` as in the demo (without the tray icon the panel always opens).
    Observe { tray: bool, open: bool },
}

impl RunKind {
    /// A tray icon exists in this run (the real app, `--demo --tray`, `--observe --tray`).
    fn tray(&self) -> bool {
        match self {
            RunKind::Normal => true,
            RunKind::Demo { tray, .. } | RunKind::Observe { tray, .. } => *tray,
        }
    }

    /// The panel shows right after start: the demo and observe mode with `open`, and the real app while the one time
    /// "Start with Windows?" offer is unanswered (so the offer is seen at the first start without a click on the tray icon).
    fn opens_at_start(&self, s: &Snapshot) -> bool {
        match self {
            RunKind::Normal => show_offer(s),
            RunKind::Demo { open, .. } | RunKind::Observe { open, .. } => *open,
        }
    }

    /// May this run write files (log.txt in the data folder)? The demo never writes anything.
    fn may_write_files(&self) -> bool {
        !matches!(self, RunKind::Demo { .. })
    }

    /// May this run change Windows (the Startup shortcut, notifications, the one time offer)? Only the real app.
    fn may_change_startup(&self) -> bool {
        matches!(self, RunKind::Normal)
    }

    /// The line in log.txt when the engine thread ended on quit (the observe mode never changed anything).
    fn quit_line(&self) -> &'static str {
        match self {
            RunKind::Observe { .. } => "yieldwren quits, the observe mode changed nothing",
            _ => "yieldwren quits, the engine restored everything",
        }
    }
}

/// Snapshot source: the real engine or the demo. `thread` ends after Command::Quit (the window waits for it).
pub struct Source {
    pub link: Link,
    pub thread: Option<JoinHandle<()>>,
}

/// Notice for the window that there is a new snapshot (called by the engine thread).
pub type Notice = Box<dyn Fn() + Send + Sync>;

pub struct Options {
    pub run_kind: RunKind,
    pub dark: Option<bool>,
    /// Creates the source only after the window exists (it gets a notify that posts WM_APP_SNAPSHOT).
    pub source: Box<dyn FnOnce(Notice) -> Source>,
}

// --- Colors ---

#[derive(Clone, Copy, Debug)]
struct Colors {
    surface: u32,
    footer: u32,
    border: u32,
    line: u32,
    text: u32,
    text2: u32,
    text3: u32,
    accent: u32,
    on_accent: u32,
    meter: u32,
    meter_trace: u32,
    above: u32,
    above_footer: u32,
    footer_on: u32,
    pressed: u32,
    field: u32,
    field_border: u32,
    off: u32,
    ok: u32,
    error: u32,
}

fn colors(dark: bool) -> Colors {
    let t = draw::Theme::new(dark, highlight_color().map(draw::from_cref));
    if dark {
        Colors {
            surface: 0x2C_2C_2C,
            footer: 0x20_20_20,
            border: 0x3D_3D_3D,
            line: 0x3B_3B_3B,
            text: 0xFF_FF_FF,
            text2: 0xD2_D2_D2,
            text3: 0x9F_9F_9F,
            accent: t.highlight,
            on_accent: 0x00_00_00,
            meter: t.highlight,
            meter_trace: 0x45_45_45,
            above: 0x3A_3A_3A,
            above_footer: 0x2D_2D_2D,
            footer_on: 0x3A_3A_3A,
            pressed: 0x33_33_33,
            field: 0x37_37_37,
            field_border: 0x40_40_40,
            off: 0xA8_A8_A8,
            ok: 0x5F_D6_8E,
            error: 0xFF_7B_7B,
        }
    } else {
        Colors {
            surface: 0xF9_F9_F9,
            footer: 0xF1_F1_F1,
            border: 0xE0_E0_E0,
            line: 0xE5_E5_E5,
            text: 0x1A_1A_1A,
            text2: 0x62_62_62,
            text3: 0x8A_8A_8A,
            accent: t.highlight,
            on_accent: 0xFF_FF_FF,
            meter: if t.highlight == 0x00_5F_B8 { 0x0F_7B_DB } else { t.highlight },
            meter_trace: 0xEB_EB_EB,
            above: 0xF0_F0_F0,
            above_footer: 0xE8_E8_E8,
            footer_on: 0xE0_E0_E0,
            pressed: 0xF5_F5_F5,
            field: 0xFD_FD_FD,
            field_border: 0xE5_E5_E5,
            off: 0x5E_5E_5E,
            ok: 0x10_7C_41,
            error: 0xC4_2B_1C,
        }
    }
}

struct Fonts {
    t14: Font,
    t12: Font,
    h18: Font,
    ic16: Font,
    ic14: Font,
    ic12: Font,
}

impl Fonts {
    fn new(s: f32) -> Fonts {
        let p = |v: f32| (v * s).round() as i32;
        Fonts {
            t14: Font::new(p(14.0), FW_NORMAL),
            t12: Font::new(p(12.0), FW_NORMAL),
            // named instance of the variable font (weight 600), otherwise GDI synthesizes a bolder font
            h18: Font::with_name("Segoe UI Variable Display Semibold", p(18.0), FW_NORMAL),
            ic16: icon_font(p(16.0), true),
            ic14: icon_font(p(14.0), true),
            ic12: icon_font(p(12.0), true),
        }
    }
}

/// Drawing in px at 100 %, converted by the scale. `dy` shifts everything below the header by the Whole PC row.
#[derive(Clone, Copy)]
struct K<'a> {
    p: &'a Canvas,
    s: f32,
    f: Colors,
    ps: &'a Fonts,
    dy: f32,
}

impl K<'_> {
    fn o(&self, x: f32, y: f32, w: f32, h: f32) -> Bounds {
        let y = y + self.dy;
        let (x0, y0) = ((x * self.s).round() as i32, (y * self.s).round() as i32);
        let (x1, y1) = (((x + w) * self.s).round() as i32, ((y + h) * self.s).round() as i32);
        Bounds { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
    }
    fn fill(&self, x: f32, y: f32, w: f32, h: f32, c: u32) {
        self.p.fill(self.o(x, y, w, h), c);
    }
    fn shape(&self, x: f32, y: f32, w: f32, h: f32, r: f32, c: u32) {
        self.p.shape(self.o(x, y, w, h), r * self.s, c);
    }
    /// Rounded rectangle with a 1 px border (CSS border).
    #[allow(clippy::too_many_arguments)] // drawing primitives take a rectangle, colours and flags as plain values
    fn ram(&self, x: f32, y: f32, w: f32, h: f32, r: f32, border: u32, fill: u32) {
        self.shape(x, y, w, h, r, border);
        let t = 1.0 / self.s * self.s.max(1.0).round();
        self.shape(x + t, y + t, w - 2.0 * t, h - 2.0 * t, (r - t).max(0.0), fill);
    }
    fn circle(&self, cx: f32, cy: f32, r: f32, c: u32) {
        self.shape(cx - r, cy - r, 2.0 * r, 2.0 * r, r, c);
    }
    #[allow(clippy::too_many_arguments)] // drawing primitives take a rectangle, colours and flags as plain values
    fn text(&self, font_ref: &Font, c: u32, t: &str, x: f32, y: f32, w: f32, h: f32, dev: u32) {
        self.p.text(font_ref, c, t, self.o(x, y, w, h), dev | DT_SINGLELINE | DT_VCENTER | DT_NOCLIP);
    }
    /// Text on several lines (word wrap), clipped to the rectangle.
    #[allow(clippy::too_many_arguments)] // drawing primitives take a rectangle, colours and flags as plain values
    fn text_more(&self, font_ref: &Font, c: u32, t: &str, x: f32, y: f32, w: f32, h: f32) {
        self.p.text(font_ref, c, t, self.o(x, y, w, h), DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS);
    }
    fn width(&self, font_ref: &Font, t: &str) -> f32 {
        self.p.width(font_ref, t) as f32 / self.s
    }
    /// Number of lines of wrapped 12 px text at width `w`.
    fn rows(&self, font_ref: &Font, t: &str, w: f32) -> usize {
        let h = self.p.text_height(font_ref, t, (w * self.s).round() as i32) as f32 / self.s;
        ((h / 16.0).round() as usize).max(1)
    }
    #[allow(clippy::too_many_arguments)] // drawing primitives take a rectangle, colours and flags as plain values
    fn icon(&self, font_ref: &Font, c: u32, g: &str, x: f32, y: f32, w: f32, h: f32) {
        self.text(font_ref, c, g, x, y, w, h, DT_CENTER);
    }
    /// State icon (shape like in the tray) of size `v` at (x, y).
    fn state_icon(&self, st: TrayState, x: f32, y: f32, v: f32, color: u32) {
        let n = (v * self.s).round() as i32;
        let px = draw::state_pixels(st, n, color);
        self.p.put_alpha((x * self.s).round() as i32, ((y + self.dy) * self.s).round() as i32, n, n, &px);
    }
}

// --- Panel elements ---

#[derive(Clone, PartialEq, Eq, Debug)]
enum Element {
    GameIcon,
    /// Button by a group (id).
    RowButton(String),
    Gear,
    Back,
    Minus,
    Plus,
    GameSwitch,
    StartupSwitch,
    LocalModelsSwitch,
    /// Language segment (index into LANGUAGE_CHOICES).
    Language(usize),
    OfferYes,
    OfferNo,
}

/// Number columns: (x, width) processor, GPU, RAM.
const COLUMNS: [(f32, f32); 3] = [(183.0, 42.0), (231.0, 42.0), (279.0, 52.0)];
const BUTTON_X: f32 = 337.0;
const DIAL_X: f32 = 256.0;
const DIAL_W: f32 = 106.0;
const SETTINGS_SWITCH_X: f32 = 322.0;
/// Language segments Auto, EN, SK: x of the first and the width of one.
const LANG_X: f32 = 239.0;
const LANG_W: f32 = 41.0;
/// Offer buttons (x, width): Not now and Yes at the bottom right of the offer box.
const OFFER_NO: (f32, f32) = (205.0, 82.0);
const OFFER_YES: (f32, f32) = (295.0, 62.0);

/// Everything needed to draw the panel (even without a window, for the snapshot mode).
struct Look {
    s: Snapshot,
    ram_total: u64,
    active_rows: Vec<usize>,
    waiting_rows: Vec<usize>,
    layout: Layout,
    shift: f32,
    config: bool,
    hover: Option<Element>,
    hover_row: Option<String>,
    pressed: Option<Element>,
    bubble: Option<String>,
    /// id of the group whose End waits for the second click (red button).
    confirming: Option<String>,
    /// Demo timeline frames only: draw a mouse pointer over the hovered row button (the GIF has no real cursor).
    pointer: bool,
}

/// Order and layout of a snapshot: in a game (manual too) AI groups at the lowest priority go to "waiting while you play", the Whole PC row
/// only with data from the engine.
fn order_and_layout(s: &Snapshot, ram_total: u64, max_h: f32) -> (Vec<usize>, Vec<usize>, Layout) {
    let (a, c) = sort_groups(&s.groups, ram_total, game_on(s));
    let r = Layout::with_upper(a.len(), c.len(), upper_height(s), max_h);
    (a, c, r)
}

impl Look {
    fn new(s: Snapshot, ram_total: u64, max_h: f32) -> Look {
        let (a, c, layout) = order_and_layout(&s, ram_total, max_h);
        Look {
            s,
            ram_total,
            active_rows: a,
            waiting_rows: c,
            layout,
            shift: 0.0,
            config: false,
            hover: None,
            hover_row: None,
            pressed: None,
            bubble: None,
            confirming: None,
            pointer: false,
        }
    }

    /// Index of the group in row `i` (active, then waiting).
    fn row_index(&self, i: usize) -> Option<usize> {
        if i < self.active_rows.len() {
            Some(self.active_rows[i])
        } else {
            self.waiting_rows.get(i - self.active_rows.len()).copied()
        }
    }

    fn row_count(&self) -> usize {
        self.active_rows.len() + self.waiting_rows.len()
    }

    fn lang(&self) -> Lang {
        lang(&self.s)
    }

    /// Settings rows (glyph, heading, subtitle, x of the control) in the window language.
    fn settings_rows(&self) -> [(&'static str, &'static str, &'static str, f32); SETTINGS_ROWS] {
        let l = self.lang();
        [
            (G_STOPWATCH, text(l, T::SetAway), text(l, T::SetAwayHint), DIAL_X),
            (G_GAMEPAD, text(l, T::SetGameAuto), text(l, T::SetGameAutoHint), SETTINGS_SWITCH_X),
            (G_POWER, text(l, T::SetStart), text(l, T::SetStartHint), SETTINGS_SWITCH_X),
            (G_CHIP, text(l, T::SetLocalModels), text(l, T::SetLocalModelsHint), SETTINGS_SWITCH_X),
            (G_GLOBE, text(l, T::SetLanguage), language_subtitle(&self.s.config.language, l), LANG_X),
        ]
    }

    /// Settings rows: (row y, lock y, footer y) from text measurement.
    fn settings_layout(&self, k: &K) -> (Vec<f32>, f32, f32) {
        let rows: Vec<usize> = self.settings_rows().iter().map(|(_, _, under, x)| k.rows(&k.ps.t12, under, x - 8.0 - 51.0)).collect();
        let dim = k.rows(&k.ps.t12, text(self.lang(), T::SetFooter), 322.0);
        settings_layout(&rows, dim)
    }

    fn height(&self, k: &K) -> f32 {
        if self.config {
            self.settings_layout(k).2 + FOOTER_H + 1.0
        } else {
            self.layout.height()
        }
    }

    fn footer_y(&self, k: &K) -> f32 {
        if self.config {
            self.settings_layout(k).2
        } else {
            self.layout.footer_y()
        }
    }

    /// Item under point (x, y) in px at 100 %.
    fn item_at(&self, k: &K, x: f32, y: f32) -> Option<Element> {
        let yp = self.footer_y(k);
        if (339.0..371.0).contains(&x) && (yp + 8.0..yp + 40.0).contains(&y) {
            return Some(Element::Gear);
        }
        if self.config {
            if (13.0..45.0).contains(&x) && (15.0..47.0).contains(&y) {
                return Some(Element::Back);
            }
            let (ys, lock_y, _) = self.settings_layout(k);
            let end = |i: usize| if i + 1 < ys.len() { ys[i + 1] - 1.0 } else { lock_y - 1.0 };
            let cy0 = (ys[0] + end(0)) / 2.0;
            if (cy0 - 16.0..cy0 + 16.0).contains(&y) {
                if (DIAL_X..DIAL_X + 28.0).contains(&x) {
                    return Some(Element::Minus);
                }
                if (DIAL_X + DIAL_W - 28.0..DIAL_X + DIAL_W).contains(&x) {
                    return Some(Element::Plus);
                }
            }
            // toggle: the whole row toggles (like the Game mode field)
            for (i, item) in [(1, Element::GameSwitch), (2, Element::StartupSwitch), (3, Element::LocalModelsSwitch)] {
                if (ys[i]..end(i)).contains(&y) && (13.0..367.0).contains(&x) {
                    return Some(item);
                }
            }
            let cy4 = (ys[4] + end(4)) / 2.0;
            if (cy4 - 14.0..cy4 + 14.0).contains(&y) && (LANG_X..LANG_X + 3.0 * LANG_W).contains(&x) {
                return Some(Element::Language(((x - LANG_X) / LANG_W) as usize));
            }
            return None;
        }
        if show_offer(&self.s) {
            let by = OFFER_Y + OFFER_H - 36.0;
            if (by..by + 28.0).contains(&y) {
                if (OFFER_NO.0..OFFER_NO.0 + OFFER_NO.1).contains(&x) {
                    return Some(Element::OfferNo);
                }
                if (OFFER_YES.0..OFFER_YES.0 + OFFER_YES.1).contains(&x) {
                    return Some(Element::OfferYes);
                }
            }
        }
        let up = self.layout.up;
        if (13.0..367.0).contains(&x) && (FIELD_Y + up..FIELD_Y + up + FIELD_H).contains(&y) {
            return Some(Element::GameIcon);
        }
        let i = self.layout.row_at(y, self.shift)?;
        let p = &self.s.groups[self.row_index(i)?];
        let y0 = self.layout.rows_y() + self.layout.row_y(i) - self.shift;
        if has_button(p) && (BUTTON_X..BUTTON_X + 28.0).contains(&x) && (y0 + 8.0..y0 + 36.0).contains(&y) {
            return Some(Element::RowButton(p.id.clone()));
        }
        None
    }

    /// id of the group in the row under the point.
    fn row_at(&self, x: f32, y: f32) -> Option<String> {
        if self.config || !(13.0..367.0).contains(&x) {
            return None;
        }
        let i = self.layout.row_at(y, self.shift)?;
        self.row_index(i).map(|j| self.s.groups[j].id.clone())
    }
}

/// Toggle 40 x 20 (WinUI style) at (x, y).
fn toggle(k: &K, x: f32, y: f32, on: bool, above: bool, press: bool, under: u32) {
    let f = k.f;
    let cy = y + 10.0;
    if on {
        k.shape(x, y, 40.0, 20.0, 10.0, f.accent);
    } else {
        k.ram(x, y, 40.0, 20.0, 10.0, f.off, if above { f.above } else { under });
    }
    let color = if on { f.on_accent } else { f.off };
    if press {
        // capsule 17 x 14, stretched towards the middle
        let x0 = if on { x + 40.0 - 3.0 - 17.0 } else { x + 3.0 };
        k.shape(x0, cy - 7.0, 17.0, 14.0, 7.0, color);
    } else {
        let cx = if on { x + 30.0 } else { x + 10.0 };
        k.circle(cx, cy, if above { 7.0 } else { 6.0 }, color);
    }
}

fn state_icon_color(f: &Colors, st: TrayState) -> u32 {
    match st {
        TrayState::Away => f.accent,
        TrayState::Present => f.text,
        TrayState::Game => f.ok,
        TrayState::VramWarning => f.error,
    }
}

fn draw(k: &K, v: &Look) {
    let f = k.f;
    let ps = k.ps;
    let l = v.lang();
    let w = PW;
    let h = v.height(k);
    k.p.set_clip(None);
    k.fill(0.0, 0.0, w, h, f.surface);
    if v.config {
        draw_settings(k, v);
    } else {
        draw_list(k, v);
    }
    // footer
    let yp = v.footer_y(k);
    k.fill(0.0, yp, w, h - yp, f.footer);
    k.fill(0.0, yp, w, 1.0, f.line);
    if v.config {
        k.text(&ps.t12, f.text2, &tf(l, T::Version, &[env!("CARGO_PKG_VERSION")]), 17.0, yp, 200.0, FOOTER_H, DT_LEFT);
    } else {
        let s = &v.s;
        k.icon(&ps.ic14, f.text2, G_CHIP, 17.0, yp, 14.0, FOOTER_H);
        let mut x = 17.0 + 14.0 + 8.0;
        let vram_word = text(l, T::Vram);
        k.text(&ps.t12, f.text2, vram_word, x, yp, 140.0, FOOTER_H, DT_LEFT);
        x += k.width(&ps.t12, vram_word) + 8.0;
        let value = if s.vram_total > 0 { vram_text(s.vram_used, s.vram_total, l) } else { text(l, T::VramUnknown).to_string() };
        k.text(&ps.t12, f.text, &value, x, yp, 140.0, FOOTER_H, DT_LEFT);
        x += k.width(&ps.t12, &value) + 8.0;
        if s.vram_total > 0 {
            let cy = yp + FOOTER_H / 2.0;
            k.shape(x, cy - 2.0, 64.0, 4.0, 2.0, f.meter_trace);
            let fraction = s.vram_used as f32 / s.vram_total as f32;
            // A threshold of 0 means the card size is unknown: no warning and no threshold mark.
            let threshold = s.config.vram_threshold_bytes;
            let above_threshold = s.vram_warning || (threshold > 0 && s.vram_used > threshold);
            let vw = fill_width(fraction, 64.0, s.vram_used == 0);
            if vw > 0.0 {
                k.shape(x, cy - 2.0, vw, 4.0, 2.0, if above_threshold { f.error } else { f.meter });
            }
            if threshold > 0 {
                let xp = x + (threshold as f32 / s.vram_total as f32).min(1.0) * 64.0;
                k.fill(xp.floor(), cy - 4.0, 1.0, 8.0, f.text2);
            }
        }
    }
    let (bg, glyph) = if v.pressed == Some(Element::Gear) {
        (Some(f.pressed), f.text2)
    } else if v.hover == Some(Element::Gear) {
        (Some(f.above_footer), f.text)
    } else if v.config {
        (Some(f.footer_on), f.text)
    } else {
        (None, f.text)
    };
    if let Some(c) = bg {
        k.shape(339.0, yp + 8.0, 32.0, 32.0, 4.0, c);
    }
    k.icon(&ps.ic16, glyph, G_GEAR, 339.0, yp + 8.0, 32.0, 32.0);
    k.p.outline(Bounds { x: 0, y: 0, w: k.p.w, h: k.p.h }, 1, f.border);
}

fn draw_list(k0: &K, v: &Look) {
    let f = k0.f;
    let ps = k0.ps;
    let s = &v.s;
    let l = v.lang();
    // header: state icon, heading, sentence (a message of the engine wins, in the error colour)
    let st = tray_state(s);
    k0.state_icon(st, 21.0, 19.0, 20.0, state_icon_color(&f, st));
    k0.text(&ps.h18, f.text, state_heading(st, l), 55.0, 15.0, 308.0, 24.0, DT_LEFT | DT_END_ELLIPSIS);
    let (sentence, bad) = header_text(s, l);
    k0.text_more(&ps.t12, if bad { f.error } else { f.text2 }, &sentence, 55.0, 41.0, 308.0, 32.0);
    let offer = if show_offer(s) { OFFER_SHIFT } else { 0.0 };
    if offer > 0.0 {
        draw_offer(k0, v);
    }
    if show_whole_pc(s) {
        draw_whole_pc(&K { dy: offer, ..*k0 }, s, l);
    }
    // everything below the header shifted by the Whole PC row
    let k = &K { dy: v.layout.up, ..*k0 };
    // Game mode field
    let on = game_on(s);
    let above = v.hover == Some(Element::GameIcon);
    let field = if above { mix(f.field, f.text, 0.04) } else { f.field };
    k.ram(13.0, FIELD_Y, 354.0, FIELD_H, 4.0, f.field_border, field);
    k.icon(&ps.ic16, f.text, G_GAMEPAD, 24.0, FIELD_Y, 20.0, FIELD_H);
    k.text(&ps.t14, f.text, text(l, T::GameMode), 56.0, 92.0, 250.0, 18.0, DT_LEFT);
    k.text(&ps.t12, if on { f.accent } else { f.text2 }, game_subtitle(s, l), 56.0, 110.0, 250.0, 16.0, DT_LEFT | DT_END_ELLIPSIS);
    toggle(k, 314.0, 99.0, on, above, v.pressed == Some(Element::GameIcon), field);
    // line and section
    k.fill(1.0, LINE_Y, PW - 2.0, 1.0, f.line);
    k.text(&ps.t12, f.text2, text(l, T::Groups), 19.0, SECTION_Y, 150.0, SECTION_H, DT_LEFT);
    for (j, key) in [T::Cpu, T::Gpu, T::Ram].iter().enumerate() {
        let (x, w) = COLUMNS[j];
        k.text(&ps.t12, f.text2, text(l, *key), x, SECTION_Y, w, SECTION_H, DT_RIGHT);
    }
    // list (scrolls, clipped to its area)
    let r = v.layout;
    let game = game_on(s);
    let clip = k.o(0.0, ROWS_Y, PW, r.list_h);
    k.p.set_clip(Some(clip));
    if !v.waiting_rows.is_empty() {
        let y = ROWS_Y + r.waiting_section_y() - v.shift;
        k.text(&ps.t12, f.text2, waiting_heading(game, l), 19.0, y, 200.0, SECTION_H, DT_LEFT);
    }
    let mut bubble: Option<(f32, String, bool)> = None;
    let mut pointer_y: Option<f32> = None;
    for i in 0..v.row_count() {
        let y = ROWS_Y + r.row_y(i) - v.shift;
        if y + ROW_H < ROWS_Y || y > ROWS_Y + r.list_h {
            continue;
        }
        let Some(ix) = v.row_index(i) else { continue };
        let p = &s.groups[ix];
        let row_above = v.hover_row.as_deref() == Some(p.id.as_str());
        let background = if row_above { f.above } else { f.surface };
        if row_above {
            k.shape(13.0, y, 354.0, ROW_H, 4.0, f.above);
        }
        draw_row(k, p, y, background, v, v.ram_total, game);
        if v.pointer && row_above && has_button(p) {
            pointer_y = Some(y);
        }
        if v.bubble.as_deref() == Some(p.id.as_str()) && has_button(p) {
            let confirm = v.confirming.as_deref() == Some(p.id.as_str());
            bubble = Some((y + 8.0, bubble_text(p, confirm, game, l), confirm));
        }
    }
    if r.scrolling() {
        let (y0, y1) = (ROWS_Y + 4.0, ROWS_Y + r.list_h - 4.0);
        let length = ((y1 - y0) * r.list_h / r.content_h()).max(16.0);
        let yz = y0 + (y1 - y0 - length) * v.shift / r.max_scroll().max(1.0);
        k.shape(371.0, yz, 3.0, length, 1.5, f.text3);
    }
    k.p.set_clip(None);
    // bubble over a button: right edge at the right edge of the button, 6 px above it; the End confirmation left of
    // the button in the same row (text in `error`)
    if let Some((yt, t, confirm)) = bubble {
        let bw = k.width(&ps.t12, &t) + 20.0;
        let (bx, by) = bubble_position(confirm, yt, bw);
        k.ram(bx, by, bw, 30.0, 6.0, f.border, f.surface);
        k.text(&ps.t12, if confirm { f.error } else { f.text }, &t, bx + 10.0, by + 6.0, bw - 20.0, 17.0, DT_LEFT);
    }
    if let Some(y) = pointer_y {
        draw_pointer(k, BUTTON_X + 15.0, y + ROW_H / 2.0 - 2.0);
    }
}

/// A plain arrow mouse pointer with its tip at (x, y), black outline and white fill (demo timeline frames only).
fn draw_pointer(k: &K, x: f32, y: f32) {
    let p = |dx: f32, dy: f32| ((x + dx) * k.s, (y + dy + k.dy) * k.s);
    let (black, white) = (0x00_0000, 0xFF_FFFF);
    k.p.triangle(p(0.0, 0.0), p(0.0, 19.0), p(13.5, 13.5), black);
    k.p.triangle(p(4.6, 12.0), p(8.6, 21.5), p(11.8, 20.0), black);
    k.p.triangle(p(4.6, 12.0), p(7.8, 11.6), p(11.8, 20.0), black);
    k.p.triangle(p(1.3, 3.2), p(1.3, 15.8), p(10.4, 12.4), white);
    k.p.triangle(p(5.4, 13.0), p(8.9, 20.0), p(10.4, 19.3), white);
}

/// Offer box below the header (first start): question, hint and the buttons Not now and Yes.
fn draw_offer(k: &K, v: &Look) {
    let f = k.f;
    let ps = k.ps;
    let l = v.lang();
    let y0 = OFFER_Y;
    k.ram(13.0, y0, 354.0, OFFER_H, 4.0, f.field_border, f.field);
    k.icon(&ps.ic16, f.accent, G_POWER, 24.0, y0 + 8.0, 20.0, 22.0);
    k.text(&ps.t14, f.text, text(l, T::StartOffer), 56.0, y0 + 10.0, 300.0, 18.0, DT_LEFT | DT_END_ELLIPSIS);
    k.text_more(&ps.t12, f.text2, text(l, T::StartOfferHint), 56.0, y0 + 30.0, 300.0, 32.0);
    let by = y0 + OFFER_H - 36.0;
    for (item, (x, w), key, accent) in [(Element::OfferNo, OFFER_NO, T::NotNow, false), (Element::OfferYes, OFFER_YES, T::Yes, true)] {
        let press = v.pressed.as_ref() == Some(&item);
        let above = v.hover.as_ref() == Some(&item);
        if accent {
            k.shape(x, by, w, 28.0, 4.0, if press { mix(f.accent, f.surface, 0.3) } else { f.accent });
        } else {
            k.ram(
                x,
                by,
                w,
                28.0,
                4.0,
                f.field_border,
                if press {
                    f.pressed
                } else if above {
                    f.above
                } else {
                    f.surface
                },
            );
        }
        k.text(&ps.t12, if accent { f.on_accent } else { f.text }, text(l, key), x, by, w, 28.0, DT_CENTER);
    }
}

/// Whole PC row at the top below the state: heading, on the right the hung foreground window tag, three cells
/// with the last value and a graph for a minute (area `meter` blended with the trace, top edge `meter`).
fn draw_whole_pc(k: &K, s: &Snapshot, l: Lang) {
    let f = k.f;
    let ps = k.ps;
    let y0 = WHOLE_PC_Y;
    k.text(&ps.t12, f.text2, text(l, T::WholePc), 19.0, y0, 150.0, 16.0, DT_LEFT);
    let (subtitle, bad) = whole_pc_subtitle(s, l);
    if bad {
        let w = k.width(&ps.t12, &subtitle).min(220.0);
        k.text(&ps.t12, f.error, &subtitle, 361.0 - w, y0, w, 16.0, DT_LEFT | DT_END_ELLIPSIS);
        k.icon(&ps.ic12, f.error, G_WARNING, 361.0 - w - 6.0 - 14.0, y0, 14.0, 16.0);
    }
    let c = &s.whole_pc;
    let ram_text = if c.ram_total > 0 {
        vram_text((last_one(&c.ram) as f64 / 100.0 * c.ram_total as f64) as u64, c.ram_total, l)
    } else {
        text_percent(last_one(&c.ram), l)
    };
    let cells = [
        (text(l, T::Cpu), &c.processor, text_percent(last_one(&c.processor), l)),
        (text(l, T::Gpu), &c.gpu, text_percent(last_one(&c.gpu), l)),
        (text(l, T::Ram), &c.ram, ram_text),
    ];
    for (j, (title_text, values, text)) in cells.iter().enumerate() {
        let x = PC_CELLS[j];
        k.text(&ps.t12, f.text2, title_text, x, y0 + 18.0, PC_CELL_W, 16.0, DT_LEFT);
        let zero = values.is_empty();
        k.text(&ps.t12, if zero { f.text3 } else { f.text }, text, x, y0 + 18.0, PC_CELL_W, 16.0, DT_RIGHT);
        k.shape(x, y0 + 36.0, PC_CELL_W, 16.0, 2.0, f.meter_trace);
        let o = k.o(x, y0 + 36.0, PC_CELL_W, 16.0);
        let edge = k.s.round().max(1.0) as i32;
        let work_area = mix(f.meter_trace, f.meter, if f.surface < 0x80_80_80 { 0.25 } else { 0.3 });
        for (column, v) in graph_columns(values, o.w, o.h).into_iter().enumerate() {
            if v > 0 {
                let xs = o.x + column as i32;
                k.p.fill(Bounds { x: xs, y: o.y + o.h - v, w: 1, h: v }, work_area);
                k.p.fill(Bounds { x: xs, y: o.y + o.h - v, w: 1, h: edge.min(v) }, f.meter);
            }
        }
    }
}

fn draw_row(k: &K, p: &GroupRow, y: f32, background: u32, v: &Look, ram_total: u64, game: bool) {
    let f = k.f;
    let ps = k.ps;
    let l = v.lang();
    let mute = |c: u32| if p.paused_flag || p.freed { mix(background, c, 0.55) } else { c };
    k.icon(&ps.ic16, mute(f.text2), group_glyph(p.icon), 19.0, y + 12.0, 20.0, 20.0);
    k.text(&ps.t14, mute(f.text), p.name.get(l), 49.0, y + 5.0, 126.0, 18.0, DT_LEFT | DT_END_ELLIPSIS);
    k.text(&ps.t12, f.text2, &row_subtitle(p, game, l), 49.0, y + 23.0, 126.0, 16.0, DT_LEFT | DT_END_ELLIPSIS);
    let muted_bar = p.paused_flag || p.freed;
    let ram_share = if ram_total > 0 { p.ram_bytes as f32 / ram_total as f32 } else { 0.0 };
    let columns = [
        (text_percent(p.processor, l), p.processor / 100.0, is_zero_percent(p.processor)),
        (text_percent(p.gpu, l), p.gpu / 100.0, is_zero_percent(p.gpu)),
        (text_gb(p.ram_bytes, l), ram_share, is_zero_gb(p.ram_bytes)),
    ];
    for (j, (t, fraction, zero)) in columns.iter().enumerate() {
        let (x, w) = COLUMNS[j];
        k.text(&ps.t12, if *zero { f.text3 } else { f.text }, t, x, y + 10.0, w, 16.0, DT_RIGHT);
        k.shape(x, y + 29.0, w, 4.0, 2.0, f.meter_trace);
        let vw = fill_width(*fraction, w, *zero);
        if vw > 0.0 {
            k.shape(x, y + 29.0, vw, 4.0, 2.0, if muted_bar { f.text3 } else { f.meter });
        }
    }
    let Some(tl) = button(p) else { return };
    let item = Element::RowButton(p.id.clone());
    let above = v.hover.as_ref() == Some(&item);
    let press = v.pressed.as_ref() == Some(&item);
    let confirm = tl == RowButton::End && v.confirming.as_deref() == Some(p.id.as_str());
    let (bg, glyph) = if confirm {
        (Some(f.error), f.on_accent)
    } else if press {
        (Some(f.pressed), f.text2)
    } else if above {
        (Some(f.meter_trace), f.text)
    } else if tl == RowButton::Resume {
        (Some(f.above), f.text)
    } else {
        (None, f.text2)
    };
    if let Some(c) = bg {
        k.shape(BUTTON_X, y + 8.0, 28.0, 28.0, 4.0, c);
    }
    k.icon(&ps.ic14, glyph, button_glyph(tl), BUTTON_X, y + 8.0, 28.0, 28.0);
}

/// Glyph of a row button; each button has its own (Free must not look like Pause).
fn button_glyph(tl: RowButton) -> &'static str {
    match tl {
        RowButton::Pause => G_PAUSE,
        RowButton::FreeVram => G_FREE,
        RowButton::Resume => G_PLAY,
        RowButton::End => G_CANCEL,
    }
}

/// Bubble position (x, y) for a button whose top edge is `yt`: below the row, right edge at the right edge of the button,
/// for the normal bubble and the End confirmation alike. It never covers the name, subtitle or numbers of its own row nor the
/// row above it (regression: the bubble over Resume in a game covered the numbers of the row above). Below the last row it
/// reaches into the footer (30 px of 48), not outside the panel.
fn bubble_position(_confirm: bool, yt: f32, bw: f32) -> (f32, f32) {
    (BUTTON_X + 28.0 - bw, yt - 8.0 + ROW_H + 2.0)
}

fn draw_settings(k: &K, v: &Look) {
    let f = k.f;
    let ps = k.ps;
    let n = &v.s.config;
    // header: back and heading
    match (&v.pressed, &v.hover) {
        (Some(Element::Back), _) => k.shape(13.0, 15.0, 32.0, 32.0, 4.0, f.pressed),
        (_, Some(Element::Back)) => k.shape(13.0, 15.0, 32.0, 32.0, 4.0, f.above),
        _ => {}
    }
    let l = v.lang();
    k.icon(&ps.ic16, f.text, G_BACK, 13.0, 15.0, 32.0, 32.0);
    k.text(&ps.h18, f.text, text(l, T::Settings), 53.0, HEADER_Y, 250.0, SETTINGS_HEADER_H, DT_LEFT);
    let (ys, yz, _) = v.settings_layout(k);
    let ends: Vec<f32> = (0..ys.len()).map(|i| if i + 1 < ys.len() { ys[i + 1] - 1.0 } else { yz - 1.0 }).collect();
    let rows = v.settings_rows();
    for (i, (glyph, heading, under, ctrl_x)) in rows.iter().enumerate() {
        let (y0, y1) = (ys[i], ends[i]);
        let rh = y1 - y0;
        let tw = ctrl_x - 8.0 - 51.0;
        let pr = k.rows(&ps.t12, under, tw) as f32;
        let th = 18.0 + 16.0 * pr;
        let you = y0 + (rh - th) / 2.0;
        k.icon(&ps.ic16, f.text, glyph, 19.0, y0, 20.0, rh);
        k.text(&ps.t14, f.text, heading, 51.0, you, tw, 18.0, DT_LEFT | DT_END_ELLIPSIS);
        k.text_more(&ps.t12, f.text2, under, 51.0, you + 18.0, tw, 16.0 * pr);
        let cy = y0 + rh / 2.0;
        match i {
            0 => {
                let (x, w) = (DIAL_X, DIAL_W);
                k.ram(x, cy - 16.0, w, 32.0, 4.0, f.field_border, f.field);
                for (item, bx) in [(Element::Minus, x + 1.0), (Element::Plus, x + w - 28.0)] {
                    let c = if v.pressed.as_ref() == Some(&item) {
                        Some(f.pressed)
                    } else if v.hover.as_ref() == Some(&item) {
                        Some(f.above)
                    } else {
                        None
                    };
                    if let Some(c) = c {
                        k.shape(bx, cy - 15.0, 27.0, 30.0, 3.0, c);
                    }
                }
                k.icon(&ps.ic12, f.text2, Z_MINUS, x, cy - 16.0, 28.0, 32.0);
                k.icon(&ps.ic12, f.text2, Z_PLUS, x + w - 28.0, cy - 16.0, 28.0, 32.0);
                k.fill(x + 28.0, cy - 15.0, 1.0, 30.0, f.field_border);
                k.fill(x + w - 29.0, cy - 15.0, 1.0, 30.0, f.field_border);
                k.text(&ps.t14, f.text, &tf(l, T::Minutes, &[&n.idle_minutes.to_string()]), x + 29.0, cy - 16.0, w - 58.0, 32.0, DT_CENTER);
            }
            1 => toggle(k, SETTINGS_SWITCH_X, cy - 10.0, n.game_auto, v.hover == Some(Element::GameSwitch), v.pressed == Some(Element::GameSwitch), f.surface),
            2 => toggle(
                k,
                SETTINGS_SWITCH_X,
                cy - 10.0,
                n.start_with_windows,
                v.hover == Some(Element::StartupSwitch),
                v.pressed == Some(Element::StartupSwitch),
                f.surface,
            ),
            3 => toggle(
                k,
                SETTINGS_SWITCH_X,
                cy - 10.0,
                n.local_models,
                v.hover == Some(Element::LocalModelsSwitch),
                v.pressed == Some(Element::LocalModelsSwitch),
                f.surface,
            ),
            _ => {
                // segments Auto, EN, SK; the selected one in the accent colour
                let chosen = language_index(&n.language);
                k.ram(LANG_X, cy - 14.0, 3.0 * LANG_W, 28.0, 4.0, f.field_border, f.field);
                for (j, key) in [T::LangAutoShort, T::LangEnShort, T::LangSkShort].iter().enumerate() {
                    let x = LANG_X + j as f32 * LANG_W;
                    let item = Element::Language(j);
                    if j == chosen {
                        k.shape(x + 2.0, cy - 12.0, LANG_W - 4.0, 24.0, 3.0, f.accent);
                    } else if v.pressed.as_ref() == Some(&item) {
                        k.shape(x + 2.0, cy - 12.0, LANG_W - 4.0, 24.0, 3.0, f.pressed);
                    } else if v.hover.as_ref() == Some(&item) {
                        k.shape(x + 2.0, cy - 12.0, LANG_W - 4.0, 24.0, 3.0, f.above);
                    }
                    k.text(&ps.t12, if j == chosen { f.on_accent } else { f.text }, text(l, *key), x, cy - 14.0, LANG_W, 28.0, DT_CENTER);
                }
            }
        }
        k.fill(1.0, y1, PW - 2.0, 1.0, f.line);
    }
    // row with the lock
    let zt = text(l, T::SetFooter);
    let dim = k.rows(&ps.t12, zt, 322.0) as f32;
    k.icon(&ps.ic14, f.text2, G_LOCK, 19.0, yz + 12.0, 14.0, 16.0);
    k.text_more(&ps.t12, f.text2, zt, 41.0, yz + 12.0, 322.0, 16.0 * dim);
}

/// Helper canvas to measure text (settings layout before the panel canvas exists).
fn with_measurer<R>(s: f32, f: Colors, ps: &Fonts, cb: impl FnOnce(&K) -> R) -> Option<R> {
    let p = Canvas::new(4, 4)?;
    Some(cb(&K { p: &p, s, f, ps, dy: 0.0 }))
}

/// The view of a snapshot scene or of a timeline frame (cursor states like in the design pictures).
fn demo_look(scene: Scene, language: &str, frame: Option<f32>) -> Look {
    let mut s = match frame {
        Some(t) => demo::snapshot_at(t),
        None => demo::snapshot(scene),
    };
    s.config.language = language.to_string();
    let mut v = Look::new(s, DEMO_RAM, 4000.0);
    v.config = frame.is_none() && scene == Scene::Settings;
    if let Some(t) = frame {
        if let Some(c) = demo::cursor_at(t) {
            v.hover = Some(Element::RowButton(c.row.into()));
            v.hover_row = Some(c.row.into());
            v.bubble = c.bubble.then(|| c.row.into());
            v.pointer = true;
        }
        return v;
    }
    match scene {
        // cursor over the Pause button of Renders (hover only, the bubble would cover the row below)
        Scene::Present => {
            v.hover = Some(Element::RowButton("renders".into()));
            v.hover_row = Some("renders".into());
        }
        // the first click on End of the orphaned processes: the red button waits for the second click
        Scene::Away => {
            v.hover = Some(Element::RowButton("orphans".into()));
            v.hover_row = Some("orphans".into());
            v.confirming = Some("orphans".into());
        }
        _ => {}
    }
    v
}

/// Panel snapshot into a BMP without a window (made-up demo data): canvas at scale, drawing, saving. Changes nothing on the PC.
/// `language` is the language setting ("auto", "en", "sk"); `frame` a second of the demo timeline instead of the scene.
pub fn snapshot_bmp(path: &std::path::Path, scene: Scene, dark: bool, scale: f32, language: &str, frame: Option<f32>) -> Result<String, String> {
    let v = demo_look(scene, language, frame);
    let s = scale.max(0.5);
    let f = colors(dark);
    let ps = Fonts::new(s);
    let h = with_measurer(s, f, &ps, |k| v.height(k)).ok_or("canvas")?;
    let (w, hh) = ((PW * s).round() as i32, (h * s).round() as i32);
    let p = Canvas::new(w, hh).ok_or("canvas")?;
    draw(&K { p: &p, s, f, ps: &ps, dy: 0.0 }, &v);
    draw::save_bmp(path, &p.snapshot(), w, hh).map_err(|e| e.to_string())?;
    Ok(format!("{w} x {hh} px, {} x {} at 100%", PW, h))
}

// --- Window ---

/// Own change after a click until the engine confirms it (at most HOLD_MS).
#[derive(Default)]
struct Hold {
    game_icon: Option<(bool, u64)>,
    pause_glyph: Vec<(String, bool, u64)>,
    model: Option<u64>,
    settings: Option<(Settings, u64)>,
}

impl Hold {
    /// Applies held changes to the snapshot from the engine and drops confirmed or old ones.
    fn apply(&mut self, s: &mut Snapshot, t: u64) {
        if let Some((v, until_ms)) = self.game_icon {
            if s.game_manual == v || t > until_ms {
                self.game_icon = None;
            } else {
                s.game_manual = v;
                if v {
                    s.mode = Mode::Game;
                } else if s.mode == Mode::Game {
                    s.mode = Mode::Present;
                }
            }
        }
        self.pause_glyph.retain(|(id, v, until_ms)| {
            let Some(p) = s.groups.iter_mut().find(|p| &p.id == id) else { return false };
            if p.paused_flag == *v || t > *until_ms {
                return false;
            }
            p.paused_flag = *v;
            true
        });
        if let Some(until_ms) = self.model {
            // Free applies to the model and ComfyUI (one Command::FreeVram)
            let pending: Vec<&mut GroupRow> = s.groups.iter_mut().filter(|p| p.can_free && !p.freed).collect();
            if pending.is_empty() || t > until_ms {
                self.model = None;
            } else {
                for p in pending {
                    p.freed = true;
                }
            }
        }
        if let Some((n, until_ms)) = &self.settings {
            if &s.config == n || t > *until_ms {
                self.settings = None;
            } else {
                s.config = n.clone();
            }
        }
    }
}

enum Effect {
    ShowPanel,
    HidePanel,
    Dimension,
    TrayMenu,
    Quit { wait_ms: u64 },
    Frame(HWND, bool, u32),
}

struct App {
    run_kind: RunKind,
    /// A tray icon exists in this run (the real app and `--demo --tray`).
    with_tray: bool,
    main_part: HWND,
    panel: HWND,
    dark_choice: Option<bool>,
    f: Colors,
    scale: f32,
    fonts: Vec<(i32, Fonts)>,
    canvas: Option<Canvas>,
    link: Link,
    thread: Option<JoinHandle<()>>,
    /// Last snapshot from the engine (without held changes) and its version.
    from_engine: Snapshot,
    version: u64,
    hold: Hold,
    v: Look,
    max_h: f32,
    order_ids: Vec<String>,
    tray_icon: HICON,
    icon_key: Option<(TrayState, bool, u32, i32)>,
    tray_theme: (bool, u32),
    tip: String,
    tray: bool,
    msg_tray: u32,
    switch: PanelToggle,
    panel_shown: bool,
    tracking_leave: bool,
    mouse_over_ms: u64,
    wheel: i32,
    safeguard: VramNotice,
    confirmation: EndConfirm,
    shortcut_checked: bool,
    error_written: Option<crate::state::Msg>,
    closing: bool,
    refresh_ms: u32,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

/// Short window log (start, end, shortcut errors) into log.txt in the data folder; only in normal mode, at most about 64 kB.
fn log_line(run_kind: &RunKind, text: &str) {
    if !run_kind.may_write_files() {
        return;
    }
    crate::engine::log_line(text);
}

impl App {
    fn is_normal(&self) -> bool {
        self.run_kind.may_change_startup()
    }

    fn open(&self) -> bool {
        self.panel != 0 && unsafe { IsWindowVisible(self.panel) } != 0
    }

    fn fonts(&mut self, s: f32) -> usize {
        let k = (s * 100.0).round() as i32;
        if let Some(i) = self.fonts.iter().position(|(m, _)| *m == k) {
            return i;
        }
        if self.fonts.len() > 2 {
            self.fonts.remove(0);
        }
        self.fonts.push((k, Fonts::new(s)));
        self.fonts.len() - 1
    }

    fn send(&self, p: Command) {
        let _ = self.link.commands.send(p);
    }

    fn set_refresh(&mut self) {
        let ms = if self.panel_shown { REFRESH_OPEN_MS } else { REFRESH_CLOSED_MS };
        if ms != self.refresh_ms {
            self.refresh_ms = ms;
            unsafe { SetTimer(self.main_part, T_REFRESH, ms, null()) };
        }
    }

    /// Takes a newer snapshot from the engine (if any) and recomputes the view.
    fn refresh(&mut self, ef: &mut Vec<Effect>) {
        let new_value = match self.link.snapshot.lock() {
            Ok(g) if g.version != self.version => Some(g.clone()),
            _ => None,
        };
        if let Some(s) = new_value {
            self.version = s.version;
            self.from_engine = s;
        }
        self.update(ef);
    }

    /// After a new snapshot or an own change: held changes, order, layout, icon, tip, notification, redraw.
    fn update(&mut self, ef: &mut Vec<Effect>) {
        let t = now_ms();
        let mut s = self.from_engine.clone();
        self.hold.apply(&mut s, t);
        let (mut a, mut c, layout) = order_and_layout(&s, self.v.ram_total, self.max_h);
        let freeze = self.panel_shown && self.tracking_leave && t.saturating_sub(self.mouse_over_ms) < 1_500;
        if freeze {
            (a, c) = order_with_freeze(&self.order_ids, &s.groups, (a, c));
        }
        self.order_ids = a.iter().chain(c.iter()).map(|&i| s.groups[i].id.clone()).collect();
        let old_h = self.v.layout.height();
        self.v.layout = layout;
        self.v.shift = self.v.shift.min(self.v.layout.max_scroll());
        self.v.active_rows = a;
        self.v.waiting_rows = c;
        self.v.s = s;
        if self.panel_shown {
            if (self.v.layout.height() - old_h).abs() > 0.5 && !self.v.config {
                ef.push(Effect::Dimension);
            } else {
                unsafe { InvalidateRect(self.panel, null(), 0) };
            }
        }
        self.refresh_tray_icon();
        // Windows notification for VRAM: once per crossing (from the engine snapshot, not from held changes)
        let warning = self.from_engine.vram_warning;
        if self.safeguard.change(warning) && self.is_normal() {
            self.notice();
        }
        if self.run_kind.may_change_startup() {
            if let Some(ch) = &self.from_engine.error {
                if self.error_written.as_ref() != Some(ch) {
                    log_line(&self.run_kind, &format!("engine reports: {}", ch.text(Lang::En)));
                    self.error_written = Some(ch.clone());
                }
            }
            if !self.shortcut_checked && self.version != 0 && self.version != u64::MAX {
                self.shortcut_checked = true;
                // at startup only add a missing shortcut when the setting is on; delete only with the toggle
                let exe = std::env::current_exe().unwrap_or_default();
                if self.from_engine.config.start_with_windows && shortcut::state(&exe) != shortcut::StartState::On {
                    if let Err(e) = shortcut::set_start_with_windows(true, &exe) {
                        log_line(&self.run_kind, &format!("Startup shortcut: {e}"));
                    }
                }
            }
        }
    }

    fn is_demo(&self) -> bool {
        matches!(self.run_kind, RunKind::Demo { .. })
    }

    fn tip(&self) -> String {
        tip_text(&self.v.s, lang(&self.v.s), self.is_demo())
    }

    // --- tray ---

    fn nid(&self) -> NOTIFYICONDATAW {
        let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = self.main_part;
        d.uID = 1;
        d
    }

    fn add_tray_icon(&mut self) {
        if !self.with_tray {
            return;
        }
        let mut d = self.nid();
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = self.tray_icon;
        self.tip = self.tip();
        d.szTip = to_array(&self.tip);
        self.tray = unsafe { Shell_NotifyIconW(NIM_ADD, &mut d) } != 0;
        if !self.tray {
            self.tray = unsafe { Shell_NotifyIconW(NIM_MODIFY, &mut d) } != 0;
        }
    }

    fn remove_tray_icon(&mut self) {
        if self.tray {
            let mut d = self.nid();
            unsafe { Shell_NotifyIconW(NIM_DELETE, &mut d) };
            self.tray = false;
        }
    }

    /// Tray icon: a new HICON only when the state, taskbar theme or size changes; the old one is destroyed. Tip only on change.
    fn refresh_tray_icon(&mut self) {
        let st = tray_state(&self.v.s);
        let (light, accent) = self.tray_theme;
        let s = tray_icon_size();
        let key = (st, light, accent, s);
        if self.icon_key != Some(key) || self.tray_icon == 0 {
            let h = draw::create_icon(&draw::tray_pixels(st, s, light, accent), s);
            if h != 0 {
                self.icon_key = Some(key);
                let old_one = std::mem::replace(&mut self.tray_icon, h);
                if self.tray {
                    let mut d = self.nid();
                    d.uFlags = NIF_ICON;
                    d.hIcon = h;
                    unsafe { Shell_NotifyIconW(NIM_MODIFY, &mut d) };
                }
                if old_one != 0 {
                    unsafe { DestroyIcon(old_one) };
                }
            }
        }
        let tip = self.tip();
        if tip != self.tip && self.tray {
            self.tip = tip;
            let mut d = self.nid();
            d.uFlags = NIF_TIP;
            d.szTip = to_array(&self.tip);
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &mut d) };
        }
    }

    /// Windows notification (balloon with a warning) when the VRAM threshold is crossed.
    fn notice(&mut self) {
        if !self.tray {
            return;
        }
        let (heading, body) = vram_notice(&self.from_engine, lang(&self.from_engine));
        let mut d = self.nid();
        d.uFlags = NIF_INFO;
        d.szInfoTitle = to_array(&heading);
        d.szInfo = to_array(&body);
        d.dwInfoFlags = NIIF_WARNING;
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &mut d) };
        let (heading, body) = vram_notice(&self.from_engine, Lang::En);
        log_line(&self.run_kind, &format!("notification: {heading}, {body}"));
    }

    fn tray_rect(&self) -> Option<RECT> {
        if !self.tray {
            return None;
        }
        let id = NOTIFYICONIDENTIFIER { cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32, hWnd: self.main_part, uID: 1, guidItem: GUID::default() };
        let mut r = RECT::default();
        (unsafe { Shell_NotifyIconGetRect(&id, &mut r) } == 0 && r.right > r.left).then_some(r)
    }

    // --- actions ---

    fn toggle_game(&mut self, ef: &mut Vec<Effect>) {
        let fresh = !game_on(&self.v.s);
        self.send(Command::GameMode(fresh));
        self.hold.game_icon = Some((fresh, now_ms() + HOLD_MS));
        self.update(ef);
    }

    fn save_config(&mut self, n: Settings, ef: &mut Vec<Effect>) {
        self.send(Command::SaveSettings(n.clone()));
        self.hold.settings = Some((n, now_ms() + HOLD_MS + 1000));
        self.update(ef);
    }

    fn toggle_startup(&mut self, ef: &mut Vec<Effect>) {
        let on = !self.v.s.config.start_with_windows;
        self.set_startup(on, ef);
    }

    /// Start with Windows on or off (the toggle, the menu and the offer); the offer counts as answered.
    fn set_startup(&mut self, on: bool, ef: &mut Vec<Effect>) {
        let mut n = self.v.s.config.clone();
        n.start_with_windows = on;
        n.start_offer_answered = true;
        if self.run_kind.may_change_startup() {
            // shortcut to the running exe in the Startup folder (no registry); unit tests never change it
            let exe = std::env::current_exe().unwrap_or_default();
            if let Err(e) = shortcut::set_start_with_windows(on, &exe) {
                log_line(&self.run_kind, &format!("Startup shortcut: {e}"));
            }
        }
        self.save_config(n, ef);
    }

    fn action(&mut self, p: Element, ef: &mut Vec<Effect>) {
        match p {
            Element::GameIcon => self.toggle_game(ef),
            Element::RowButton(id) => {
                let Some(pr) = self.v.s.groups.iter().find(|x| x.id == id).cloned() else { return };
                let now = now_ms();
                let t = now + HOLD_MS;
                self.v.bubble = None;
                match button(&pr) {
                    Some(RowButton::FreeVram) => {
                        self.send(Command::FreeVram);
                        self.hold.model = Some(t);
                    }
                    Some(RowButton::Resume) => {
                        self.send(Command::Resume(id.clone()));
                        self.hold.pause_glyph.retain(|x| x.0 != id);
                        self.hold.pause_glyph.push((id, false, t));
                    }
                    Some(RowButton::Pause) => {
                        self.send(Command::Pause(id.clone()));
                        self.hold.pause_glyph.retain(|x| x.0 != id);
                        self.hold.pause_glyph.push((id, true, t));
                    }
                    Some(RowButton::End) => {
                        // only on the user's click and with a confirming second click within 4 s
                        if let Some(seen) = self.confirmation.click(&id, &pr.end_ids, now) {
                            self.send(Command::End(id, Some(seen)));
                            self.v.confirming = None;
                            unsafe { KillTimer(self.main_part, T_CONFIRM) };
                        } else {
                            self.v.bubble = Some(id.clone());
                            self.v.confirming = Some(id);
                            unsafe { SetTimer(self.main_part, T_CONFIRM, CONFIRM_MS as u32, null()) };
                        }
                    }
                    None => {}
                }
                self.update(ef);
            }
            Element::Gear => {
                self.v.config = !self.v.config;
                self.v.hover = None;
                ef.push(Effect::Dimension);
            }
            Element::Back => {
                self.v.config = false;
                self.v.hover = None;
                ef.push(Effect::Dimension);
            }
            Element::Minus | Element::Plus => {
                let mut n = self.v.s.config.clone();
                n.idle_minutes = change_minutes(n.idle_minutes, if p == Element::Plus { 1 } else { -1 });
                self.save_config(n, ef);
            }
            Element::GameSwitch => {
                let mut n = self.v.s.config.clone();
                n.game_auto = !n.game_auto;
                self.save_config(n, ef);
            }
            Element::StartupSwitch => self.toggle_startup(ef),
            Element::LocalModelsSwitch => {
                let mut n = self.v.s.config.clone();
                n.local_models = !n.local_models;
                self.save_config(n, ef);
            }
            Element::Language(i) => {
                let mut n = self.v.s.config.clone();
                n.language = LANGUAGE_CHOICES[i.min(LANGUAGE_CHOICES.len() - 1)].to_string();
                self.save_config(n, ef);
                // other texts, other line breaks: the settings page gets its new height at once
                ef.push(Effect::Dimension);
            }
            Element::OfferYes => {
                self.set_startup(true, ef);
                ef.push(Effect::Dimension);
            }
            Element::OfferNo => {
                let mut n = self.v.s.config.clone();
                n.start_offer_answered = true;
                self.save_config(n, ef);
                ef.push(Effect::Dimension);
            }
        }
    }

    // --- panel ---

    fn schedule_trim(&self) {
        unsafe { SetTimer(self.main_part, T_TRIM, 3000, null()) };
    }

    /// Panel position and size (window_logic::panel_position): above the tray icon, otherwise the bottom right corner of the work
    /// area of the monitor with the taskbar. Scale by that monitor; height by the number of groups (at most the work area).
    fn prepare_panel(&mut self) -> (HWND, i32, i32, i32, i32) {
        let bounds = |r: RECT| (r.left, r.top, r.right, r.bottom);
        let tray_hwnd = unsafe { FindWindowW(ws("Shell_TrayWnd").as_ptr(), null()) };
        let mut lr = RECT::default();
        let tray = (tray_hwnd != 0 && unsafe { GetWindowRect(tray_hwnd, &mut lr) } != 0 && lr.right > lr.left).then(|| bounds(lr));
        let hmon = unsafe {
            if tray_hwnd != 0 {
                MonitorFromWindow(tray_hwnd, MONITOR_DEFAULTTOPRIMARY)
            } else {
                MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY)
            }
        };
        let icon = self.tray_rect().map(bounds);
        let s = monitor_scale(hmon);
        self.scale = s;
        let work = monitor_work_area(hmon)
            .map(|(_, p)| bounds(p))
            .unwrap_or_else(|| unsafe { (0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN) - (48.0 * s) as i32) });
        self.max_h = (work.3 - work.1) as f32 / s - 24.0;
        let mut ef = Vec::new();
        self.update(&mut ef);
        let ip = self.fonts(s);
        let h = with_measurer(s, self.f, &self.fonts[ip].1, |k| self.v.height(k)).unwrap_or(self.v.layout.height());
        let (w, hh) = ((PW * s).round() as i32, (h * s).round() as i32);
        let border = (12.0 * s).round() as i32;
        let (x, y) = panel_position(icon, tray, work, w, hh, border);
        self.canvas = None;
        unsafe { InvalidateRect(self.panel, null(), 0) };
        (self.panel, x, y, w, hh)
    }

    fn draw_into(&mut self, dc: HDC) {
        let s = self.scale;
        let mut rc = RECT::default();
        unsafe { GetClientRect(self.panel, &mut rc) };
        let (w, h) = ((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(1));
        if self.canvas.as_ref().is_none_or(|p| p.w != w || p.h != h) {
            self.canvas = Canvas::new(w, h);
        }
        let ip = self.fonts(s);
        let Some(p) = self.canvas.as_ref() else { return };
        draw(&K { p, s, f: self.f, ps: &self.fonts[ip].1, dy: 0.0 }, &self.v);
        unsafe { BitBlt(dc, 0, 0, w, h, p.dc, 0, 0, SRCCOPY) };
    }

    fn refresh_theme(&mut self, ef: &mut Vec<Effect>) {
        let dark = self.dark_choice.unwrap_or_else(|| !light_theme());
        self.f = colors(dark);
        self.tray_theme = tray_theme_of();
        self.icon_key = None;
        self.refresh_tray_icon();
        if self.panel != 0 {
            ef.push(Effect::Frame(self.panel, dark, self.f.border));
            unsafe { InvalidateRect(self.panel, null(), 0) };
        }
    }

    /// End stops waiting for the second click (time ran out, the panel closed).
    fn cancel_confirmation(&mut self) {
        self.confirmation.cancel();
        if self.v.confirming.take().is_some() {
            self.v.bubble = None;
            if self.panel != 0 {
                unsafe { InvalidateRect(self.panel, null(), 0) };
            }
        }
    }

    fn point(&self, lp: LPARAM) -> (f32, f32) {
        let s = self.scale.max(0.5);
        ((lp & 0xFFFF) as i16 as f32 / s, ((lp >> 16) & 0xFFFF) as i16 as f32 / s)
    }

    fn item_at(&mut self, x: f32, y: f32) -> Option<Element> {
        let s = self.scale;
        let ip = self.fonts(s);
        let ps = &self.fonts[ip].1;
        with_measurer(s, self.f, ps, |k| self.v.item_at(k, x, y)).flatten()
    }

    fn panel_message(&mut self, msg: u32, wp: WPARAM, lp: LPARAM, ef: &mut Vec<Effect>) -> Option<LRESULT> {
        match msg {
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let (x, y) = self.point(lp);
                self.v.pressed = self.item_at(x, y);
                self.v.bubble = None;
                unsafe { InvalidateRect(self.panel, null(), 0) };
                Some(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = self.point(lp);
                let p = self.item_at(x, y);
                let st = self.v.pressed.take();
                unsafe { InvalidateRect(self.panel, null(), 0) };
                if let (Some(p), Some(st)) = (p, st) {
                    if p == st {
                        self.action(p, ef);
                    }
                }
                Some(0)
            }
            WM_MOUSEMOVE => {
                self.mouse_over_ms = now_ms();
                let (x, y) = self.point(lp);
                let h = self.item_at(x, y);
                let r = self.v.row_at(x, y);
                if h != self.v.hover || r != self.v.hover_row {
                    if h != self.v.hover {
                        self.v.bubble = None;
                        unsafe { KillTimer(self.main_part, T_BUBBLE) };
                        if matches!(h, Some(Element::RowButton(_))) {
                            unsafe { SetTimer(self.main_part, T_BUBBLE, 500, null()) };
                        }
                    }
                    self.v.hover = h;
                    self.v.hover_row = r;
                    unsafe { InvalidateRect(self.panel, null(), 0) };
                }
                if !self.tracking_leave {
                    let mut t =
                        TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.panel, dwHoverTime: 0 };
                    unsafe { TrackMouseEvent(&mut t) };
                    self.tracking_leave = true;
                }
                Some(0)
            }
            WM_MOUSELEAVE => {
                self.tracking_leave = false;
                self.v.hover = None;
                self.v.hover_row = None;
                self.v.bubble = None;
                self.v.pressed = None;
                unsafe { InvalidateRect(self.panel, null(), 0) };
                Some(0)
            }
            WM_MOUSEWHEEL => {
                let d = ((wp >> 16) & 0xFFFF) as i16 as i32;
                self.wheel += d;
                let notches = self.wheel / 120;
                self.wheel -= notches * 120;
                if notches != 0 {
                    if self.v.config {
                        let mut pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
                        unsafe { ScreenToClient(self.panel, &mut pt) };
                        let (x, y) = (pt.x as f32 / self.scale, pt.y as f32 / self.scale);
                        if matches!(self.item_at(x, y), Some(Element::Minus | Element::Plus)) || (DIAL_X..DIAL_X + DIAL_W).contains(&x) {
                            let mut n = self.v.s.config.clone();
                            n.idle_minutes = change_minutes(n.idle_minutes, notches);
                            self.save_config(n, ef);
                        }
                    } else {
                        let new_item = wheel_scroll(self.v.shift, notches, self.v.layout.max_scroll());
                        if new_item != self.v.shift {
                            self.v.shift = new_item;
                            self.v.bubble = None;
                            unsafe { InvalidateRect(self.panel, null(), 0) };
                        }
                    }
                }
                Some(0)
            }
            WM_KEYDOWN => {
                if wp == VK_ESCAPE {
                    // without a tray icon nothing could open the panel again: Esc closes the demo
                    ef.push(if self.with_tray { Effect::HidePanel } else { Effect::Quit { wait_ms: 2_000 } });
                }
                Some(0)
            }
            WM_ACTIVATE => {
                if wp & 0xFFFF == WA_INACTIVE && self.with_tray {
                    self.switch.focus_lost(self.panel_shown, now_ms());
                    ef.push(Effect::HidePanel);
                }
                Some(0)
            }
            WM_DPICHANGED => Some(0),
            WM_CLOSE => {
                ef.push(if self.with_tray { Effect::HidePanel } else { Effect::Quit { wait_ms: 2_000 } });
                Some(0)
            }
            _ => None,
        }
    }

    fn message(&mut self, h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, ef: &mut Vec<Effect>) -> Option<LRESULT> {
        match msg {
            WM_PRINTCLIENT if h == self.panel => {
                self.draw_into(wp as HDC);
                return Some(0);
            }
            WM_ERASEBKGND => return Some(1),
            _ => {}
        }
        if h == self.panel {
            return self.panel_message(msg, wp, lp, ef);
        }
        if h != self.main_part {
            return None;
        }
        match msg {
            WM_TRAY => {
                match lp as u32 {
                    WM_LBUTTONDOWN => self.switch.press_event(now_ms()),
                    WM_LBUTTONUP => match self.switch.click(self.open(), now_ms()) {
                        IconClick::Hide => ef.push(Effect::HidePanel),
                        IconClick::Show => ef.push(Effect::ShowPanel),
                        IconClick::Nothing => {}
                    },
                    WM_RBUTTONUP => ef.push(Effect::TrayMenu),
                    NIN_BALLOONUSERCLICK => ef.push(Effect::ShowPanel),
                    _ => {}
                }
                Some(0)
            }
            WM_APP_SNAPSHOT => {
                self.refresh(ef);
                Some(0)
            }
            WM_APP_SHOW => {
                ef.push(Effect::ShowPanel);
                Some(0)
            }
            WM_TIMER => {
                match wp {
                    T_REFRESH => self.refresh(ef),
                    T_BUBBLE => {
                        unsafe { KillTimer(self.main_part, T_BUBBLE) };
                        if let Some(Element::RowButton(id)) = &self.v.hover {
                            self.v.bubble = Some(id.clone());
                            unsafe { InvalidateRect(self.panel, null(), 0) };
                        }
                    }
                    T_CONFIRM => {
                        unsafe { KillTimer(self.main_part, T_CONFIRM) };
                        self.cancel_confirmation();
                    }
                    T_TRIM => {
                        unsafe { KillTimer(self.main_part, T_TRIM) };
                        if !self.open() {
                            self.fonts.clear();
                            self.canvas = None;
                            trim_memory();
                        }
                    }
                    _ => {}
                }
                Some(0)
            }
            WM_SETTINGCHANGE => {
                if lp != 0 {
                    let mut t = Vec::new();
                    for i in 0..64 {
                        let c = unsafe { *(lp as *const u16).add(i) };
                        if c == 0 {
                            break;
                        }
                        t.push(c);
                    }
                    if String::from_utf16_lossy(&t) == "ImmersiveColorSet" {
                        self.refresh_theme(ef);
                    }
                }
                self.icon_key = None;
                self.refresh_tray_icon();
                None
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE => {
                self.icon_key = None;
                self.refresh_tray_icon();
                Some(0)
            }
            WM_QUERYENDSESSION => Some(1),
            WM_ENDSESSION => {
                if wp != 0 {
                    // sign out or shutdown: the engine restores priorities and resumes paused processes while Windows waits
                    ef.push(Effect::Quit { wait_ms: 4_000 });
                }
                Some(0)
            }
            WM_CLOSE => {
                ef.push(Effect::Quit { wait_ms: 10_000 });
                Some(0)
            }
            _ if msg == self.msg_tray && msg != 0 => {
                self.tray = false;
                self.add_tray_icon();
                Some(0)
            }
            _ => None,
        }
    }

    /// Exit: Command::Quit and waiting until the engine thread ends (at most `wait_ms`), then the tray icon goes away.
    fn cleanup(&mut self, wait_ms: u64) {
        if self.closing {
            return;
        }
        self.closing = true;
        unsafe {
            KillTimer(self.main_part, T_REFRESH);
            KillTimer(self.main_part, T_BUBBLE);
            KillTimer(self.main_part, T_TRIM);
            KillTimer(self.main_part, T_CONFIRM);
        }
        self.send(Command::Quit);
        if let Some(v) = self.thread.take() {
            let finish = now_ms() + wait_ms;
            while !v.is_finished() && now_ms() < finish {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            if v.is_finished() {
                let _ = v.join();
                log_line(&self.run_kind, self.run_kind.quit_line());
            } else {
                log_line(&self.run_kind, &format!("yieldwren quits, the engine did not finish within {wait_ms} ms (the next start restores from the journal)"));
            }
        }
        self.remove_tray_icon();
        if self.tray_icon != 0 {
            unsafe { DestroyIcon(self.tray_icon) };
            self.tray_icon = 0;
        }
    }
}

/// Light taskbar and the accent of the Away icon (light on a dark taskbar, dark on a light one).
fn tray_theme_of() -> (bool, u32) {
    let light = light_taskbar();
    (light, draw::Theme::new(!light, highlight_color().map(draw::from_cref)).highlight)
}

/// Tray icon size by the taskbar DPI (GetSystemMetricsForDpi(SM_CXSMICON)), otherwise by the system DPI.
fn tray_icon_size() -> i32 {
    let tray = unsafe { FindWindowW(ws("Shell_TrayWnd").as_ptr(), null()) };
    let dpi = if tray != 0 { unsafe { GetDpiForWindow(tray) } } else { 0 };
    let dpi = if dpi != 0 { dpi } else { unsafe { GetDpiForSystem() } };
    let s = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) };
    if s >= 16 {
        s
    } else {
        icon_size(dpi)
    }
}

fn set_frame(h: HWND, dark: bool, border: u32) {
    let v: BOOL = dark as BOOL;
    let corner = DWMWCP_ROUND;
    let color = draw::cref(border);
    unsafe {
        DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &v as *const BOOL as *const _, 4);
        DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const u32 as *const _, 4);
        DwmSetWindowAttribute(h, DWMWA_BORDER_COLOR, &color as *const u32 as *const _, 4);
    }
}

unsafe extern "system" fn window_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_PAINT {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(h, &mut ps);
        with_app(|a| {
            if h == a.panel {
                a.draw_into(dc)
            }
        });
        EndPaint(h, &ps);
        return 0;
    }
    let mut ef: Vec<Effect> = Vec::new();
    let r = with_app(|a| a.message(h, msg, wp, lp, &mut ef)).flatten();
    for e in ef {
        run_effects(e);
    }
    match r {
        Some(v) => v,
        None => DefWindowProcW(h, msg, wp, lp),
    }
}

/// Right click menu on the icon: Game mode, Start with Windows (with a check mark), Quit.
fn menu(owner: HWND, x: i32, y: i32) {
    unsafe {
        let Some((game_icon, launch, l)) = with_app(|a| (game_on(&a.v.s), a.v.s.config.start_with_windows, lang(&a.v.s))) else { return };
        let m = CreatePopupMenu();
        AppendMenuW(m, MF_STRING | if game_icon { MF_CHECKED } else { 0 }, 1, ws(text(l, T::GameMode)).as_ptr());
        AppendMenuW(m, MF_STRING | if launch { MF_CHECKED } else { 0 }, 2, ws(text(l, T::SetStart)).as_ptr());
        AppendMenuW(m, MF_SEPARATOR, 0, null());
        AppendMenuW(m, MF_STRING, 3, ws(text(l, T::MenuQuit)).as_ptr());
        SetForegroundWindow(owner);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_RIGHTALIGN | TPM_NONOTIFY, x, y, 0, owner, null());
        PostMessageW(owner, WM_NULL, 0, 0);
        DestroyMenu(m);
        let mut ef = Vec::new();
        match cmd {
            1 => {
                with_app(|a| a.toggle_game(&mut ef));
            }
            2 => {
                with_app(|a| a.toggle_startup(&mut ef));
            }
            3 => ef.push(Effect::Quit { wait_ms: 10_000 }),
            _ => {}
        }
        for e in ef {
            run_effects(e);
        }
    }
}

fn run_effects(e: Effect) {
    unsafe {
        match e {
            Effect::ShowPanel => {
                let Some((h, x, y, w, hh)) = with_app(|a| {
                    a.panel_shown = true;
                    a.v.hover = None;
                    a.v.hover_row = None;
                    a.v.pressed = None;
                    a.v.bubble = None;
                    a.v.shift = 0.0;
                    a.send(Command::PanelOpen(true));
                    a.set_refresh();
                    let mut ef = Vec::new();
                    a.refresh(&mut ef);
                    a.prepare_panel()
                }) else {
                    return;
                };
                SetWindowPos(h, HWND_TOPMOST, x, y, w, hh, SWP_SHOWWINDOW);
                SetForegroundWindow(h);
            }
            Effect::HidePanel => {
                if let Some(h) = with_app(|a| {
                    let was = a.panel_shown;
                    a.panel_shown = false;
                    a.v.config = false;
                    a.v.hover = None;
                    a.v.hover_row = None;
                    a.v.pressed = None;
                    a.v.bubble = None;
                    a.cancel_confirmation();
                    if was {
                        a.send(Command::PanelOpen(false));
                    }
                    a.set_refresh();
                    a.panel
                }) {
                    ShowWindow(h, SW_HIDE);
                    with_app(|a| {
                        a.canvas = None;
                        a.schedule_trim();
                    });
                }
            }
            Effect::Dimension => {
                if let Some((h, x, y, w, hh, shown)) = with_app(|a| {
                    let (h, x, y, w, hh) = a.prepare_panel();
                    (h, x, y, w, hh, a.panel_shown)
                }) {
                    if shown {
                        SetWindowPos(h, 0, x, y, w, hh, SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                }
            }
            Effect::Frame(h, dark, border) => set_frame(h, dark, border),
            Effect::TrayMenu => {
                let Some(hl) = with_app(|a| a.main_part) else { return };
                let mut p = POINT::default();
                GetCursorPos(&mut p);
                menu(hl, p.x, p.y);
            }
            Effect::Quit { wait_ms } => {
                let windows = with_app(|a| {
                    a.cleanup(wait_ms);
                    [a.panel, a.main_part]
                });
                if let Some(windows) = windows {
                    for h in windows {
                        if h != 0 {
                            DestroyWindow(h);
                        }
                    }
                }
                PostQuitMessage(0);
            }
        }
    }
}

/// Window classes: `Yieldwren` and `YieldwrenPanel` for the real app, `YieldwrenTest` and `YieldwrenTestPanel` for the demo.
fn window_class(b: &RunKind, part: &str) -> String {
    let kind = match b {
        RunKind::Normal => "",
        RunKind::Demo { .. } => "Test",
        RunKind::Observe { .. } => "Observe",
    };
    format!("{CLASS}{kind}{part}")
}

fn register_class(name: &str, icons: (HICON, HICON)) {
    unsafe {
        let t = ws(name);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: GetModuleHandleW(null()),
            hIcon: icons.0,
            hCursor: LoadCursorW(0, IDC_ARROW as *const u16),
            hbrBackground: 0,
            lpszMenuName: null(),
            lpszClassName: t.as_ptr(),
            hIconSm: icons.1,
        };
        RegisterClassExW(&wc);
    }
}

/// Runs the app (tray icon and panel) and returns the exit code.
pub fn run(v: Options) -> i32 {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // COM STA on the window thread: shortcut file for the Start with Windows toggle
        let com = CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED);
        let code = run_window(v);
        if com >= 0 {
            CoUninitialize();
        }
        code
    }
}

unsafe fn run_window(v: Options) -> i32 {
    let icons = (draw::create_icon(&draw::icon_pixels(32), 32), draw::create_icon(&draw::icon_pixels(16), 16));
    let t_main = window_class(&v.run_kind, "");
    let t_panel = window_class(&v.run_kind, "Panel");
    for t in [&t_main, &t_panel] {
        register_class(t, icons);
    }
    let inst = GetModuleHandleW(null());
    let main_part = CreateWindowExW(WS_EX_TOOLWINDOW, ws(&t_main).as_ptr(), ws(TITLE).as_ptr(), WS_POPUP, 0, 0, 0, 0, 0, 0, inst, null_mut());
    let panel = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST, ws(&t_panel).as_ptr(), ws(TITLE).as_ptr(), WS_POPUP, 0, 0, 380, 721, 0, 0, inst, null_mut());
    if main_part == 0 || panel == 0 {
        return 1;
    }
    let notify: Notice = Box::new(move || {
        PostMessageW(main_part, WM_APP_SNAPSHOT, 0, 0);
    });
    let source = (v.source)(notify);
    let from_engine = source.link.snapshot.lock().map(|g| g.clone()).unwrap_or_else(|_| demo::snapshot(DemoScene::Present));
    let ram = if matches!(v.run_kind, RunKind::Demo { .. }) { DEMO_RAM } else { ram_total() };
    let dark = v.dark.unwrap_or_else(|| !light_theme());
    let f = colors(dark);
    let with_tray = v.run_kind.tray();
    let app = App {
        run_kind: v.run_kind.clone(),
        with_tray,
        main_part,
        panel,
        dark_choice: v.dark,
        f,
        scale: 1.0,
        fonts: Vec::new(),
        canvas: None,
        link: source.link,
        thread: source.thread,
        version: from_engine.version,
        v: Look::new(from_engine.clone(), ram, 2000.0),
        from_engine,
        hold: Hold::default(),
        max_h: 2000.0,
        order_ids: Vec::new(),
        tray_icon: 0,
        icon_key: None,
        tray_theme: tray_theme_of(),
        tip: String::new(),
        tray: false,
        msg_tray: RegisterWindowMessageW(ws("TaskbarCreated").as_ptr()),
        switch: PanelToggle::default(),
        panel_shown: false,
        tracking_leave: false,
        mouse_over_ms: 0,
        wheel: 0,
        safeguard: VramNotice::default(),
        confirmation: EndConfirm::default(),
        shortcut_checked: false,
        error_written: None,
        closing: false,
        refresh_ms: 0,
    };
    APP.with(|a| *a.borrow_mut() = Some(app));
    set_frame(panel, dark, f.border);
    with_app(|a| {
        let mut ef = Vec::new();
        a.update(&mut ef);
        a.add_tray_icon();
        log_line(&a.run_kind, &format!("yieldwren {} started", env!("CARGO_PKG_VERSION")));
        a.set_refresh();
        a.schedule_trim();
    });
    let open_now = with_app(|a| a.run_kind.opens_at_start(&a.from_engine)).unwrap_or(false);
    if open_now {
        run_effects(Effect::ShowPanel);
    }
    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, 0, 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    // if the loop ended other than via Quit (for example WM_QUIT from outside), the engine gets Quit anyway
    with_app(|a| a.cleanup(10_000));
    APP.with(|a| a.borrow_mut().take());
    for h in [icons.0, icons.1] {
        if h != 0 {
            DestroyIcon(h);
        }
    }
    0
}

/// Second start: if the app already runs, shows its panel and returns true.
pub fn show_running() -> bool {
    unsafe {
        let h = FindWindowW(ws(CLASS).as_ptr(), null());
        if h == 0 {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, &mut pid);
        AllowSetForegroundWindow(pid);
        PostMessageW(h, WM_APP_SHOW, 0, 0);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_and_mutexes_do_not_collide_with_other_tools() {
        // Every class, mutex and title carries the own name, so it cannot be the name of another program.
        let names = [CLASS.to_string(), format!("{CLASS}Panel"), crate::engine::mutex_name(), "Local\\yieldwren".to_string(), TITLE.to_string()];
        for n in &names {
            let own = n.strip_prefix("Local\\").unwrap_or(n).to_lowercase();
            assert!(own.starts_with("yieldwren"), "{n} does not start with the own name");
        }
        assert!(crate::engine::mutex_name().starts_with("Local\\yieldwren-engine-"));
        assert_eq!(CLASS, "Yieldwren");
    }

    fn look(scene: DemoScene) -> Look {
        Look::new(demo::snapshot(scene), DEMO_RAM, 4000.0)
    }

    #[test]
    fn each_button_has_own_glyph() {
        // Regression: Free was drawn with the pause glyph like Pause.
        let all = [RowButton::Pause, RowButton::FreeVram, RowButton::Resume, RowButton::End];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(button_glyph(*a), button_glyph(*b), "{a:?} a {b:?}");
            }
        }
        assert_ne!(button_glyph(RowButton::FreeVram), G_PAUSE);
        // Regression: the Upload arrow (U+E898) looked like upload; Free is the eject glyph.
        assert_ne!(button_glyph(RowButton::FreeVram), "\u{E898}");
        assert_eq!(button_glyph(RowButton::FreeVram), "\u{F847}");
    }

    #[test]
    fn bubbles_do_not_cover_row_above() {
        // Regression: the confirmation bubble covered the numbers of the row above Orphans, and the bubble over
        // Resume in a game covered the numbers of the row above Renders.
        let y = 300.0;
        for confirm in [true, false] {
            let (_, by) = bubble_position(confirm, y + 8.0, 220.0);
            assert!(by >= y + ROW_H, "the bubble starts below its own row ({confirm})");
        }
    }

    #[test]
    fn end_confirm_does_not_cover_own_row_subtitle_or_numbers() {
        // Regression: the bubble covered the subtitle and numbers of the Orphans row ("node, 3 proces...").
        let _z = crate::draw::tests::gdi_lock();
        let ps = Fonts::new(1.0);
        let p = Canvas::new(10, 10).unwrap();
        let k = K { p: &p, f: colors(true), ps: &ps, s: 1.0, dy: 0.0 };
        for lang in [Lang::En, Lang::Sk] {
            let bw = k.width(&ps.t12, text(lang, T::BubbleEndConfirm)) + 20.0;
            let overlaps = |a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)| a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3;
            let y = 300.0;
            let (bx, by) = bubble_position(true, y + 8.0, bw);
            let bubble = (bx, by, bw, 30.0);
            // Name and subtitle (x 49 to 175), numbers and bars (COLUMNS) and the button of the whole row.
            let content = (49.0, y, BUTTON_X + 28.0 - 49.0, ROW_H);
            assert!(!overlaps(bubble, content), "bubble {bubble:?} covers its own row {content:?}");
            assert!(bx >= 1.0 && bx + bw <= PW - 1.0, "the bubble is inside the panel");
            // Below the last row of the list it stays in the footer, not outside the panel.
            let last_item = ROWS_Y + 7.0 * ROW_H - ROW_H;
            let yp = ROWS_Y + 7.0 * ROW_H + INDENT;
            let (_, by) = bubble_position(true, last_item + 8.0, bw);
            assert!(by + 30.0 <= yp + FOOTER_H, "below the last row it fits into the footer");
        }
    }

    fn look_lang(scene: DemoScene, lang: &str) -> Look {
        let mut s = demo::snapshot(scene);
        s.config.language = lang.into();
        Look::new(s, DEMO_RAM, 4000.0)
    }

    /// Panel sizes of the demo: 7 groups 545 px, the game with the waiting section 573 px, 54 px more with the Whole PC row,
    /// 106 px more with the offer; settings with 5 rows.
    #[test]
    fn scene_sizes_as_designed() {
        let _z = crate::draw::tests::gdi_lock();
        let f = colors(true);
        let ps = Fonts::new(1.0);
        let without_pc = |sc: DemoScene| {
            let mut s = demo::snapshot(sc);
            s.whole_pc = Default::default();
            s.hung_window = None;
            Look::new(s, DEMO_RAM, 4000.0)
        };
        let p = without_pc(DemoScene::Present);
        assert_eq!(with_measurer(1.0, f, &ps, |k| p.height(k)), Some(545.0));
        let h = without_pc(DemoScene::Game);
        assert_eq!(with_measurer(1.0, f, &ps, |k| h.height(k)), Some(573.0));
        assert_eq!(with_measurer(1.0, f, &ps, |k| look(DemoScene::Present).height(k)), Some(599.0));
        assert_eq!(with_measurer(1.0, f, &ps, |k| look(DemoScene::Game).height(k)), Some(627.0));
        assert_eq!(with_measurer(1.0, f, &ps, |k| look(DemoScene::Offer).height(k)), Some(705.0));
        for lang in ["en", "sk"] {
            let mut n = look_lang(DemoScene::Settings, lang);
            n.config = true;
            let hn = with_measurer(1.0, f, &ps, |k| n.height(k)).unwrap();
            assert!((443.0..700.0).contains(&hn), "{lang}: {hn}");
        }
        // only a hung window without graphs: the Whole PC row shows too
        let mut s = demo::snapshot(DemoScene::Present);
        s.whole_pc = Default::default();
        s.hung_window = Some("game.exe".into());
        assert_eq!(Look::new(s, DEMO_RAM, 4000.0).layout.up, WHOLE_PC_H);
    }

    /// Items under the cursor (with the Whole PC row, everything below the header 54 lower): Game mode field, the Renders
    /// button, no button for You, AI agents, Builds and System, gear, settings rows, offer buttons.
    #[test]
    fn items_under_cursor() {
        let _z = crate::draw::tests::gdi_lock();
        let f = colors(false);
        let ps = Fonts::new(1.0);
        let v = look(DemoScene::Present);
        let d = WHOLE_PC_H;
        let row = |id: &str| (0..v.row_count()).find(|&i| v.s.groups[v.row_index(i).unwrap()].id == id).unwrap();
        let row_y = |id: &str| 180.0 + d + 44.0 * row(id) as f32;
        with_measurer(1.0, f, &ps, |k| {
            assert_eq!(v.item_at(k, 100.0, 100.0), None, "the Whole PC row is not an item");
            assert_eq!(v.item_at(k, 100.0, 100.0 + d), Some(Element::GameIcon));
            assert_eq!(v.item_at(k, 350.0, row_y("renders") + 20.0), Some(Element::RowButton("renders".into())));
            assert_eq!(v.row_at(100.0, row_y("renders") + 20.0), Some("renders".into()));
            assert_eq!(v.item_at(k, 350.0, row_y("local_models") + 20.0), Some(Element::RowButton("local_models".into())), "Free");
            assert_eq!(v.item_at(k, 350.0, row_y("orphans") + 20.0), Some(Element::RowButton("orphans".into())), "End");
            for id in ["you", "ai_agents", "builds", "system"] {
                assert_eq!(v.item_at(k, 350.0, row_y(id) + 20.0), None, "{id} without a button");
            }
            assert_eq!(v.item_at(k, 350.0, v.layout.footer_y() + 24.0), Some(Element::Gear));
        });
        for lang in ["en", "sk"] {
            let mut n = look_lang(DemoScene::Settings, lang);
            n.config = true;
            with_measurer(1.0, f, &ps, |k| {
                let (ys, lock_y, yp) = n.settings_layout(k);
                assert_eq!(ys.len(), SETTINGS_ROWS);
                let mid = |i: usize| (ys[i] + if i + 1 < ys.len() { ys[i + 1] } else { lock_y }) / 2.0;
                assert_eq!(n.item_at(k, 20.0, 30.0), Some(Element::Back));
                assert_eq!(n.item_at(k, 260.0, mid(0)), Some(Element::Minus));
                assert_eq!(n.item_at(k, 355.0, mid(0)), Some(Element::Plus));
                assert_eq!(n.item_at(k, 200.0, mid(1)), Some(Element::GameSwitch));
                assert_eq!(n.item_at(k, 200.0, mid(2)), Some(Element::StartupSwitch));
                assert_eq!(n.item_at(k, 200.0, mid(3)), Some(Element::LocalModelsSwitch));
                for j in 0..3 {
                    assert_eq!(n.item_at(k, LANG_X + LANG_W * j as f32 + 20.0, mid(4)), Some(Element::Language(j)), "{lang} segment {j}");
                }
                assert_eq!(n.item_at(k, 100.0, mid(4)), None, "the language row toggles nothing");
                assert_eq!(n.item_at(k, 350.0, yp + 24.0), Some(Element::Gear));
            });
        }
        // Away: Orphans has End
        let a = look(DemoScene::Away);
        let i = (0..a.row_count()).find(|&i| a.s.groups[a.row_index(i).unwrap()].id == "orphans").unwrap();
        with_measurer(1.0, f, &ps, |k| {
            assert_eq!(a.item_at(k, 350.0, 180.0 + d + a.layout.row_y(i) + 20.0), Some(Element::RowButton("orphans".into())));
        });
        // Offer: Not now and Yes; the Game mode field 106 px lower
        let o = look(DemoScene::Offer);
        let by = OFFER_Y + OFFER_H - 36.0 + 14.0;
        with_measurer(1.0, f, &ps, |k| {
            assert_eq!(o.item_at(k, OFFER_NO.0 + 10.0, by), Some(Element::OfferNo));
            assert_eq!(o.item_at(k, OFFER_YES.0 + 10.0, by), Some(Element::OfferYes));
            assert_eq!(o.item_at(k, 100.0, 100.0 + d + OFFER_SHIFT), Some(Element::GameIcon));
        });
    }

    /// Offer buttons and language segments fit their boxes in both languages (no clipped text).
    #[test]
    fn controls_fit_their_text() {
        let _z = crate::draw::tests::gdi_lock();
        let ps = Fonts::new(1.0);
        let p = Canvas::new(10, 10).unwrap();
        let k = K { p: &p, f: colors(true), ps: &ps, s: 1.0, dy: 0.0 };
        for lang in [Lang::En, Lang::Sk] {
            assert!(k.width(&ps.t12, text(lang, T::NotNow)) + 12.0 <= OFFER_NO.1, "{lang:?}");
            assert!(k.width(&ps.t12, text(lang, T::Yes)) + 12.0 <= OFFER_YES.1, "{lang:?}");
            for key in [T::LangAutoShort, T::LangEnShort, T::LangSkShort] {
                assert!(k.width(&ps.t12, text(lang, key)) + 8.0 <= LANG_W, "{key:?}");
            }
            assert!(k.width(&ps.t14, text(lang, T::StartOffer)) <= 300.0, "{lang:?}");
            assert!(k.rows(&ps.t12, text(lang, T::StartOfferHint), 300.0) <= 2, "{lang:?}");
            assert!(k.width(&ps.h18, text(lang, T::TitlePresent)) <= 308.0, "{lang:?}");
            for key in [T::SentencePresent, T::SentenceAway] {
                let t = tf(lang, key, &[&crate::i18n::minutes(lang, 59)]);
                assert!(k.rows(&ps.t12, &t, 308.0) <= 2, "{key:?} {lang:?}");
            }
        }
        const { assert!(LANG_X + 3.0 * LANG_W <= 367.0) };
        const { assert!(OFFER_YES.0 + OFFER_YES.1 <= 357.0 && OFFER_NO.0 + OFFER_NO.1 < OFFER_YES.0) };
    }

    /// Repeated drawing of all scenes in both themes and scales does not leak GDI objects.
    #[test]
    fn panel_draw_time() {
        let _z = crate::draw::tests::gdi_lock();
        let mut v = look(DemoScene::Game);
        v.hover_row = Some("renders".into());
        let ps = Fonts::new(1.0);
        let f = colors(true);
        let h = with_measurer(1.0, f, &ps, |k| v.height(k)).unwrap();
        let p = Canvas::new(380, h as i32).unwrap();
        let k = K { p: &p, s: 1.0, f, ps: &ps, dy: 0.0 };
        let t = std::time::Instant::now();
        for _ in 0..50 {
            draw(&k, &v);
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0 / 50.0;
        let t = std::time::Instant::now();
        for _ in 0..200 {
            let _ = with_measurer(1.0, f, &ps, |k| v.item_at(k, 200.0, 400.0));
        }
        let ms_item = t.elapsed().as_secs_f64() * 1000.0 / 200.0;
        println!("panel drawing {ms:.2} ms, item under the cursor {ms_item:.3} ms");
        assert!(ms < 40.0, "drawing {ms} ms");
    }

    #[test]
    fn drawing_without_gdi_leak() {
        let _z = crate::draw::tests::gdi_lock();
        let d = std::env::temp_dir().join("yieldwren").join("test").join("window-tests");
        std::fs::create_dir_all(&d).unwrap();
        let before = gui_objects();
        for i in 0..20 {
            for sc in [Scene::Present, Scene::Game, Scene::Settings, Scene::VramWarning, Scene::Offer, Scene::Away] {
                let c = d.join(format!("leak-{}.bmp", i % 2));
                let lang = if i % 2 == 0 { "en" } else { "sk" };
                snapshot_bmp(&c, sc, i % 2 == 0, if i % 3 == 0 { 1.5 } else { 1.0 }, lang, None).unwrap();
            }
        }
        let after = gui_objects();
        assert!(after.0 <= before.0 + 10, "GDI before {before:?}, after {after:?}");
        let b = std::fs::read(d.join("leak-0.bmp")).unwrap();
        assert_eq!(&b[0..2], b"BM");
    }

    /// The demo timeline is deterministic: two snapshots of the same second give the same bitmap (the GIF frames repeat).
    #[test]
    fn demo_frame_is_deterministic() {
        let _z = crate::draw::tests::gdi_lock();
        let d = std::env::temp_dir().join("yieldwren").join("test").join("window-tests");
        std::fs::create_dir_all(&d).unwrap();
        for t in [2.5, 3.6, 5.2] {
            let (a, b) = (d.join("frame-a.bmp"), d.join("frame-b.bmp"));
            snapshot_bmp(&a, Scene::Present, false, 1.0, "en", Some(t)).unwrap();
            snapshot_bmp(&b, Scene::Present, false, 1.0, "en", Some(t)).unwrap();
            assert_eq!(std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap(), "frame {t}");
        }
        let (a, b) = (d.join("frame-a.bmp"), d.join("frame-b.bmp"));
        snapshot_bmp(&a, Scene::Present, false, 1.0, "en", Some(0.5)).unwrap();
        snapshot_bmp(&b, Scene::Present, false, 1.0, "en", Some(2.0)).unwrap();
        assert_ne!(std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap(), "present and away differ");
    }

    /// Held own change: until the engine confirms it (at most 2 s), the panel shows the clicked state.
    #[test]
    fn holding_own_change() {
        let mut d = Hold { game_icon: Some((true, 2_000)), ..Default::default() };
        d.pause_glyph.push(("renders".into(), true, 2_000));
        let mut s = demo::snapshot(DemoScene::Present);
        d.apply(&mut s, 1_000);
        assert!(s.game_manual && s.mode == Mode::Game);
        assert!(s.groups.iter().find(|p| p.id == "renders").unwrap().paused_flag);
        // the engine confirmed the pause: the hold is dropped, the game one not yet
        let mut s2 = demo::snapshot(DemoScene::Present);
        s2.groups.iter_mut().find(|p| p.id == "renders").unwrap().paused_flag = true;
        d.apply(&mut s2, 1_500);
        assert!(d.pause_glyph.is_empty());
        assert!(d.game_icon.is_some());
        // after 2 s the engine wins
        let mut s3 = demo::snapshot(DemoScene::Present);
        d.apply(&mut s3, 2_500);
        assert!(!s3.game_manual && d.game_icon.is_none());
    }

    #[test]
    fn group_glyphs_as_designed() {
        assert_eq!(group_glyph(GroupIcon::You), "\u{E77B}");
        assert_eq!(group_glyph(GroupIcon::Model), "\u{E99A}");
        assert_eq!(group_glyph(GroupIcon::System), "\u{E770}");
    }

    #[test]
    fn demo_window_classes() {
        assert_eq!(window_class(&RunKind::Normal, ""), "Yieldwren");
        assert_eq!(window_class(&RunKind::Normal, "Panel"), "YieldwrenPanel");
        assert_eq!(window_class(&RunKind::Demo { tray: false, open: true }, ""), "YieldwrenTest");
        assert_eq!(window_class(&RunKind::Demo { tray: true, open: false }, "Panel"), "YieldwrenTestPanel");
        assert_eq!(window_class(&RunKind::Observe { tray: true, open: false }, ""), "YieldwrenObserve");
        assert_eq!(window_class(&RunKind::Observe { tray: false, open: true }, "Panel"), "YieldwrenObservePanel");
        assert!(RunKind::Normal.tray() && !RunKind::Observe { tray: false, open: true }.tray() && RunKind::Demo { tray: true, open: false }.tray());
    }

    #[test]
    fn observe_open_and_quit_line() {
        // --observe --tray --open shows the panel at start like the demo; without --open it stays in the tray
        let answered = demo::snapshot(DemoScene::Present);
        assert!(answered.config.start_offer_answered);
        assert!(RunKind::Observe { tray: true, open: true }.opens_at_start(&answered));
        assert!(!RunKind::Observe { tray: true, open: false }.opens_at_start(&answered));
        assert!(RunKind::Demo { tray: false, open: true }.opens_at_start(&answered) && !RunKind::Normal.opens_at_start(&answered));
        // the observe mode never changed anything, so its log line must not claim a restore
        assert!(!RunKind::Observe { tray: true, open: false }.quit_line().contains("restored"));
        assert!(RunKind::Normal.quit_line().contains("restored everything"));
    }

    /// First start of the real app: the panel opens by itself while the start offer is unanswered (and start with Windows is off),
    /// never again after an answer or when start with Windows is on already.
    #[test]
    fn first_start_shows_the_offer() {
        let mut s = demo::snapshot(DemoScene::Present);
        s.observe = false;
        s.config.start_offer_answered = false;
        s.config.start_with_windows = false;
        assert!(RunKind::Normal.opens_at_start(&s), "first start: the panel with the offer opens");
        s.config.start_with_windows = true;
        assert!(!RunKind::Normal.opens_at_start(&s), "start with Windows is on already (for example from an installer)");
        s.config.start_with_windows = false;
        s.config.start_offer_answered = true;
        assert!(!RunKind::Normal.opens_at_start(&s), "answered: the app starts quietly in the tray");
        assert!(!RunKind::Demo { tray: true, open: false }.opens_at_start(&s));
    }

    /// The demo writes no file and changes nothing in Windows; the observe mode writes only log.txt; only the real app
    /// touches the Startup shortcut.
    #[test]
    fn what_each_run_kind_may_change() {
        let demo_kinds = [RunKind::Demo { tray: true, open: false }, RunKind::Demo { tray: false, open: true }];
        for k in &demo_kinds {
            assert!(!k.may_write_files() && !k.may_change_startup(), "{k:?}");
        }
        for k in [RunKind::Observe { tray: true, open: false }, RunKind::Observe { tray: false, open: true }] {
            assert!(k.may_write_files() && !k.may_change_startup(), "{k:?}");
        }
        assert!(RunKind::Normal.may_write_files() && RunKind::Normal.may_change_startup());
    }

    /// The guards sit where the writes happen: log_line returns first for a run that may not write, and every call that
    /// changes the Startup shortcut is inside a `may_change_startup()` branch (a regression that drops one fails here).
    #[test]
    fn window_writes_are_behind_the_run_kind_guards() {
        let src = include_str!("window.rs").replace("\r\n", "\n");
        let start = src.find("fn log_line(run_kind: &RunKind, text: &str) {").expect("log_line");
        let body: Vec<&str> = src[start..].lines().skip(1).take(3).map(str::trim).collect();
        assert_eq!(body, ["if !run_kind.may_write_files() {", "return;", "}"], "log_line must return first for the demo");
        let call = ["shortcut::set_start", "_with_windows("].concat();
        let guard = ["if self.run_kind.may_change", "_startup() {"].concat();
        let lines: Vec<&str> = src.lines().collect();
        let mut calls = 0;
        for (i, l) in lines.iter().enumerate() {
            if !l.contains(&call) || l.trim_start().starts_with("//") || l.contains("let call") {
                continue;
            }
            calls += 1;
            let indent = l.len() - l.trim_start().len();
            // walk up to the enclosing blocks: one of them must be the guard
            let guarded = lines[..i].iter().rev().take(20).any(|p| p.trim() == guard && p.len() - p.trim_start().len() < indent);
            assert!(guarded, "line {}: a Startup shortcut change outside `{guard}`", i + 1);
        }
        assert_eq!(calls, 2, "the toggle and the start check");
        // the guarded wrapper is the only way to the engine log: no direct call that skips the demo guard
        let code = &src[..src.find("\n#[cfg(test)]").expect("test module")];
        let direct = ["engine::", "log_line"].concat();
        assert_eq!(code.matches(&direct).count(), 1, "only the wrapper log_line calls the engine log");
        assert!(!code.lines().any(|l| l.trim_start().starts_with("use ") && l.contains("log_line")), "no import of the engine log");
        // no alias of the engine module or its log (`use crate::engine as eng;`, `use crate::engine::{...}`)
        assert!(!code.lines().any(|l| l.trim_start().starts_with("use ") && l.contains("engine")), "no import of the engine");
        assert!(!code.contains(&["engine", " as "].concat()), "no alias of the engine");
        // every call of a log_line is the wrapper (its first argument is the run kind), its definition or the one engine call
        let wrapper_body = &code[start..start + code[start..].find("\n}\n").unwrap()];
        let mut rest = code;
        while let Some(a) = rest.find("log_line(") {
            let before = &rest[..a];
            let after = &rest[a + "log_line(".len()..];
            let ok = before.ends_with("fn ")
                || after.starts_with("&self.run_kind")
                || after.starts_with("&a.run_kind")
                || (before.ends_with(&["crate::", "engine::"].concat()) && wrapper_body.contains(&[direct.as_str(), "(text)"].concat()));
            assert!(ok, "a log_line call that is not the guarded wrapper: {}", &rest[a.saturating_sub(40)..(a + 40).min(rest.len())]);
            assert!(before.ends_with("fn ") || !before.ends_with("::") || before.ends_with(&["crate::", "engine::"].concat()), "alias call");
            rest = after;
        }
    }

    /// Body of the function or match arm that starts at `head`, up to the next line with the same indentation.
    fn block_at<'a>(src: &'a str, head: &str) -> &'a str {
        let from = src.find(head).unwrap_or_else(|| panic!("{head}"));
        let line_start = src[..from].rfind('\n').map_or(0, |i| i + 1);
        let indent = from - line_start;
        let rest = &src[from..];
        let mut end = rest.len();
        let mut offset = 0;
        for (i, l) in rest.split_inclusive('\n').enumerate() {
            if i > 0 && l.trim() == "}" && l.len() - l.trim_start().len() == indent {
                end = offset + l.len();
                break;
            }
            offset += l.len();
        }
        &rest[..end]
    }

    /// Every way out of the window ends with the engine giving priorities back: sign out or shutdown and close push
    /// Effect::Quit, Effect::Quit runs cleanup, and cleanup sends Command::Quit before it waits for the engine thread.
    #[test]
    fn every_exit_sends_quit_to_the_engine() {
        let src = include_str!("window.rs").replace("\r\n", "\n");
        let code = &src[..src.find("\n#[cfg(test)]").unwrap()];
        let session = block_at(code, "WM_ENDSESSION => {");
        assert!(session.contains("if wp != 0 {") && session.contains("ef.push(Effect::Quit {"), "WM_ENDSESSION: {session}");
        // the main window (after WM_ENDSESSION) quits on WM_CLOSE; the panel quits too unless the tray icon keeps the app
        let main_window = &code[code.find("WM_ENDSESSION => {").unwrap()..];
        assert!(block_at(main_window, "WM_CLOSE => {").contains("ef.push(Effect::Quit {"));
        assert!(block_at(code, "WM_CLOSE => {").contains("Effect::Quit {"), "the panel without a tray icon quits");
        let effect = block_at(code, "Effect::Quit { wait_ms } => {");
        assert!(effect.contains("a.cleanup(wait_ms)"), "Effect::Quit: {effect}");
        let cleanup = block_at(code, "fn cleanup(&mut self, wait_ms: u64) {");
        let quit = cleanup.find("self.send(Command::Quit);").expect("cleanup sends Command::Quit");
        let wait = cleanup.find("self.thread.take()").expect("cleanup waits for the engine thread");
        assert!(quit < wait, "Quit is sent before waiting");
    }

    /// README: End only on two clicks, pause only on a click. The window sends Command::End exactly once, inside the branch
    /// of the confirming second click (with the processes the user saw), and Command::Pause exactly once, in the Pause
    /// button arm. No other place in the window code names either command.
    #[test]
    fn end_needs_the_confirming_click_and_pause_only_its_button() {
        let src = include_str!("window.rs").replace("\r\n", "\n");
        let code = &src[..src.find("\n#[cfg(test)]").unwrap()];
        assert_eq!(code.matches("::End(").count(), 1, "one place sends End");
        assert_eq!(code.matches("::Pause(").count(), 1, "one place sends Pause");
        assert!(!code.contains("Command as") && !code.contains("Command::End as") && !code.contains("Command::Pause as"), "no alias");
        let end_arm = block_at(code, "Some(RowButton::End) => {");
        let head = "if let Some(seen) = self.confirmation.click(&id, &pr.end_ids, now) {";
        let from = end_arm.find(head).expect("End waits for the confirming click");
        let confirmed = &end_arm[from..from + end_arm[from..].find("} else {").expect("else: first click only asks")];
        assert!(confirmed.contains("self.send(Command::End(id, Some(seen)));"), "End inside the confirmed branch: {confirmed}");
        let first_click = &end_arm[from + confirmed.len()..];
        assert!(!first_click.contains("self.send("), "the first click sends nothing: {first_click}");
        let pause_arm = block_at(code, "Some(RowButton::Pause) => {");
        assert!(pause_arm.contains("self.send(Command::Pause(id.clone()));"), "Pause arm: {pause_arm}");
    }
}
