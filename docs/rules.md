# Groups and rules

The rules decide which group each process belongs to. yieldwren ships built-in rules; you can replace them with your own
file.

## Your own rules file

1. Write the built-in rules to a file as a start:
   `yieldwren.exe --export-rules "%APPDATA%\yieldwren\rules.json"` (an existing file is overwritten only with `--force`).
2. Edit it. `rules.json` next to `config.json` is used automatically; another name or folder goes into `rules_file` in
   the config.
3. Check it: `yieldwren.exe --check-config` prints how many groups and rules were read and every problem.
4. Quit and start yieldwren again. The rules are read at start.

A missing file means the built-in rules, without a message. A file that is not valid JSON, or has no `groups` or no
`rules` list, is not used: the built-in rules apply and the panel says so. Items it does not understand are skipped one by
one and listed by `--check-config`; the rest applies.

## Format

```json
{
  "version": 1,
  "groups": [
    { "id": "ai_agents", "icon": "agent", "background": true, "lower": true, "pause": false }
  ],
  "never": { "exe": ["taskmgr.exe"] },
  "rules": [
    { "id": "ai-agents-claude-cli", "group": "ai_agents", "exe": ["claude.exe"] }
  ],
  "games": { "library_dirs": [], "path_contains": [], "exe_exceptions": [], "window_class_exceptions": [],
             "not_game_if_exe": [], "threshold_3d_percent": 25.0, "threshold_3d_seconds": 5 }
}
```

A `note` key is allowed at the top, in a group and in a rule, and is ignored.

## Groups

| Key | Default | Meaning |
| --- | --- | --- |
| `id` | required | 1 to 32 characters of `a-z`, `0-9` and `_` |
| `name` | built-in name or the id | a text, or `{"en": "...", "sk": "..."}` for the two window languages |
| `icon` | `other` | `you`, `system`, `agent`, `batch`, `server`, `image`, `model`, `render`, `emulator`, `build`, `media`, `orphans`, `other` |
| `background` | `false` | background work that gives way to you |
| `lower` | `false` | its priority may be lowered (CPU, I/O and GPU) |
| `pause` | `false` | shows a Pause button; pausing happens only on your click |
| `memory_low` | `false` | lowering also sets memory priority Low |
| `lower_while_present` | `true` | `false` = not lowered while you are at the PC, only in game mode |
| `yield_to_streaming` | `false` | also lowered while you are away when a media server streams |
| `media_server` | `false` | the group is a source of media streaming |
| `keep_awake` | `false` | the PC does not go to sleep while the group works |
| `vram_release` | `null` | `"ollama"` or `"comfyui"`: the row gets a Free VRAM button (only with `local_models.enabled`) |
| `can_be_orphan` | `true` | `false` = a process of this group is never marked as orphaned |
| `label_after` | none | a part of the command line; the file name after it is shown under the group name in the panel (also allowed in a rule, with `label_until` for where it ends and `label_strip` for a prefix to remove) |

The groups `you`, `system` and `orphans` always exist; if your file leaves them out, they are added. `you` and `system`
are never lowered or paused: `background`, `lower`, `pause` and `memory_low` are always `false` for them, whatever the
file says. A process that no rule matches belongs to `you`.

## Rules

Rules are tried from the top; the first rule that matches decides. Processes are handled oldest first, so a parent has
its group before its children.

| Key | Meaning |
| --- | --- |
| `id` | a name for problem messages |
| `group` | the group id, or `"$parent"` for the group of the parent process |
| `exe` | exe names; `*` is a wildcard, for example `"qemu-system-*.exe"` |
| `path_contains` | parts of the exe path; one is enough |
| `path_excludes` | parts of the exe path; none may be present |
| `cmd_contains` | parts of the command line; one is enough |
| `cmd_all` | parts of the command line; all must be present |
| `cmd_script` | parts of the name of a `.py` script on the command line |
| `parent_exe` | exe names of the parent |
| `ancestor_exe` | exe names of any ancestor |
| `parent_group` | group ids of the parent |
| `ancestor_group` | group ids of any ancestor |
| `no_path` | `true` = only processes whose path cannot be read |
| `background`, `lower`, `pause` | only `false`, to take that right away from the group for this rule |

All given keys of a rule must match; in a list, one value is enough (except `cmd_all` and `path_excludes`). Names are
compared in lowercase. Paths use backslashes, command lines forward slashes. A parent counts only if it was created before
the child.

The command line is read only for these programs: `python.exe`, `pythonw.exe`, `node.exe`, `java.exe`, `javaw.exe`,
`claude.exe`, `chrome.exe`, `chrome-headless-shell.exe`, `ffmpeg.exe`, `ffprobe.exe`, `bash.exe`, `sh.exe` and
`rustdesk.exe`. A rule with `cmd_contains`, `cmd_all` or `cmd_script` for any other program never matches. The command
line is used in memory and dropped at once.

`cmd_regex` is not supported; a rule with it is skipped.

## What a rule can never do

- The hard guard in the code comes first, and no file changes it. It never touches process ids 0 and 4, yieldwren
  itself, processes whose path cannot be read, the Windows processes and apps on its fixed lists, Windows Defender (by
  name and by path), ESET (by path), anything under the usual game folders, the Claude desktop app installed from the Microsoft Store (by its
  `WindowsApps` folder; another install of it is protected only from pausing) and children of creative apps (Topaz,
  Premiere, Lightroom, Blender, DaVinci Resolve, Adobe Media Encoder). It never pauses `claude.exe`, `adb.exe` or a program from the Windows folder (such a program
  may run at the lower priority of a background parent that started it).
- `never.exe` adds exe names to that list. Nothing can be removed from it.
- A rule can only take a right away from its group (`"lower": false`). `"lower": true` in a rule for a group without
  `lower` is ignored and listed as a problem.
- `pause` only shows a button. Nothing is paused without your click.
- Ending works only for the Orphaned group, after two clicks.

## Built-in groups

| id | background | lower | pause | other |
| --- | --- | --- | --- | --- |
| `you` | no | no | no | |
| `system` | no | no | no | |
| `ai_agents` | yes | yes | no | icon `agent` |
| `local_models` | yes | yes | no | `vram_release: "ollama"` |
| `comfyui` | yes | yes | yes | `vram_release: "comfyui"` |
| `renders` | yes | yes | yes | `memory_low` |
| `training` | yes | yes | yes | |
| `builds` | yes | yes | no | `memory_low` |
| `emulators` | yes | yes | no | |
| `media_servers` | no | no | no | `media_server`, `keep_awake` |
| `orphans` | yes | yes | no | End button |

What goes into each group is listed in the README and in the exported file.

## Example: your own group

A group for a render tool of your own, lowered while you are at the PC, with a Pause button:

```json
{ "id": "my_renders", "name": "My renders", "icon": "render", "background": true, "lower": true, "pause": true }
```

and a rule above the others in `rules`:

```json
{ "id": "my-render-tool", "group": "my_renders", "exe": ["myrender.exe"] }
```

To keep it at normal priority while you are at the PC and lower it only in game mode, add
`"lower_while_present": false` to the group.

## Example: another AI agent

The built-in `ai_agents` rules know Claude Code (`claude.exe` from a terminal) and the headless Chrome of agents. Codex
CLI, Gemini CLI, aider and other agents are not in them: until you add a rule, such an agent stays with You and is never
lowered. Run `yieldwren.exe --list --processes` while the agent works to see its exe name and group, then add rules above
the others in `rules`, for example:

```json
{ "id": "codex-cli", "group": "ai_agents", "exe": ["codex*.exe"] },
{ "id": "gemini-cli", "group": "ai_agents", "exe": ["node.exe"], "cmd_contains": ["gemini-cli"] },
{ "id": "aider", "group": "ai_agents", "exe": ["aider.exe"] }
```

The command line is read only for the programs listed above (`node.exe` and `python.exe` are on that list), so for any
other agent use `exe` or `path_contains`. Programs the agent starts (builds, scripts) then join `ai_agents` as its children.
Check the file with `yieldwren.exe --check-config`.

## Games

The `games` section controls automatic game mode:

| Key | Built-in | Meaning |
| --- | --- | --- |
| `library_dirs` | Steam, Epic Games, XboxGames, Riot Games, GOG Games under `C:\` | folders whose programs count as games |
| `path_contains` | `\steamapps\common\`, `\xboxgames\`, `\epic games\`, `\riot games\`, `\gog games\`, `\gog galaxy\games\` | path parts that count as a game on any drive |
| `exe_exceptions` | launchers, Explorer, the lock screen and similar | programs that never count as a game |
| `window_class_exceptions` | desktop and taskbar classes | windows that never count as a game |
| `not_game_if_exe` | browsers, VLC, mpv, OBS and similar | more programs that never count as a game (a film in full screen) |
| `threshold_3d_percent` | `25.0` | 3D engine use of the window's process above which it counts as a game |
| `threshold_3d_seconds` | `5` | for how long, at most 120 |

Game mode starts when a full screen window in front is a game by these rules for the given seconds, and ends 20 seconds
after the game leaves the full screen front.
