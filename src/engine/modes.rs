// Mode state machine (pure logic, testable without Windows): Away, Present, Game.
// At the PC: input within the last seconds_at_pc or a full screen window in the foreground. Away: idle_minutes without input
// and without a full screen window. In between the state does not change (hysteresis). Game: a full screen window in the foreground whose
// process uses 3D heavily (engtype_3D above the threshold) or lies in a games folder, contiguously for threshold_3d_s seconds; automatic only with
// game_auto, manual always. Game end: the game window is not in full screen foreground for more than 20 s.
use crate::state::{Mode, Settings};

pub type Id = (u32, u64);

/// How many seconds the game window may be missing (alt-tab, loading) before the game ends.
pub const GAME_END_S: f64 = 20.0;
/// Game mode (manual and automatic) turns off by itself after this much idle time without real input and without RustDesk, so
/// it does not hold the lock slots all night (a game left full screen in its menu). A full screen window holds it only when it is
/// a game exception (a movie in a browser or VLC), not a game. Hooks do not see a gamepad, hence an hour, not minutes.
/// Win+L turns manual mode off at once.
pub const MANUAL_IDLE_S: u32 = 3600;

/// Why game mode turned off by itself (a sentence for the user).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManualEnd {
    Locked,
    Idle,
    /// Automatic game mode after an hour without real input (the game is suppressed until the user touches the mouse
    /// or keyboard, or until the game ends).
    GameIdle,
}

/// Foreground window that covers its whole monitor (other windows are not passed to the state machine).
#[derive(Clone, Debug, PartialEq)]
pub struct FullscreenWindow {
    pub id: Id,
    /// 3D engine percent of the process (sum of engtype_3D instances).
    pub d3: f32,
    pub game_path: bool,
    /// Excluded from games (Wallpaper Engine, a browser, Task Manager, the lock screen and similar).
    pub exception: bool,
    /// Counts as the user at the PC (not the lock screen).
    pub presence: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ModeInput {
    pub now_s: f64,
    /// Seconds since the last real input (hooks without synthetic events).
    pub idle_s: u32,
    pub window: Option<FullscreenWindow>,
    /// Session locked (Win+L): away at once.
    pub locked: bool,
    /// Active RustDesk connection: the user is at the PC remotely.
    pub rustdesk: bool,
    /// A creative app that meets the game condition without full screen (Topaz, Premiere, Lightroom, Blender in the foreground
    /// with heavy GPU use, OBS while recording).
    pub creative: Option<Id>,
}

#[derive(Clone, Debug, Default)]
pub struct ModeMachine {
    present: Option<bool>,
    pub game_manual: bool,
    /// Process of the game that turned on game mode by itself.
    pub game_auto_on: Option<Id>,
    game_seen: f64,
    candidate: Option<(Id, f64)>,
    /// A game whose game mode the user turned off manually (until it ends, it does not turn on again by itself).
    suppressed: Option<(Id, f64)>,
    /// The game was suppressed by idle time, not by the user: the first real input lifts the suppression.
    suppressed_idle: bool,
    /// Game mode just turned off by itself (the engine makes a sentence of it and resets it).
    pub manual_end: Option<ManualEnd>,
}

impl ModeMachine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn manual(&mut self, enable: bool, now_s: f64) {
        self.game_manual = enable;
        if !enable {
            if let Some(id) = self.game_auto_on.take() {
                self.suppressed = Some((id, now_s));
                self.suppressed_idle = false;
            }
        }
    }

    pub fn present(&self) -> bool {
        self.present.unwrap_or(true)
    }

    pub fn step(&mut self, v: &ModeInput, n: &Settings, threshold_3d: f32, threshold_3d_s: u32) -> Mode {
        let t = v.now_s;
        let window_presence = v.window.as_ref().is_some_and(|o| o.presence);
        let away_after = n.idle_minutes.max(1) * 60;
        let at_pc = !v.locked && (v.idle_s <= n.seconds_at_pc || window_presence || v.rustdesk);
        let prec = v.locked || (v.idle_s >= away_after && !window_presence && !v.rustdesk);
        match self.present {
            None => self.present = Some(!prec),
            Some(_) if at_pc => self.present = Some(true),
            Some(_) if prec => self.present = Some(false),
            _ => {}
        }
        // Game mode must not hold the lock slots all night: Win+L turns manual off at once, an hour without
        // real input and without RustDesk turns off manual and automatic. Only a full screen movie (a game exception) holds it,
        // a full screen game does not (in its menu it draws 3D all night).
        let movie = v.window.as_ref().is_some_and(|o| o.presence && o.exception);
        let long_idle = v.idle_s >= MANUAL_IDLE_S && !v.rustdesk;
        if self.game_manual {
            let finish = if v.locked {
                Some(ManualEnd::Locked)
            } else if long_idle && !movie {
                Some(ManualEnd::Idle)
            } else {
                None
            };
            if let Some(k) = finish {
                self.game_manual = false;
                self.manual_end = Some(k);
            }
        }

        // Game candidate and how long it has met the condition contiguously.
        let strong = v.window.as_ref().filter(|o| !o.exception && (o.d3 >= threshold_3d || o.game_path)).map(|o| o.id).or(v.creative);
        let contiguous = match strong {
            Some(sid) => {
                let from = match self.candidate {
                    Some((id, from)) if id == sid => from,
                    _ => t,
                };
                self.candidate = Some((sid, from));
                t - from >= threshold_3d_s as f64
            }
            None => {
                self.candidate = None;
                false
            }
        };
        let in_foreground = v.window.as_ref().filter(|o| !o.exception).map(|o| o.id);
        let holds_game = |id: Id| in_foreground == Some(id) || v.creative == Some(id);

        // Suppressed game: remembered until its window is missing for more than 20 s. A suppression for idle time is lifted by real input.
        if self.suppressed_idle && v.idle_s <= n.seconds_at_pc {
            self.suppressed = None;
            self.suppressed_idle = false;
        }
        if let Some((id, seen)) = self.suppressed {
            if holds_game(id) {
                self.suppressed = Some((id, t));
            } else if t - seen > GAME_END_S {
                self.suppressed = None;
                self.suppressed_idle = false;
            }
        }

        // Automatic game mode after an hour without real input: release slots and suppress the game;
        // Present stays (the game window holds presence) until the user touches the mouse or keyboard.
        if let Some(id) = self.game_auto_on {
            if long_idle && !movie {
                self.game_auto_on = None;
                self.suppressed = Some((id, t));
                self.suppressed_idle = true;
                self.manual_end.get_or_insert(ManualEnd::GameIdle);
            }
        }

        if let Some(id) = self.game_auto_on {
            if holds_game(id) {
                self.game_seen = t;
            } else if contiguous && strong != self.suppressed.map(|p| p.0) {
                // Another full screen game replaced the first one: the mode continues.
                self.game_auto_on = strong;
                self.game_seen = t;
            } else if t - self.game_seen > GAME_END_S {
                self.game_auto_on = None;
            }
        } else if n.game_auto && contiguous {
            let id = strong.unwrap();
            if self.suppressed.map(|p| p.0) != Some(id) {
                self.game_auto_on = Some(id);
                self.game_seen = t;
            }
        }

        if self.game_manual || self.game_auto_on.is_some() {
            Mode::Game
        } else if self.present() {
            Mode::Present
        } else {
            Mode::Away
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n() -> Settings {
        Settings::default()
    }

    fn input(t: f64, idle: u32, window: Option<FullscreenWindow>) -> ModeInput {
        ModeInput { now_s: t, idle_s: idle, window, ..Default::default() }
    }

    fn game(id: u32, d3: f32) -> FullscreenWindow {
        FullscreenWindow { id: (id, 1000 + id as u64), d3, game_path: false, exception: false, presence: true }
    }

    #[test]
    fn at_pc_away_and_hysteresis() {
        let mut a = ModeMachine::new();
        assert_eq!(a.step(&input(0.0, 3, None), &n(), 25.0, 5), Mode::Present);
        // 3 minutes without input: no longer "at the PC", but not away yet (5 minutes): the state does not change.
        assert_eq!(a.step(&input(1.0, 180, None), &n(), 25.0, 5), Mode::Present);
        assert_eq!(a.step(&input(2.0, 299, None), &n(), 25.0, 5), Mode::Present);
        assert_eq!(a.step(&input(3.0, 300, None), &n(), 25.0, 5), Mode::Away, "away after 5 minutes");
        // Return: input 200 s ago is not enough (above 120 s), fresh input is.
        assert_eq!(a.step(&input(4.0, 200, None), &n(), 25.0, 5), Mode::Away);
        assert_eq!(a.step(&input(5.0, 1, None), &n(), 25.0, 5), Mode::Present, "back");
    }

    #[test]
    fn start_after_long_idle_is_away_and_minutes_setting() {
        let mut a = ModeMachine::new();
        assert_eq!(a.step(&input(0.0, 3600, None), &n(), 25.0, 5), Mode::Away);
        let mut a = ModeMachine::new();
        let n2 = Settings { idle_minutes: 10, ..n() };
        a.step(&input(0.0, 1, None), &n2, 25.0, 5);
        assert_eq!(a.step(&input(1.0, 400, None), &n2, 25.0, 5), Mode::Present, "not yet at 10 minutes");
        assert_eq!(a.step(&input(2.0, 600, None), &n2, 25.0, 5), Mode::Away);
    }

    #[test]
    fn fullscreen_window_keeps_presence_without_input() {
        // A full screen movie in Firefox (a game exception, but the user is at the PC).
        let mut a = ModeMachine::new();
        let movie = FullscreenWindow { exception: true, ..game(5, 3.0) };
        a.step(&input(0.0, 1, None), &n(), 25.0, 5);
        assert_eq!(a.step(&input(1.0, 3600, Some(movie.clone())), &n(), 25.0, 5), Mode::Present);
        // A full screen lock screen is not presence.
        let lock = FullscreenWindow { presence: false, ..movie };
        assert_eq!(a.step(&input(2.0, 3600, Some(lock)), &n(), 25.0, 5), Mode::Away);
    }

    #[test]
    fn game_starts_after_5_s_and_ends_after_20_s() {
        let mut a = ModeMachine::new();
        let h = game(7, 60.0);
        assert_eq!(a.step(&input(0.0, 1, Some(h.clone())), &n(), 25.0, 5), Mode::Present, "not at once");
        assert_eq!(a.step(&input(4.0, 1, Some(h.clone())), &n(), 25.0, 5), Mode::Present);
        assert_eq!(a.step(&input(5.0, 1, Some(h.clone())), &n(), 25.0, 5), Mode::Game, "after 5 s in a row");
        // In its menu the game draws little 3D but is still in full screen foreground: the mode continues.
        assert_eq!(a.step(&input(30.0, 1, Some(game(7, 2.0))), &n(), 25.0, 5), Mode::Game);
        // Alt-tab for 15 s: still a game (hysteresis 20 s).
        assert_eq!(a.step(&input(45.0, 1, None), &n(), 25.0, 5), Mode::Game);
        assert_eq!(a.step(&input(50.0, 1, Some(h.clone())), &n(), 25.0, 5), Mode::Game);
        assert_eq!(a.step(&input(65.0, 1, None), &n(), 25.0, 5), Mode::Game, "15 s without the window");
        assert_eq!(a.step(&input(70.5, 1, None), &n(), 25.0, 5), Mode::Present, "more than 20 s without the window: the end");
    }

    #[test]
    fn interrupted_3d_does_not_start_game_and_game_path_does() {
        let mut a = ModeMachine::new();
        a.step(&input(0.0, 1, Some(game(7, 60.0))), &n(), 25.0, 5);
        a.step(&input(3.0, 1, Some(game(7, 10.0))), &n(), 25.0, 5);
        assert_eq!(a.step(&input(6.0, 1, Some(game(7, 60.0))), &n(), 25.0, 5), Mode::Present, "the counter starts again");
        let mut a = ModeMachine::new();
        let from_library = FullscreenWindow { game_path: true, ..game(8, 0.0) };
        a.step(&input(0.0, 1, Some(from_library.clone())), &n(), 25.0, 5);
        assert_eq!(a.step(&input(5.0, 1, Some(from_library)), &n(), 25.0, 5), Mode::Game);
        // An exception (Wallpaper Engine in steamapps) is not.
        let mut a = ModeMachine::new();
        let wallpaper = FullscreenWindow { game_path: true, exception: true, ..game(9, 90.0) };
        a.step(&input(0.0, 1, Some(wallpaper.clone())), &n(), 25.0, 5);
        assert_eq!(a.step(&input(9.0, 1, Some(wallpaper)), &n(), 25.0, 5), Mode::Present);
    }

    #[test]
    fn game_auto_off_and_manual_mode() {
        let mut a = ModeMachine::new();
        let n2 = Settings { game_auto: false, ..n() };
        a.step(&input(0.0, 1, Some(game(7, 90.0))), &n2, 25.0, 5);
        assert_eq!(a.step(&input(9.0, 1, Some(game(7, 90.0))), &n2, 25.0, 5), Mode::Present, "turned off by itself");
        a.manual(true, 10.0);
        assert_eq!(a.step(&input(10.0, 1, None), &n2, 25.0, 5), Mode::Game, "by hand even without a window");
        assert_eq!(a.step(&input(500.0, 1800, None), &n2, 25.0, 5), Mode::Game, "half an hour without the mouse (a game on a controller) still lasts");
        a.manual(false, 501.0);
        assert_eq!(a.step(&input(502.0, 1801, None), &n2, 25.0, 5), Mode::Away);
        assert_eq!(a.manual_end, None, "the user turned it off, not by itself");
    }

    #[test]
    fn manual_game_mode_ends_after_win_l_and_hour_idle() {
        // Regression: manual game mode used to continue after locking; this test checks the opposite.
        let mut a = ModeMachine::new();
        a.step(&input(0.0, 1, None), &n(), 25.0, 5);
        a.manual(true, 1.0);
        let locked = ModeInput { locked: true, ..input(60.0, 30, None) };
        assert_eq!(a.step(&locked, &n(), 25.0, 5), Mode::Away, "Win+L turns the manual mode off at once");
        assert_eq!(a.manual_end, Some(ManualEnd::Locked));
        assert!(!a.game_manual);
        // Unlocking does not turn it on again.
        assert_eq!(a.step(&input(70.0, 0, None), &n(), 25.0, 5), Mode::Present);
        // An hour without real input.
        let mut a = ModeMachine::new();
        a.step(&input(0.0, 1, None), &n(), 25.0, 5);
        a.manual(true, 1.0);
        assert_eq!(a.step(&input(3599.0, 3599, None), &n(), 25.0, 5), Mode::Game);
        assert_eq!(a.step(&input(3600.0, 3600, None), &n(), 25.0, 5), Mode::Away);
        assert_eq!(a.manual_end, Some(ManualEnd::Idle));
        // A full screen movie keeps the user at the PC: manual mode continues even after an hour without a touch.
        let mut a = ModeMachine::new();
        a.manual(true, 0.0);
        let movie = FullscreenWindow { exception: true, ..game(5, 1.0) };
        assert_eq!(a.step(&input(4000.0, 4000, Some(movie)), &n(), 25.0, 5), Mode::Game);
        // A full screen game (not an exception) does not hold manual mode: after an hour it turns off too.
        let mut a = ModeMachine::new();
        a.manual(true, 0.0);
        assert_eq!(a.step(&input(3600.0, 3600, Some(game(7, 2.0))), &n(), 25.0, 5), Mode::Present);
        assert_eq!(a.manual_end, Some(ManualEnd::Idle));
    }

    #[test]
    fn auto_game_after_hour_idle_frees_slots() {
        // Regression: automatic game mode had no idle limit, a game in its menu held the slots all night.
        let mut a = ModeMachine::new();
        let menu = game(7, 2.0);
        a.step(&input(0.0, 1, Some(game(7, 60.0))), &n(), 25.0, 5);
        assert_eq!(a.step(&input(5.0, 1, Some(game(7, 60.0))), &n(), 25.0, 5), Mode::Game);
        assert_eq!(a.step(&input(3600.0, 3599, Some(menu.clone())), &n(), 25.0, 5), Mode::Game, "less than an hour still lasts");
        assert_eq!(a.step(&input(3601.0, 3600, Some(menu.clone())), &n(), 25.0, 5), Mode::Present, "hodina bez vstupu: koniec hry");
        assert_eq!(a.manual_end, Some(ManualEnd::GameIdle));
        assert_eq!(a.game_auto_on, None);
        // The game is suppressed: it does not turn on again by itself, not even when it draws heavily again.
        assert_eq!(a.step(&input(3700.0, 3700, Some(game(7, 90.0))), &n(), 25.0, 5), Mode::Present);
        assert_eq!(a.step(&input(9000.0, 9000, Some(game(7, 90.0))), &n(), 25.0, 5), Mode::Present, "not the whole night");
        // The user came back and moved the mouse: the game turns on again after threshold_3d_s.
        a.step(&input(9001.0, 0, Some(game(7, 90.0))), &n(), 25.0, 5);
        assert_eq!(a.step(&input(9006.0, 1, Some(game(7, 90.0))), &n(), 25.0, 5), Mode::Game);
        // RustDesk holds the game even without real input.
        let mut a = ModeMachine::new();
        a.step(&input(0.0, 1, Some(game(8, 60.0))), &n(), 25.0, 5);
        a.step(&input(5.0, 1, Some(game(8, 60.0))), &n(), 25.0, 5);
        let rd = ModeInput { rustdesk: true, ..input(5000.0, 5000, Some(game(8, 60.0))) };
        assert_eq!(a.step(&rd, &n(), 25.0, 5), Mode::Game);
    }

    #[test]
    fn manual_off_suppresses_running_game() {
        let mut a = ModeMachine::new();
        let h = game(7, 90.0);
        a.step(&input(0.0, 1, Some(h.clone())), &n(), 25.0, 5);
        assert_eq!(a.step(&input(6.0, 1, Some(h.clone())), &n(), 25.0, 5), Mode::Game);
        a.manual(false, 7.0);
        assert_eq!(a.step(&input(8.0, 1, Some(h.clone())), &n(), 25.0, 5), Mode::Present, "the user turned it off");
        assert_eq!(a.step(&input(60.0, 1, Some(h.clone())), &n(), 25.0, 5), Mode::Present, "sama sa nezapne znova");
        // The game ends (window missing > 20 s) and a new game turns on normally.
        a.step(&input(61.0, 1, None), &n(), 25.0, 5);
        a.step(&input(90.0, 1, None), &n(), 25.0, 5);
        a.step(&input(91.0, 1, Some(h.clone())), &n(), 25.0, 5);
        assert_eq!(a.step(&input(97.0, 1, Some(h)), &n(), 25.0, 5), Mode::Game);
    }

    #[test]
    fn reused_pid_with_other_creation_time_is_other_game() {
        let mut a = ModeMachine::new();
        let h = game(7, 90.0);
        a.step(&input(0.0, 1, Some(h.clone())), &n(), 25.0, 5);
        // Same pid, other creation time: the 5 s counter starts again.
        let ina = FullscreenWindow { id: (7, 5555), ..h };
        assert_eq!(a.step(&input(5.0, 1, Some(ina)), &n(), 25.0, 5), Mode::Present);
    }

    #[test]
    fn win_l_is_away_at_once_and_rustdesk_is_at_pc() {
        let mut a = ModeMachine::new();
        assert_eq!(a.step(&input(0.0, 1, None), &n(), 25.0, 5), Mode::Present);
        // Win+L 10 s after the last input: away at once, not after 5 minutes.
        let lock = ModeInput { locked: true, ..input(10.0, 10, None) };
        assert_eq!(a.step(&lock, &n(), 25.0, 5), Mode::Away);
        // Unlock and real input: back.
        assert_eq!(a.step(&input(20.0, 0, None), &n(), 25.0, 5), Mode::Present);
        // RustDesk: its input is synthetic (idle grows), but the user is at the PC.
        let rd = ModeInput { rustdesk: true, ..input(900.0, 900, None) };
        assert_eq!(a.step(&rd, &n(), 25.0, 5), Mode::Present);
        assert_eq!(a.step(&input(901.0, 901, None), &n(), 25.0, 5), Mode::Away, "the connection ended, 15 minutes without real input");
        // A locked session beats both RustDesk and a full screen window.
        let both = ModeInput { locked: true, rustdesk: true, ..input(902.0, 0, Some(FullscreenWindow { exception: true, ..game(3, 0.0) })) };
        assert_eq!(a.step(&both, &n(), 25.0, 5), Mode::Away);
    }

    #[test]
    fn fullscreen_video_without_input_is_at_pc() {
        let mut a = ModeMachine::new();
        let movie = FullscreenWindow { exception: true, ..game(5, 1.0) };
        a.step(&input(0.0, 1, Some(movie.clone())), &n(), 25.0, 5);
        assert_eq!(a.step(&input(3600.0, 3600, Some(movie)), &n(), 25.0, 5), Mode::Present, "hodina filmu bez dotyku");
    }

    #[test]
    fn creative_app_starts_game_and_ends_after_20_s() {
        let mut a = ModeMachine::new();
        let topaz = (42u32, 4242u64);
        let with_creative = |t: f64| ModeInput { creative: Some(topaz), ..input(t, 1, None) };
        a.step(&with_creative(0.0), &n(), 25.0, 5);
        assert_eq!(a.step(&with_creative(5.0), &n(), 25.0, 5), Mode::Game);
        assert_eq!(a.step(&input(20.0, 1, None), &n(), 25.0, 5), Mode::Game);
        assert_eq!(a.step(&input(25.5, 1, None), &n(), 25.0, 5), Mode::Present, "viac ako 20 s bez tvorby: koniec");
    }
}
