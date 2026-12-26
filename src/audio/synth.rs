use crate::math::{TAU, clamp, lerp, smoothstep};
use crate::types::{EngineAudioState, SoundEvent};

pub const SAMPLE_RATE: f32 = 44_100.0;
pub const INV_SAMPLE_RATE: f32 = 1.0 / SAMPLE_RATE;
pub const MAX_VOICES: usize = 24;

#[derive(Debug, Clone, Copy)]
struct Voice {
    active: bool,
    event: SoundEvent,
    age: f32,
    duration: f32,
    phase_a: f32,
    phase_b: f32,
    phase_c: f32,
    lp_state: f32,
    bp_state: f32,
    pitch_mul: f32,
    pan: f32, // -1.0 (L) .. +1.0 (R)
    gain: f32,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            active: false,
            event: SoundEvent::BlasterFire,
            age: 0.0,
            duration: 0.1,
            phase_a: 0.0,
            phase_b: 0.0,
            phase_c: 0.0,
            lp_state: 0.0,
            bp_state: 0.0,
            pitch_mul: 1.0,
            pan: 0.0,
            gain: 0.0,
        }
    }
}

/// Zero-allocation 44.1 kHz stereo procedural sci-fi synthesizer & polyphonic mixer.
pub struct SynthState {
    voices: [Voice; MAX_VOICES],
    engine_target: EngineAudioState,

    // Slewed continuous engine & atmosphere parameters (click-free transitions)
    slew_ship_mix: f32,
    slew_throttle: f32,
    slew_speed: f32,
    slew_boost: f32,
    slew_air_density: f32,
    slew_reentry: f32,
    slew_mute_gain: f32,

    // Continuous oscillator & filter state for starfighter engine / wind / re-entry
    eng_phase_l: f32,
    eng_phase_r: f32,
    eng_sub_phase: f32,
    eng_whine_phase: f32,
    reentry_rumble_phase: f32,
    eng_lp_l: f32,
    eng_lp_r: f32,
    afterburner_lp: f32,
    wind_lp: f32,
    wind_hp: f32,
    reentry_lp: f32,
    reentry_bp: f32,

    // Master stereo DC blockers
    dc_prev_in_l: f32,
    dc_prev_out_l: f32,
    dc_prev_in_r: f32,
    dc_prev_out_r: f32,

    // Fast deterministic xorshift32 PRNG for noise & micro-pitch variation
    rng_state: u32,
}

impl Default for SynthState {
    fn default() -> Self {
        Self::new()
    }
}

impl SynthState {
    pub fn new() -> Self {
        Self {
            voices: [Voice::default(); MAX_VOICES],
            engine_target: EngineAudioState::default(),
            slew_ship_mix: 0.0,
            slew_throttle: 0.0,
            slew_speed: 0.0,
            slew_boost: 0.0,
            slew_air_density: 1.0,
            slew_reentry: 0.0,
            slew_mute_gain: 1.0,
            eng_phase_l: 0.0,
            eng_phase_r: 0.0,
            eng_sub_phase: 0.0,
            eng_whine_phase: 0.0,
            reentry_rumble_phase: 0.0,
            eng_lp_l: 0.0,
            eng_lp_r: 0.0,
            afterburner_lp: 0.0,
            wind_lp: 0.0,
            wind_hp: 0.0,
            reentry_lp: 0.0,
            reentry_bp: 0.0,
            dc_prev_in_l: 0.0,
            dc_prev_out_l: 0.0,
            dc_prev_in_r: 0.0,
            dc_prev_out_r: 0.0,
            rng_state: 0x6D2B_79F5,
        }
    }

    #[inline]
    fn next_noise(&mut self) -> f32 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng_state = x;
        // Uniform in [-1.0, 1.0]
        ((x >> 8) as f32) * (2.0 / 16_777_216.0) - 1.0
    }

    pub fn update_engine(&mut self, state: &EngineAudioState) {
        self.engine_target = *state;
    }

    pub fn trigger_event(&mut self, event: SoundEvent) {
        let slot = self.allocate_voice_slot();
        let (duration, gain, jitter_amt, pan_spread) = match event {
            SoundEvent::BlasterFire => (0.115, 0.36, 0.055, 0.28),
            SoundEvent::HeavyFire => (0.160, 0.44, 0.045, 0.25),
            SoundEvent::SniperFire => (0.245, 0.46, 0.025, 0.14),
            SoundEvent::Explosion => (0.740, 0.64, 0.090, 0.36),
            SoundEvent::HitConfirm => (0.068, 0.34, 0.015, 0.05),
            SoundEvent::CaptureTick => (0.095, 0.28, 0.005, 0.08),
            SoundEvent::CaptureComplete => (0.560, 0.42, 0.0, 0.0),
            SoundEvent::ShipBoard => (0.360, 0.42, 0.0, 0.0),
            SoundEvent::MissileLaunch => (0.460, 0.48, 0.035, 0.22),
            SoundEvent::ShieldHit => (0.215, 0.42, 0.060, 0.30),
            SoundEvent::ReentryWhoosh => (0.680, 0.45, 0.040, 0.20),
            SoundEvent::Victory => (1.350, 0.46, 0.0, 0.0),
            SoundEvent::Defeat => (1.350, 0.46, 0.0, 0.0),
        };

        let pitch_mul = 1.0 + self.next_noise() * jitter_amt;
        let pan = self.next_noise() * pan_spread;

        self.voices[slot] = Voice {
            active: true,
            event,
            age: 0.0,
            duration,
            phase_a: 0.0,
            phase_b: 0.0,
            phase_c: 0.0,
            lp_state: 0.0,
            bp_state: 0.0,
            pitch_mul,
            pan,
            gain,
        };
    }

    pub fn active_voice_count(&self) -> usize {
        self.voices.iter().filter(|v| v.active).count()
    }

    fn allocate_voice_slot(&self) -> usize {
        for (i, v) in self.voices.iter().enumerate() {
            if !v.active {
                return i;
            }
        }
        // Voice pool full: steal the voice farthest along its envelope lifecycle
        let mut best_idx = 0usize;
        let mut best_progress = -1.0f32;
        for (i, v) in self.voices.iter().enumerate() {
            let progress = v.age / v.duration.max(1e-4);
            if progress > best_progress {
                best_progress = progress;
                best_idx = i;
            }
        }
        best_idx
    }

    /// Synthesizes interleaved stereo float32 frames (`[L0, R0, L1, R1, ...]`) in-place.
    /// Strictly zero heap allocations; every output sample is finite and clamped in `[-1.0, 1.0]`.
    pub fn render_block(&mut self, out_interleaved: &mut [f32]) {
        let frames = out_interleaved.len() / 2;

        let target_ship_mix = if self.engine_target.in_ship { 1.0 } else { 0.0 };
        let target_throttle = clamp(self.engine_target.throttle, 0.0, 1.0);
        let target_speed = clamp(self.engine_target.speed, 0.0, 450.0);
        let target_boost = if self.engine_target.boosting && self.engine_target.in_ship {
            1.0
        } else {
            0.0
        };
        let target_air_density = 1.0 - smoothstep(1400.0, 3200.0, self.engine_target.altitude);
        let target_reentry = clamp(self.engine_target.reentry_intensity, 0.0, 1.0);
        let target_mute_gain = if self.engine_target.muted { 0.0 } else { 1.0 };

        for frame in 0..frames {
            // Smooth per-sample parameter slewing (no zippering or switching clicks)
            self.slew_ship_mix = lerp(self.slew_ship_mix, target_ship_mix, 0.0005);
            self.slew_throttle = lerp(self.slew_throttle, target_throttle, 0.0012);
            self.slew_speed = lerp(self.slew_speed, target_speed, 0.0008);
            self.slew_boost = lerp(self.slew_boost, target_boost, 0.0015);
            self.slew_air_density = lerp(self.slew_air_density, target_air_density, 0.0005);
            self.slew_reentry = lerp(self.slew_reentry, target_reentry, 0.0010);
            self.slew_mute_gain = lerp(self.slew_mute_gain, target_mute_gain, 0.0020);

            let (mut mix_l, mut mix_r) = self.step_continuous_engine_and_atmo();

            // Mix all active polyphonic one-shot SFX voices
            for vi in 0..MAX_VOICES {
                if !self.voices[vi].active {
                    continue;
                }
                let noise = self.next_noise();
                let sample = step_voice(&mut self.voices[vi], noise);
                let pan = self.voices[vi].pan;
                let gain_l = 0.707 * (1.0 - pan * 0.5);
                let gain_r = 0.707 * (1.0 + pan * 0.5);
                mix_l += sample * gain_l;
                mix_r += sample * gain_r;
            }

            // Apply master mute slew + gentle headroom + DC blocker + warm tanh soft limiter
            let scaled_l = mix_l * self.slew_mute_gain * 0.72;
            let scaled_r = mix_r * self.slew_mute_gain * 0.72;

            let dc_l = scaled_l - self.dc_prev_in_l + 0.995 * self.dc_prev_out_l;
            self.dc_prev_in_l = scaled_l;
            self.dc_prev_out_l = dc_l;

            let dc_r = scaled_r - self.dc_prev_in_r + 0.995 * self.dc_prev_out_r;
            self.dc_prev_in_r = scaled_r;
            self.dc_prev_out_r = dc_r;

            let out_l = clamp(dc_l.tanh(), -1.0, 1.0);
            let out_r = clamp(dc_r.tanh(), -1.0, 1.0);

            out_interleaved[frame * 2] = if out_l.is_finite() { out_l } else { 0.0 };
            out_interleaved[frame * 2 + 1] = if out_r.is_finite() { out_r } else { 0.0 };
        }
    }

    fn step_continuous_engine_and_atmo(&mut self) -> (f32, f32) {
        let mut l = 0.0f32;
        let mut r = 0.0f32;
        let white = self.next_noise();

        // 1. Starfighter ion turbine hum + afterburner noise
        if self.slew_ship_mix > 1e-4 {
            let base_freq =
                66.0 + self.slew_throttle * 78.0 + self.slew_speed * 0.20 + self.slew_boost * 44.0;
            self.eng_phase_l = wrap_phase(self.eng_phase_l + base_freq * INV_SAMPLE_RATE);
            self.eng_phase_r = wrap_phase(self.eng_phase_r + base_freq * 1.008 * INV_SAMPLE_RATE);
            self.eng_sub_phase =
                wrap_phase(self.eng_sub_phase + base_freq * 0.50 * INV_SAMPLE_RATE);
            let whine_freq = 390.0 + self.slew_throttle * 340.0 + self.slew_boost * 240.0;
            self.eng_whine_phase = wrap_phase(self.eng_whine_phase + whine_freq * INV_SAMPLE_RATE);

            // Detuned saw + triangle stereo turbine voice
            let saw_l = 2.0 * self.eng_phase_l - 1.0;
            let saw_r = 2.0 * self.eng_phase_r - 1.0;
            let tri_l = 4.0 * (self.eng_phase_l - 0.5).abs() - 1.0;
            let tri_r = 4.0 * (self.eng_phase_r - 0.5).abs() - 1.0;
            let sub = (self.eng_sub_phase * TAU).sin();
            let whine = (self.eng_whine_phase * TAU).sin() * (0.045 + 0.04 * self.slew_boost);

            let raw_l = saw_l * 0.45 + tri_l * 0.35 + sub * 0.45;
            let raw_r = saw_r * 0.45 + tri_r * 0.35 + sub * 0.45;

            // Dynamic low-pass cutoff opens sharply during throttle & boost
            let cutoff = 210.0 + self.slew_throttle * 420.0 + self.slew_boost * 720.0;
            let alpha = one_pole_alpha(cutoff);
            self.eng_lp_l += alpha * (raw_l - self.eng_lp_l);
            self.eng_lp_r += alpha * (raw_r - self.eng_lp_r);

            // Afterburner jet roar noise
            let ab_alpha = one_pole_alpha(520.0 + self.slew_boost * 1100.0);
            self.afterburner_lp += ab_alpha * (white - self.afterburner_lp);
            let ab_level = (0.05 + 0.14 * self.slew_throttle + 0.28 * self.slew_boost)
                * (0.55 + 0.45 * self.slew_air_density);
            let ab_noise = self.afterburner_lp * ab_level;

            let hum_level =
                (0.14 + 0.12 * self.slew_throttle + 0.08 * self.slew_boost) * self.slew_ship_mix;
            l += (self.eng_lp_l + whine) * hum_level + ab_noise * self.slew_ship_mix;
            r += (self.eng_lp_r + whine) * hum_level + ab_noise * self.slew_ship_mix;
        }

        // 2. Atmospheric slipstream wind rush (fades cleanly to zero in Low Orbit vacuum!)
        let speed_norm = clamp(self.slew_speed / 240.0, 0.0, 1.2);
        let wind_amt = self.slew_air_density * speed_norm * 0.18;
        if wind_amt > 1e-4 {
            let w_alpha = one_pole_alpha(380.0 + speed_norm * 900.0);
            self.wind_lp += w_alpha * (white - self.wind_lp);
            let hp_alpha = one_pole_alpha(110.0);
            self.wind_hp += hp_alpha * (self.wind_lp - self.wind_hp);
            let band = self.wind_lp - self.wind_hp;
            l += band * wind_amt;
            r += band * wind_amt * 0.94;
        }

        // 3. Fiery atmospheric re-entry plasma roar & hull shake rumble
        if self.slew_reentry > 1e-4 {
            self.reentry_rumble_phase = wrap_phase(
                self.reentry_rumble_phase + (48.0 + 18.0 * self.slew_reentry) * INV_SAMPLE_RATE,
            );
            let lp_a = one_pole_alpha(650.0 + self.slew_reentry * 1350.0);
            self.reentry_lp += lp_a * (white - self.reentry_lp);
            let hp_a = one_pole_alpha(150.0);
            self.reentry_bp += hp_a * (self.reentry_lp - self.reentry_bp);
            let plasma_roar = (self.reentry_lp - self.reentry_bp) * 1.45;
            let cabin_rumble = (self.reentry_rumble_phase * TAU).sin() * 0.35;
            let amt = self.slew_reentry * 0.44;
            l += (plasma_roar + cabin_rumble) * amt;
            r += (plasma_roar * 0.92 - cabin_rumble * 0.85) * amt;
        }

        (l, r)
    }
}

/// Synthesizes one mono sample for an active polyphonic voice and advances its state.
fn step_voice(v: &mut Voice, noise: f32) -> f32 {
    let t = v.age;
    let dur = v.duration.max(1e-4);
    let progress = clamp(t / dur, 0.0, 1.0);
    v.age += INV_SAMPLE_RATE;
    if v.age >= dur {
        v.active = false;
        return 0.0;
    }

    let raw = match v.event {
        SoundEvent::BlasterFire => {
            // Iconic exponential sci-fi blaster pew: 1950 Hz -> 220 Hz + FM bite + crisp snap
            let freq = (220.0 + 1730.0 * (-t * 29.0).exp()) * v.pitch_mul;
            v.phase_a = wrap_phase(v.phase_a + freq * INV_SAMPLE_RATE);
            v.phase_b = wrap_phase(v.phase_b + freq * 2.02 * INV_SAMPLE_RATE);
            let fm = (v.phase_b * TAU).sin() * (1.8 * (-t * 36.0).exp());
            let body = (v.phase_a * TAU + fm).sin();
            let tri = 4.0 * (v.phase_a - 0.5).abs() - 1.0;
            let snap = noise * (-t * 140.0).exp() * 0.55;
            let env = fast_attack(t, 0.002) * (-t * 22.0).exp() * (1.0 - progress * progress);
            (body * 0.65 + tri * 0.35 + snap) * env
        }
        SoundEvent::HeavyFire => {
            // Punchy heavy rotary cannon blast: 820 Hz -> 90 Hz + sub thump + saturated bark
            let freq = (90.0 + 730.0 * (-t * 21.0).exp()) * v.pitch_mul;
            v.phase_a = wrap_phase(v.phase_a + freq * INV_SAMPLE_RATE);
            v.phase_b = wrap_phase(v.phase_b + freq * 0.5 * INV_SAMPLE_RATE);
            let sq = ((v.phase_a * TAU).sin() * 2.4).tanh();
            let sub = (v.phase_b * TAU).sin();
            let lp_a = one_pole_alpha(1400.0 * (1.0 - 0.7 * progress));
            v.lp_state += lp_a * (noise - v.lp_state);
            let punch = v.lp_state * (-t * 34.0).exp() * 0.75;
            let env = fast_attack(t, 0.002) * (-t * 15.0).exp() * (1.0 - progress);
            (sq * 0.55 + sub * 0.45 + punch) * env
        }
        SoundEvent::SniperFire => {
            // High-velocity rail-blaster crack: 3100 -> 160 Hz + resonant metallic ring
            let freq = (160.0 + 2940.0 * (-t * 38.0).exp()) * v.pitch_mul;
            v.phase_a = wrap_phase(v.phase_a + freq * INV_SAMPLE_RATE);
            v.phase_b = wrap_phase(v.phase_b + 1080.0 * v.pitch_mul * INV_SAMPLE_RATE);
            v.phase_c = wrap_phase(v.phase_c + 1620.0 * v.pitch_mul * INV_SAMPLE_RATE);
            let crack = noise * (-t * 95.0).exp() * 0.95;
            let sweep = (v.phase_a * TAU).sin() * (-t * 24.0).exp() * 0.75;
            let ring = ((v.phase_b * TAU).sin() * 0.55 + (v.phase_c * TAU).sin() * 0.45)
                * (-t * 13.0).exp()
                * 0.42;
            (crack + sweep + ring) * fast_attack(t, 0.001) * (1.0 - progress)
        }
        SoundEvent::Explosion => {
            // Seismic detonation: sub drop 112 -> 24 Hz + sweeping low-pass rumble + crackle
            let sub_freq = (24.0 + 88.0 * (-t * 7.5).exp()) * v.pitch_mul;
            v.phase_a = wrap_phase(v.phase_a + sub_freq * INV_SAMPLE_RATE);
            let sub = (v.phase_a * TAU).sin() * (-t * 4.2).exp() * 0.85;

            let cutoff = 130.0 + 2500.0 * (-t * 6.0).exp();
            let alpha = one_pole_alpha(cutoff);
            v.lp_state += alpha * (noise - v.lp_state);
            v.bp_state += alpha * (v.lp_state - v.bp_state); // 2-pole smooth rumble

            let crackle = noise * (-t * 48.0).exp() * 0.65;
            let rumble = v.bp_state * 2.1 * (-t * 3.1).exp();
            let env = fast_attack(t, 0.003) * (1.0 - progress * progress);
            (sub + rumble + crackle) * env
        }
        SoundEvent::HitConfirm => {
            // Crisp dual-step metallic Battlefront hit tick
            let freq = if progress < 0.42 { 1820.0 } else { 2460.0 } * v.pitch_mul;
            v.phase_a = wrap_phase(v.phase_a + freq * INV_SAMPLE_RATE);
            v.phase_b = wrap_phase(v.phase_b + freq * 1.5 * INV_SAMPLE_RATE);
            let tone = (v.phase_a * TAU).sin() * 0.75 + (v.phase_b * TAU).sin() * 0.25;
            let env = fast_attack(t, 0.0015) * (-t * 42.0).exp();
            tone * env
        }
        SoundEvent::CaptureTick => {
            // Holographic capture chime pulse
            let freq = 660.0 * v.pitch_mul;
            v.phase_a = wrap_phase(v.phase_a + freq * INV_SAMPLE_RATE);
            v.phase_b = wrap_phase(v.phase_b + freq * 1.5 * INV_SAMPLE_RATE);
            let env = fast_attack(t, 0.004) * (-t * 26.0).exp();
            ((v.phase_a * TAU).sin() * 0.7 + (v.phase_b * TAU).sin() * 0.3) * env
        }
        SoundEvent::CaptureComplete => {
            // Triumphant 4-note ascending sci-fi harmonic arpeggio (C5-E5-G5-C6)
            let notes = [523.25f32, 659.25, 783.99, 1046.50];
            let step = ((progress * 4.0) as usize).min(3);
            let step_t = t - (step as f32) * (dur * 0.25);
            let f = notes[step];
            v.phase_a = wrap_phase(v.phase_a + f * INV_SAMPLE_RATE);
            v.phase_b = wrap_phase(v.phase_b + f * 0.5 * INV_SAMPLE_RATE);
            let note_env = fast_attack(step_t.max(0.0), 0.006) * (-step_t.max(0.0) * 8.5).exp();
            let tail_env = 1.0 - smoothstep(0.75, 1.0, progress);
            ((v.phase_a * TAU).sin() * 0.65 + (v.phase_b * TAU).sin() * 0.35) * note_env * tail_env
        }
        SoundEvent::ShipBoard => {
            // Cockpit canopy seal + turbine spool-up + dual electronic ready chime
            let spool_f = lerp(135.0, 420.0, progress * progress);
            v.phase_a = wrap_phase(v.phase_a + spool_f * INV_SAMPLE_RATE);
            let chime_f = if progress < 0.5 { 880.0 } else { 1320.0 };
            v.phase_b = wrap_phase(v.phase_b + chime_f * INV_SAMPLE_RATE);
            let turbine = (2.0 * v.phase_a - 1.0) * 0.45;
            let lp_a = one_pole_alpha(480.0 + progress * 900.0);
            v.lp_state += lp_a * (turbine - v.lp_state);
            let chime = (v.phase_b * TAU).sin() * (-((t - 0.14).abs()) * 22.0).exp() * 0.45;
            let env = fast_attack(t, 0.015) * (1.0 - smoothstep(0.72, 1.0, progress));
            (v.lp_state + chime) * env
        }
        SoundEvent::MissileLaunch => {
            // Brief target lock ping followed by fiery swept bandpass rocket ignition roar
            v.phase_a = wrap_phase(v.phase_a + 1480.0 * v.pitch_mul * INV_SAMPLE_RATE);
            let lock_ping = (v.phase_a * TAU).sin() * (-t * 55.0).exp() * 0.45;

            let center = 480.0 + 2100.0 * (progress * core::f32::consts::PI).sin();
            let lp_a = one_pole_alpha(center);
            v.lp_state += lp_a * (noise - v.lp_state);
            let hp_a = one_pole_alpha(180.0);
            v.bp_state += hp_a * (v.lp_state - v.bp_state);
            let whoosh = (v.lp_state - v.bp_state) * 1.9 * fast_attack(t, 0.018) * (1.0 - progress);
            lock_ping + whoosh
        }
        SoundEvent::ShieldHit => {
            // Electric deflector shield ring-mod buzz + descending energy zap
            let carrier = (420.0 + 360.0 * (-t * 14.0).exp()) * v.pitch_mul;
            v.phase_a = wrap_phase(v.phase_a + carrier * INV_SAMPLE_RATE);
            v.phase_b = wrap_phase(v.phase_b + 73.0 * INV_SAMPLE_RATE);
            let ring_mod = (v.phase_a * TAU).sin() * (v.phase_b * TAU).sin();
            let lp_a = one_pole_alpha(2400.0 * (1.0 - 0.75 * progress));
            v.lp_state += lp_a * (noise - v.lp_state);
            let crackle = v.lp_state * 0.65;
            let env = fast_attack(t, 0.002) * (-t * 11.0).exp() * (1.0 - progress);
            (ring_mod * 0.85 + crackle) * env
        }
        SoundEvent::ReentryWhoosh => {
            // Sweeping atmospheric plasma wind swell
            let sweep = (progress * core::f32::consts::PI).sin();
            let lp_a = one_pole_alpha(300.0 + 1300.0 * sweep);
            v.lp_state += lp_a * (noise - v.lp_state);
            let hp_a = one_pole_alpha(120.0);
            v.bp_state += hp_a * (v.lp_state - v.bp_state);
            v.phase_a = wrap_phase(v.phase_a + 58.0 * INV_SAMPLE_RATE);
            let sub = (v.phase_a * TAU).sin() * 0.25;
            ((v.lp_state - v.bp_state) * 1.8 + sub) * sweep
        }
        SoundEvent::Victory => {
            // Triumphant warm brass-like major fanfare chord (C4 - G4 - C5/E5)
            let f1 = 261.63; // C4
            let f2 = 392.00; // G4
            let f3 = if progress < 0.35 { 523.25 } else { 659.25 }; // C5 -> E5 lift!
            v.phase_a = wrap_phase(v.phase_a + f1 * INV_SAMPLE_RATE);
            v.phase_b = wrap_phase(v.phase_b + f2 * INV_SAMPLE_RATE);
            v.phase_c = wrap_phase(v.phase_c + f3 * INV_SAMPLE_RATE);
            let brass = ((2.0 * v.phase_a - 1.0)
                + (2.0 * v.phase_b - 1.0) * 0.85
                + (2.0 * v.phase_c - 1.0) * 0.75)
                * 0.38;
            let lp_a = one_pole_alpha(650.0 + 950.0 * smoothstep(0.0, 0.35, progress));
            v.lp_state += lp_a * (brass - v.lp_state);
            let env = fast_attack(t, 0.06) * (1.0 - smoothstep(0.68, 1.0, progress));
            v.lp_state * env * 1.4
        }
        SoundEvent::Defeat => {
            // Somber descending minor brass cadence (D4 -> C4 -> A3 over low D3 drone)
            let lead_f = if progress < 0.33 {
                293.66 // D4
            } else if progress < 0.66 {
                261.63 // C4
            } else {
                220.00 // A3
            };
            v.phase_a = wrap_phase(v.phase_a + lead_f * INV_SAMPLE_RATE);
            v.phase_b = wrap_phase(v.phase_b + 146.83 * INV_SAMPLE_RATE); // D3 pedal
            v.phase_c = wrap_phase(v.phase_c + 174.61 * INV_SAMPLE_RATE); // F3 minor third
            let raw_brass = ((2.0 * v.phase_a - 1.0) * 0.55
                + (2.0 * v.phase_b - 1.0) * 0.45
                + (v.phase_c * TAU).sin() * 0.35)
                * 0.55;
            let lp_a = one_pole_alpha(520.0 - 220.0 * progress);
            v.lp_state += lp_a * (raw_brass - v.lp_state);
            let env = fast_attack(t, 0.08) * (1.0 - smoothstep(0.70, 1.0, progress));
            v.lp_state * env * 1.35
        }
    };

    raw * v.gain
}

#[inline]
fn wrap_phase(p: f32) -> f32 {
    if p >= 1.0 { p - p.floor() } else { p }
}

#[inline]
fn fast_attack(t: f32, attack_sec: f32) -> f32 {
    if t < attack_sec { t / attack_sec } else { 1.0 }
}

#[inline]
fn one_pole_alpha(cutoff_hz: f32) -> f32 {
    let c = clamp(cutoff_hz, 20.0, SAMPLE_RATE * 0.42);
    let rc = 1.0 / (TAU * c);
    let dt = INV_SAMPLE_RATE;
    dt / (rc + dt)
}
