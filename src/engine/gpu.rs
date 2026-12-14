// GPU from PDH performance counters: parsing of instance names and calculations (pure logic) and live sampling (ffi::Pdh).
// GPU Engine: name pid_<pid>_luid_<hi>_<lo>_phys_<n>_eng_<n>_engtype_<type>, value is the engine percent.
// GPU column like Task Manager: within a process the sum over engines of the same type (and card), then the maximum over types.
// Game: sum of the engtype_3D instances of a process. Process VRAM: GPU Process Memory(*)\Dedicated Usage (pid_<pid>_luid_..._phys_n).
// Used VRAM of the card: GPU Adapter Memory(*)\Dedicated Usage (luid_..._phys_n), the card with the most usage
// (Microsoft Basic Render Driver has 0 B). The sum of processes does not match the card (it includes shared memory), so the threshold
// comes from the card and processes only tell who is responsible.
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub struct Engine<'a> {
    pub pid: u32,
    pub luid: &'a str,
    pub phys: u32,
    pub eng: u32,
    pub kind_str: &'a str,
}

/// Parses a GPU Engine instance name.
pub fn parse_engine(name: &str) -> Option<Engine<'_>> {
    let z = name.strip_prefix("pid_")?;
    let (pid, z) = z.split_once("_luid_")?;
    let pid: u32 = pid.parse().ok()?;
    let (luid, z) = z.split_once("_phys_")?;
    let (phys, z) = z.split_once("_eng_")?;
    let (eng, kind_str) = z.split_once("_engtype_")?;
    Some(Engine { pid, luid, phys: phys.parse().ok()?, eng: eng.parse().ok()?, kind_str })
}

/// Parses a GPU Process Memory instance name: (pid, luid).
pub fn parse_process_memory(name: &str) -> Option<(u32, &str)> {
    let z = name.strip_prefix("pid_")?;
    let (pid, z) = z.split_once("_luid_")?;
    let (luid, phys) = z.split_once("_phys_")?;
    phys.parse::<u32>().ok()?;
    Some((pid.parse().ok()?, luid))
}

/// Parses a GPU Adapter Memory instance name: luid (instances with _part_ are skipped).
pub fn parse_adapter(name: &str) -> Option<&str> {
    let z = name.strip_prefix("luid_")?;
    let (luid, phys) = z.split_once("_phys_")?;
    phys.parse::<u32>().ok()?;
    Some(luid)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ProcessGpu {
    /// Percent like the GPU column in Task Manager (0 to 100).
    pub percent: f32,
    /// 3D engine percent (sum of 3D instances).
    pub d3: f32,
    /// Video encode percent (sum of VideoEncode instances): OBS while recording.
    pub enc: f32,
    pub vram: u64,
}

/// Card with the most used VRAM: (luid, bytes).
pub fn main_card(adapters: &[(String, f64)]) -> Option<(String, u64)> {
    adapters
        .iter()
        .filter_map(|(m, v)| parse_adapter(m).map(|l| (l.to_string(), v.max(0.0) as u64)))
        .fold(HashMap::<String, u64>::new(), |mut a, (l, v)| {
            *a.entry(l).or_default() += v;
            a
        })
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
}

/// GPU by pid from the PDH arrays. `card` = luid of the main card (None = all cards).
pub fn process_gpu(engines: &[(String, f64)], memory: &[(String, f64)], tab: Option<&str>) -> HashMap<u32, ProcessGpu> {
    // (pid, luid, phys, type) -> sum
    let mut sums: HashMap<(u32, &str, u32, &str), f64> = HashMap::new();
    for (m, v) in engines {
        let Some(e) = parse_engine(m) else { continue };
        if tab.is_some_and(|k| k != e.luid) {
            continue;
        }
        *sums.entry((e.pid, e.luid, e.phys, e.kind_str)).or_default() += v.max(0.0);
    }
    let mut out: HashMap<u32, ProcessGpu> = HashMap::new();
    for ((pid, _, _, kind_str), s) in sums {
        let s = s.min(100.0) as f32;
        let g = out.entry(pid).or_default();
        g.percent = g.percent.max(s);
        if kind_str.eq_ignore_ascii_case("3D") {
            g.d3 = (g.d3 + s).min(100.0);
        } else if kind_str.eq_ignore_ascii_case("VideoEncode") {
            g.enc = (g.enc + s).min(100.0);
        }
    }
    for (m, v) in memory {
        let Some((pid, luid)) = parse_process_memory(m) else { continue };
        if tab.is_some_and(|k| k != luid) {
            continue;
        }
        out.entry(pid).or_default().vram += v.max(0.0) as u64;
    }
    out
}

/// GPU of the whole PC like Task Manager (Performance tab): the busiest engine of the card, sum over processes on it.
pub fn gpu_total(engines: &[(String, f64)], tab: Option<&str>) -> f32 {
    let mut sums: HashMap<(&str, u32, u32), f64> = HashMap::new();
    for (m, v) in engines {
        let Some(e) = parse_engine(m) else { continue };
        if tab.is_some_and(|k| k != e.luid) {
            continue;
        }
        *sums.entry((e.luid, e.phys, e.eng)).or_default() += v.max(0.0);
    }
    sums.values().fold(0.0f64, |a, &b| a.max(b)).min(100.0) as f32
}

/// Live sampling of three counters. The query is reopened once every 10 minutes (to be safe, in case the wildcard instances
/// do not expand to new processes; this was verified only partly).
pub struct GpuCollector {
    pdh: Option<crate::ffi::Pdh>,
    opened_ms: u64,
    samples: u32,
}

#[derive(Clone, Debug, Default)]
pub struct GpuSample {
    pub processes: HashMap<u32, ProcessGpu>,
    pub card_used: u64,
    /// GPU of the whole PC (0 to 100).
    pub overall: f32,
    /// The first sample after opening has no percentages (a rate counter needs two samples).
    pub valid_percents: bool,
}

const PATHS: [&str; 3] = [r"\GPU Engine(*)\Utilization Percentage", r"\GPU Process Memory(*)\Dedicated Usage", r"\GPU Adapter Memory(*)\Dedicated Usage"];

impl Default for GpuCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl GpuCollector {
    pub fn new() -> Self {
        GpuCollector { pdh: None, opened_ms: 0, samples: 0 }
    }

    pub fn collect(&mut self) -> GpuSample {
        let now = crate::ffi::tick_ms();
        if self.pdh.is_none() || now.saturating_sub(self.opened_ms) > 600_000 {
            self.pdh = crate::ffi::Pdh::open(&PATHS);
            self.opened_ms = now;
            self.samples = 0;
        }
        let Some(p) = self.pdh.as_mut() else { return GpuSample::default() };
        if !p.collect() {
            return GpuSample::default();
        }
        self.samples += 1;
        let engines = if self.samples >= 2 { p.field(0) } else { Vec::new() };
        let memory = p.field(1);
        let adapters = p.field(2);
        let tab = main_card(&adapters);
        let luid = tab.as_ref().map(|k| k.0.as_str());
        let processes = process_gpu(&engines, &memory, luid);
        let overall = gpu_total(&engines, luid);
        GpuSample { processes, card_used: tab.map(|k| k.1).unwrap_or(0), overall, valid_percents: self.samples >= 2 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: &str = "0x00000000_0x00011CAE";

    fn e(pid: u32, eng: u32, kind_str: &str, v: f64) -> (String, f64) {
        (format!("pid_{pid}_luid_{L}_phys_0_eng_{eng}_engtype_{kind_str}"), v)
    }

    #[test]
    fn parse_instance_names() {
        let x = parse_engine("pid_10628_luid_0x00000000_0x00011CAE_phys_0_eng_0_engtype_3D").unwrap();
        assert_eq!((x.pid, x.luid, x.phys, x.eng, x.kind_str), (10628, L, 0, 0, "3D"));
        let x = parse_engine("pid_7_luid_0x00000000_0x00011CAE_phys_0_eng_12_engtype_Security_1").unwrap();
        assert_eq!(x.kind_str, "Security_1", "the type is the rest of the text");
        assert!(parse_engine("pid_x_luid_a_phys_0_eng_0_engtype_3D").is_none());
        assert!(parse_engine("luid_0x0_0x1_phys_0").is_none());
        assert_eq!(parse_process_memory("pid_10628_luid_0x00000000_0x00011CAE_phys_0"), Some((10628, L)));
        assert_eq!(parse_adapter("luid_0x00000000_0x00011CAE_phys_0"), Some(L));
        assert_eq!(parse_adapter("luid_0x00000000_0x00011CAE_phys_0_part_0"), None, "the adapter part is skipped");
    }

    #[test]
    fn percent_like_task_manager() {
        let v = vec![
            // Process 1: two 3D engines (sum 30 + 25 = 55), video decoder 70 -> column 70, 3D 55.
            e(1, 0, "3D", 30.0),
            e(1, 1, "3D", 25.0),
            e(1, 3, "VideoDecode", 70.0),
            e(1, 5, "Copy", 5.0),
            // Process 2: copy only.
            e(2, 5, "Copy", 4.0),
            // Process 3 on another card (Basic Render Driver) is not counted.
            ("pid_3_luid_0x00000000_0x00014839_phys_0_eng_0_engtype_3D".into(), 90.0),
            // A sum above 100 is clamped.
            e(4, 0, "3D", 80.0),
            e(4, 1, "3D", 70.0),
        ];
        let mem = vec![
            (format!("pid_1_luid_{L}_phys_0"), 1.5e9),
            (format!("pid_2_luid_{L}_phys_0"), 2.0e8),
            ("pid_3_luid_0x00000000_0x00014839_phys_0".into(), 5.0e8),
        ];
        let g = process_gpu(&v, &mem, Some(L));
        assert_eq!(g[&1].percent, 70.0);
        assert_eq!(g[&1].d3, 55.0);
        assert_eq!(g[&1].vram, 1_500_000_000);
        assert_eq!(g[&2].percent, 4.0);
        assert_eq!(g[&2].d3, 0.0);
        assert!(!g.contains_key(&3), "another card is skipped");
        assert_eq!(g[&4].percent, 100.0);
        assert_eq!(g[&4].d3, 100.0);
        // Whole PC: engine 3D (eng 0) has 30 + 80 = 110 -> 100; without process 4 the highest would be VideoDecode 70.
        assert_eq!(gpu_total(&v, Some(L)), 100.0);
        assert_eq!(gpu_total(&v[..4], Some(L)), 70.0);
        assert_eq!(gpu_total(&[], Some(L)), 0.0);
        // Video encoding (OBS is recording).
        let used_mem = process_gpu(&[e(9, 6, "VideoEncode", 12.0), e(9, 0, "3D", 3.0)], &[], Some(L));
        assert_eq!((used_mem[&9].enc, used_mem[&9].d3, used_mem[&9].percent), (12.0, 3.0, 12.0));
    }

    #[test]
    fn main_card_by_usage() {
        let a = vec![("luid_0x00000000_0x00014839_phys_0".to_string(), 0.0), (format!("luid_{L}_phys_0"), 2.191e9), (format!("luid_{L}_phys_0_part_0"), 9e9)];
        assert_eq!(main_card(&a), Some((L.to_string(), 2_191_000_000)));
        assert_eq!(main_card(&[]), None);
    }
}
