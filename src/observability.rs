use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;

use crate::math::Vec3;
use crate::types::{AltitudeRegime, TelemetrySnapshot};

/// Parsed CLI configuration for ORBITAL FRONT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub capture_dir: Option<PathBuf>,
    pub bench_frames: Option<u32>,
    pub telemetry_log: Option<PathBuf>,
    pub seed: u64,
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
           --seed <u64>            Deterministic world/AI seed (default: 42)\n\
           --width <u32>           Viewport / capture width in pixels (default: 1280)\n\
           --height <u32>          Viewport / capture height in pixels (default: 720)\n\
           -h, --help              Print this help text and exit"
    }

    pub fn from_env() -> Result<Self, String> {
        Self::from_args(std::env::args().skip(1))
    }

    pub fn from_args<I, S>(args: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut cfg = Self::default();
        let mut iter = args.into_iter().map(Into::into);

        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "-h" | "--help" => {
                    cfg.show_help = true;
                }
                "--capture-dir" => {
                    let val = iter
                        .next()
                        .ok_or_else(|| "missing value for --capture-dir".to_string())?;
                    cfg.capture_dir = Some(PathBuf::from(val));
                }
                "--bench-frames" => {
                    let val = iter
                        .next()
                        .ok_or_else(|| "missing value for --bench-frames".to_string())?;
                    let parsed: u32 = val
                        .parse()
                        .map_err(|_| format!("invalid --bench-frames value: {val}"))?;
                    if parsed == 0 {
                        return Err("--bench-frames must be >= 1".to_string());
                    }
                    cfg.bench_frames = Some(parsed);
                }
                "--telemetry-log" => {
                    let val = iter
                        .next()
                        .ok_or_else(|| "missing value for --telemetry-log".to_string())?;
                    cfg.telemetry_log = Some(PathBuf::from(val));
                }
                "--seed" => {
                    let val = iter
                        .next()
                        .ok_or_else(|| "missing value for --seed".to_string())?;
                    cfg.seed = val
                        .parse()
                        .map_err(|_| format!("invalid --seed value: {val}"))?;
                }
                "--width" => {
                    let val = iter
                        .next()
                        .ok_or_else(|| "missing value for --width".to_string())?;
                    let w: u32 = val
                        .parse()
                        .map_err(|_| format!("invalid --width value: {val}"))?;
                    if !(64..=7680).contains(&w) {
                        return Err(format!("--width out of range (64..=7680): {w}"));
                    }
                    cfg.width = w;
                }
                "--height" => {
                    let val = iter
                        .next()
                        .ok_or_else(|| "missing value for --height".to_string())?;
                    let h: u32 = val
                        .parse()
                        .map_err(|_| format!("invalid --height value: {val}"))?;
                    if !(64..=4320).contains(&h) {
                        return Err(format!("--height out of range (64..=4320): {h}"));
                    }
                    cfg.height = h;
                }
                unknown => {
                    return Err(format!("unknown argument: {unknown}"));
                }
            }
        }
        Ok(cfg)
    }

    pub fn is_headless(&self) -> bool {
        self.capture_dir.is_some() || self.bench_frames.is_some()
    }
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

    pub fn percentiles(&self) -> (f32, f32, f32) {
        if self.len == 0 {
            return (0.0, 0.0, 0.0);
        }
        let mut scratch = [0.0f32; HIST_CAPACITY];
        scratch[..self.len].copy_from_slice(&self.samples[..self.len]);
        let slice = &mut scratch[..self.len];
        slice.sort_unstable_by(|a, b| a.total_cmp(b));

        let pick = |q: f32| -> f32 {
            let idx = (((self.len - 1) as f32) * q).round() as usize;
            slice[idx.min(self.len - 1)]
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
pub fn escape_json(input: &str, out: &mut String) {
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use core::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
}

/// Structured JSONL telemetry logger and live HUD telemetry provider.
pub struct Telemetry {
    writer: Option<BufWriter<File>>,
    histogram: FrameHistogram,
    latest: FrameMetrics,
    frame_seq: u64,
    log_every_n_frames: u64,
    line_buf: String,
}

impl Telemetry {
    pub fn new(log_path: Option<&PathBuf>, log_every_n_frames: u64) -> Result<Self, String> {
        let writer = if let Some(path) = log_path {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create telemetry directory: {e}"))?;
            }
            let file = File::create(path)
                .map_err(|e| format!("failed to create telemetry log {}: {e}", path.display()))?;
            Some(BufWriter::new(file))
        } else {
            None
        };

        Ok(Self {
            writer,
            histogram: FrameHistogram::new(),
            latest: FrameMetrics::default(),
            frame_seq: 0,
            log_every_n_frames: log_every_n_frames.max(1),
            line_buf: String::with_capacity(256),
        })
    }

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
            self.line_buf.clear();
            use core::fmt::Write as _;
            let _ = writeln!(
                self.line_buf,
                "{{\"kind\":\"frame\",\"seq\":{},\"t\":{:.3},\"frame_ms\":{:.3},\"sim_ms\":{:.3},\"render_ms\":{:.3},\"fps\":{:.1},\"draw_calls\":{},\"instances\":{},\"altitude_m\":{:.1},\"regime\":\"{}\"}}",
                self.frame_seq,
                sim_time,
                metrics.frame_ms,
                metrics.sim_ms,
                metrics.render_ms,
                fps,
                metrics.draw_calls,
                metrics.instances,
                metrics.altitude_m,
                metrics.regime.telemetry_key()
            );
            if let Some(writer) = &mut self.writer {
                let _ = writer.write_all(self.line_buf.as_bytes());
            }
        }
    }

    pub fn record_event(&mut self, sim_time: f32, category: &str, name: &str, detail: &str) {
        if self.writer.is_none() {
            return;
        }
        self.line_buf.clear();
        use core::fmt::Write as _;
        let _ = write!(
            self.line_buf,
            "{{\"kind\":\"event\",\"t\":{:.3},\"category\":\"",
            sim_time
        );
        escape_json(category, &mut self.line_buf);
        self.line_buf.push_str("\",\"name\":\"");
        escape_json(name, &mut self.line_buf);
        self.line_buf.push_str("\",\"detail\":\"");
        escape_json(detail, &mut self.line_buf);
        self.line_buf.push_str("\"}\n");

        if let Some(writer) = &mut self.writer {
            let _ = writer.write_all(self.line_buf.as_bytes());
        }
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

    pub fn summary_json(&self) -> String {
        let (p50, p95, p99) = self.histogram.percentiles();
        format!(
            "{{\"kind\":\"summary\",\"frames\":{},\"p50_ms\":{:.3},\"p95_ms\":{:.3},\"p99_ms\":{:.3},\"avg_fps\":{:.1},\"max_instances\":{},\"avg_draw_calls\":{:.1}}}",
            self.histogram.total_frames(),
            p50,
            p95,
            p99,
            self.histogram.lifetime_avg_fps(),
            self.histogram.max_instances(),
            self.histogram.avg_draw_calls(),
        )
    }

    pub fn flush_summary(&mut self) {
        let line = self.summary_json();
        if let Some(writer) = &mut self.writer {
            let _ = writeln!(writer, "{line}");
            let _ = writer.flush();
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
}
