use std::fs::File;
use std::io::Write;
use std::path::PathBuf;

use crate::math::Vec3;
use crate::terrain_math::{
    BiomeId, BuildingDensity, IndoorLayoutKind, MAX_CPS, MIN_CPS, MapArchetype, MapOverrides,
    MapSize, SymmetryMode, WeatherKind, parse_seed_str,
};
use crate::types::{AltitudeRegime, TelemetrySnapshot};

/// Parsed CLI configuration for ORBITAL FRONT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub capture_dir: Option<PathBuf>,
    pub bench_frames: Option<u32>,
    pub telemetry_log: Option<PathBuf>,
    pub seed: u64,
    pub map_overrides: MapOverrides,
    pub width: u32,
    pub height: u32,
    pub show_help: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            capture_dir: None,
            bench_frames: None,
            telemetry_log: None,
            seed: 42,
            map_overrides: MapOverrides::default(),
            width: 1280,
            height: 720,
            show_help: false,
        }
    }
}

impl Config {
    pub const fn usage() -> &'static str {
        "ORBITAL FRONT — Continuous Space-to-Ground Battlefront Homage\n\
         \n\
         USAGE:\n\
           orbital-front [OPTIONS]\n\
         \n\
         OPTIONS:\n\
           --capture-dir <path>    Render deterministic verification tour PNGs and exit\n\
           --bench-frames <n>      Run <n> headless benchmark frames and exit\n\
           --telemetry-log <path>  Write structured JSONL telemetry log to <path>\n\
           --seed <u64|text>       Deterministic map/AI seed (default: 42; accepts text e.g. HOTH-7)\n\
           --biome <name>          Override biome: canyon|cryo|volcanic|highland|dusk\n\
           --archetype <name>      Override terrain: canyon|caldera|ridges|archipelago|pass\n\
           --density <mode>        Override mode: outdoor|mixed|indoor (alias --building-density)\n\
           --map-size <size>       Override map scale: small|medium|large (alias --size)\n\
           --indoor-base           Launch procedural Indoor Base mode (alias for --density indoor)\n\
           --indoor-layout <name>  Override indoor layout: auto|ring|twins|lanes|labyrinth|diagonal|hub\n\
           --cps <3..=9>           Override Command Post count (3 to 9, labeled A..I)\n\
           --weather <name>        Override weather: clear|rain|snow|sand|ash\n\
           --symmetry <mode>       Override symmetry: rotational|mirror|asymmetric\n\
           --width <u32>           Viewport / capture width in pixels (default: 1280)\n\
           --height <u32>          Viewport / capture height in pixels (default: 720)\n\
           -h, --help              Print this help text and exit"
    }

    pub fn from_env() -> Result<Self, String> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        parse_args_slice(&args)
    }

    pub fn from_args<I, S>(args: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let owned: Vec<String> = args.into_iter().map(Into::into).collect();
        parse_args_slice(&owned)
    }

    pub fn is_headless(&self) -> bool {
        self.capture_dir.is_some() || self.bench_frames.is_some()
    }
}

#[inline(never)]
fn err_msg(prefix: &str, detail: &str) -> String {
    let mut s = String::with_capacity(prefix.len() + detail.len());
    s.push_str(prefix);
    s.push_str(detail);
    s
}

#[inline(never)]
fn parse_u64_decimal(s: &str) -> Option<u64> {
    if s.is_empty() {
        return None;
    }
    let mut acc: u64 = 0;
    for &b in s.as_bytes() {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add((b - b'0') as u64)?;
    }
    Some(acc)
}

#[inline(never)]
fn parse_args_slice(args: &[String]) -> Result<Config, String> {
    let mut cfg = Config::default();
    let mut i = 0;

    while i < args.len() {
        let arg = args[i].as_str();
        i += 1;
        let next_val = |idx: &mut usize, flag: &str| -> Result<&str, String> {
            if *idx < args.len() {
                let v = args[*idx].as_str();
                *idx += 1;
                Ok(v)
            } else {
                Err(err_msg("missing value for ", flag))
            }
        };

        match arg {
            "-h" | "--help" => cfg.show_help = true,
            "--capture-dir" => cfg.capture_dir = Some(PathBuf::from(next_val(&mut i, arg)?)),
            "--telemetry-log" => cfg.telemetry_log = Some(PathBuf::from(next_val(&mut i, arg)?)),
            "--bench-frames" => {
                let val = next_val(&mut i, arg)?;
                let parsed = parse_u64_decimal(val)
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or_else(|| err_msg("invalid --bench-frames value: ", val))?;
                if parsed == 0 {
                    return Err("--bench-frames must be >= 1".to_string());
                }
                cfg.bench_frames = Some(parsed);
            }
            "--seed" => {
                let val = next_val(&mut i, arg)?;
                cfg.seed =
                    parse_seed_str(val).ok_or_else(|| err_msg("invalid --seed value: ", val))?;
            }
            "--biome" => {
                let val = next_val(&mut i, arg)?;
                cfg.map_overrides.biome = Some(
                    BiomeId::from_cli(val)
                        .ok_or_else(|| err_msg("invalid --biome value: ", val))?,
                );
            }
            "--archetype" => {
                let val = next_val(&mut i, arg)?;
                if val.eq_ignore_ascii_case("indoor")
                    || val.eq_ignore_ascii_case("indoor-base")
                    || val.eq_ignore_ascii_case("base")
                    || val.eq_ignore_ascii_case("interior")
                {
                    cfg.map_overrides.building_density = Some(BuildingDensity::Indoor);
                } else {
                    cfg.map_overrides.archetype = Some(
                        MapArchetype::from_cli_str(val)
                            .ok_or_else(|| err_msg("invalid --archetype value: ", val))?,
                    );
                }
            }
            "--indoor-base" => {
                cfg.map_overrides.building_density = Some(BuildingDensity::Indoor);
            }
            "--indoor-layout" => {
                let val = next_val(&mut i, arg)?;
                if val.eq_ignore_ascii_case("auto") {
                    cfg.map_overrides.indoor_layout = None;
                } else {
                    cfg.map_overrides.indoor_layout = Some(
                        IndoorLayoutKind::from_cli_str(val)
                            .ok_or_else(|| err_msg("invalid --indoor-layout value: ", val))?,
                    );
                }
            }
            "--cps" => {
                let val = next_val(&mut i, arg)?;
                let n = parse_u64_decimal(val)
                    .and_then(|v| usize::try_from(v).ok())
                    .ok_or_else(|| err_msg("invalid --cps value: ", val))?;
                if !(MIN_CPS..=MAX_CPS).contains(&n) {
                    return Err(err_msg("--cps out of range (3..=9): ", val));
                }
                cfg.map_overrides.cp_count = Some(n);
            }
            "--weather" => {
                let val = next_val(&mut i, arg)?;
                cfg.map_overrides.weather = Some(
                    WeatherKind::from_cli(val)
                        .ok_or_else(|| err_msg("invalid --weather value: ", val))?,
                );
            }
            "--density" | "--building-density" => {
                let val = next_val(&mut i, arg)?;
                cfg.map_overrides.building_density = Some(
                    BuildingDensity::from_cli_str(val)
                        .ok_or_else(|| err_msg("invalid --density value: ", val))?,
                );
            }
            "--map-size" | "--size" => {
                let val = next_val(&mut i, arg)?;
                cfg.map_overrides.map_size = Some(
                    MapSize::from_cli_str(val)
                        .ok_or_else(|| err_msg("invalid --map-size value: ", val))?,
                );
            }
            "--symmetry" => {
                let val = next_val(&mut i, arg)?;
                cfg.map_overrides.symmetry = Some(
                    SymmetryMode::from_cli(val)
                        .ok_or_else(|| err_msg("invalid --symmetry value: ", val))?,
                );
            }
            "--width" => {
                let val = next_val(&mut i, arg)?;
                let w = parse_u64_decimal(val)
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or_else(|| err_msg("invalid --width value: ", val))?;
                if !(64..=7680).contains(&w) {
                    return Err(err_msg("--width out of range (64..=7680): ", val));
                }
                cfg.width = w;
            }
            "--height" => {
                let val = next_val(&mut i, arg)?;
                let h = parse_u64_decimal(val)
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or_else(|| err_msg("invalid --height value: ", val))?;
                if !(64..=4320).contains(&h) {
                    return Err(err_msg("--height out of range (64..=4320): ", val));
                }
                cfg.height = h;
            }
            unknown => return Err(err_msg("unknown argument: ", unknown)),
        }
    }
    Ok(cfg)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FrameMetrics {
    pub frame_ms: f32,
    pub sim_ms: f32,
    pub render_ms: f32,
    pub draw_calls: u32,
    pub instances: u32,
    pub altitude_m: f32,
    pub regime: AltitudeRegime,
    pub player_pos: Vec3,
}

const HIST_CAPACITY: usize = 240;

/// Zero-allocation rolling frame-time histogram computing `p50`, `p95`, `p99`, and `avg_fps`.
#[derive(Debug, Clone)]
pub struct FrameHistogram {
    samples: [f32; HIST_CAPACITY],
    len: usize,
    cursor: usize,
    total_frames: u64,
    sum_frame_ms: f64,
    total_draw_calls: u64,
    max_instances: u32,
}

impl Default for FrameHistogram {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameHistogram {
    pub const fn new() -> Self {
        Self {
            samples: [0.0; HIST_CAPACITY],
            len: 0,
            cursor: 0,
            total_frames: 0,
            sum_frame_ms: 0.0,
            total_draw_calls: 0,
            max_instances: 0,
        }
    }

    pub fn push(&mut self, frame_ms: f32, draw_calls: u32, instances: u32) {
        let clamped = if frame_ms.is_finite() && frame_ms >= 0.0 {
            frame_ms
        } else {
            0.0
        };
        self.samples[self.cursor] = clamped;
        self.cursor = (self.cursor + 1) % HIST_CAPACITY;
        if self.len < HIST_CAPACITY {
            self.len += 1;
        }
        self.total_frames += 1;
        self.sum_frame_ms += clamped as f64;
        self.total_draw_calls += draw_calls as u64;
        if instances > self.max_instances {
            self.max_instances = instances;
        }
    }

    /// Compact insertion sort over <= 240 samples (zero heap alloc, avoids quicksort code bloat).
    #[inline(never)]
    pub fn percentiles(&self) -> (f32, f32, f32) {
        if self.len == 0 {
            return (0.0, 0.0, 0.0);
        }
        let mut scratch = [0.0f32; HIST_CAPACITY];
        let n = self.len;
        scratch[..n].copy_from_slice(&self.samples[..n]);
        for i in 1..n {
            let key = scratch[i];
            let mut j = i;
            while j > 0 && scratch[j - 1] > key {
                scratch[j] = scratch[j - 1];
                j -= 1;
            }
            scratch[j] = key;
        }

        let pick = |q: f32| -> f32 {
            let idx = (((n - 1) as f32) * q).round() as usize;
            scratch[idx.min(n - 1)]
        };
        (pick(0.50), pick(0.95), pick(0.99))
    }

    pub fn rolling_avg_ms(&self) -> f32 {
        if self.len == 0 {
            return 0.0;
        }
        let sum: f32 = self.samples[..self.len].iter().sum();
        sum / (self.len as f32)
    }

    pub fn avg_fps(&self) -> f32 {
        let avg_ms = self.rolling_avg_ms();
        if avg_ms > 1e-4 { 1000.0 / avg_ms } else { 0.0 }
    }

    pub fn lifetime_avg_fps(&self) -> f32 {
        if self.total_frames == 0 || self.sum_frame_ms <= 1e-6 {
            return 0.0;
        }
        let avg_ms = self.sum_frame_ms / (self.total_frames as f64);
        (1000.0 / avg_ms) as f32
    }

    pub fn avg_draw_calls(&self) -> f32 {
        if self.total_frames == 0 {
            0.0
        } else {
            (self.total_draw_calls as f64 / self.total_frames as f64) as f32
        }
    }

    pub const fn total_frames(&self) -> u64 {
        self.total_frames
    }

    pub const fn max_instances(&self) -> u32 {
        self.max_instances
    }
}

/// Escapes a string into a JSON-safe literal (without surrounding quotes).
#[inline(never)]
pub fn escape_json(input: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let code = c as usize;
                out.push_str("\\u00");
                out.push(HEX[(code >> 4) & 0xf] as char);
                out.push(HEX[code & 0xf] as char);
            }
            c => out.push(c),
        }
    }
}

#[inline(never)]
fn push_u64(out: &mut String, mut v: u64) {
    let mut digits = [0u8; 20];
    let mut len = 0usize;
    loop {
        digits[len] = b'0' + (v % 10) as u8;
        len += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    while len > 0 {
        len -= 1;
        out.push(digits[len] as char);
    }
}

/// Appends a finite `f32` formatted with fixed decimal places (`1` or `3`) without `flt2dec` overhead.
#[inline(never)]
fn push_fixed(out: &mut String, val: f32, decimals: u8) {
    if !val.is_finite() {
        out.push_str("0.0");
        return;
    }
    let scale: u64 = if decimals >= 3 { 1000 } else { 10 };
    let negative = val < 0.0;
    let scaled = ((val.abs() as f64) * (scale as f64)).round() as u64;
    if negative && scaled > 0 {
        out.push('-');
    }
    push_u64(out, scaled / scale);
    out.push('.');
    let frac = scaled % scale;
    if decimals >= 3 {
        out.push((b'0' + ((frac / 100) % 10) as u8) as char);
        out.push((b'0' + ((frac / 10) % 10) as u8) as char);
        out.push((b'0' + (frac % 10) as u8) as char);
    } else {
        out.push((b'0' + (frac % 10) as u8) as char);
    }
}

/// Structured JSONL telemetry logger and live HUD telemetry provider.
pub struct Telemetry {
    writer: Option<File>,
    histogram: FrameHistogram,
    latest: FrameMetrics,
    frame_seq: u64,
    log_every_n_frames: u64,
    out_buf: String,
}

impl Telemetry {
    #[inline(never)]
    pub fn new(log_path: Option<&PathBuf>, log_every_n_frames: u64) -> Result<Self, String> {
        let writer = if let Some(path) = log_path {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)
                    .map_err(|_| err_msg("failed to create telemetry directory: ", ""))?;
            }
            let file =
                File::create(path).map_err(|_| err_msg("failed to create telemetry log", ""))?;
            Some(file)
        } else {
            None
        };

        Ok(Self {
            writer,
            histogram: FrameHistogram::new(),
            latest: FrameMetrics::default(),
            frame_seq: 0,
            log_every_n_frames: log_every_n_frames.max(1),
            out_buf: String::with_capacity(4096),
        })
    }

    fn flush_if_large(&mut self) {
        if self.out_buf.len() >= 3584 {
            self.flush_buf();
        }
    }

    #[inline(never)]
    fn flush_buf(&mut self) {
        if !self.out_buf.is_empty()
            && let Some(file) = &mut self.writer
        {
            let _ = file.write_all(self.out_buf.as_bytes());
        }
        self.out_buf.clear();
    }

    #[inline(never)]
    pub fn record_frame(&mut self, sim_time: f32, metrics: FrameMetrics) {
        self.frame_seq += 1;
        self.latest = metrics;
        self.histogram
            .push(metrics.frame_ms, metrics.draw_calls, metrics.instances);

        if self.writer.is_some() && self.frame_seq.is_multiple_of(self.log_every_n_frames) {
            let fps = if metrics.frame_ms > 1e-4 {
                1000.0 / metrics.frame_ms
            } else {
                0.0
            };
            let b = &mut self.out_buf;
            b.push_str("{\"kind\":\"frame\",\"seq\":");
            push_u64(b, self.frame_seq);
            b.push_str(",\"t\":");
            push_fixed(b, sim_time, 3);
            b.push_str(",\"frame_ms\":");
            push_fixed(b, metrics.frame_ms, 3);
            b.push_str(",\"sim_ms\":");
            push_fixed(b, metrics.sim_ms, 3);
            b.push_str(",\"render_ms\":");
            push_fixed(b, metrics.render_ms, 3);
            b.push_str(",\"fps\":");
            push_fixed(b, fps, 1);
            b.push_str(",\"draw_calls\":");
            push_u64(b, metrics.draw_calls as u64);
            b.push_str(",\"instances\":");
            push_u64(b, metrics.instances as u64);
            b.push_str(",\"altitude_m\":");
            push_fixed(b, metrics.altitude_m, 1);
            b.push_str(",\"regime\":\"");
            b.push_str(metrics.regime.telemetry_key());
            b.push_str("\"}\n");
            self.flush_if_large();
        }
    }

    #[inline(never)]
    pub fn record_event(&mut self, sim_time: f32, category: &str, name: &str, detail: &str) {
        if self.writer.is_none() {
            return;
        }
        let b = &mut self.out_buf;
        b.push_str("{\"kind\":\"event\",\"t\":");
        push_fixed(b, sim_time, 3);
        b.push_str(",\"category\":\"");
        escape_json(category, b);
        b.push_str("\",\"name\":\"");
        escape_json(name, b);
        b.push_str("\",\"detail\":\"");
        escape_json(detail, b);
        b.push_str("\"}\n");
        self.flush_if_large();
    }

    pub fn snapshot(&self) -> TelemetrySnapshot {
        let (p50_ms, p95_ms, p99_ms) = self.histogram.percentiles();
        TelemetrySnapshot {
            fps: self.histogram.avg_fps(),
            frame_ms: self.latest.frame_ms,
            p50_ms,
            p95_ms,
            p99_ms,
            sim_ms: self.latest.sim_ms,
            render_ms: self.latest.render_ms,
            draw_calls: self.latest.draw_calls,
            instances: self.latest.instances,
            altitude_m: self.latest.altitude_m,
            regime: self.latest.regime,
            player_pos: self.latest.player_pos,
        }
    }

    #[inline(never)]
    pub fn summary_json(&self) -> String {
        let (p50, p95, p99) = self.histogram.percentiles();
        let mut s = String::with_capacity(160);
        s.push_str("{\"kind\":\"summary\",\"frames\":");
        push_u64(&mut s, self.histogram.total_frames());
        s.push_str(",\"p50_ms\":");
        push_fixed(&mut s, p50, 3);
        s.push_str(",\"p95_ms\":");
        push_fixed(&mut s, p95, 3);
        s.push_str(",\"p99_ms\":");
        push_fixed(&mut s, p99, 3);
        s.push_str(",\"avg_fps\":");
        push_fixed(&mut s, self.histogram.lifetime_avg_fps(), 1);
        s.push_str(",\"max_instances\":");
        push_u64(&mut s, self.histogram.max_instances() as u64);
        s.push_str(",\"avg_draw_calls\":");
        push_fixed(&mut s, self.histogram.avg_draw_calls(), 1);
        s.push('}');
        s
    }

    #[inline(never)]
    pub fn flush_summary(&mut self) {
        let line = self.summary_json();
        self.out_buf.push_str(&line);
        self.out_buf.push('\n');
        self.flush_buf();
        if let Some(file) = &mut self.writer {
            let _ = file.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parser_parses_all_flags() {
        let cfg = Config::from_args([
            "--capture-dir",
            "captures/out",
            "--bench-frames",
            "300",
            "--telemetry-log",
            "logs/run.jsonl",
            "--seed",
            "999",
            "--width",
            "1920",
            "--height",
            "1080",
        ])
        .expect("valid flags");

        assert_eq!(cfg.capture_dir, Some(PathBuf::from("captures/out")));
        assert_eq!(cfg.bench_frames, Some(300));
        assert_eq!(cfg.telemetry_log, Some(PathBuf::from("logs/run.jsonl")));
        assert_eq!(cfg.seed, 999);
        assert_eq!(cfg.width, 1920);
        assert_eq!(cfg.height, 1080);
        assert!(cfg.is_headless());
    }

    #[test]
    fn cli_parser_supports_text_seed_and_map_overrides() {
        let cfg = Config::from_args([
            "--seed",
            "HOTH-7",
            "--biome",
            "cryo",
            "--archetype",
            "caldera",
            "--symmetry",
            "asymmetric",
            "--building-density",
            "urban",
        ])
        .expect("valid map flags");
        assert_eq!(cfg.seed, parse_seed_str("hoth-7").unwrap());
        assert_eq!(cfg.map_overrides.biome, Some(BiomeId::CryoTundra));
        assert_eq!(
            cfg.map_overrides.archetype,
            Some(MapArchetype::CalderaBasin)
        );
        assert_eq!(cfg.map_overrides.symmetry, Some(SymmetryMode::Asymmetric));
        assert_eq!(
            cfg.map_overrides.building_density,
            Some(BuildingDensity::Indoor)
        );
        assert!(Config::from_args(["--biome", "marsh"]).is_err());
        assert!(Config::from_args(["--archetype", "flat"]).is_err());
        assert!(Config::from_args(["--symmetry", "random"]).is_err());
        assert!(Config::from_args(["--building-density", "megacity"]).is_err());
        assert!(Config::from_args(["--density", "megacity"]).is_err());
        assert!(Config::from_args(["--map-size", "colossal"]).is_err());
        assert!(Config::usage().contains("--density"));
        assert!(Config::usage().contains("--map-size"));
    }

    #[test]
    fn cli_parser_supports_unified_density_and_map_size_flags() {
        for (flag, val, expected) in [
            ("--density", "outdoor", BuildingDensity::Outdoor),
            ("--density", "open", BuildingDensity::Outdoor),
            ("--building-density", "sparse", BuildingDensity::Outdoor),
            ("--density", "mixed", BuildingDensity::Mixed),
            ("--building-density", "normal", BuildingDensity::Mixed),
            ("--density", "hybrid", BuildingDensity::Mixed),
            ("--density", "indoor", BuildingDensity::Indoor),
            ("--building-density", "dense", BuildingDensity::Indoor),
            ("--building-density", "urban", BuildingDensity::Indoor),
            ("--density", "base", BuildingDensity::Indoor),
        ] {
            let c = Config::from_args([flag, val]).expect("valid density flag");
            assert_eq!(c.map_overrides.building_density, Some(expected));
        }

        for (flag, val, expected) in [
            ("--map-size", "small", MapSize::Small),
            ("--size", "s", MapSize::Small),
            ("--map-size", "medium", MapSize::Medium),
            ("--size", "med", MapSize::Medium),
            ("--map-size", "large", MapSize::Large),
            ("--size", "big", MapSize::Large),
        ] {
            let c = Config::from_args([flag, val]).expect("valid map-size flag");
            assert_eq!(c.map_overrides.map_size, Some(expected));
        }
    }

    #[test]
    fn cli_parser_rejects_invalid_args() {
        assert!(Config::from_args(["--unknown"]).is_err());
        assert!(Config::from_args(["--bench-frames", "0"]).is_err());
        assert!(Config::from_args(["--width", "12"]).is_err());
        assert!(Config::from_args(["--seed"]).is_err());
    }

    #[test]
    fn histogram_computes_accurate_percentiles() {
        let mut hist = FrameHistogram::new();
        for i in 1..=100 {
            hist.push(i as f32, 30, 500 + i);
        }
        let (p50, p95, p99) = hist.percentiles();
        assert!((p50 - 50.5).abs() <= 1.0, "p50={p50}");
        assert!((p95 - 95.0).abs() <= 1.5, "p95={p95}");
        assert!((p99 - 99.0).abs() <= 1.5, "p99={p99}");
        assert_eq!(hist.max_instances(), 600);
        assert_eq!(hist.total_frames(), 100);
    }

    #[test]
    fn json_escaping_handles_quotes_and_newlines() {
        let mut out = String::new();
        escape_json("hello \"world\"\nline\\2", &mut out);
        assert_eq!(out, "hello \\\"world\\\"\\nline\\\\2");
    }

    #[test]
    fn telemetry_writes_valid_jsonl_records() {
        let path = std::env::temp_dir().join(format!(
            "orbital_front_telemetry_test_{}.jsonl",
            std::process::id()
        ));
        {
            let mut tel = Telemetry::new(Some(&path), 1).expect("create telemetry");
            tel.record_event(0.0, "system", "init", "Metal \"M1 Pro\" ready");
            tel.record_frame(
                0.016,
                FrameMetrics {
                    frame_ms: 4.5,
                    sim_ms: 0.7,
                    render_ms: 3.6,
                    draw_calls: 24,
                    instances: 842,
                    altitude_m: 1200.0,
                    regime: AltitudeRegime::CloudDeck,
                    player_pos: Vec3::new(1.0, 1200.0, 2.0),
                },
            );
            tel.flush_summary();
        }
        let text = std::fs::read_to_string(&path).expect("read jsonl");
        let _ = std::fs::remove_file(&path);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("\"kind\":\"event\""));
        assert!(lines[0].contains("Metal \\\"M1 Pro\\\" ready"));
        assert!(lines[1].contains("\"kind\":\"frame\""));
        assert!(lines[1].contains("\"regime\":\"cloud_deck\""));
        assert!(lines[2].contains("\"kind\":\"summary\""));
    }

    #[test]
    fn cli_parser_supports_indoor_base_flag_and_archetype_aliases() {
        let cfg = Config::from_args(["--indoor-base", "--seed", "77"]).expect("indoor flag");
        assert_eq!(
            cfg.map_overrides.building_density,
            Some(BuildingDensity::Indoor)
        );
        assert_eq!(cfg.seed, 77);
        for alias in ["indoor", "indoor-base", "base", "interior", "INDOOR"] {
            let c = Config::from_args(["--archetype", alias]).expect("indoor alias");
            assert_eq!(
                c.map_overrides.building_density,
                Some(BuildingDensity::Indoor)
            );
        }
    }

    #[test]
    fn cli_parser_supports_cps_and_indoor_layout_overrides() {
        for n in 3..=9usize {
            let ns = n.to_string();
            let cfg = Config::from_args(["--cps", &ns]).expect("valid --cps");
            assert_eq!(cfg.map_overrides.cp_count, Some(n));
        }
        assert!(Config::from_args(["--cps", "2"]).is_err());
        assert!(Config::from_args(["--cps", "10"]).is_err());
        assert!(Config::from_args(["--cps", "abc"]).is_err());

        let auto_cfg = Config::from_args(["--indoor-layout", "auto"]).expect("auto layout");
        assert_eq!(auto_cfg.map_overrides.indoor_layout, None);
        for (cli, expected) in [
            ("ring", IndoorLayoutKind::RingComplex),
            ("twins", IndoorLayoutKind::TwinAtriums),
            ("lanes", IndoorLayoutKind::ThreeLaneDeck),
            ("labyrinth", IndoorLayoutKind::ResearchLabyrinth),
            ("diagonal", IndoorLayoutKind::DiagonalStronghold),
            ("hub", IndoorLayoutKind::ReactorHub),
        ] {
            let cfg = Config::from_args(["--indoor-layout", cli]).expect("valid layout");
            assert_eq!(cfg.map_overrides.indoor_layout, Some(expected));
        }
        assert!(Config::from_args(["--indoor-layout", "spiral"]).is_err());
        assert!(Config::usage().contains("--cps"));
        assert!(Config::usage().contains("--indoor-layout"));
    }
}
