# Changelog

All notable changes to this project are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.1.0] - 2026-12-14

First public release.

### Added

- Tray app with a panel that shows the whole PC and each group of processes (processor, memory, graphics).
- Presence from the mouse and keyboard (injected input is ignored): while you are at the PC, background groups run
  below normal priority; when you step away, they get the PC back.
- Game mode, manual or automatic: background work runs at the lowest priority while you play.
- Groups and rules in readable JSON (`--export-rules` writes the built-in rules to a file you can edit,
  `--check-config` checks your config and rules). A hard-coded protection for system processes, Windows Defender,
  ESET, a fixed list of everyday apps and the usual game folders that the rules cannot override; programs from the
  Windows folder are never paused.
- Pause and Resume for groups that allow it, only on your click. End for orphaned processes, only after a second click.
- Optional freeing of graphics memory through Ollama and ComfyUI on 127.0.0.1, off by default.
- `--observe`: measures and classifies like a normal run and changes nothing.
- `--demo`: the panel with made-up processes, for screenshots.
- English and Slovak window texts, following the Windows language or the setting.
- Start with Windows through a shortcut in the Startup folder, off by default; at the first start the panel opens by
  itself and offers it once.
- Every changed priority is written to a journal before the change and restored on quit and at the next start after
  a crash.
