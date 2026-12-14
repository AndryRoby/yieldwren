# Security

Please report a security problem privately through GitHub: open the
[Security tab](https://github.com/AndryRoby/yieldwren/security) of this repository and choose "Report a vulnerability".
Do not open a public issue for it.

yieldwren changes the priority of other processes, so these count as security problems:

- a way around the hard guard `protect()` in `src/engine/rules.rs` (a system process, an antivirus process, an app on its
  fixed list or a process in a game folder that gets lowered, paused or ended), through the config, the rules file or
  anything else;
- a write to a process that the rules do not allow, a pause without a click on Pause, or an end without two clicks on
  End;
- any network connection to an address other than 127.0.0.1, or any connection while the option "Free VRAM through Ollama and ComfyUI" is off;
- a priority or pause that is not put back on quit or after a crash.

yieldwren needs no administrator rights and runs as a normal user. Everything it reads and writes is listed in
[PRIVACY.md](PRIVACY.md).

Only the latest release gets fixes.
