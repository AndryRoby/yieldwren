# yieldwren

A tiny native Windows tray app that gives you priority when you are at the PC and lets AI agents, renders and builds run full speed when you step away.
0.93 MB exe, no network unless you turn on the option "Free VRAM through Ollama and ComfyUI" (127.0.0.1 only).

![The yieldwren panel with made-up processes: You have priority, then AI at full speed when the user steps away, a click on Pause for Renders, game mode with background work at the lowest priority, and Resume](docs/demo.gif)

[Download](https://github.com/AndryRoby/yieldwren/releases/latest) · Windows 11 (Windows 10 untested) · MIT

> **Like it?** yieldwren is free and open source. If it saves you some time, you can [buy us a coffee on Ko-fi](https://ko-fi.com/arling).

## Why yieldwren?

| You want ... | yieldwren ... |
| --- | --- |
| A quick PC while you work and the full PC for your agents when you leave | watches the real mouse and keyboard (synthetic input such as a mouse jiggler is ignored); while you are at the PC, background groups run below normal priority, and 5 minutes after you leave (you choose 1 to 60) they get their own priority back |
| Groups for AI agents, local models, renders and builds | ships rules for Claude Code (`claude.exe`), headless Chrome of agents, Ollama and llama-server, ComfyUI, ffmpeg, training scripts, Gradle and builds started by agents; the rules are readable JSON you can export and change; Codex CLI, Gemini CLI, aider and other agents need one rule each ([example](docs/rules.md#example-another-ai-agent)) |
| Your game first | game mode, by hand or by itself for a full screen game: background work drops to the lowest priority, and VRAM can be freed |
| VRAM back from Ollama and ComfyUI | one click on Free VRAM asks Ollama and ComfyUI on 127.0.0.1 to unload their models; off by default |
| Nothing left behind | every changed priority is written to a journal before the change and put back on quit, and at the next start after a crash |
| No surprises | nothing is paused unless you click Pause, nothing is ended unless you click End twice, system processes and the apps on its fixed list are never changed |
| A small native program | `yieldwren.exe` in the zip is 926,208 bytes, written in Rust against the Win32 API, no runtime to install and no third-party crates |

## Features

- A panel by the tray icon: the whole PC (CPU, GPU and RAM for the last minute), every group with its CPU, GPU and RAM,
  and the used VRAM with a mark at the warning threshold.
- Three modes. **Present**: background groups run at Below normal CPU priority, Low I/O priority and Below normal GPU
  priority (some groups also Low memory priority). **Away**: they get their own priority back. **Game**: they run at Idle
  CPU priority, Very low I/O priority and Idle GPU priority.
- Presence comes from low level mouse and keyboard hooks that only note the time of the last real input. Injected input
  is ignored. Locking the PC (Win+L) counts as away at once. A full screen window in front counts as present.
- Game mode turns on by itself when, for 5 seconds, a full screen window in front uses the 3D engine of the GPU above
  25% or comes from a game folder (Steam, Epic, Xbox, Riot, GOG). Creative apps such as Premiere or Blender with the
  same GPU use, and OBS while its encoder works, turn it on too. It ends 20 seconds after the game leaves the full
  screen front. You can also switch it by hand in the panel or in the tray menu.
- Pause and Resume for groups that allow it (ComfyUI, renders, training). A pause made during a game is resumed by
  itself after the game.
- End for orphaned helper processes of agents (headless Chrome, Git Bash tools, MCP servers left without a parent for 10
  minutes), only after a second click on the same button within 4 seconds.
- A Windows notification once when the VRAM goes above the threshold (85% of the largest graphics card by default).
- While background groups work, the PC does not go to sleep; when they stop, Windows decides again.
- `--observe`: measures and classifies all processes like a normal run, shows what it would do and changes nothing.
- English and Slovak, light and dark, per-monitor DPI.

## Screenshots

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshot-dark.png">
  <img alt="The yieldwren panel with made-up processes. Light: You have priority, with groups Local models, You, AI agents, Renders, System, Builds and Orphaned. Dark: Game, with AI agents and Builds at the lowest priority, Renders paused and Local models freed from memory" src="docs/screenshot-light.png">
</picture>

![The settings in the same panel: full speed after you leave, game mode by itself, Start with Windows, free VRAM through Ollama and ComfyUI, language](docs/screenshot-settings.png)

The screenshots use made-up processes from `--demo`. The Free VRAM button and "freed from memory" in the first two
appear only with the option "Free VRAM through Ollama and ComfyUI" turned on; the settings screenshot shows it off, as it
is by default.

## Install

Download the zip from [Releases](https://github.com/AndryRoby/yieldwren/releases/latest), unpack it and run `yieldwren.exe`.

The exe is not code signed, so Windows SmartScreen may stop it once. Click "More info", then "Run anyway".

### Optional

- To check the download, compare `Get-FileHash` of the zip with the line in `SHA256SUMS` from the same release page.
- To start it with Windows, answer Yes in the panel: at the first start it opens by itself with that offer. Or turn on
  "Start with Windows" in the settings or the tray menu. It puts a shortcut `yieldwren.lnk` into your Startup folder (`shell:startup`) and
  removes it when you turn the option off. No registry entry.
- To see first what it would do, run `yieldwren.exe --observe`. It opens the panel with the real processes and changes
  nothing (no priorities, no pauses, no journal, no network).
- To build it yourself: install Rust with rustup and run `cargo build --release` (the toolchain pinned in
  `rust-toolchain.toml` is 1.93.0). `target\release` then has `yieldwren.exe` and `yieldwren-testload.exe`, a small test
  process for the test mode in CONTRIBUTING.md that is not in the zip. There are no third-party crates.
- There is no winget package.

## Use

- Click the tray icon to open or close the panel. A second start of `yieldwren.exe` opens the panel of the running one.
- Right-click the tray icon for the menu: Game mode, Start with Windows, Quit.
- In the panel: the Game mode switch, a button at the end of a group row (Pause or Resume, Free VRAM, End) and the gear
  at the bottom for the settings.
- Quit puts every priority back and resumes everything yieldwren paused before it exits.
- Command line (the full list is in `yieldwren.exe --help`):

| Switch | Does |
| --- | --- |
| `--observe [--tray]` | the real measuring with an engine that changes nothing; without `--tray` the panel stays open |
| `--list [--json] [--processes]` | one measurement printed to the console: groups, numbers, VRAM; reads only |
| `--check-config [<file>]` | prints what yieldwren reads from a config and its rules file and every item it cannot use; when the config file is missing (the default one or the given `<file>`), it checks the defaults and the `rules.json` next to it; writes nothing |
| `--export-rules <file> [--force]` | writes the built-in rules to a file as a start for your own `rules.json` |
| `--restore` | puts back every priority and pause from the journal (refused while yieldwren runs) |
| `--config <file>` | uses another config file; its folder then holds the rules, the journal and the log |
| `--demo` | made-up processes and groups; changes nothing on the PC |
| `--version`, `--help` | version and the list of all switches |

An unknown switch, a missing value or two modes at once end with exit code 2 before anything starts.

## Groups and rules

Every process falls into the first group whose rule matches. A process that no rule matches belongs to You and is never
changed. Built-in groups:

| Group | Lowered | Pause button | What goes in |
| --- | --- | --- | --- |
| You | never | no | browsers, games from game folders, your other programs |
| System | never | no | Windows processes, Windows Defender, ESET, processes it cannot read, other programs from the Windows folder unless background work started them |
| AI agents | yes | no | `claude.exe` from a terminal (not the Claude desktop app), headless Chrome started by agents |
| Local models | yes | no | `ollama.exe`, `llama-server.exe` (the Ollama tray app is not lowered) |
| ComfyUI | yes | yes | Python from a `ComfyUI` folder or running `comfyui/main.py` |
| Renders | yes | yes | `ffmpeg.exe` and `ffprobe.exe` started by a background group |
| Training | yes | yes | Python running a `.py` script with `train` or `finetune` in its name |
| Builds | yes | no | Gradle and Kotlin on Java; `cargo`, `rustc`, `msbuild`, `cl` and `link` started by an AI agent |
| Emulators | yes | no | Android emulator, QEMU, `netsimd.exe` (`adb.exe` is shown there but not lowered) |
| Media servers | never | no | Jellyfin, ErsatzTV, Audiobookshelf and their ffmpeg; the PC stays awake while they work |
| Orphaned | yes | End | helper processes of agents whose parent has been gone for 10 minutes |

Children of a background group join their parent's group, unless an earlier rule places them elsewhere (your programs
from Program Files stay with You). A build you start yourself in a terminal is not lowered.
To change the groups, run `yieldwren.exe --export-rules "%APPDATA%\yieldwren\rules.json"`, edit the file and check it with
`yieldwren.exe --check-config`. A rule can only take rights away from its group, and the hard guard in the code always
wins over the file. Format, every key and an example of your own group: [docs/rules.md](docs/rules.md).

## Presence

yieldwren decides that you are at the PC from real mouse and keyboard input. It installs low level hooks that pass every
event on at once and keep only the time of the last real one; they read the flag that marks injected input, never which
key you pressed. Injected input (mouse
jigglers, remote input tools, scripts) is ignored, so a jiggler does not keep background work slow. An active RustDesk
connection counts as you, because its input is injected on purpose. A gamepad is not seen, see Limitations.

## Local models

Off by default. Turn on "Free VRAM through Ollama and ComfyUI" in the settings (`local_models.enabled`). Then the Local
models and ComfyUI rows get a Free VRAM button, and in game mode yieldwren frees them by itself when the VRAM is above
the threshold (at most once a minute, and only after the models took more VRAM again). It asks Ollama to unload every loaded model (`keep_alive` 0) and ComfyUI to free
its memory (`POST /free`). The address is always 127.0.0.1; only the ports can be set (11434 and 8188 by default).

## Settings

None are needed. The gear in the panel opens the settings: minutes until full speed after you leave, game mode by itself,
Start with Windows, freeing VRAM through Ollama and ComfyUI, and the language. Everything is stored in
`%APPDATA%\yieldwren\config.json` (or the file given with `--config <file>`):

| Key | Default | Meaning |
| --- | --- | --- |
| `language` | `auto` | `auto` (your Windows language), `en` or `sk` |
| `start_with_windows` | `false` | shortcut in your Startup folder |
| `away_after_minutes` | `5` | minutes without mouse and keyboard until background work gets full speed, 1 to 60 |
| `present_seconds` | `120` | seconds after the last input that still count as present, 10 to 600 |
| `game_mode_auto` | `true` | game mode turns on by itself for a full screen game |
| `vram_warn_percent` | `85` | VRAM warning threshold in percent of the largest graphics card, 50 to 98 |
| `vram_warn_mb` | `null` | a fixed threshold in MiB instead of the percentage |
| `rules_file` | `null` | your rules file; `null` = `rules.json` next to config.json if it exists, else the built-in rules |
| `refuse_if_window_class` | `[]` | window classes of other priority tools; while one of them runs, yieldwren changes nothing |
| `local_models` | off, `11434`, `8188` | `enabled`, `ollama_port`, `comfyui_port` |
| `orphans` | `600`, `[]` | `after_seconds` without a parent, `script_dirs` that make your own node and Python scripts candidates |
| `lock_slots` | off | lock files for your own job queue during games, see docs/config.md |
| `minute_log` | off | one CSV line per minute with the mode and numbers per group, files kept 7 days by default |

A broken file is renamed to `config.corrupt.json` and defaults are used; unknown keys stay when the panel saves.
Every key with examples: [docs/config.md](docs/config.md).

## What it never does

- It never changes the Windows processes on its fixed list (for example `csrss.exe`, `dwm.exe`, `explorer.exe`,
  `svchost.exe`), Windows Defender (by name and by its folders), ESET, processes it cannot read, the apps on its fixed
  list (browsers, OBS, Blender, Photoshop, Premiere, DaVinci Resolve, Steam, Discord, Spotify, VS Code, Windows Terminal
  and others) or anything under the usual game folders (Steam, Xbox, Epic, Riot, GOG). Your rules can add to these
  lists, never remove from them.
- It never pauses a program from the Windows folder. With the built-in rules such a program belongs to System and is
  not changed, unless background work started it (for example `cmd.exe` or `conhost.exe` under an agent): then it runs
  at the lower priority of its parent.
- It never pauses a process unless you click Pause, and never pauses `claude.exe`.
- It never ends a process unless you click End twice, and End works only on the Orphaned group.
- It never talks to anything but 127.0.0.1, and only after you turn on the option "Free VRAM through Ollama and ComfyUI".
- It never writes the registry. It only reads it (graphics card memory, light or dark mode, accent colour).
- On quit and at the next start after a crash it puts every priority it changed back to the value it found. A value that
  another program or you changed in the meantime is left as it is.

## Performance

Measured on version 0.1.0, the release build from the zip, in `--observe` mode: it measures and classifies all
processes like a normal run and changes nothing, so the cost of setting priorities is not included. Intel Core i7-10700F,
Windows 11, two runs each, 60 seconds after 15 seconds of settling, on 14 December 2026:

| | hidden in the tray | panel open |
| --- | --- | --- |
| Private memory | 11.1 to 12.0 MB | 12.6 to 13.1 MB |
| Working set | 7.1 to 7.6 MB | 9.2 to 9.5 MB |
| CPU, share of one core | 0.44 to 0.57% | 1.8 to 1.9% |

The ranges are the two runs. `yieldwren.exe` is 926,208 bytes (0.93 MB). MB here means 1,000,000 bytes. They are numbers
for one machine, not a promise. [docs/performance.md](docs/performance.md) shows how they were measured and how to check
them on your machine.

## How it compares

Stars as reported by GitHub on 14 December 2026; language, license and the last column as read on 13 December 2026. The last column uses only what each project says
in its own README or on its own pages on that day. We did not measure other apps.

| Project | Technology | Stars | License | What their README or site says |
| --- | --- | --- | --- | --- |
| Process Lasso by Bitsum | not checked | not checked | free to use, paid Pro license ([free vs pro](https://bitsum.com/process-lasso-free-vs-pro/)) | "Process Lasso is free to use indefinitely, but some advanced features may disable over time…" ([free vs pro](https://bitsum.com/process-lasso-free-vs-pro/)); ProBalance is in the free version; "ProBalance dynamically lowers the priority class of problematic background processes" ([how ProBalance works](https://bitsum.com/how-probalance-works/)); IdleSaver: "Use a faster power plan while you use the PC and a power-saving one when it is idle" ([Process Lasso](https://bitsum.com/processlasso/)) |
| [Process Governor](https://github.com/SystemXFiles/process-governor) | Python | 329 | GPL-3.0 | "a Python utility that automates the management of Windows processes and services by adjusting their priorities, I/O priorities, and core affinity according to user-defined rules"; run it "with administrative privileges" |
| [ThreadPilot](https://github.com/PrimeBuild-pc/ThreadPilot) | C# | 91 | AGPL-3.0 | "Game Boost restores everything when the game closes"; "~0.1% of one core and ~35 MB in the tray" by their own numbers |
| [Winderust](https://github.com/TatshSiow/Winderust) | Rust | 29 | GPL-3.0 | "Winderust is still in ALPHA state"; its Adaptive Engine is "automatic background process restraint." |
| yieldwren | Rust and Win32 | new | MIT | presence from real mouse and keyboard input, groups for AI agents and local models, freeing VRAM through Ollama and ComfyUI, an exe of 926,208 bytes, no third-party crates |

In the READMEs of the three GitHub projects above we did not find presence based switching, groups for AI agents or
freeing VRAM (read on 13 December 2026). Of Process Lasso we read only the three pages linked in the table, not its
documentation.

[LocustWrinkle/process-lasso-alternative](https://github.com/LocustWrinkle/process-lasso-alternative) (129 stars, MIT, on
14 December 2026) is not in the table: its README lists the app's features under "What Rein will do", and of its to-do list only
"Brand, icon and screens" is checked; the service with game detection and the apps list are not.

If something here is out of date, please open an issue.

## Privacy

No telemetry, no update check, no connection at all unless you turn on the option "Free VRAM through Ollama and ComfyUI", and then only to
127.0.0.1. The journal and the log name a process only by its exe name, never by its path or command line. Details of everything
yieldwren reads and writes: [PRIVACY.md](PRIVACY.md).

## Limitations

- The exe is not code signed.
- Windows 10 is listed in the manifest but has not been tried; yieldwren was built and checked on Windows 11.
- It runs as a normal user. It cannot read the path of processes of other accounts and of most services, and leaves
  such processes alone.
- A gamepad is not seen. Game mode turns off by itself after an hour without mouse and keyboard input, so a game played
  only on a gamepad loses game mode after an hour.
- The 3D threshold of 25% for automatic game mode is an estimate; set `threshold_3d_percent` in your rules if it does not
  fit your games.
- The RustDesk check (an active connection counts as present) has not been tried with a live connection.
- The CPU numbers in the panel have not been compared side by side with Task Manager.
- The command line of a process is read only for a fixed list of programs (Python, Node, Java, Claude, Chrome, ffmpeg,
  bash and a few others); a rule with a command line condition for any other program never matches.
- Only Windows Defender and ESET are protected as antivirus by name; add the exe of another antivirus to `never.exe` in
  your rules.
- The panel works with the mouse; Esc hides it. Screen readers do not see its controls.
- Paths in the config on another computer (`\\server\share`) and paths with `..` are refused; the defaults are used.
- With the option "Free VRAM through Ollama and ComfyUI", freeing VRAM was checked with unit tests against a fake server, not against a running
  Ollama or ComfyUI.

More detail: [docs/limits.md](docs/limits.md).

## FAQ

**Does it make my agents faster?** No. It never raises a priority above the value it found. It lowers background work
while you are at the PC and gives the priority back when you leave, so you get a quick PC and your agents get the whole
PC when you are away.

**Does it send anything out?** No. Without that option it opens no connection; with it, only to 127.0.0.1.

**What happens if it crashes?** Every change is written to `journal.json` before it is made. The next start puts the
priorities back and resumes what it paused; `yieldwren.exe --restore` does the same by hand.

**Another priority tool runs too.** Put its window class into `refuse_if_window_class`; while that window exists,
yieldwren changes nothing and says so in the panel.

**How do I remove it all?** Turn off "Start with Windows", quit yieldwren (it puts everything back), then delete the exe
and `%APPDATA%\yieldwren`.

**Slovak?** Yes. The window follows your Windows language, or set `language` in the settings.

If yieldwren saves your evening game from a busy agent, a star helps others find it.

## More tiny native tools

- [TrayHawk](https://github.com/AndryRoby/trayhawk): all your Claude Code sessions and accounts in a tray window, no network.
- [dimlark](https://github.com/AndryRoby/dimlark): brightness for all your monitors from the tray, plus the Windows Night light.

## License

MIT, see [LICENSE](LICENSE). See also [CHANGELOG.md](CHANGELOG.md), [CONTRIBUTING.md](CONTRIBUTING.md) and
[SECURITY.md](SECURITY.md).

Not affiliated with Bitsum, Process Lasso, Anthropic, Ollama, ComfyUI, Microsoft or any other program named here.

Made by ARLing s. r. o.
