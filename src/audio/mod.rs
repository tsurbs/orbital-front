#[cfg(target_os = "macos")]
mod macos_audio;
pub mod synth;

use std::sync::{Arc, Mutex};

use crate::audio::synth::SynthState;
use crate::types::{EngineAudioState, SoundEvent};

#[cfg(target_os = "macos")]
use crate::audio::macos_audio::{AudioSharedState, MacOsAudioOutput};

/// Pure-Rust real-time 44.1 kHz stereo procedural CoreAudio synthesizer.
///
/// Opens a macOS `AudioToolbox` `AudioQueue` output stream when `headless == false`;
/// skips all audio hardware initialization when `headless == true` (for capture/bench/CI).
pub struct AudioEngine {
    headless: bool,
    events_processed: u64,
    #[cfg(target_os = "macos")]
    shared: Arc<AudioSharedState>,
    #[cfg(not(target_os = "macos"))]
    synth: Arc<Mutex<SynthState>>,
    #[cfg(target_os = "macos")]
    output: Option<MacOsAudioOutput>,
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
        #[cfg(not(target_os = "macos"))]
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

    pub fn update_engine(&mut self, state: &EngineAudioState) {
        let mut synth = self.lock_synth();
        synth.update_engine(state);
    }

    pub const fn is_headless(&self) -> bool {
        self.headless
    }

    pub const fn events_processed(&self) -> u64 {
        self.events_processed
    }

    pub fn shutdown(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(mut out) = self.output.take() {
            out.shutdown();
        }
    }

    fn lock_synth(&self) -> std::sync::MutexGuard<'_, SynthState> {
        #[cfg(target_os = "macos")]
        let mutex: &Mutex<SynthState> = &self.shared.synth;
        #[cfg(not(target_os = "macos"))]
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

    #[test]
    fn every_sound_event_synthesizes_bounded_non_silent_audio_and_decays() {
        let all_events = [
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
        ];

        for event in all_events {
            let mut synth = SynthState::new();
            synth.trigger_event(event);
            assert_eq!(synth.active_voice_count(), 1);

            // Render first 1.5 seconds (enough for every one-shot event including Victory/Defeat)
            let total_frames = (SAMPLE_RATE * 1.5) as usize;
            let mut buf = vec![0.0f32; total_frames * 2];
            synth.render_block(&mut buf);

            let (peak, rms) = peak_and_rms(&buf);
            assert!(
                peak > 0.04 && rms > 0.004,
                "{event:?} produced too-quiet output: peak={peak}, rms={rms}"
            );
            assert_eq!(
                synth.active_voice_count(),
                0,
                "{event:?} voice failed to finish within 1.5s"
            );

            // Render trailing silence block after completion
            let mut tail = vec![0.0f32; 1024];
            synth.render_block(&mut tail);
            let (tail_peak, _) = peak_and_rms(&tail);
            assert!(
                tail_peak < 0.01,
                "{event:?} did not decay cleanly to silence: tail_peak={tail_peak}"
            );
        }
    }

    #[test]
    fn continuous_engine_boost_reentry_and_mute_behave_smoothly() {
        let mut synth = SynthState::new();
        let mut buf = vec![0.0f32; 4096 * 2];

        // 1. Starfighter idle/cruise hum
        synth.update_engine(&EngineAudioState {
            in_ship: true,
            throttle: 0.4,
            speed: 80.0,
            boosting: false,
            altitude: 250.0,
            reentry_intensity: 0.0,
            muted: false,
        });
        // Warm up parameter slewing
        synth.render_block(&mut buf);
        synth.render_block(&mut buf);
        let (cruise_peak, cruise_rms) = peak_and_rms(&buf);
        assert!(
            cruise_peak > 0.04 && cruise_rms > 0.015,
            "cruise engine too quiet: peak={cruise_peak}, rms={cruise_rms}"
        );

        // 2. Afterburner boost + atmospheric re-entry increases energy dramatically
        synth.update_engine(&EngineAudioState {
            in_ship: true,
            throttle: 1.0,
            speed: 320.0,
            boosting: true,
            altitude: 2100.0,
            reentry_intensity: 0.85,
            muted: false,
        });
        synth.render_block(&mut buf);
        synth.render_block(&mut buf);
        let (_, boost_rms) = peak_and_rms(&buf);
        assert!(
            boost_rms > cruise_rms * 1.4,
            "boost+reentry rms ({boost_rms}) should exceed cruise rms ({cruise_rms})"
        );

        // 3. Muting smoothly fades audio down to near-zero silence
        synth.update_engine(&EngineAudioState {
            in_ship: true,
            throttle: 1.0,
            speed: 320.0,
            boosting: true,
            altitude: 2100.0,
            reentry_intensity: 0.85,
            muted: true,
        });
        for _ in 0..8 {
            synth.render_block(&mut buf);
        }
        let (muted_peak, _) = peak_and_rms(&buf);
        assert!(
            muted_peak < 0.005,
            "muted synth should be silent, got peak={muted_peak}"
        );
    }

    #[test]
    fn polyphonic_voice_stealing_and_soft_limiter_survive_heavy_battle_load() {
        let mut synth = SynthState::new();
        // Trigger 40 overlapping heavy events (> MAX_VOICES = 24)
        for i in 0..40 {
            let ev = match i % 4 {
                0 => SoundEvent::Explosion,
                1 => SoundEvent::BlasterFire,
                2 => SoundEvent::HeavyFire,
                _ => SoundEvent::MissileLaunch,
            };
            synth.trigger_event(ev);
        }
        assert_eq!(synth.active_voice_count(), MAX_VOICES);

        let mut buf = vec![0.0f32; 2048 * 2];
        synth.render_block(&mut buf);
        let (peak, rms) = peak_and_rms(&buf);
        assert!(
            peak > 0.5 && peak <= 1.0,
            "unexpected heavy mix peak={peak}"
        );
        assert!(rms > 0.15, "unexpected heavy mix rms={rms}");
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

        engine.update_engine(&EngineAudioState {
            in_ship: true,
            throttle: 0.8,
            speed: 200.0,
            boosting: true,
            altitude: 1200.0,
            reentry_intensity: 0.0,
            muted: false,
        });

        // Verify AudioEngine's internal synth actually produces valid audio samples
        let mut buf = vec![0.0f32; 1024 * 2];
        engine.lock_synth().render_block(&mut buf);
        let (peak, _) = peak_and_rms(&buf);
        assert!(peak > 0.05, "headless engine synth produced silence");

        engine.shutdown();
        engine.shutdown(); // shutdown must be idempotent
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_audio_queue_lifecycle_starts_pumps_and_shuts_down_cleanly() {
        let mut engine = AudioEngine::new(false);
        assert!(!engine.is_headless());
        // Mute immediately so automated tests stay silent while exercising real AudioQueue callbacks
        engine.update_engine(&EngineAudioState {
            in_ship: true,
            throttle: 0.5,
            speed: 100.0,
            boosting: false,
            altitude: 300.0,
            reentry_intensity: 0.0,
            muted: true,
        });
        engine.push_events(&[SoundEvent::BlasterFire]);
        std::thread::sleep(std::time::Duration::from_millis(35));
        engine.shutdown();
        assert!(engine.output.is_none());
    }
}
