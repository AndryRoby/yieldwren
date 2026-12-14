# Limits and known issues

What yieldwren does not do, and what was not checked.

## What it changes

- **It only lowers.** yieldwren never raises a priority above the value it found. "Full speed" when you are away means
  that background work gets its own priority back; it does not get more than that.
- **CPU priority classes from Below normal to Above normal.** A process at Idle or High priority, or Realtime, is left as
  it is (it set that on purpose). I/O priority is lowered only from Low or Normal, GPU priority from Below normal, Normal
  or Above normal.
- **Normal user rights.** yieldwren runs without administrator rights. It cannot read the path of processes of other
  accounts and of most services; such processes are never changed (with the built-in rules they show under System).
- **Values changed by someone else stay.** If you or another program change a priority yieldwren set, yieldwren leaves
  the new value in place when it puts things back, because that change is newer and on purpose.
- **Other priority tools.** Two tools that set priorities at the same time fight each other. Put the window class of the
  other tool into `refuse_if_window_class`, and yieldwren changes nothing while it runs.

## Presence

- **Mouse and keyboard only.** A gamepad, a pen or a touch screen are not seen by the hooks. Game mode turns off by
  itself after an hour without mouse and keyboard input (so that a game left in its menu does not hold it all night),
  so a game played only on a gamepad loses game mode after an hour. You can turn it on again by hand.
- **Injected input is ignored**, also input from tools you may want to count (an on-screen keyboard, a macro tool). An
  active RustDesk connection is the one exception and counts as present; this was not tried with a live connection.
- **If the hooks cannot be installed**, yieldwren falls back to the last input time of Windows, which also counts
  synthetic mouse moves, and the panel says so.
- **Locking the PC** (Win+L) counts as away at once and turns off game mode that you turned on by hand.

## Game mode

- The 3D threshold of 25% for 5 seconds is an estimate. A light game may stay below it; then it counts as a game only
  when it runs from a game folder or you turn game mode on by hand. Change `threshold_3d_percent` in your rules if needed.
- Only full screen windows count as games. A game in a window that does not cover the whole monitor is not detected.
- Creative apps (Topaz, Premiere, Lightroom, Blender, DaVinci Resolve, Adobe Media Encoder) in front with GPU use above
  the same threshold, also without full screen, and OBS while its encoder works, turn on game mode too, so your work gets
  the PC first.

## Groups

- The built-in rules know the programs named in the README. Other agent tools, model servers and render tools fall into
  You and are never changed until you add a rule for them ([rules.md](rules.md)).
- The command line is read only for a fixed list of programs; command line conditions for other programs never match.
- Antivirus programs other than Windows Defender and ESET are not on the fixed list. Add their exe to `never.exe`.
- Orphaned processes are only the helper types listed in the README; your own scripts count only when their command line
  contains one of `orphans.script_dirs`.

## Local models

- Off by default. When on, freeing VRAM sends requests only to 127.0.0.1 on the configured ports. In this version it was
  checked with unit tests against a local fake server, not against a running Ollama or ComfyUI.
- A freed model loads again the next time something asks for it.
- The VRAM warning needs the size of the graphics card from the registry. If it cannot be found, there is no warning,
  unless you set `vram_warn_mb`.

## Numbers in the panel

- CPU is the share of the whole PC (all logical processors). It was not compared side by side with Task Manager.
- RAM is the private working set of the processes in a group.
- GPU and VRAM come from the Windows performance counters. The VRAM of the processes does not add up to the VRAM of the
  card (shared memory is counted differently), so the warning uses the card and the processes only show who holds it.

## Windows

- Built and checked on Windows 11 only. Windows 10 is listed in the manifest but has not been tried.
- The exe is not code signed, so SmartScreen may stop it once.
- The panel works with the mouse; Esc hides it. It draws its own controls, and screen readers do not see them.
