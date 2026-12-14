// yieldwren as a library.
// Two parts: the engine and the window, which talk only through the contract in `state`.

// Contract between engine and window (Snapshot, Command, Link, Settings). Fields are only ever added.
pub mod state;

// Engine: measuring, rules, priorities, pausing, journal, mode state machine.
pub mod config;
pub mod engine;
pub mod ffi;
pub mod json;

// Window and icons: drawing the state icons, the panel, the tray, shortcuts.
pub mod demo;
pub mod draw;
pub mod ffi_window;
// Window texts in English and Slovak (the only source file with Slovak text).
pub mod i18n;
// The .res file with icon, VERSIONINFO and manifest; build.rs includes it, the library exports it for the tests.
pub mod resfile;
pub mod shortcut;
pub mod window;
pub mod window_logic;

// Automatic check of recurring patterns (dashes, JSON without escaping) over all sources and documents.
#[cfg(test)]
mod source_checks;
