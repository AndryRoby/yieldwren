# Performance

yieldwren sits in the tray all day and measures every process, so it should cost little while it waits.

## Numbers

Version 0.1.0, the release build that is in the zip: `yieldwren.exe`, 926,208 bytes (0.93 MB). MB on this page means
1,000,000 bytes.

Machine: Intel Core i7-10700F (16 logical processors), Windows 11 (10.0.26300). Measured on 14 December 2026.

Mode: `--observe`. It runs the same measuring as a normal run (the process list, GPU counters, the presence hooks and
the classification into groups) with a writer that refuses every change, so the cost of setting priorities is not in
these numbers. Each run had its own empty config file given with `--config`.

| | hidden in the tray | panel open |
| --- | --- | --- |
| Private memory, run 1 | 12.0 MB | 12.6 MB |
| Private memory, run 2 | 11.1 MB | 13.1 MB |
| Working set, run 1 | 7.6 MB | 9.2 MB |
| Working set, run 2 | 7.1 MB | 9.5 MB |
| CPU, share of one core, run 1 | 0.57% | 1.8% |
| CPU, share of one core, run 2 | 0.44% | 1.9% |

These are numbers for one machine, not a promise.

## How they were measured

1. The exe was taken from the release zip, and its SHA-256 was checked against the zip before measuring.
2. Hidden in the tray: `yieldwren.exe --observe --tray --config <empty config>`; the panel stays hidden. Panel open:
   `yieldwren.exe --observe --config <empty config>`, without a tray icon; the panel opens by itself and stays open.
   The engine measures every 2 seconds while the panel is hidden and every second while it is open.
3. After 15 seconds of settling, private memory (`PrivateUsage`), working set and CPU time (`GetProcessTimes`) were read,
   and again after 60 seconds. Memory is the value at the end; CPU is the CPU time used in the 60 seconds divided by
   their length.
4. Each way was run twice. The app was then closed with `WM_CLOSE` and exited with code 0. In the config folder there
   were only `config.json` and `log.txt`.

## Check it on your machine

Start yieldwren, wait a minute and run in PowerShell:

```powershell
$p = Get-Process yieldwren
"{0:N1} MB private, {1:N1} MB working set" -f ($p.PrivateMemorySize64 / 1e6), ($p.WorkingSet64 / 1e6)
$a = $p.TotalProcessorTime; Start-Sleep 60; $p.Refresh()
"{0:N2} % of one core" -f (($p.TotalProcessorTime - $a).TotalSeconds / 60 * 100)
```

On your PC the numbers also depend on how many processes run, and a normal run adds the work of setting priorities when
the mode changes; neither was measured here.
