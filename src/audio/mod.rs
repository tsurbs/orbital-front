#[cfg(any(target_os = "android", test))]
pub mod android_audio;
#[cfg(target_os = "macos")]
mod macos_audio;
pub mod synth;

use std::sync::{Arc, Mutex};

use crate::audio::synth::SynthState;
use crate::types::{AudioCue, EngineAudioState, SoundEvent};

#[cfg(target_os = "android")]
use crate::audio::android_audio::{AndroidAudioOutput, AndroidAudioShared};
#[cfg(target_os = "macos")]
use crate::audio::macos_audio::{AudioSharedState, MacOsAudioOutput};

/// Pure-Rust real-time 44.1 kHz stereo procedural synthesizer.
///
/// Opens a macOS `AudioToolbox` `AudioQueue` stream on macOS or a low-latency
/// `AAudio` output stream on Android when `headless == false`; skips all audio
/// hardware initialization when `headless == true` (for capture/bench/CI/WASM).
pub struct AudioEngine {
    headless: bool,
    events_processed: u64,
    #[cfg(target_os = "macos")]
    shared: Arc<AudioSharedState>,
    #[cfg(target_os = "android")]
    shared: Arc<AndroidAudioShared>,
    #[cfg(not(any(target_os = "macos", target_os = "android")))]
    synth: Arc<Mutex<SynthState>>,
    #[cfg(target_os = "macos")]
    output: Option<MacOsAudioOutput>,
    #[cfg(target_os = "android")]
    output: Option<AndroidAudioOutput>,
}

impl AudioEngine {
    pub fn new(headless: bool) -> Self {
        #[cfg(target_os = "macos")]
        {
            let shared = Arc::new(AudioSharedState::new());
            let output = if headless {
                None
            } else {
                MacOsAudioOutput::start(Arc::clone(&shared))
            };
            Self {
                headless,
                events_processed: 0,
                shared,
                output,
            }
        }
        #[cfg(target_os = "android")]
        {
            let shared = Arc::new(AndroidAudioShared::new());
            let output = if headless {
                None
            } else {
                AndroidAudioOutput::start(Arc::clone(&shared))
            };
            Self {
                headless,
                events_processed: 0,
                shared,
                output,
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "android")))]
        {
            Self {
                headless,
                events_processed: 0,
                synth: Arc::new(Mutex::new(SynthState::new())),
            }
        }
    }

    pub fn push_events(&mut self, events: &[SoundEvent]) {
        if events.is_empty() {
            return;
        }
        self.events_processed += events.len() as u64;
        let mut synth = self.lock_synth();
        for &ev in events {
            synth.trigger_event(ev);
        }
    }

    pub fn push_cues(&mut self, cues: &[AudioCue]) {
        if cues.is_empty() {
            return;
        }
        self.events_processed += cues.len() as u64;
        let mut synth = self.lock_synth();
        for &cue in cues {
            synth.trigger_cue(cue);
        }
    }

    pub fn update_engine(&mut self, state: &EngineAudioState) {
        let mut synth = self.lock_synth();
        synth.update_engine(state);
    }

    /// Returns the synthesizer's native output sample rate (`44100.0` Hz).
    #[inline]
    pub const fn sample_rate() -> f32 {
        crate::audio::synth::SAMPLE_RATE
    }

    /// Renders interleaved stereo `f32` PCM frames (`[L0, R0, L1, R1, ...]`) at `44100 Hz`
    /// directly into `out`. Used by browser Web Audio (`wasm32`) and headless tests.
    pub fn render_stereo_pcm(&mut self, out: &mut [f32]) {
        let mut synth = self.lock_synth();
        synth.render_block(out);
    }

    pub const fn is_headless(&self) -> bool {
        self.headless
    }

    pub const fn events_processed(&self) -> u64 {
        self.events_processed
    }

    pub fn pause(&mut self) {
        #[cfg(target_os = "android")]
        if let Some(out) = self.output.as_mut() {
            out.pause();
        }
    }

    pub fn resume(&mut self) {
        #[cfg(target_os = "android")]
        if !self.headless {
            if let Some(out) = self.output.as_mut() {
                out.resume();
            } else {
                self.output = AndroidAudioOutput::start(Arc::clone(&self.shared));
            }
        }
    }

    pub fn shutdown(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(mut out) = self.output.take() {
            out.shutdown();
        }
        #[cfg(target_os = "android")]
        if let Some(mut out) = self.output.take() {
            out.close();
        }
    }

    fn lock_synth(&self) -> std::sync::MutexGuard<'_, SynthState> {
        #[cfg(any(target_os = "macos", target_os = "android"))]
        let mutex: &Mutex<SynthState> = &self.shared.synth;
        #[cfg(not(any(target_os = "macos", target_os = "android")))]
        let mutex: &Mutex<SynthState> = &self.synth;

        mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::synth::{MAX_VOICES, SAMPLE_RATE, SynthState};

    const ALL_EVENTS: [SoundEvent; 16] = [
        SoundEvent::BlasterFire,
        SoundEvent::HeavyFire,
        SoundEvent::SniperFire,
        SoundEvent::Explosion,
        SoundEvent::HitConfirm,
        SoundEvent::CaptureTick,
        SoundEvent::CaptureComplete,
        SoundEvent::ShipBoard,
        SoundEvent::MissileLaunch,
        SoundEvent::ShieldHit,
        SoundEvent::ReentryWhoosh,
        SoundEvent::Victory,
        SoundEvent::Defeat,
        SoundEvent::Thunder,
        SoundEvent::ScatterFire,
        SoundEvent::WeaponSpool,
    ];

    fn peak_and_rms(samples: &[f32]) -> (f32, f32) {
        let mut peak = 0.0f32;
        let mut sum_sq = 0.0f64;
        for &s in samples {
            assert!(s.is_finite(), "non-finite audio sample: {s}");
            assert!(
                (-1.0..=1.0).contains(&s),
                "sample exceeded [-1.0, 1.0] soft limiter bounds: {s}"
            );
            peak = peak.max(s.abs());
            sum_sq += (s as f64) * (s as f64);
        }
        let rms = (sum_sq / (samples.len().max(1) as f64)).sqrt() as f32;
        (peak, rms)
    }

    fn max_channel_step(samples: &[f32]) -> f32 {
        let (frames, _) = samples.as_chunks::<2>();
        let mut max_diff = 0.0f32;
        let mut prev = [0.0f32; 2];
        for &[l, r] in frames {
            max_diff = max_diff.max((l - prev[0]).abs()).max((r - prev[1]).abs());
            prev = [l, r];
        }
        max_diff
    }

    fn normalized_brightness(samples: &[f32]) -> f32 {
        let (frames, _) = samples.as_chunks::<2>();
        let mut sum_diff = 0.0f64;
        let mut sum_sq = 0.0f64;
        let mut prev = 0.0f32;
        for &[l, r] in frames {
            let m = 0.5 * (l + r);
            sum_diff += (m - prev).abs() as f64;
            sum_sq += (m as f64) * (m as f64);
            prev = m;
        }
        let rms = (sum_sq / frames.len().max(1) as f64).sqrt();
        let mean_diff = sum_diff / frames.len().max(1) as f64;
        if rms > 1e-6 {
            (mean_diff / rms) as f32
        } else {
            0.0
        }
    }

    #[test]
    fn every_sound_event_synthesizes_consistent_bounded_audio_and_decays() {
        for event in ALL_EVENTS {
            let mut synth = SynthState::new();
            synth.trigger_event(event);
            assert_eq!(synth.active_voice_count(), 1, "{event:?} failed to trigger");

            // Render first 1.5 seconds (enough for every one-shot event including Victory/Defeat)
            let total_frames = (SAMPLE_RATE * 1.5) as usize;
            let mut buf = vec![0.0f32; total_frames * 2];
            synth.render_block(&mut buf);

            let (peak, full_rms) = peak_and_rms(&buf);
            // Measure RMS over active frames (where magnitude > 1% of peak) for loudness consistency
            let active_thresh = peak * 0.01;
            let mut active_sq = 0.0f64;
            let mut active_n = 0usize;
            for &s in &buf {
                if s.abs() > active_thresh {
                    active_sq += (s as f64) * (s as f64);
                    active_n += 1;
                }
            }
            let active_rms = (active_sq / active_n.max(1) as f64).sqrt() as f32;

            assert!(
                (0.16..=0.88).contains(&peak),
                "{event:?} peak out of calibrated consistency range: peak={peak:.3}"
            );
            assert!(
                (0.04..=0.45).contains(&active_rms),
                "{event:?} active RMS out of calibrated consistency range: active_rms={active_rms:.3}"
            );
            assert!(
                full_rms > 0.010,
                "{event:?} full-window RMS too quiet: full_rms={full_rms:.4}"
            );
            assert_eq!(
                synth.active_voice_count(),
                0,
                "{event:?} voice failed to finish within 1.5s"
            );

            // Render trailing block after completion to confirm reverb tail decays cleanly
            let mut settle = vec![0.0f32; 4096 * 2];
            synth.render_block(&mut settle);
            let mut tail = vec![0.0f32; 1024 * 2];
            synth.render_block(&mut tail);
            let (tail_peak, _) = peak_and_rms(&tail);
            assert!(
                tail_peak < 0.01,
                "{event:?} did not decay cleanly to silence: tail_peak={tail_peak}"
            );
        }
    }

    #[test]
    fn tonal_ui_and_fanfare_cues_are_click_free() {
        let tonal_cases = [
            (SoundEvent::HitConfirm, 0.24f32),
            (SoundEvent::CaptureTick, 0.10f32),
            (SoundEvent::CaptureComplete, 0.14f32),
            (SoundEvent::ShipBoard, 0.14f32),
            (SoundEvent::Victory, 0.12f32),
            (SoundEvent::Defeat, 0.12f32),
        ];

        for (event, max_allowed_step) in tonal_cases {
            let mut synth = SynthState::new();
            synth.trigger_event(event);
            let mut buf = vec![0.0f32; (SAMPLE_RATE * 1.5) as usize * 2];
            synth.render_block(&mut buf);
            let (peak, _) = peak_and_rms(&buf);
            let step = max_channel_step(&buf);
            assert!(peak > 0.16, "{event:?} too quiet: peak={peak:.3}");
            assert!(
                step <= max_allowed_step,
                "{event:?} exhibited click discontinuity: max_step={step:.3} > {max_allowed_step:.3}"
            );
        }
    }

    #[test]
    fn cooldown_deduplication_and_concurrency_caps_prevent_voice_spam_clipping() {
        // 1. Firing 10 identical blasters in the same frame coalesces cleanly to 1 voice
        let mut synth = SynthState::new();
        for _ in 0..10 {
            synth.trigger_event(SoundEvent::BlasterFire);
        }
        assert_eq!(
            synth.active_voice_count(),
            1,
            "same-frame BlasterFire spam must coalesce via cooldown"
        );
        let mut single_buf = vec![0.0f32; 4096 * 2];
        synth.render_block(&mut single_buf);
        let (single_peak, single_rms) = peak_and_rms(&single_buf);
        assert!(
            single_peak < 0.72 && single_rms < 0.25,
            "coalesced blaster should not slam limiter: peak={single_peak:.3}, rms={single_rms:.3}"
        );

        // 2. Staggered rapid fire (30 ms spacing > 28 ms cooldown) caps at max_concurrent = 5
        //    and widens stereo pan without harsh distortion.
        let mut rapid = SynthState::new();
        let step_frames = (SAMPLE_RATE * 0.030) as usize;
        let mut step_buf = vec![0.0f32; step_frames * 2];
        let mut stereo_diff = 0.0f32;
        for _ in 0..8 {
            rapid.trigger_event(SoundEvent::BlasterFire);
            assert!(
                rapid.active_event_count(SoundEvent::BlasterFire) <= 5,
                "BlasterFire concurrency exceeded cap of 5"
            );
            rapid.render_block(&mut step_buf);
            let (p, _) = peak_and_rms(&step_buf);
            assert!(p <= 0.96, "rapid blaster burst over-saturated: peak={p:.3}");
            for &[l, r] in step_buf.as_chunks::<2>().0 {
                stereo_diff = stereo_diff.max((l - r).abs());
            }
        }
        assert!(
            stereo_diff > 0.03,
            "overlapping blaster bursts should widen across stereo field: diff={stereo_diff:.4}"
        );
    }

    #[test]
    fn priority_voice_stealing_protects_ui_cues_under_heavy_combat_saturation() {
        let mut synth = SynthState::new();
        let step_frames = (SAMPLE_RATE * 0.060) as usize; // 60 ms > blaster/heavy/explosion cooldowns
        let mut buf = vec![0.0f32; step_frames * 2];

        // Fill the 24-voice pool with staggered Tier 1 & Tier 2 combat voices
        let combat = [
            SoundEvent::Explosion,
            SoundEvent::ReentryWhoosh,
            SoundEvent::MissileLaunch,
            SoundEvent::SniperFire,
            SoundEvent::ShieldHit,
            SoundEvent::HeavyFire,
            SoundEvent::BlasterFire,
        ];
        for round in 0..6 {
            for &ev in &combat {
                synth.trigger_event(ev);
            }
            if round < 5 {
                // Advance 60 ms between waves (shorter than Explosion/Reentry/Missile/Sniper/Shield tails)
                let short_step = (SAMPLE_RATE * 0.056) as usize;
                let mut short_buf = vec![0.0f32; short_step * 2];
                synth.render_block(&mut short_buf);
                peak_and_rms(&short_buf);
            }
        }
        assert!(
            synth.active_voice_count() >= 18,
            "expected heavy combat pool saturation, got {}",
            synth.active_voice_count()
        );

        // High-priority UI feedback MUST acquire slots cleanly even under saturation
        synth.trigger_event(SoundEvent::CaptureComplete);
        synth.trigger_event(SoundEvent::HitConfirm);
        assert_eq!(
            synth.active_event_count(SoundEvent::CaptureComplete),
            1,
            "CaptureComplete (prio 4) must not be blocked by combat load"
        );
        assert_eq!(
            synth.active_event_count(SoundEvent::HitConfirm),
            1,
            "HitConfirm (prio 3) must not be blocked by combat load"
        );

        // Advance past weapon cooldowns and hammer with Tier 1 spam; CaptureComplete MUST survive
        let burst_step = (SAMPLE_RATE * 0.036) as usize;
        let mut burst_buf = vec![0.0f32; burst_step * 2];
        for _ in 0..5 {
            synth.render_block(&mut burst_buf);
            let (p, rms) = peak_and_rms(&burst_buf);
            assert!(
                p <= 1.0 && rms > 0.08,
                "saturated mix unhealthy: p={p}, rms={rms}"
            );
            synth.trigger_event(SoundEvent::BlasterFire);
            synth.trigger_event(SoundEvent::HeavyFire);
            synth.trigger_event(SoundEvent::ShieldHit);
            assert_eq!(
                synth.active_event_count(SoundEvent::CaptureComplete),
                1,
                "low-priority combat spam must NEVER steal CaptureComplete"
            );
        }

        // Verify compressor keeps full battle load controlled and finite
        synth.render_block(&mut buf);
        let (peak, rms) = peak_and_rms(&buf);
        assert!(peak > 0.25 && peak <= 1.0, "heavy mix peak={peak:.3}");
        assert!(rms > 0.05 && rms < 0.70, "heavy mix rms={rms:.3}");
        assert!(synth.active_voice_count() <= MAX_VOICES);
    }

    #[test]
    fn continuous_engine_altitude_vacuum_and_orbital_hull_filter_behave_smoothly() {
        let mut synth = SynthState::new();
        let mut buf = vec![0.0f32; 4096 * 2];

        // 1. Ground sprinting produces subtle warm canyon wind ambience
        synth.update_engine(&EngineAudioState {
            speed: 16.0,
            altitude: 25.0,
            ..EngineAudioState::default()
        });
        synth.render_block(&mut buf);
        synth.render_block(&mut buf);
        let (canyon_peak, _) = peak_and_rms(&buf);
        assert!(
            (0.005..=0.14).contains(&canyon_peak),
            "canyon ground breeze should be subtle and warm: peak={canyon_peak:.4}"
        );

        // 2. Starfighter cruise hum
        synth.update_engine(&EngineAudioState {
            in_ship: true,
            throttle: 0.4,
            speed: 80.0,
            altitude: 250.0,
            ..EngineAudioState::default()
        });
        for _ in 0..3 {
            synth.render_block(&mut buf);
        }
        let (cruise_peak, cruise_rms) = peak_and_rms(&buf);
        assert!(
            cruise_peak > 0.04 && cruise_rms > 0.015,
            "cruise engine too quiet: peak={cruise_peak:.3}, rms={cruise_rms:.3}"
        );

        // 3. Afterburner boost + atmospheric re-entry increases energy smoothly
        synth.update_engine(&EngineAudioState {
            in_ship: true,
            throttle: 1.0,
            speed: 320.0,
            boosting: true,
            altitude: 2100.0,
            reentry_intensity: 0.85,
            ..EngineAudioState::default()
        });
        for _ in 0..3 {
            synth.render_block(&mut buf);
        }
        let (_, boost_rms) = peak_and_rms(&buf);
        assert!(
            boost_rms > cruise_rms * 1.4,
            "boost+reentry rms ({boost_rms:.3}) should exceed cruise rms ({cruise_rms:.3})"
        );

        // 4. Transition to Low Orbit vacuum: external wind fades smoothly to zero
        synth.update_engine(&EngineAudioState {
            speed: 180.0,
            altitude: 3600.0,
            ..EngineAudioState::default()
        });
        for _ in 0..8 {
            synth.render_block(&mut buf);
        }
        let (vacuum_peak, _) = peak_and_rms(&buf);
        assert!(
            vacuum_peak < 0.005,
            "external wind must fade to silence in Low Orbit vacuum: peak={vacuum_peak:.4}"
        );

        // 5. Low Orbit cockpit hull filter warms world BlasterFire while keeping UI HitConfirm crisp
        let measure_brightness = |altitude: f32, ev: SoundEvent| -> f32 {
            let mut s = SynthState::new();
            s.update_engine(&EngineAudioState {
                altitude,
                ..EngineAudioState::default()
            });
            let mut warm = vec![0.0f32; 4096 * 2];
            for _ in 0..6 {
                s.render_block(&mut warm);
            }
            s.trigger_event(ev);
            let mut out = vec![0.0f32; 6144 * 2];
            s.render_block(&mut out);
            peak_and_rms(&out);
            normalized_brightness(&out)
        };
        let blaster_gnd = measure_brightness(30.0, SoundEvent::BlasterFire);
        let blaster_orb = measure_brightness(3600.0, SoundEvent::BlasterFire);
        let hit_gnd = measure_brightness(30.0, SoundEvent::HitConfirm);
        let hit_orb = measure_brightness(3600.0, SoundEvent::HitConfirm);
        assert!(
            blaster_orb < blaster_gnd * 0.82,
            "Low Orbit hull LPF should warm world blasters: gnd={blaster_gnd:.3}, orb={blaster_orb:.3}"
        );
        assert!(
            (hit_orb - hit_gnd).abs() < hit_gnd * 0.12,
            "UI HitConfirm must stay crisp in Low Orbit: gnd={hit_gnd:.3}, orb={hit_orb:.3}"
        );

        // 6. Muting smoothly fades engine audio to silence
        synth.update_engine(&EngineAudioState {
            in_ship: true,
            throttle: 1.0,
            speed: 320.0,
            boosting: true,
            altitude: 1200.0,
            reentry_intensity: 0.85,
            muted: true,
            ..EngineAudioState::default()
        });
        for _ in 0..8 {
            synth.render_block(&mut buf);
        }
        let (muted_peak, _) = peak_and_rms(&buf);
        assert!(
            muted_peak < 0.005,
            "muted synth should be silent, got peak={muted_peak:.4}"
        );
    }

    #[test]
    fn weather_wind_and_rain_beds_attenuate_when_sheltered_indoors_or_in_orbit() {
        let mut synth = SynthState::new();
        let mut buf = vec![0.0f32; 4096 * 2];

        // 1. Standing outdoors in a Monsoon Storm generates audible rain + wind bed
        synth.update_engine(&EngineAudioState {
            altitude: 40.0,
            weather_wind: 0.65,
            rain_level: 0.90,
            sheltered: false,
            ..EngineAudioState::default()
        });
        for _ in 0..5 {
            synth.render_block(&mut buf);
        }
        let (_, outdoor_rms) = peak_and_rms(&buf);
        assert!(
            outdoor_rms > 0.015,
            "outdoor monsoon storm must synthesize audible wind & rain bed (rms={outdoor_rms:.4})"
        );

        // 2. Stepping indoors beneath a bunker roof muffles storm audio substantially!
        synth.update_engine(&EngineAudioState {
            altitude: 40.0,
            weather_wind: 0.65,
            rain_level: 0.90,
            sheltered: true,
            ..EngineAudioState::default()
        });
        for _ in 0..6 {
            synth.render_block(&mut buf);
        }
        let (_, indoor_rms) = peak_and_rms(&buf);
        assert!(
            indoor_rms < outdoor_rms * 0.55,
            "indoor shelter must muffle storm bed (indoor={indoor_rms:.4}, outdoor={outdoor_rms:.4})"
        );

        // 3. Low Orbit vacuum silences external storm wind/rain completely
        synth.update_engine(&EngineAudioState {
            altitude: 3600.0,
            weather_wind: 0.0,
            rain_level: 0.0,
            sheltered: false,
            ..EngineAudioState::default()
        });
        for _ in 0..8 {
            synth.render_block(&mut buf);
        }
        let (orb_peak, _) = peak_and_rms(&buf);
        assert!(
            orb_peak < 0.005,
            "Low Orbit must silence storm audio (peak={orb_peak:.4})"
        );
    }

    #[test]
    fn headless_audio_engine_tracks_events_without_hardware_output() {
        let mut engine = AudioEngine::new(true);
        assert!(engine.is_headless());
        assert_eq!(engine.events_processed(), 0);
        #[cfg(target_os = "macos")]
        assert!(engine.output.is_none());

        engine.push_events(&[
            SoundEvent::BlasterFire,
            SoundEvent::HitConfirm,
            SoundEvent::Explosion,
        ]);
        assert_eq!(engine.events_processed(), 3);

        engine.push_cues(&[
            AudioCue::ui(SoundEvent::CaptureTick),
            AudioCue::spatial(SoundEvent::Explosion, 0.5, 0.75),
        ]);
        assert_eq!(engine.events_processed(), 5);

        engine.update_engine(&EngineAudioState {
            in_ship: true,
            throttle: 0.8,
            speed: 200.0,
            boosting: true,
            altitude: 1200.0,
            ..EngineAudioState::default()
        });

        let mut buf = vec![0.0f32; 1024 * 2];
        engine.lock_synth().render_block(&mut buf);
        let (peak, _) = peak_and_rms(&buf);
        assert!(peak > 0.05, "headless engine synth produced silence");

        engine.shutdown();
        engine.shutdown();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_audio_queue_lifecycle_starts_pumps_and_shuts_down_cleanly() {
        let mut engine = AudioEngine::new(false);
        assert!(!engine.is_headless());
        engine.update_engine(&EngineAudioState {
            in_ship: true,
            throttle: 0.5,
            speed: 100.0,
            altitude: 300.0,
            muted: true,
            ..EngineAudioState::default()
        });
        engine.push_events(&[SoundEvent::BlasterFire]);
        // Briefly hold the synth mutex while AudioQueue callbacks run to exercise try_lock fallback
        {
            let _hold = engine.lock_synth();
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        engine.shutdown();
        assert!(engine.output.is_none());
    }
}
