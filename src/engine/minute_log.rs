// Optional minute log (off by default, `minute_log` in the config): one line per minute into a file YYYY-MM-DD.csv
// in the log folder (in test mode YIELDWREN_MINUTE_LOG). Only the mode, whole PC numbers and group ids
// with numbers, never process names of the user, paths or command lines. Files older than `days` are deleted, but only
// our own: name exactly YYYY-MM-DD.csv in this folder AND the first line is exactly our header (a foreign export named by
// date stays). The first write error goes once to log.txt.
use crate::ffi::SYSTEMTIME;
use crate::state::{Mode, Snapshot};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const DEFAULT_DAYS: i64 = 7;

/// The first line of every minute log file; only files that start with it are ever deleted.
pub const HEADER: &str = "time;mode;cpu_pc;gpu_pc;ram_pc;vram_mb;slots;streaming;vram_warning;group=cpu/ram_mb/gpu";

/// Does the file start with exactly our header line (reads at most a few hundred bytes)?
pub fn is_own_file(path: &Path) -> bool {
    use std::io::Read;
    let mut buf = [0u8; 160];
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return false,
        }
    }
    let head = &buf[..n];
    let line = head.split(|&c| c == b'\n').next().unwrap_or(&[]);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    line == HEADER.as_bytes() && n > HEADER.len()
}

/// Number of days since 1 Jan 1970 (days_from_civil algorithm).
pub fn day_number(r: i64, m: i64, d: i64) -> i64 {
    let r = if m <= 2 { r - 1 } else { r };
    let era = if r >= 0 { r } else { r - 399 } / 400;
    let yoe = r - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Date from the name of our own file "YYYY-MM-DD.csv"; other names None (those are never deleted).
pub fn file_date(name: &str) -> Option<(i64, i64, i64)> {
    let z = name.strip_suffix(".csv")?;
    let b = z.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' || !z.chars().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit()) {
        return None;
    }
    let r = z[0..4].parse().ok()?;
    let m: i64 = z[5..7].parse().ok()?;
    let d: i64 = z[8..10].parse().ok()?;
    ((1..=12).contains(&m) && (1..=31).contains(&d)).then_some((r, m, d))
}

fn mode_text(r: Mode) -> &'static str {
    match r {
        Mode::Away => "away",
        Mode::Present => "present",
        Mode::Game => "game",
    }
}

fn average(v: &[f32]) -> f32 {
    if v.is_empty() {
        0.0
    } else {
        v.iter().sum::<f32>() / v.len() as f32
    }
}

/// Log line (without the time).
pub fn row(s: &Snapshot) -> String {
    let mut o = format!(
        "{};{:.0};{:.0};{:.0};{};{};{};{}",
        mode_text(s.mode),
        average(&s.whole_pc.processor),
        average(&s.whole_pc.gpu),
        average(&s.whole_pc.ram),
        s.vram_used >> 20,
        s.taken_slots,
        s.media_transfer as u8,
        s.vram_warning as u8
    );
    o.push(';');
    let parts: Vec<String> = s.groups.iter().map(|p| format!("{}={:.0}/{}/{:.0}", p.id, p.processor, p.ram_bytes >> 20, p.gpu)).collect();
    o.push_str(&parts.join("|"));
    o
}

pub struct MinuteLog {
    pub data_dir: Option<PathBuf>,
    pub days: i64,
    last_one: Option<(u16, u16, u16, u16, u16)>,
    purged_day: i64,
    /// The first write error (already reported once; later ones are silent).
    pub error: Option<String>,
}

impl MinuteLog {
    pub fn new(data_dir: Option<PathBuf>) -> Self {
        MinuteLog { data_dir, days: DEFAULT_DAYS, last_one: None, purged_day: i64::MIN, error: None }
    }

    /// As the config says: off unless `minute_log.enabled`; the folder is `minute_log.dir` (relative to the config folder) or
    /// `minute-log` next to config.json. In test mode only YIELDWREN_MINUTE_LOG.
    pub fn from_config(c: &crate::config::Config, config_dir: Option<&Path>, test_only: bool) -> Self {
        let dir = if test_only {
            std::env::var_os("YIELDWREN_MINUTE_LOG").filter(|p| !p.is_empty()).map(PathBuf::from)
        } else {
            config_dir.and_then(|d| c.minute_log_dir(d))
        };
        MinuteLog { days: c.minute_log.days as i64, ..Self::new(dir) }
    }

    /// Writes a line if the minute changed. A write error is skipped silently (the log is optional).
    pub fn write(&mut self, s: &Snapshot, t: SYSTEMTIME) {
        let Some(d) = self.data_dir.clone() else { return };
        let key = (t.year, t.month, t.day, t.hour, t.minute);
        if self.last_one == Some(key) || s.version < 3 {
            return;
        }
        self.last_one = Some(key);
        let file = d.join(format!("{:04}-{:02}-{:02}.csv", t.year, t.month, t.day));
        let new_item = !file.exists();
        if !new_item && !is_own_file(&file) {
            // a foreign file with today's name (an export, a note): never append to it; the log stays off from now on
            let text = format!("minute log: {} is not a yieldwren log, nothing written, the minute log is off", file.display());
            super::log_line(&text);
            self.error = Some(text);
            self.data_dir = None;
            return;
        }
        let res = std::fs::create_dir_all(&d).and_then(|_| std::fs::OpenOptions::new().create(true).append(true).open(&file)).and_then(|mut f| {
            if new_item {
                writeln!(f, "{HEADER}")?;
            }
            writeln!(f, "{:02}:{:02};{}", t.hour, t.minute, row(s))
        });
        if let Err(e) = res {
            if self.error.is_none() {
                let text = format!("minute log: cannot write {} ({e})", file.display());
                super::log_line(&text);
                self.error = Some(text);
            }
            return;
        }
        let today = day_number(t.year as i64, t.month as i64, t.day as i64);
        if self.purged_day != today {
            self.purged_day = today;
            purge_old(&d, today, self.days);
        }
    }
}

/// Deletes our own log files older than `days` (name YYYY-MM-DD.csv and our header as the first line). Returns the number deleted.
pub fn purge_old(d: &Path, today: i64, days: i64) -> usize {
    let mut n = 0;
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some((r, m, day)) = file_date(&name) else { continue };
        if today - day_number(r, m, day) > days && e.file_type().is_ok_and(|t| t.is_file()) && is_own_file(&e.path()) && std::fs::remove_file(e.path()).is_ok()
        {
            n += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_deleting_only_own_old() {
        assert_eq!(day_number(1970, 1, 1), 0);
        assert_eq!(day_number(2026, 12, 12) - day_number(2026, 12, 5), 7);
        assert_eq!(day_number(2027, 1, 2) - day_number(2026, 12, 31), 2);
        assert_eq!(file_date("2026-12-05.csv"), Some((2026, 12, 5)));
        assert_eq!(file_date("2026-12-05.csv.bak"), None);
        assert_eq!(file_date("poznamky.csv"), None);
        assert_eq!(file_date("2026-13-05.csv"), None);
        let d = crate::config::test_dir("minute-log");
        let own = format!("{HEADER}\n00:01;present;1;1;1;0;0;0;0;\n");
        for m in ["2026-12-01.csv", "2026-12-04.csv", "2026-12-05.csv", "2026-12-12.csv", "notes.csv", "2026-11-01.txt"] {
            std::fs::write(d.join(m), &own).unwrap();
        }
        // foreign files named by date, older than `days`: a bank export, an empty file and a file with only our header text inside
        std::fs::write(d.join("2026-11-02.csv"), "date;amount\n2026-11-02;10\n").unwrap();
        std::fs::write(d.join("2026-11-03.csv"), "").unwrap();
        std::fs::write(d.join("2026-11-04.csv"), format!("x;{HEADER}\n")).unwrap();
        assert_eq!(purge_old(&d, day_number(2026, 12, 12), DEFAULT_DAYS), 2);
        for m in ["2026-11-02.csv", "2026-11-03.csv", "2026-11-04.csv"] {
            assert!(d.join(m).exists(), "{m}: a foreign file named by date is never deleted");
        }
        assert!(!d.join("2026-12-01.csv").exists() && !d.join("2026-12-04.csv").exists());
        assert!(d.join("2026-12-05.csv").exists(), "exactly 7 days stays");
        assert!(d.join("notes.csv").exists() && d.join("2026-11-01.txt").exists(), "foreign files never");
        assert_eq!(purge_old(&d, day_number(2026, 12, 12), 3), 1, "days from the config");
        assert!(!d.join("2026-12-05.csv").exists() && d.join("2026-12-12.csv").exists());
    }

    #[test]
    fn row_only_group_names_and_numbers() {
        let mut s = crate::demo::snapshot(crate::demo::DemoScene::Present);
        s.whole_pc.processor = vec![10.0, 20.0];
        let r = row(&s);
        assert!(r.starts_with("present;15;"), "{r}");
        assert!(r.contains("renders=6/"), "{r}");
        assert!(!r.contains("ffmpeg") && !r.contains("firefox"), "subtitles with program names are never written: {r}");
        let d = crate::config::test_dir("minute-log-write");
        let mut z = MinuteLog::new(Some(d.clone()));
        s.version = 10;
        let t = SYSTEMTIME { year: 2026, month: 12, day: 12, hour: 18, minute: 5, ..Default::default() };
        z.write(&s, t);
        z.write(&s, t);
        z.write(&s, SYSTEMTIME { minute: 6, ..t });
        let text = std::fs::read_to_string(d.join("2026-12-12.csv")).unwrap();
        assert_eq!(text.lines().count(), 3, "the header and two minutes: {text}");
        assert!(text.starts_with("time;mode;"), "English header");
    }

    #[test]
    fn off_by_default_and_error_reported_once() {
        let c = crate::config::Config::default();
        let dir = Path::new(r"C:\data");
        assert!(MinuteLog::from_config(&c, Some(dir), false).data_dir.is_none(), "off by default");
        let mut on = c.clone();
        on.minute_log.enabled = true;
        on.minute_log.days = 30;
        let m = MinuteLog::from_config(&on, Some(dir), false);
        assert_eq!((m.data_dir, m.days), (Some(dir.join("minute-log")), 30));
        assert!(MinuteLog::from_config(&on, None, false).data_dir.is_none(), "no data folder, no log");
        let d = crate::config::test_dir("minute-log-error");
        let blocker = d.join("file");
        std::fs::write(&blocker, "x").unwrap();
        let mut z = MinuteLog::new(Some(blocker.join("sub")));
        let mut s = crate::demo::snapshot(crate::demo::DemoScene::Present);
        s.version = 10;
        let t = SYSTEMTIME { year: 2026, month: 12, day: 12, hour: 18, minute: 5, ..Default::default() };
        z.write(&s, t);
        let first = z.error.clone().expect("the error is kept");
        z.write(&s, SYSTEMTIME { minute: 6, ..t });
        assert_eq!(z.error.as_deref(), Some(first.as_str()), "reported once");
    }

    /// A foreign file that has today's name stays byte for byte as it was; the log turns itself off.
    #[test]
    fn never_appends_to_a_foreign_file_with_todays_name() {
        let d = crate::config::test_dir("minute-log-foreign");
        let foreign = d.join("2026-12-12.csv");
        let bytes = b"date;amount\r\n2026-12-12;10\r\n".to_vec();
        std::fs::write(&foreign, &bytes).unwrap();
        let mut z = MinuteLog::new(Some(d.clone()));
        let mut s = crate::demo::snapshot(crate::demo::DemoScene::Present);
        s.version = 10;
        let t = SYSTEMTIME { year: 2026, month: 12, day: 12, hour: 18, minute: 5, ..Default::default() };
        z.write(&s, t);
        z.write(&s, SYSTEMTIME { minute: 6, ..t });
        assert_eq!(std::fs::read(&foreign).unwrap(), bytes, "the foreign file is unchanged");
        assert!(z.data_dir.is_none() && z.error.as_deref().is_some_and(|e| e.contains("not a yieldwren log")));
        z.write(&s, SYSTEMTIME { day: 13, ..t });
        assert!(!d.join("2026-12-13.csv").exists(), "the log stays off");
    }
}
