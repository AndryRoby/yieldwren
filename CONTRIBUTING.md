# Contributing

Issues and pull requests are welcome.

## Build and check

Install Rust with rustup. The toolchain is pinned in `rust-toolchain.toml` (1.93.0), so `cargo` picks it up by itself.

```
cargo build --release
cargo test --release
cargo clippy --release --all-targets -- -D warnings
cargo fmt --check
```

All four must pass before a pull request is merged. The build makes two exes: `yieldwren.exe` (the app, with its icon,
version info and manifest from `build.rs` and `src/resfile.rs`) and `yieldwren-testload.exe` (a test process, see
below). Only `yieldwren.exe` goes into the release zip.

## Rules

- No third-party crates. Only the Rust standard library and Win32 through the hand-written FFI in `src/ffi.rs` and
  `src/ffi_window.rs`.
- Network code lives only in `src/engine/local_http.rs`, and only for 127.0.0.1 (`Ipv4Addr::LOCALHOST`).
- Calls that change other processes (`SetPriorityClass`, `NtSetInformationProcess`, `NtSuspendProcess`,
  `NtResumeProcess`, `TerminateProcess`) and `SetThreadExecutionState` are declared and wrapped only in `src/ffi.rs`.
- The hard guard `protect()` in `src/engine/rules.rs` must stay in front of everything the rules file says. The tests
  `config_cannot_bypass_protect`, `rule_override_cannot_grant` and `system_and_you_never_lowered` keep it that way.
- Tests must not depend on line endings (a checkout with CRLF must pass too): compare JSON after parsing, not line by
  line, and do not split the project's own source files into lines in tests.
- Tests never change real processes, the real Startup folder or your settings folder. They use fake writers and fake
  measurements, and folders under the temp directory (`YIELDWREN_DIR` points the data folder elsewhere).
- Window texts live in `src/i18n.rs`, in English and Slovak, one row per key. Add both when you add a text. The command
  line, the log and error output are English only.

## Trying a change

- `yieldwren.exe --demo` shows the panel with made-up processes and groups (`src/demo.rs`); it never calls the code that
  changes processes. `--snapshot out.bmp --scene present` draws the panel into a BMP without a window (scenes: present,
  away, game, settings, vram, offer; `--demo-frame <seconds>` for a moment of the demo animation, 0 to 8).
- `yieldwren.exe --observe` runs the real measuring and classifying with a writer that refuses every change.
- `yieldwren.exe --list --processes` prints one measurement with the group of every process; `--check-config` checks a
  config and its rules.
- Test mode for real writes: yieldwren writes only to `yieldwren-testload.exe` and to `ping.exe` started from
  `%TEMP%\yieldwren\test`, and only to children of the calling process or its parent.
  `yieldwren.exe --test-write <pid>` always runs in this mode: it lowers and pauses such a test process, puts it back and
  checks that a write to `explorer.exe` is refused. `--run-for <seconds>` runs the whole engine without a window and
  needs `YIELDWREN_TEST_ONLY=1` and `YIELDWREN_DIR`.

## Architecture

- `src/engine/` is the engine thread: it measures every 2 seconds (every second with the panel open), decides the mode,
  and is the only thread that writes to processes. `run.rs` holds the main loop, `priorities.rs` remembers and restores
  every value, `journal.rs` writes the journal before each change, `rules.rs` holds the groups, the rules and `protect()`.
- `src/window.rs` and `src/window_logic.rs` draw the panel with GDI into their own bitmap. The window never touches a
  process; it sends a `Command` to the engine (`src/state.rs`) and draws the `Snapshot` the engine sends back.
- `src/config.rs` reads and saves `config.json`; `src/engine/default-rules.json` are the built-in rules.

## Release

After `cargo build --release`, `python scripts/package.py --target-dir target/release --out dist` builds the zip and
`SHA256SUMS` from the release build. Its notes come from the section of the current version in `CHANGELOG.md`.

What yieldwren reads and writes is described in [PRIVACY.md](PRIVACY.md); keep it true when you change the code.
