# Privacy

yieldwren sends nothing anywhere: no telemetry, no crash reports, no update check. Without the option "Free VRAM through Ollama and ComfyUI" it
opens no network connection at all. With the option on, it talks only to 127.0.0.1 (see below). Everything below stays
on your PC.

## What it reads

- The list of running processes (`NtQuerySystemInformation`): process id, parent, creation time, exe name, CPU time,
  memory and number of threads.
- The path of each new process, to put it into a group. The command line only of a few programs (Python, Node, Java,
  `claude.exe`, Chrome and its headless shell, ffmpeg, ffprobe, bash, sh, RustDesk): it is read once when the process is
  first seen, used in memory to pick the group, and dropped at once. It is never stored, logged or printed.
- GPU use and VRAM per process and per graphics card from the Windows performance counters (PDH).
- The memory size of the graphics cards from the registry (`HardwareInformation.qwMemorySize` under
  `HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}`), read only, to
  set the VRAM warning threshold.
- Light or dark mode and the accent colour (`HKEY_CURRENT_USER`, read only), and your Windows display language, to
  match the window.
- The time of your last real mouse or keyboard input, from low level hooks. A hook reads only the flag that marks
  injected input and the time; it never reads which key you pressed or where the mouse is, and passes every event on at
  once.
- Whether the session is locked, and the window in front: whether it covers the whole monitor, its window class, its
  process and whether it is not responding. It never reads window titles or window content.
- With `refuse_if_window_class` set: whether a window of those classes exists (`FindWindowW`), nothing more.
- Its own files listed below.

## What it changes and writes

- The CPU, I/O, GPU and memory priority of processes in background groups, as the rules allow. It never raises a
  priority above the value it found, and puts the found value back on quit and at the next start after a crash (a value
  someone else changed in the meantime is left as it is).
- It pauses a process only when you click Pause, and resumes it when you click Resume, after a game when the pause was
  made during the game, and on quit.
- It ends a process only when you click End twice on the Orphaned row.
- While background groups work, it asks Windows to keep the PC awake (`SetThreadExecutionState`); when they stop, or when
  yieldwren quits, the request ends.
- In `%APPDATA%\yieldwren` (or the folder of the file given with `--config`):
  - `config.json`: your settings, written when you change a setting or answer the start offer;
  - `rules.json`: only if you create it yourself, for example with `--export-rules`; yieldwren never writes it on its
    own;
  - `journal.json`: every changed priority and pause with process id, creation time, exe name, group id and the
    original value, written before each change and emptied when everything is back; `journal.corrupt.json` if it was
    damaged;
  - `log.txt` (and `log.1.txt` after 64 kB): start, quit and error messages with exe names and error codes;
  - `config.corrupt.json` if your config could not be read as JSON.
- `yieldwren.lnk` in your Startup folder, only when "Start with Windows" is on; it is removed when you turn the option
  off. No registry entry.
- Only when you turn them on in `config.json`: lock files `slot-1.lock` and up in the folder you give in `lock_slots`
  during games (text: process id, time and your note), and a minute log, one `YYYY-MM-DD.csv` per day with the mode,
  the numbers of the whole PC and each group id. Neither of them holds program paths or command lines. Old minute log
  files are deleted only when their first line is the minute log header.
- `--export-rules <file>` writes only the file you name (an existing one only with `--force`).

`--observe` writes only `log.txt`: it changes no priority, pauses nothing, keeps no journal, takes no lock slot, opens no
connection and saves no settings. `--demo`, `--snapshot`, `--list` and `--check-config` change no process.

## Network

Only with `local_models.enabled` set to `true` (the switch "Free VRAM through Ollama and ComfyUI"). Then yieldwren
connects to `127.0.0.1` on the Ollama port (11434 by default) and the ComfyUI port (8188 by default) to list and unload
models (`/api/ps`, `/api/generate` with `keep_alive` 0) and to free ComfyUI memory (`POST /free`). The address is fixed
in the code; the config gives only the port numbers, and every request checks again that the address is exactly
127.0.0.1. It reads at most 64 kB of each answer.

## Removing it

Turn off "Start with Windows", quit yieldwren (it puts every priority back), then delete `yieldwren.exe` and the
folder `%APPDATA%\yieldwren`.
