# Configuration

yieldwren needs no configuration. Everything here is optional.

## Where the file is

- `%APPDATA%\yieldwren\config.json`, or the file given with `--config <file>` (a relative path is taken from the current
  folder). Without `APPDATA`, `%USERPROFILE%\AppData\Roaming\yieldwren`.
- The same folder holds `rules.json` (optional, your own rules), `journal.json`, `log.txt` and `log.1.txt`.
- When neither `APPDATA` nor `USERPROFILE` is set, there is no data folder: settings live in memory only, nothing is
  written, and yieldwren changes no process (without a journal it does not change anything).

`yieldwren.exe --check-config [<file>]` prints every value it reads, every item it cannot use and the problems of the
rules file, and exits with 0 when all is fine and 1 when not. It writes nothing. A config file that is missing
(the default one or the given `<file>`) means the defaults: the check goes on with the `rules.json` next to it. A folder in
its place, a file it cannot read or a file over 1,048,576 bytes is an error.

## How it is read and saved

- A missing key gets its default. A key with a wrong type or a value out of range gets its default too, and
  `--check-config` lists it as a bad item.
- A file that is not a JSON object is renamed to `config.corrupt.json` (an older one is never overwritten: then
  `config.corrupt.1.json` and so on) and defaults are used.
- A file that exists but cannot be read (for example locked) is never overwritten; defaults apply until you quit.
- The settings in the panel write only `language`, `start_with_windows`, `start_offer_answered`, `away_after_minutes`,
  `game_mode_auto` and `local_models.enabled`. They are merged into the file on disk, so keys yieldwren does not know stay
  in place, also inside known objects.
- If the file changed outside yieldwren since it was loaded, the panel saves nothing and says "config.json changed
  outside, nothing saved". Quit and start yieldwren again to load your edit.

## Example with every key and its default

```json
{
  "version": 1,
  "language": "auto",
  "start_with_windows": false,
  "start_offer_answered": false,
  "away_after_minutes": 5,
  "present_seconds": 120,
  "game_mode_auto": true,
  "vram_warn_percent": 85,
  "vram_warn_mb": null,
  "rules_file": null,
  "refuse_if_window_class": [],
  "local_models": { "enabled": false, "ollama_port": 11434, "comfyui_port": 8188 },
  "orphans": { "after_seconds": 600, "script_dirs": [] },
  "lock_slots": { "dir": null, "count": 3, "note": "yieldwren: game running, do not delete, released automatically" },
  "minute_log": { "enabled": false, "dir": null, "days": 7 }
}
```

## Keys

| Key | Default | Range | Meaning |
| --- | --- | --- | --- |
| `version` | `1` | `1` | format version; another number is listed by `--check-config` and the file is read as version 1 |
| `language` | `"auto"` | `"auto"`, `"en"`, `"sk"` | window language; `auto` is Slovak when the Windows display language is Slovak, else English |
| `start_with_windows` | `false` | | a shortcut `yieldwren.lnk` in your Startup folder to the full path of the running exe; when it is `true` and the shortcut is missing, yieldwren adds it at start |
| `start_offer_answered` | `false` | | `false` shows the question "Start yieldwren with Windows?" once in the panel; Yes and Not now both set it to `true`, only Yes turns the option on |
| `away_after_minutes` | `5` | 1 to 60 | minutes without real mouse and keyboard input after which you count as away and background work gets its own priority back |
| `present_seconds` | `120` | 10 to 600 | seconds after the last input that still count as present (only in the file) |
| `game_mode_auto` | `true` | | game mode turns on by itself for a full screen game (see [rules.md](rules.md#games)) |
| `vram_warn_percent` | `85` | 50 to 98 | VRAM warning threshold as a percentage of the graphics card with the most memory; if its size cannot be found, there is no warning |
| `vram_warn_mb` | `null` | 256 to 65536 | a fixed threshold in MiB (1 MiB = 1,048,576 bytes); when set, it wins over the percentage |
| `rules_file` | `null` | | your rules file, relative to the folder of config.json or absolute (not on another computer, no `..`); `null` = `rules.json` there if it exists, else the built-in rules |
| `refuse_if_window_class` | `[]` | | window classes of other tools that set priorities; while a window of one of them exists, yieldwren puts back what it changed, changes nothing, pauses and ends nothing, frees no VRAM, does not keep the PC awake and says so in the panel |
| `local_models.enabled` | `false` | | turns on the Free VRAM button and the automatic freeing in game mode; without it yieldwren opens no network connection |
| `local_models.ollama_port` | `11434` | 1 to 65535 | Ollama port on 127.0.0.1 |
| `local_models.comfyui_port` | `8188` | 1 to 65535 | ComfyUI port on 127.0.0.1 |
| `orphans.after_seconds` | `600` | 60 to 86400 | how long a candidate must be without a parent before it counts as orphaned |
| `orphans.script_dirs` | `[]` | | parts of a command line (lowercase, `/` as separator) that make your own `node.exe`, `python.exe` and `pythonw.exe` scripts orphan candidates, for example `"/my-agents/"`; each must name a folder (starts and ends with `/`, at least three letters or digits), so `"/"` or `"c:"` is refused |
| `lock_slots.dir` | `null` | | folder of your job queue lock files (not on another computer, no `..`); `null` = off (see below) |
| `lock_slots.count` | `3` | 1 to 16 | number of slot files |
| `lock_slots.note` | text above | 1 to 200 characters, one line | the text written after the process id and time in each slot yieldwren takes |
| `minute_log.enabled` | `false` | | one CSV line per minute with the mode, the whole PC and each group |
| `minute_log.dir` | `null` | | folder of the minute log, relative to the folder of config.json or absolute (not on another computer, no `..`); `null` = `minute-log` there |
| `minute_log.days` | `7` | 1 to 90 | files older than this are deleted, only files named exactly `YYYY-MM-DD.csv` in that folder whose first line is the minute log header |

The address of Ollama and ComfyUI cannot be set: the code always uses 127.0.0.1 and takes only the port from the file.

## Job queue lock slots

Off by default. Use it if you run your own queue of heavy jobs (renders, builds, agent runs) and want new jobs to wait
while you play.

- `lock_slots.dir` must be an absolute path to a folder that exists. yieldwren never creates it. `--check-config` says
  whether the folder exists.
- During game mode yieldwren takes every free slot: it creates each of `slot-1.lock` to `slot-<count>.lock` that does not
  exist at that moment, atomically (create new only), with the text `PID EPOCH note` (its process id, Unix time in seconds and your note). It
  refreshes the time once an hour and deletes its own slots after the game.
- It never deletes or overwrites a slot file it did not create, not even one whose process is gone.
- Every slot it takes is written to the journal first. After a crash, the next start deletes only a slot with exactly
  its own process id and time.
- A process that runs under a slot of your queue is never paused or ended by yieldwren.
- Your queue joins in by waiting for a free slot before it starts a heavy job. A job that is already running is not
  stopped by a slot.

## Minute log

Off by default. The files use `;` between fields. Each line has the time, the mode (`away`, `present` or `game`), the
numbers of the whole PC and, per group, its id with CPU, RAM and GPU. No program names, paths or command lines. The first write error goes once to `log.txt`.

## Files you may see

| File | When |
| --- | --- |
| `config.json` | after you change a setting or answer the start question |
| `rules.json` | only if you make it, for example with `--export-rules` |
| `journal.json` | written before every change; it holds what to put back and is emptied when everything is back |
| `journal.corrupt.json` | the journal could not be read and was set aside |
| `log.txt`, `log.1.txt` | start, quit and problems; renamed to `log.1.txt` above 64 kB |
| `config.corrupt.json` | your config was not valid JSON |
