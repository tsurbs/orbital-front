use crate::math::{PI, TAU, lerp};
use crate::types::{AudioCue, EngineAudioState, SoundEvent};

pub const SAMPLE_RATE: f32 = 44_100.0;
pub const INV_SAMPLE_RATE: f32 = 1.0 / SAMPLE_RATE;
pub const MAX_VOICES: usize = 24;

const EVENT_COUNT: usize = 17;
const REVERB_LEN: usize = 1024;
const REVERB_MASK: usize = REVERB_LEN - 1;
const FADE_OUT_SEC: f32 = 0.003;
const DECLICK_DECAY: f32 = 0.9925; // ~3 ms smooth exponential decay
const INV_128: f32 = 1.0 / 128.0;
const INV_255: f32 = 1.0 / 255.0;

// Osc-A synthesis modes (`VoicePatch::modes` bits 0..2)
const OA_OFF: u8 = 0;
const OA_SAW_SVF: u8 = 1; // PolyBLEP saw into SVF (Blaster, Heavy, ShipBoard spool)
const OA_SIN_DRY: u8 = 2; // Pitch-swept sine into dry (Sniper rail, Explosion sub, Missile pop, Reentry sub)
const OA_SHIELD_FM: u8 = 3; // Harmonic FM fifth/octave shimmer (ShieldHit 440/660 Hz mod 220 Hz)

// SVF cutoff modulation modes (`VoicePatch::modes` bits 2..4)
const FC_EXP: u8 = 0 << 2; // Exponential sweep fc0 -> fc1 at svf_rate
const FC_TRACK_A: u8 = 1 << 2; // Track osc A freq * 1.15 (Blaster woody resonant chirp)
const FC_SWELL: u8 = 2 << 2; // Smooth sin(pi*progress) bell sweep (Missile, Reentry, Victory)
const FC_LERP: u8 = 3 << 2; // Linear sweep / static (ShipBoard, Defeat, HitConfirm, CaptureComplete)

// Master voice envelope modes (`VoicePatch::modes` bits 4..6)
const ENV_AD: u8 = 0 << 4; // att * exp(-t * env_dec) * tail
const ENV_TAIL: u8 = 1 << 4; // tail (chimes, pads, ShipBoard)
const ENV_SWELL2: u8 = 2 << 4; // sin(pi*progress)^2 (ReentryWhoosh)
const ENV_ONE: u8 = 3 << 4; // 1.0 (MissileLaunch, Victory, Defeat)

// Special routing flags (`VoicePatch::modes` bits 6..8)
const FLAG_NOTES_SVF: u8 = 1 << 6; // Route polyphonic notes through SVF
const FLAG_EXTRA: u8 = 1 << 7; // Missile delayed pop/whoosh env or Explosion debris crackle

/// Compact 28-byte parametric patch + mix rules for each `SoundEvent`.
#[derive(Clone, Copy)]
struct VoicePatch {
    dur_10ms: u8, // duration = dur_10ms * 10 ms
    cd_5ms: u8,   // cooldown = cd_5ms * 5 ms
    gain_u8: u8,
    jitter_u8: u8, // pitch_jitter = jitter_u8 / 1000.0
    pan_u8: u8,    // pan_spread = pan_u8 / 255.0
    /// `[7] = is_ui`, `[6..4] = priority (1..4)`, `[3..0] = max_concurrent (1..5)`.
    mix_flags: u8,
    /// `[7..3] = start in ALL_NOTES`, `[2..0] = note count`.
    notes: u8,
    /// Packed synthesis routing flags (`OA_* | FC_* | ENV_* | FLAG_*`).
    modes: u8,

    // Osc A & Osc B frequencies in 10 Hz units (up to 2550 Hz)
    a_f0: u8,
    a_f1: u8,
    a_rate: u8,
    a_gain: u8, // /255
    b_f0: u8,
    b_f1: u8,
    b_rate: u8,
    b_gain: u8, // /255

    // Noise snap, SVF pink feed & resonant 2-pole SVF (cutoffs in 20 Hz units)
    snap_rate: u8,
    snap_gain: u8, // /255
    pink_gain: u8, // /128
    pink_rate: u8,
    fc0_20: u8,
    fc1_20: u8,
    svf_rate: u8,
    svf_q_x10: u8,
    lp_w: u8, // /128
    bp_w: u8, // /128
    svf_dec: u8,
    env_dec: u8,
}

const fn mfl(max_conc: u8, prio: u8, is_ui: bool) -> u8 {
    ((is_ui as u8) << 7) | ((prio & 0x7) << 4) | (max_conc & 0xF)
}

const fn nr(start: u8, len: u8) -> u8 {
    ((start & 0x1F) << 3) | (len & 0x7)
}

const PATCHES: [VoicePatch; EVENT_COUNT] = [
    // 0: BlasterFire (130 ms, 30 ms cooldown, max 5, prio 1)
    VoicePatch {
        dur_10ms: 13,
        cd_5ms: 6,
        gain_u8: 145,
        jitter_u8: 40,
        pan_u8: 71,
        mix_flags: mfl(5, 1, false),
        notes: 0,
        modes: OA_SAW_SVF | FC_TRACK_A | ENV_AD,
        a_f0: 210,
        a_f1: 26,
        a_rate: 32,
        a_gain: 255,
        b_f0: 28,
        b_f1: 10,
        b_rate: 28,
        b_gain: 122,
        snap_rate: 170,
        snap_gain: 107,
        pink_gain: 0,
        pink_rate: 0,
        fc0_20: 120,
        fc1_20: 15,
        svf_rate: 0,
        svf_q_x10: 25,
        lp_w: 45,
        bp_w: 77,
        svf_dec: 0,
        env_dec: 16,
    },
    // 1: HeavyFire (180 ms, 35 ms cooldown, max 4, prio 1)
    VoicePatch {
        dur_10ms: 18,
        cd_5ms: 7,
        gain_u8: 196,
        jitter_u8: 35,
        pan_u8: 64,
        mix_flags: mfl(4, 1, false),
        notes: 0,
        modes: OA_SAW_SVF | FC_EXP | ENV_AD,
        a_f0: 24,
        a_f1: 4,
        a_rate: 20,
        a_gain: 166,
        b_f0: 48,
        b_f1: 8,
        b_rate: 20,
        b_gain: 166,
        snap_rate: 0,
        snap_gain: 0,
        pink_gain: 115,
        pink_rate: 24,
        fc0_20: 90,
        fc1_20: 15,
        svf_rate: 16,
        svf_q_x10: 14,
        lp_w: 109,
        bp_w: 0,
        svf_dec: 0,
        env_dec: 12,
    },
    // 2: SniperFire (280 ms, 45 ms cooldown, max 3, prio 2)
    VoicePatch {
        dur_10ms: 28,
        cd_5ms: 9,
        gain_u8: 188,
        jitter_u8: 25,
        pan_u8: 41,
        mix_flags: mfl(3, 2, false),
        notes: 0,
        modes: OA_SIN_DRY | FC_EXP | ENV_AD,
        a_f0: 255,
        a_f1: 14,
        a_rate: 28,
        a_gain: 199,
        b_f0: 88,
        b_f1: 0,
        b_rate: 0,
        b_gain: 255,
        snap_rate: 105,
        snap_gain: 122,
        pink_gain: 70,
        pink_rate: 105,
        fc0_20: 168,
        fc1_20: 48,
        svf_rate: 14,
        svf_q_x10: 26,
        lp_w: 0,
        bp_w: 72,
        svf_dec: 10,
        env_dec: 0,
    },
    // 3: Explosion (850 ms, 55 ms cooldown, max 4, prio 2)
    VoicePatch {
        dur_10ms: 85,
        cd_5ms: 11,
        gain_u8: 199,
        jitter_u8: 75,
        pan_u8: 92,
        mix_flags: mfl(4, 2, false),
        notes: 0,
        modes: OA_SIN_DRY | FC_EXP | ENV_AD | FLAG_EXTRA,
        a_f0: 10,
        a_f1: 3,
        a_rate: 5,
        a_gain: 219,
        b_f0: 0,
        b_f1: 0,
        b_rate: 0,
        b_gain: 0,
        snap_rate: 95,
        snap_gain: 242,
        pink_gain: 218,
        pink_rate: 0,
        fc0_20: 95,
        fc1_20: 6,
        svf_rate: 5,
        svf_q_x10: 14,
        lp_w: 122,
        bp_w: 23,
        svf_dec: 3,
        env_dec: 0,
    },
    // 4: HitConfirm (70 ms, 45 ms cooldown, max 2, prio 3, UI)
    VoicePatch {
        dur_10ms: 7,
        cd_5ms: 9,
        gain_u8: 158,
        jitter_u8: 8,
        pan_u8: 10,
        mix_flags: mfl(2, 3, true),
        notes: nr(0, 2),
        modes: OA_OFF | FC_LERP | ENV_TAIL,
        a_f0: 0,
        a_f1: 0,
        a_rate: 0,
        a_gain: 0,
        b_f0: 0,
        b_f1: 0,
        b_rate: 0,
        b_gain: 0,
        snap_rate: 0,
        snap_gain: 0,
        pink_gain: 128,
        pink_rate: 160,
        fc0_20: 90,
        fc1_20: 90,
        svf_rate: 0,
        svf_q_x10: 30,
        lp_w: 0,
        bp_w: 41,
        svf_dec: 0,
        env_dec: 0,
    },
    // 5: CaptureTick (120 ms, 120 ms cooldown, max 1, prio 1, UI)
    VoicePatch {
        dur_10ms: 12,
        cd_5ms: 24,
        gain_u8: 142,
        jitter_u8: 5,
        pan_u8: 15,
        mix_flags: mfl(1, 1, true),
        notes: nr(2, 2),
        modes: OA_OFF | FC_LERP | ENV_TAIL,
        a_f0: 0,
        a_f1: 0,
        a_rate: 0,
        a_gain: 0,
        b_f0: 0,
        b_f1: 0,
        b_rate: 0,
        b_gain: 0,
        snap_rate: 0,
        snap_gain: 0,
        pink_gain: 0,
        pink_rate: 0,
        fc0_20: 50,
        fc1_20: 50,
        svf_rate: 0,
        svf_q_x10: 8,
        lp_w: 0,
        bp_w: 0,
        svf_dec: 0,
        env_dec: 0,
    },
    // 6: CaptureComplete (620 ms, 150 ms cooldown, max 1, prio 4, UI)
    VoicePatch {
        dur_10ms: 62,
        cd_5ms: 30,
        gain_u8: 196,
        jitter_u8: 0,
        pan_u8: 0,
        mix_flags: mfl(1, 4, true),
        notes: nr(4, 5),
        modes: OA_OFF | FC_LERP | ENV_TAIL | FLAG_NOTES_SVF,
        a_f0: 0,
        a_f1: 0,
        a_rate: 0,
        a_gain: 0,
        b_f0: 0,
        b_f1: 0,
        b_rate: 0,
        b_gain: 0,
        snap_rate: 0,
        snap_gain: 0,
        pink_gain: 0,
        pink_rate: 0,
        fc0_20: 180,
        fc1_20: 180,
        svf_rate: 0,
        svf_q_x10: 9,
        lp_w: 128,
        bp_w: 0,
        svf_dec: 0,
        env_dec: 0,
    },
    // 7: ShipBoard (420 ms, 120 ms cooldown, max 1, prio 3, UI)
    VoicePatch {
        dur_10ms: 42,
        cd_5ms: 24,
        gain_u8: 156,
        jitter_u8: 0,
        pan_u8: 0,
        mix_flags: mfl(1, 3, true),
        notes: nr(9, 2),
        modes: OA_SAW_SVF | FC_LERP | ENV_TAIL,
        a_f0: 11,
        a_f1: 36,
        a_rate: 0,
        a_gain: 255,
        b_f0: 15,
        b_f1: 5,
        b_rate: 28,
        b_gain: 184,
        snap_rate: 0,
        snap_gain: 0,
        pink_gain: 0,
        pink_rate: 0,
        fc0_20: 14,
        fc1_20: 63,
        svf_rate: 0,
        svf_q_x10: 13,
        lp_w: 69,
        bp_w: 0,
        svf_dec: 0,
        env_dec: 0,
    },
    // 8: MissileLaunch (500 ms, 55 ms cooldown, max 3, prio 2)
    VoicePatch {
        dur_10ms: 50,
        cd_5ms: 11,
        gain_u8: 158,
        jitter_u8: 30,
        pan_u8: 56,
        mix_flags: mfl(3, 2, false),
        notes: nr(11, 1),
        modes: OA_SIN_DRY | FC_SWELL | ENV_ONE | FLAG_EXTRA,
        a_f0: 18,
        a_f1: 6,
        a_rate: 30,
        a_gain: 166,
        b_f0: 0,
        b_f1: 0,
        b_rate: 0,
        b_gain: 0,
        snap_rate: 0,
        snap_gain: 0,
        pink_gain: 237,
        pink_rate: 0,
        fc0_20: 16,
        fc1_20: 88,
        svf_rate: 0,
        svf_q_x10: 18,
        lp_w: 0,
        bp_w: 118,
        svf_dec: 0,
        env_dec: 0,
    },
    // 9: ShieldHit (240 ms, 40 ms cooldown, max 3, prio 1)
    VoicePatch {
        dur_10ms: 24,
        cd_5ms: 8,
        gain_u8: 142,
        jitter_u8: 15,
        pan_u8: 77,
        mix_flags: mfl(3, 1, false),
        notes: 0,
        modes: OA_SHIELD_FM | FC_EXP | ENV_AD,
        a_f0: 44,
        a_f1: 44,
        a_rate: 11,
        a_gain: 199,
        b_f0: 0,
        b_f1: 0,
        b_rate: 0,
        b_gain: 0,
        snap_rate: 0,
        snap_gain: 0,
        pink_gain: 198,
        pink_rate: 0,
        fc0_20: 110,
        fc1_20: 28,
        svf_rate: 14,
        svf_q_x10: 23,
        lp_w: 0,
        bp_w: 87,
        svf_dec: 16,
        env_dec: 0,
    },
    // 10: ReentryWhoosh (750 ms, 160 ms cooldown, max 2, prio 2)
    VoicePatch {
        dur_10ms: 75,
        cd_5ms: 32,
        gain_u8: 158,
        jitter_u8: 35,
        pan_u8: 46,
        mix_flags: mfl(2, 2, false),
        notes: 0,
        modes: OA_SIN_DRY | FC_SWELL | ENV_SWELL2,
        a_f0: 5,
        a_f1: 4,
        a_rate: 0,
        a_gain: 92,
        b_f0: 0,
        b_f1: 0,
        b_rate: 0,
        b_gain: 0,
        snap_rate: 0,
        snap_gain: 0,
        pink_gain: 230,
        pink_rate: 0,
        fc0_20: 11,
        fc1_20: 58,
        svf_rate: 0,
        svf_q_x10: 16,
        lp_w: 44,
        bp_w: 118,
        svf_dec: 0,
        env_dec: 0,
    },
    // 11: Victory (1380 ms, 250 ms cooldown, max 1, prio 4, UI)
    VoicePatch {
        dur_10ms: 138,
        cd_5ms: 50,
        gain_u8: 178,
        jitter_u8: 0,
        pan_u8: 0,
        mix_flags: mfl(1, 4, true),
        notes: nr(12, 6),
        modes: OA_OFF | FC_SWELL | ENV_ONE | FLAG_NOTES_SVF,
        a_f0: 0,
        a_f1: 0,
        a_rate: 0,
        a_gain: 0,
        b_f0: 0,
        b_f1: 0,
        b_rate: 0,
        b_gain: 0,
        snap_rate: 0,
        snap_gain: 0,
        pink_gain: 0,
        pink_rate: 0,
        fc0_20: 21,
        fc1_20: 83,
        svf_rate: 0,
        svf_q_x10: 11,
        lp_w: 173,
        bp_w: 0,
        svf_dec: 0,
        env_dec: 0,
    },
    // 12: Defeat (1380 ms, 250 ms cooldown, max 1, prio 4, UI)
    VoicePatch {
        dur_10ms: 138,
        cd_5ms: 50,
        gain_u8: 208,
        jitter_u8: 0,
        pan_u8: 0,
        mix_flags: mfl(1, 4, true),
        notes: nr(18, 7),
        modes: OA_OFF | FC_LERP | ENV_ONE | FLAG_NOTES_SVF,
        a_f0: 0,
        a_f1: 0,
        a_rate: 0,
        a_gain: 0,
        b_f0: 0,
        b_f1: 0,
        b_rate: 0,
        b_gain: 0,
        snap_rate: 0,
        snap_gain: 0,
        pink_gain: 0,
        pink_rate: 0,
        fc0_20: 38,
        fc1_20: 13,
        svf_rate: 0,
        svf_q_x10: 10,
        lp_w: 173,
        bp_w: 0,
        svf_dec: 0,
        env_dec: 0,
    },
    // 13: Thunder (1280 ms rolling storm crack & deep sub-rumble, 200 ms cd, max 2, prio 2)
    VoicePatch {
        dur_10ms: 128,
        cd_5ms: 40,
        gain_u8: 186,
        jitter_u8: 60,
        pan_u8: 96,
        mix_flags: mfl(2, 2, false),
        notes: 0,
        modes: OA_SIN_DRY | FC_EXP | ENV_AD | FLAG_EXTRA,
        a_f0: 9,
        a_f1: 3,
        a_rate: 3,
        a_gain: 192,
        b_f0: 0,
        b_f1: 0,
        b_rate: 0,
        b_gain: 0,
        snap_rate: 55,
        snap_gain: 180,
        pink_gain: 224,
        pink_rate: 0,
        fc0_20: 62,
        fc1_20: 4,
        svf_rate: 3,
        svf_q_x10: 12,
        lp_w: 124,
        bp_w: 28,
        svf_dec: 2,
        env_dec: 0,
    },
    // 14: BlastDoor (380 ms pneumatic hiss + low hydraulic servo sweep, 140 ms cd, max 3, prio 1)
    VoicePatch {
        dur_10ms: 38,
        cd_5ms: 28,
        gain_u8: 124,
        jitter_u8: 35,
        pan_u8: 64,
        mix_flags: mfl(3, 1, false),
        notes: 0,
        modes: OA_SAW_SVF | FC_EXP | ENV_AD,
        a_f0: 26,
        a_f1: 14,
        a_rate: 7,
        a_gain: 112,
        b_f0: 0,
        b_f1: 0,
        b_rate: 0,
        b_gain: 0,
        snap_rate: 95,
        snap_gain: 78,
        pink_gain: 185,
        pink_rate: 6,
        fc0_20: 110,
        fc1_20: 24,
        svf_rate: 8,
        svf_q_x10: 18,
        lp_w: 36,
        bp_w: 118,
        svf_dec: 5,
        env_dec: 5,
    },
    // 15: ScatterFire (210 ms punchy CQC shotgun boom + crisp pellet crack, 40 ms cd, max 4, prio 2)
    VoicePatch {
        dur_10ms: 21,
        cd_5ms: 8,
        gain_u8: 205,
        jitter_u8: 45,
        pan_u8: 56,
        mix_flags: mfl(4, 2, false),
        notes: 0,
        modes: OA_SIN_DRY | FC_EXP | ENV_AD,
        a_f0: 32,
        a_f1: 6,
        a_rate: 22,
        a_gain: 215,
        b_f0: 110,
        b_f1: 18,
        b_rate: 30,
        b_gain: 96,
        snap_rate: 120,
        snap_gain: 200,
        pink_gain: 195,
        pink_rate: 14,
        fc0_20: 138,
        fc1_20: 16,
        svf_rate: 16,
        svf_q_x10: 16,
        lp_w: 92,
        bp_w: 58,
        svf_dec: 10,
        env_dec: 11,
    },
    // 16: WeaponSpool (140 ms rising rotary servo whirr, 65 ms cd, max 2, prio 1)
    VoicePatch {
        dur_10ms: 14,
        cd_5ms: 13,
        gain_u8: 138,
        jitter_u8: 15,
        pan_u8: 24,
        mix_flags: mfl(2, 1, false),
        notes: 0,
        modes: OA_SAW_SVF | FC_LERP | ENV_AD,
        a_f0: 30,
        a_f1: 78,
        a_rate: 14,
        a_gain: 210,
        b_f0: 60,
        b_f1: 156,
        b_rate: 14,
        b_gain: 120,
        snap_rate: 0,
        snap_gain: 0,
        pink_gain: 68,
        pink_rate: 12,
        fc0_20: 52,
        fc1_20: 118,
        svf_rate: 0,
        svf_q_x10: 22,
        lp_w: 58,
        bp_w: 84,
        svf_dec: 0,
        env_dec: 7,
    },
];

/// Unified 8-byte tonal note specification (warm bell chimes & detuned PolyBLEP brass).
#[derive(Clone, Copy)]
struct NoteSpec {
    onset_ms: u16,
    freq_x10: u16,
    param: u8,
    att_flags: u8,
    weight: u8,
}

impl NoteSpec {
    const fn chime(onset_ms: u16, freq_x10: u16, att_ms: u8, decay: u8, weight: u8) -> Self {
        Self {
            onset_ms,
            freq_x10,
            param: decay,
            att_flags: att_ms & 0x7F,
            weight,
        }
    }

    const fn brass(onset_ms: u16, dur_10ms: u8, freq_x10: u16, weight: u8) -> Self {
        Self {
            onset_ms,
            freq_x10,
            param: dur_10ms,
            att_flags: 0x80 | 75,
            weight,
        }
    }
}

const ALL_NOTES: [NoteSpec; 25] = [
    // 0..2: HitConfirm (D6 1174.7 Hz -> A6 1760 Hz smoothly crossfaded fifth;
    // stays crystalline & non-harsh across 0.90x..1.85x vitality/kill pitch scaling)
    NoteSpec::chime(0, 11747, 3, 62, 217),
    NoteSpec::chime(14, 17600, 3, 52, 242),
    // 2..4: CaptureTick (D5 + A5 warm holographic ping)
    NoteSpec::chime(0, 5873, 6, 22, 210),
    NoteSpec::chime(8, 8800, 8, 28, 90),
    // 4..9: CaptureComplete (D5-F5-A5-D6 ascending shimmer + warm D4 pad)
    NoteSpec::chime(0, 5873, 14, 5, 118),
    NoteSpec::chime(85, 6985, 14, 5, 118),
    NoteSpec::chime(170, 8800, 14, 5, 118),
    NoteSpec::chime(255, 11747, 14, 5, 118),
    NoteSpec::brass(0, 62, 2937, 82),
    // 9..11: ShipBoard (A4 -> D5 cockpit ready chime)
    NoteSpec::chime(110, 4400, 10, 11, 120),
    NoteSpec::chime(200, 5873, 10, 10, 142),
    // 11..12: MissileLaunch (A5 lock confirmed chirp)
    NoteSpec::chime(0, 8800, 3, 42, 154),
    // 12..18: Victory (D major cinematic detuned PolyBLEP brass fanfare)
    NoteSpec::brass(0, 138, 1468, 87),   // D3
    NoteSpec::brass(0, 138, 2200, 66),   // A3
    NoteSpec::brass(0, 72, 2937, 66),    // D4
    NoteSpec::brass(320, 106, 3700, 77), // F#4
    NoteSpec::brass(360, 102, 4400, 66), // A4
    NoteSpec::brass(460, 92, 5873, 56),  // D5
    // 18..25: Defeat (D minor -> Bb -> A noble descending brass cadence)
    NoteSpec::brass(0, 138, 1468, 92),  // D3 pedal
    NoteSpec::brass(0, 58, 2937, 71),   // D4 (Dm)
    NoteSpec::brass(0, 58, 3492, 61),   // F4 (Dm)
    NoteSpec::brass(420, 58, 2331, 71), // Bb3 (Bb)
    NoteSpec::brass(420, 58, 2937, 56), // D4 (Bb)
    NoteSpec::brass(820, 56, 2200, 82), // A3 (A)
    NoteSpec::brass(820, 56, 3296, 56), // E4 (A)
];

// -3 dB per concurrent overlapping voice of the same SoundEvent
const OVERLAP_ATTEN: [f32; 5] = [1.0, 0.708, 0.501, 0.355, 0.251];
const REVERB_TAPS: [[u16; 2]; 2] = [[613, 997], [521, 887]];

const SL_SHIP: usize = 0;
const SL_THROTTLE: usize = 1;
const SL_SPEED: usize = 2;
const SL_BOOST: usize = 3;
const SL_AIR: usize = 4;
const SL_SPACE: usize = 5;
const SL_REENTRY: usize = 6;
const SL_MUTE: usize = 7;
const SL_WWIND: usize = 8;
const SL_WRAIN: usize = 9;

const SLEW_RATES: [f32; 10] = [
    0.0005, 0.0012, 0.0008, 0.0015, 0.0005, 0.0005, 0.0010, 0.0020, 0.0005, 0.0005,
];

#[inline]
const fn event_index(event: SoundEvent) -> usize {
    match event {
        SoundEvent::BlasterFire => 0,
        SoundEvent::HeavyFire => 1,
        SoundEvent::SniperFire => 2,
        SoundEvent::Explosion => 3,
        SoundEvent::HitConfirm => 4,
        SoundEvent::CaptureTick => 5,
        SoundEvent::CaptureComplete => 6,
        SoundEvent::ShipBoard => 7,
        SoundEvent::MissileLaunch => 8,
        SoundEvent::ShieldHit => 9,
        SoundEvent::ReentryWhoosh => 10,
        SoundEvent::Victory => 11,
        SoundEvent::Defeat => 12,
        SoundEvent::Thunder => 13,
        SoundEvent::BlastDoor => 14,
        SoundEvent::ScatterFire => 15,
        SoundEvent::WeaponSpool => 16,
    }
}

/// Unconditionally stable 2-pole resonant State-Variable Filter (TPT bilinear form).
#[derive(Debug, Clone, Copy, Default)]
struct Svf {
    ic1eq: f32,
    ic2eq: f32,
}

impl Svf {
    /// Returns `(lp, bp)` for `input` at `(cutoff_hz, q)`.
    #[inline(never)]
    fn step(&mut self, input: f32, cutoff_hz: f32, q: f32) -> (f32, f32) {
        let fc = clip(cutoff_hz, 24.0, 18_000.0);
        let g = (PI * fc * INV_SAMPLE_RATE).tan();
        let k = 1.0 / clip(q, 0.5, 10.0);
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let v3 = input - self.ic2eq;
        let v1 = a1 * self.ic1eq + a2 * v3;
        let v2 = self.ic2eq + a2 * self.ic1eq + g * a2 * v3;
        self.ic1eq = 2.0 * v1 - self.ic1eq;
        self.ic2eq = 2.0 * v2 - self.ic2eq;
        (v2, v1)
    }
}

/// 3-stage Paul Kellet economy pink noise generator (`-3 dB/octave` at 44.1 kHz).
#[derive(Debug, Clone, Copy, Default)]
struct PinkNoise {
    b0: f32,
    b1: f32,
    b2: f32,
}

impl PinkNoise {
    #[inline(never)]
    fn step(&mut self, white: f32) -> f32 {
        self.b0 = 0.99765 * self.b0 + white * 0.099_046_0;
        self.b1 = 0.96300 * self.b1 + white * 0.296_516_4;
        self.b2 = 0.57000 * self.b2 + white * 1.052_691_3;
        (self.b0 + self.b1 + self.b2 + white * 0.1848) * 0.24
    }
}

#[derive(Debug, Clone, Copy)]
struct Voice {
    active: bool,
    event: SoundEvent,
    priority: u8,
    age: f32,
    duration: f32,
    fade_left: f32,
    phase_a: f32,
    phase_b: f32,
    svf: Svf,
    pitch_mul: f32,
    pan: f32,
    gain: f32,
    last_out: [f32; 2],
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            active: false,
            event: SoundEvent::BlasterFire,
            priority: 0,
            age: 0.0,
            duration: 0.0,
            fade_left: 0.0,
            phase_a: 0.0,
            phase_b: 0.0,
            svf: Svf::default(),
            pitch_mul: 0.0,
            pan: 0.0,
            gain: 0.0,
            last_out: [0.0; 2],
        }
    }
}

/// Zero-allocation 44.1 kHz stereo procedural sci-fi synthesizer & priority-aware mixer.
///
/// `#[repr(C)]` keeps hot scalar/filter fields within ARM64's 12-bit immediate offset
/// range (`< 4096 B`) ahead of `voices` and `reverb`.
#[repr(C)]
pub struct SynthState {
    slew: [f32; 10],
    eng_phase: [f32; 2],
    eng_sub_phase: f32,
    eng_whine_phase: f32,
    reentry_rumble_phase: f32,
    eng_svf: [Svf; 2],
    afterburner_svf: Svf,
    wind_svf: Svf,
    rain_svf: Svf,
    reentry_svf: Svf,
    hull_svf: [Svf; 2],
    pink: [PinkNoise; 2],
    reverb_damp: [f32; 2],
    declick: [f32; 2],
    comp_env: f32,
    dc_in: [f32; 2],
    dc_out: [f32; 2],
    sample_clock: u32,
    rng_state: u32,
    reverb_idx: usize,
    engine_target: EngineAudioState,
    last_trigger_sample: [u32; EVENT_COUNT],
    last_trigger_gain: [u8; EVENT_COUNT],
    last_trigger_pitch: [u8; EVENT_COUNT],

    voices: [Voice; MAX_VOICES],
    reverb: [[f32; 2]; REVERB_LEN],
}

impl Default for SynthState {
    fn default() -> Self {
        Self::new()
    }
}

impl SynthState {
    pub fn new() -> Self {
        Self {
            slew: [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            eng_phase: [0.0; 2],
            eng_sub_phase: 0.0,
            eng_whine_phase: 0.0,
            reentry_rumble_phase: 0.0,
            eng_svf: [Svf::default(); 2],
            afterburner_svf: Svf::default(),
            wind_svf: Svf::default(),
            rain_svf: Svf::default(),
            reentry_svf: Svf::default(),
            hull_svf: [Svf::default(); 2],
            pink: [PinkNoise::default(); 2],
            reverb_damp: [0.0; 2],
            declick: [0.0; 2],
            comp_env: 0.0,
            dc_in: [0.0; 2],
            dc_out: [0.0; 2],
            sample_clock: 100_000,
            rng_state: 0x6D2B_79F5,
            reverb_idx: 0,
            engine_target: EngineAudioState::default(),
            last_trigger_sample: [0; EVENT_COUNT],
            last_trigger_gain: [0; EVENT_COUNT],
            last_trigger_pitch: [0; EVENT_COUNT],
            voices: [Voice::default(); MAX_VOICES],
            reverb: [[0.0; 2]; REVERB_LEN],
        }
    }

    pub fn update_engine(&mut self, state: &EngineAudioState) {
        self.engine_target = *state;
    }

    pub fn trigger_event(&mut self, event: SoundEvent) {
        self.trigger_cue(AudioCue::ui(event));
    }

    #[inline(never)]
    pub fn trigger_cue(&mut self, cue: AudioCue) {
        if !cue.gain.is_finite() || cue.gain <= 0.015 {
            return;
        }
        let gain_scale = clip(cue.gain, 0.0, 1.0);
        let gain_u8 = (gain_scale * 255.0) as u8;
        let cue_pitch = if cue.pitch_mul.is_finite() {
            clip(cue.pitch_mul, 0.5, 2.2)
        } else {
            1.0
        };
        let pitch_u8 = (cue_pitch * 100.0) as u8;
        let event = cue.event;
        let idx = event_index(event);
        let patch = &PATCHES[idx];

        let in_cooldown = self
            .sample_clock
            .wrapping_sub(self.last_trigger_sample[idx])
            < u32::from(patch.cd_5ms) * 220;
        if in_cooldown
            && gain_u8 <= self.last_trigger_gain[idx].saturating_add(64)
            && pitch_u8 <= self.last_trigger_pitch[idx].saturating_add(15)
        {
            return;
        }

        let base_prio = (patch.mix_flags >> 4) & 0x7;
        let incoming_prio = if gain_scale < 0.25 { 0 } else { base_prio };
        let max_conc = usize::from(patch.mix_flags & 0xF);
        let mut same_count = 0usize;
        let mut loud_same = 0usize;
        let mut same_victim = usize::MAX;
        let mut same_victim_score = -1.0f32;
        let mut free_slot = usize::MAX;
        let mut victim_slot = usize::MAX;
        let mut victim_score = -1.0f32;

        for (i, v) in self.voices.iter().enumerate() {
            if !v.active {
                if free_slot == usize::MAX {
                    free_slot = i;
                }
                continue;
            }
            if v.event == event && v.fade_left <= 0.0 {
                same_count += 1;
                if v.priority >= incoming_prio {
                    loud_same += 1;
                }
                if v.priority <= incoming_prio {
                    let s_score = f32::from(8 - v.priority) * 4.0 + v.age / v.duration;
                    if s_score > same_victim_score {
                        same_victim_score = s_score;
                        same_victim = i;
                    }
                }
            }
            if v.priority <= incoming_prio {
                let score = (if v.fade_left > 0.0 { 16.0 } else { 0.0 })
                    + f32::from(8 - v.priority) * 2.0
                    + v.age / v.duration;
                if score > victim_score {
                    victim_score = score;
                    victim_slot = i;
                }
            }
        }

        let slot = if same_count >= max_conc {
            if same_victim == usize::MAX {
                return;
            }
            if free_slot != usize::MAX {
                if let Some(old) = self.voices.get_mut(same_victim) {
                    old.fade_left = FADE_OUT_SEC;
                }
                free_slot
            } else {
                same_victim
            }
        } else if free_slot != usize::MAX {
            free_slot
        } else {
            victim_slot
        };

        let Some(dst) = self.voices.get_mut(slot) else {
            return;
        };
        if dst.active {
            self.declick[0] += dst.last_out[0];
            self.declick[1] += dst.last_out[1];
        }

        let overlap = loud_same.min(4);
        let rng_pitch = next_noise(&mut self.rng_state);
        let rng_pan = next_noise(&mut self.rng_state);
        let spread = f32::from(patch.pan_u8) * INV_255;
        let cue_pan = if cue.pan.is_finite() { cue.pan } else { 0.0 };
        let pan = if cue_pan.abs() > 1e-4 {
            clip(cue_pan, -1.0, 1.0)
        } else if overlap > 0 && spread > 0.08 {
            let side = if (overlap & 1) == 1 { 1.0 } else { -1.0 };
            clip(
                side * (0.28 + 0.54 * rng_pan.abs()) * (spread + 0.15 * (overlap as f32)),
                -0.82,
                0.82,
            )
        } else {
            rng_pan * spread
        };

        self.last_trigger_sample[idx] = self.sample_clock;
        self.last_trigger_gain[idx] = gain_u8;
        self.last_trigger_pitch[idx] = pitch_u8;
        *dst = Voice {
            active: true,
            event,
            priority: incoming_prio,
            age: 0.0,
            duration: f32::from(patch.dur_10ms) * 0.01,
            fade_left: 0.0,
            phase_a: 0.0,
            phase_b: 0.0,
            svf: Svf::default(),
            pitch_mul: (1.0 + rng_pitch * (f32::from(patch.jitter_u8) * 0.001)) * cue_pitch,
            pan,
            gain: f32::from(patch.gain_u8) * INV_255 * OVERLAP_ATTEN[overlap] * gain_scale,
            last_out: [0.0; 2],
        };
    }

    pub fn active_voice_count(&self) -> usize {
        self.voices.iter().filter(|v| v.active).count()
    }

    #[cfg(test)]
    pub fn active_event_count(&self, event: SoundEvent) -> usize {
        self.voices
            .iter()
            .filter(|v| v.active && v.event == event && v.fade_left <= 0.0)
            .count()
    }

    /// Synthesizes interleaved stereo float32 frames (`[L0, R0, L1, R1, ...]`) in-place.
    /// Strictly zero heap allocations; every output sample is finite and clamped in `[-1.0, 1.0]`.
    #[inline(never)]
    pub fn render_block(&mut self, out_interleaved: &mut [f32]) {
        let shelter_mul = if self.engine_target.sheltered {
            0.35
        } else {
            1.0
        };
        let targets = [
            f32::from(self.engine_target.in_ship),
            clip(self.engine_target.throttle, 0.0, 1.0),
            clip(self.engine_target.speed, 0.0, 450.0),
            f32::from(self.engine_target.boosting && self.engine_target.in_ship),
            1.0 - smooth01((self.engine_target.altitude - 1400.0) * (1.0 / 1600.0)),
            smooth01((self.engine_target.altitude - 2200.0) * (1.0 / 1000.0)),
            clip(self.engine_target.reentry_intensity, 0.0, 1.0),
            f32::from(!self.engine_target.muted),
            clip(self.engine_target.weather_wind, 0.0, 1.0) * shelter_mul,
            clip(self.engine_target.rain_level, 0.0, 1.0) * shelter_mul,
        ];

        let (frames, _) = out_interleaved.as_chunks_mut::<2>();
        for dst in frames {
            self.sample_clock = self.sample_clock.wrapping_add(1);

            for ((s, &t), &r) in self.slew.iter_mut().zip(&targets).zip(&SLEW_RATES) {
                *s = lerp(*s, t, r);
            }

            let p_atmo = self.pink[0].step(next_noise(&mut self.rng_state));
            let p_sfx = self.pink[1].step(next_noise(&mut self.rng_state));
            let eng = self.step_continuous_engine_and_atmo(p_atmo);

            // Mix polyphonic one-shot voices into World SFX and Crisp UI buses
            let mut world = self.declick;
            self.declick[0] *= DECLICK_DECAY;
            self.declick[1] *= DECLICK_DECAY;
            let mut ui = [0.0f32; 2];

            for v in &mut self.voices {
                if !v.active {
                    continue;
                }
                let (sample, is_ui) = step_voice(v, next_noise(&mut self.rng_state), p_sfx);
                let s = sample * 0.707;
                let stereo = [s * (1.0 - v.pan * 0.5), s * (1.0 + v.pan * 0.5)];
                v.last_out = stereo;
                let bus = if is_ui { &mut ui } else { &mut world };
                bus[0] += stereo[0];
                bus[1] += stereo[1];
            }

            // Early-reflection stereo micro-reverb + Low Orbit cockpit hull LPF
            let idx = self.reverb_idx;
            let space = self.slew[SL_SPACE];
            let hull_fc = lerp(7600.0, 680.0, space);
            let mute = self.slew[SL_MUTE];
            let mut raw = [0.0f32; 2];
            for (ch, raw_ch) in raw.iter_mut().enumerate() {
                let taps = REVERB_TAPS[ch];
                let er = self.reverb[idx.wrapping_sub(usize::from(taps[0])) & REVERB_MASK][ch]
                    * 0.62
                    + self.reverb[idx.wrapping_sub(usize::from(taps[1])) & REVERB_MASK][ch ^ 1]
                        * 0.38;
                self.reverb_damp[ch] +=
                    0.36 * (world[ch] + ui[ch] * 0.12 + er * 0.22 - self.reverb_damp[ch]);
                self.reverb[idx][ch] = self.reverb_damp[ch];
                let mut w = world[ch] + er * 0.125;
                if space > 1e-3 {
                    let (h, _) = self.hull_svf[ch].step(w, hull_fc, 1.25);
                    w = lerp(w, h, space * 0.96);
                }
                *raw_ch = (w + ui[ch] + eng[ch]) * mute;
            }
            self.reverb_idx = (idx + 1) & REVERB_MASK;

            // Envelope-following stereo bus compressor + DC blocker + warm tanh ceiling
            let level = raw[0].abs().max(raw[1].abs());
            let env_c = if level > self.comp_env {
                0.006
            } else {
                0.00035
            };
            self.comp_env += env_c * (level - self.comp_env);
            let comp_gain = if self.comp_env > 0.52 {
                (0.52 + (self.comp_env - 0.52) / 3.5) / self.comp_env
            } else {
                1.0
            };

            for (ch, out_ch) in dst.iter_mut().enumerate() {
                let scaled = raw[ch] * comp_gain * 0.86;
                let dc = scaled - self.dc_in[ch] + 0.995 * self.dc_out[ch];
                self.dc_in[ch] = scaled;
                self.dc_out[ch] = dc;
                let out = dc.tanh();
                *out_ch = if out.is_finite() { out } else { 0.0 };
            }
        }
    }

    fn step_continuous_engine_and_atmo(&mut self, pink: f32) -> [f32; 2] {
        let mut out = [0.0f32; 2];
        let ship = self.slew[SL_SHIP];
        let thr = self.slew[SL_THROTTLE];
        let spd = self.slew[SL_SPEED];
        let bst = self.slew[SL_BOOST];
        let air = self.slew[SL_AIR];
        let ree = self.slew[SL_REENTRY];

        // 1. Starfighter twin-ion PolyBLEP turbine + warm pink afterburner jet
        if ship > 1e-4 {
            let base_f = 64.0 + thr * 74.0 + spd * 0.18 + bst * 42.0;
            let sub = osc_sin(&mut self.eng_sub_phase, base_f * 0.5);
            let whine = osc_sin(&mut self.eng_whine_phase, 340.0 + thr * 290.0 + bst * 210.0)
                * (0.030 + 0.028 * bst);
            let cutoff = 190.0 + thr * 380.0 + bst * 640.0;
            let (ab_lp, _) = self
                .afterburner_svf
                .step(pink * 1.35, 420.0 + bst * 1050.0, 1.05);
            let ab_jet = ab_lp * (0.05 + 0.13 * thr + 0.28 * bst) * (0.55 + 0.45 * air) * ship;
            let hum = (0.14 + 0.11 * thr + 0.07 * bst) * ship;
            for (ch, out_ch) in out.iter_mut().enumerate() {
                let saw = osc_saw(
                    &mut self.eng_phase[ch],
                    base_f * (1.0 + (ch as f32) * 0.007),
                );
                let (fl, _) = self.eng_svf[ch].step(saw * 0.55 + sub * 0.50, cutoff, 0.90);
                *out_ch += (fl + whine) * hum + ab_jet;
            }
        }

        // 2. Ground canyon breeze / storm gale + atmospheric slipstream (0 in Low Orbit)
        let wwind = self.slew[SL_WWIND];
        let wrain = self.slew[SL_WRAIN];
        let wind_scale = if ship < 0.5 { 0.0047 } else { 0.00092 };
        let wind_level = air * ((spd * wind_scale).min(0.24) + wwind * 0.20).min(0.32);
        if wind_level > 1e-4 {
            let fc = 220.0 + (spd * 3.0).min(780.0) + wwind * 310.0;
            let (_, wind_bp) = self.wind_svf.step(pink * 1.6, fc, 1.05 + wwind * 0.45);
            out[0] += wind_bp * wind_level;
            out[1] += wind_bp * wind_level * 0.92;
        }
        // 2b. Soft high-band rain patter bed (muffled automatically when sheltered indoors)
        if wrain > 1e-4 && air > 1e-4 {
            let (_, rain_bp) = self
                .rain_svf
                .step(pink * 1.5, 2200.0 + wrain * 1200.0, 0.72);
            let r_amt = wrain * air * 0.14;
            out[0] += rain_bp * r_amt;
            out[1] += rain_bp * r_amt * 0.94;
        }

        // 3. Fiery atmospheric re-entry plasma bow-shock & stereo hull rumble
        if ree > 1e-4 {
            let rumble = osc_sin(&mut self.reentry_rumble_phase, 46.0 + 18.0 * ree) * 0.34;
            let (r_lp, r_bp) = self.reentry_svf.step(pink * 1.8, 340.0 + ree * 960.0, 1.45);
            let plasma = r_bp * 0.90 + r_lp * 0.35;
            let amt = ree * 0.46;
            out[0] += (plasma + rumble) * amt;
            out[1] += (plasma * 0.92 - rumble * 0.82) * amt;
        }

        out
    }
}

/// Unified table-driven voice synthesizer covering all 13 `SoundEvent`s cleanly.
/// Returns `(mono_sample, is_ui)`.
#[inline(never)]
fn step_voice(v: &mut Voice, white: f32, pink: f32) -> (f32, bool) {
    let p = &PATCHES[event_index(v.event)];
    let is_ui = (p.mix_flags & 0x80) != 0;
    let t = v.age;
    let progress = clip(t / v.duration, 0.0, 1.0);
    v.age += INV_SAMPLE_RATE;
    if v.age >= v.duration {
        v.active = false;
        return (0.0, is_ui);
    }

    let mut fade_gain = 1.0f32;
    if v.fade_left > 0.0 {
        fade_gain = clip(v.fade_left * (1.0 / FADE_OUT_SEC), 0.0, 1.0);
        v.fade_left -= INV_SAMPLE_RATE;
        if v.fade_left <= 0.0 {
            v.active = false;
            return (0.0, is_ui);
        }
    }

    let pm = v.pitch_mul;
    let oa_mode = p.modes & 0x3;
    let fc_mode = p.modes & 0x0C;
    let env_mode = p.modes & 0x30;
    let notes_to_svf = (p.modes & FLAG_NOTES_SVF) != 0;
    let extra = (p.modes & FLAG_EXTRA) != 0;

    let mut dry = 0.0f32;
    let mut svf_in = 0.0f32;
    let mut tracked_freq = 440.0f32;

    // 1. Polyphonic note layer (chimes & detuned PolyBLEP brass)
    let n_len = usize::from(p.notes & 0x7);
    if n_len > 0 {
        let n_sig = eval_notes(t, pm, usize::from(p.notes >> 3), n_len);
        if notes_to_svf {
            svf_in += n_sig;
        } else {
            dry += n_sig;
        }
    }

    // 2. Primary Oscillator A (PolyBLEP saw -> SVF, swept sine -> dry, or Shield FM shimmer)
    let a_f0 = f32::from(p.a_f0) * 10.0;
    let a_f1 = f32::from(p.a_f1) * 10.0;
    let a_g = f32::from(p.a_gain) * INV_255;
    if oa_mode == OA_SAW_SVF {
        let f = if p.a_rate > 0 {
            exp_sweep(a_f1, a_f0 - a_f1, f32::from(p.a_rate), t) * pm
        } else {
            lerp(a_f0, a_f1, smooth01(progress * 1.18))
        };
        tracked_freq = f;
        let saw_env = if p.a_rate == 0 {
            smooth01((t - 0.02) * 8.5)
        } else {
            1.0
        };
        svf_in += osc_saw(&mut v.phase_a, f) * a_g * saw_env;
    } else if oa_mode == OA_SIN_DRY {
        if p.a_rate > 0 {
            let pop_delay = if fc_mode == FC_SWELL && extra {
                0.012
            } else {
                0.0
            };
            let lt = (t - pop_delay).max(0.0);
            let mut s = sweep_sin(
                &mut v.phase_a,
                lt,
                a_f1,
                a_f0 - a_f1,
                f32::from(p.a_rate),
                pm,
            );
            if pop_delay > 0.0 {
                s *= smooth01(lt * 160.0);
            } else if extra {
                s = (s * 1.55).tanh();
            }
            dry += s * a_g;
        } else {
            dry += osc_sin(&mut v.phase_a, lerp(a_f0, a_f1, progress)) * a_g;
        }
    } else if oa_mode == OA_SHIELD_FM {
        let f0 = a_f0 * pm;
        let mod_s = osc_sin(&mut v.phase_b, f0 * 0.5) * (1.35 * (-t * 12.0).exp());
        let (s, c) = (t * f0 * TAU + mod_s).sin_cos();
        dry += (s * 0.62 + s * c * 0.72) * (-t * f32::from(p.a_rate)).exp() * a_g;
    }

    // 3. Secondary Oscillator B (warm saturated punch body or Sniper harmonic whine)
    if p.b_gain > 0 {
        let b_f0 = f32::from(p.b_f0) * 10.0;
        let b_g = f32::from(p.b_gain) * INV_255;
        if p.b_rate > 0 {
            let b_f1 = f32::from(p.b_f1) * 10.0;
            let punch = sweep_sin(
                &mut v.phase_b,
                t,
                b_f1,
                b_f0 - b_f1,
                f32::from(p.b_rate),
                pm,
            );
            dry += (punch * 1.45).tanh() * b_g;
        } else {
            let (s, c) = (t * b_f0 * pm * TAU).sin_cos();
            svf_in += s * (0.58 + 0.78 * c) * b_g;
        }
    }

    // 4. Noise transient snap & pink noise feed into SVF
    if p.snap_gain > 0 {
        dry += (pink * 0.55 + white * 0.45)
            * (-t * f32::from(p.snap_rate)).exp()
            * (f32::from(p.snap_gain) * INV_255);
    }
    if p.pink_gain > 0 {
        svf_in += pink * (f32::from(p.pink_gain) * INV_128) * (-t * f32::from(p.pink_rate)).exp();
    }

    // 5. Resonant 2-pole SVF processing
    let swell = (progress * PI).sin();
    if p.lp_w > 0 || p.bp_w > 0 {
        let fc0 = f32::from(p.fc0_20) * 20.0;
        let fc1 = f32::from(p.fc1_20) * 20.0;
        let mut fc = if fc_mode == FC_TRACK_A {
            tracked_freq * 1.15
        } else if fc_mode == FC_EXP {
            exp_sweep(fc1, fc0 - fc1, f32::from(p.svf_rate), t)
        } else if fc_mode == FC_SWELL {
            fc0 + (fc1 - fc0) * swell
        } else {
            lerp(fc0, fc1, progress)
        };
        if fc_mode == FC_EXP || fc_mode == FC_LERP {
            fc *= pm;
        }
        let (lp, bp) = v.svf.step(svf_in, fc, f32::from(p.svf_q_x10) * 0.1);
        let sd = (-t * f32::from(p.svf_dec)).exp() * INV_128;
        let mut bp_o = bp * f32::from(p.bp_w) * sd;
        if fc_mode == FC_SWELL && extra {
            bp_o *= smooth01((t - 0.018) * 27.0) * smooth01((1.0 - progress) * 2.4);
        } else if extra && white.abs() > 0.82 {
            dry += white * 0.24 * smooth01((t - 0.03) * 16.0) * (-t * 4.5).exp();
        }
        dry += lp * f32::from(p.lp_w) * sd + bp_o;
    }

    // 6. Master voice envelope
    let tail = smooth01((1.0 - progress) * 3.5);
    let env = if env_mode == ENV_AD {
        smooth01(t * 360.0) * (-t * f32::from(p.env_dec)).exp() * tail
    } else if env_mode == ENV_TAIL {
        tail
    } else if env_mode == ENV_SWELL2 {
        swell * swell
    } else {
        1.0
    };

    (dry * env * v.gain * fade_gain, is_ui)
}

#[inline(never)]
fn eval_notes(t: f32, pitch_mul: f32, start: usize, len: usize) -> f32 {
    let Some(notes) = ALL_NOTES.get(start..start + len) else {
        return 0.0;
    };
    let mut sum = 0.0f32;
    for n in notes {
        let lt = t - f32::from(n.onset_ms) * 0.001;
        if lt <= 0.0 {
            continue;
        }
        let freq = f32::from(n.freq_x10) * 0.1 * pitch_mul;
        let w = f32::from(n.weight) * INV_255;
        let sig = if (n.att_flags & 0x80) != 0 {
            let dur = f32::from(n.param) * 0.01;
            if lt >= dur {
                continue;
            }
            let env = smooth01(lt * 13.0) * smooth01((dur - lt) * 3.2);
            let mut saw = 0.0f32;
            for k in 0..2 {
                let f = freq * (0.9965 + (k as f32) * 0.007);
                saw += polyblep_saw((lt * f).fract(), f * INV_SAMPLE_RATE);
            }
            saw * 0.5 * env
        } else {
            let env =
                smooth01(lt / (f32::from(n.att_flags) * 0.001)) * (-lt * f32::from(n.param)).exp();
            let (s, c) = (lt * freq * TAU).sin_cos();
            s * (0.80 + 0.40 * c) * env
        };
        sum += sig * w;
    }
    sum
}

#[inline(never)]
fn next_noise(rng: &mut u32) -> f32 {
    let mut x = *rng;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *rng = x;
    ((x >> 8) as f32) * (2.0 / 16_777_216.0) - 1.0
}

#[inline(never)]
fn polyblep_saw(phase: f32, dt: f32) -> f32 {
    let dt = clip(dt, 1e-6, 0.45);
    let blep = if phase < dt {
        let x = phase / dt;
        x + x - x * x - 1.0
    } else if phase > 1.0 - dt {
        let x = (phase - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    };
    (2.0 * phase - 1.0) - blep
}

#[inline(never)]
fn osc_sin(phase: &mut f32, freq: f32) -> f32 {
    *phase = wrap_phase(*phase + freq * INV_SAMPLE_RATE);
    (*phase * TAU).sin()
}

#[inline]
fn osc_saw(phase: &mut f32, freq: f32) -> f32 {
    let dt = freq * INV_SAMPLE_RATE;
    *phase = wrap_phase(*phase + dt);
    polyblep_saw(*phase, dt)
}

#[inline(never)]
fn sweep_sin(phase: &mut f32, t: f32, f_end: f32, f_span: f32, rate: f32, pitch: f32) -> f32 {
    let e = (-t * rate).exp();
    osc_sin(phase, (f_end + f_span * e) * pitch) * e
}

#[inline]
fn exp_sweep(base: f32, span: f32, rate: f32, t: f32) -> f32 {
    base + span * (-t * rate).exp()
}

#[inline(never)]
fn smooth01(x: f32) -> f32 {
    let u = clip(x, 0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

#[inline]
fn wrap_phase(p: f32) -> f32 {
    p - p.floor()
}

#[inline]
fn clip(x: f32, lo: f32, hi: f32) -> f32 {
    x.clamp(lo, hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel_rms(interleaved: &[f32]) -> (f32, f32) {
        let (frames, _) = interleaved.as_chunks::<2>();
        let mut sum_l = 0.0f64;
        let mut sum_r = 0.0f64;
        for &[l, r] in frames {
            assert!(l.is_finite() && r.is_finite());
            sum_l += f64::from(l) * f64::from(l);
            sum_r += f64::from(r) * f64::from(r);
        }
        let n = frames.len().max(1) as f64;
        ((sum_l / n).sqrt() as f32, (sum_r / n).sqrt() as f32)
    }

    #[test]
    fn render_block_spatial_pan_and_gain_attenuation_behave_accurately() {
        let frames = (SAMPLE_RATE * 0.45) as usize;

        // 1. Right-panned explosion produces measurably stronger Right channel RMS than Left
        let mut right_synth = SynthState::new();
        right_synth.trigger_cue(AudioCue::spatial(SoundEvent::Explosion, 1.0, 0.85));
        let mut right_buf = vec![0.0f32; frames * 2];
        right_synth.render_block(&mut right_buf);
        let (r_l, r_r) = channel_rms(&right_buf);
        assert!(
            r_r > r_l * 1.6,
            "right-panned cue must be significantly louder in Right channel: L={r_l:.4}, R={r_r:.4}"
        );

        // 2. Left-panned explosion produces measurably stronger Left channel RMS than Right
        let mut left_synth = SynthState::new();
        left_synth.trigger_cue(AudioCue::spatial(SoundEvent::Explosion, 1.0, -0.85));
        let mut left_buf = vec![0.0f32; frames * 2];
        left_synth.render_block(&mut left_buf);
        let (l_l, l_r) = channel_rms(&left_buf);
        assert!(
            l_l > l_r * 1.6,
            "left-panned cue must be significantly louder in Left channel: L={l_l:.4}, R={l_r:.4}"
        );

        // 3. Attenuated gain = 0.2 produces significantly lower RMS than full gain = 1.0
        let mut loud_synth = SynthState::new();
        loud_synth.trigger_cue(AudioCue::spatial(SoundEvent::Explosion, 1.0, 0.0));
        let mut loud_buf = vec![0.0f32; frames * 2];
        loud_synth.render_block(&mut loud_buf);
        let (loud_l, loud_r) = channel_rms(&loud_buf);
        let loud_rms = 0.5 * (loud_l + loud_r);

        let mut quiet_synth = SynthState::new();
        quiet_synth.trigger_cue(AudioCue::spatial(SoundEvent::Explosion, 0.2, 0.0));
        let mut quiet_buf = vec![0.0f32; frames * 2];
        quiet_synth.render_block(&mut quiet_buf);
        let (quiet_l, quiet_r) = channel_rms(&quiet_buf);
        let quiet_rms = 0.5 * (quiet_l + quiet_r);

        assert!(
            quiet_rms > 0.005 && quiet_rms < loud_rms * 0.45,
            "gain=0.2 must be clearly attenuated vs gain=1.0: quiet={quiet_rms:.4}, loud={loud_rms:.4}"
        );

        // 4. Silent culling at or below 0.015 (and non-finite gain) spawns zero voices
        let mut cull_synth = SynthState::new();
        for g in [0.015f32, 0.01, 0.0, -0.5, f32::NAN] {
            cull_synth.trigger_cue(AudioCue::spatial(SoundEvent::Explosion, g, 0.5));
        }
        assert_eq!(
            cull_synth.active_voice_count(),
            0,
            "cues with gain <= 0.015 or NaN must be culled silently"
        );
    }

    #[test]
    fn distant_low_gain_cues_never_steal_close_explosions_or_ui_and_close_overrides_cooldown() {
        let mut synth = SynthState::new();
        let step_frames = (SAMPLE_RATE * 0.060) as usize;
        let mut buf = vec![0.0f32; step_frames * 2];

        // Trigger 4 close full-gain explosions (fills Explosion max_concurrent = 4)
        for _ in 0..4 {
            synth.trigger_cue(AudioCue::spatial(SoundEvent::Explosion, 1.0, 0.25));
            synth.render_block(&mut buf);
        }
        assert_eq!(synth.active_event_count(SoundEvent::Explosion), 4);
        assert!(
            synth
                .voices
                .iter()
                .filter(|v| v.active && v.event == SoundEvent::Explosion && v.fade_left <= 0.0)
                .all(|v| v.priority == 2)
        );

        // Distant quiet explosion (gain < 0.25 -> priority 0) must NEVER steal any close explosion
        synth.trigger_cue(AudioCue::spatial(SoundEvent::Explosion, 0.12, -0.7));
        assert!(
            synth
                .voices
                .iter()
                .filter(|v| v.active && v.event == SoundEvent::Explosion && v.fade_left <= 0.0)
                .all(|v| v.priority == 2),
            "distant gain<0.25 explosion must not steal close-range explosions"
        );

        // Distant quiet explosion arriving first must NEVER block a same-frame close explosion via cooldown
        let mut cd_synth = SynthState::new();
        cd_synth.trigger_cue(AudioCue::spatial(SoundEvent::Explosion, 0.08, -0.5));
        assert_eq!(cd_synth.active_voice_count(), 1);
        cd_synth.trigger_cue(AudioCue::spatial(SoundEvent::Explosion, 1.0, 0.4));
        assert!(
            cd_synth
                .voices
                .iter()
                .any(|v| v.active && v.event == SoundEvent::Explosion && v.priority == 2),
            "close full-gain explosion must bypass cooldown set by a distant quiet rumble"
        );

        // Pool saturated with priority-0 distant rumbles yields immediately to normal close voices & UI
        let mut sat = SynthState::new();
        let short_frames = (SAMPLE_RATE * 0.060) as usize;
        let mut sbuf = vec![0.0f32; short_frames * 2];
        for _ in 0..8 {
            for &ev in &[
                SoundEvent::Explosion,
                SoundEvent::ReentryWhoosh,
                SoundEvent::MissileLaunch,
                SoundEvent::SniperFire,
            ] {
                sat.trigger_cue(AudioCue::spatial(ev, 0.10, 0.5));
            }
            sat.render_block(&mut sbuf);
        }
        sat.trigger_cue(AudioCue::ui(SoundEvent::CaptureComplete));
        sat.trigger_cue(AudioCue::spatial(SoundEvent::Explosion, 1.0, 0.0));
        assert_eq!(sat.active_event_count(SoundEvent::CaptureComplete), 1);
        assert!(
            sat.voices
                .iter()
                .any(|v| v.active && v.event == SoundEvent::Explosion && v.priority == 2)
        );
    }

    fn zero_crossing_hz(interleaved: &[f32]) -> f32 {
        let (frames, _) = interleaved.as_chunks::<2>();
        let mut crossings = 0usize;
        let mut prev = 0.0f32;
        let mut active_frames = 0usize;
        for &[l, r] in frames {
            let m = 0.5 * (l + r);
            if m.abs() > 0.015 {
                active_frames += 1;
                if (prev <= 0.0 && m > 0.0) || (prev >= 0.0 && m < 0.0) {
                    crossings += 1;
                }
            }
            prev = m;
        }
        let secs = (active_frames.max(1) as f32) * INV_SAMPLE_RATE;
        (crossings as f32) * 0.5 / secs
    }

    #[test]
    fn pitched_hit_confirm_and_shield_hit_render_cleanly_with_higher_frequency() {
        let frames = (SAMPLE_RATE * 0.12) as usize;

        let render_cue = |cue: AudioCue| -> (Vec<f32>, f32, f32, f32) {
            let mut synth = SynthState::new();
            synth.trigger_cue(cue);
            assert_eq!(synth.active_voice_count(), 1);
            let mut buf = vec![0.0f32; frames * 2];
            synth.render_block(&mut buf);
            let mut peak = 0.0f32;
            let mut max_step = 0.0f32;
            let mut prev = [0.0f32; 2];
            for &[l, r] in buf.as_chunks::<2>().0 {
                assert!(l.is_finite() && r.is_finite());
                assert!((-1.0..=1.0).contains(&l) && (-1.0..=1.0).contains(&r));
                peak = peak.max(l.abs()).max(r.abs());
                max_step = max_step.max((l - prev[0]).abs()).max((r - prev[1]).abs());
                prev = [l, r];
            }
            let zc_hz = zero_crossing_hz(&buf);
            (buf, peak, max_step, zc_hz)
        };

        // 1. HitConfirm at 0.92x (full HP) vs 1.75x (kill) vs 1.85x (headshot kill)
        let (_, low_peak, low_step, low_hz) =
            render_cue(AudioCue::ui_pitched(SoundEvent::HitConfirm, 0.92));
        let (_, high_peak, high_step, high_hz) =
            render_cue(AudioCue::ui_pitched(SoundEvent::HitConfirm, 1.75));
        let (_, hs_peak, hs_step, hs_hz) =
            render_cue(AudioCue::ui_pitched(SoundEvent::HitConfirm, 1.85));

        assert!((0.15..=0.88).contains(&low_peak), "low peak={low_peak:.3}");
        assert!(
            (0.15..=0.88).contains(&high_peak),
            "high peak={high_peak:.3}"
        );
        assert!((0.15..=0.88).contains(&hs_peak), "hs peak={hs_peak:.3}");
        assert!(
            low_step < 0.25 && high_step < 0.35 && hs_step < 0.38,
            "pitched HitConfirm must stay smooth/click-free: steps=({low_step:.3}, {high_step:.3}, {hs_step:.3})"
        );
        assert!(
            high_hz > low_hz * 1.45,
            "1.75x HitConfirm zero-crossing frequency ({high_hz:.1} Hz) must be substantially higher than 0.92x ({low_hz:.1} Hz)"
        );
        assert!(
            hs_hz > high_hz,
            "1.85x headshot kill ({hs_hz:.1} Hz) must exceed 1.75x kill ({high_hz:.1} Hz)"
        );

        // 2. ShieldHit also respects pitch_mul cleanly across 0.92x .. 1.55x
        let (_, sh_lo_peak, _, sh_lo_hz) =
            render_cue(AudioCue::ui_pitched(SoundEvent::ShieldHit, 0.92));
        let (_, sh_hi_peak, _, sh_hi_hz) =
            render_cue(AudioCue::ui_pitched(SoundEvent::ShieldHit, 1.55));
        assert!((0.15..=0.88).contains(&sh_lo_peak) && (0.15..=0.88).contains(&sh_hi_peak));
        assert!(
            sh_hi_hz > sh_lo_hz * 1.25,
            "1.55x ShieldHit frequency ({sh_hi_hz:.1} Hz) must exceed 0.92x ({sh_lo_hz:.1} Hz)"
        );

        // 3. Extreme / NaN pitch_mul is safely clamped to [0.5, 2.2] (fallback 1.0 on NaN)
        let mut clamp_synth = SynthState::new();
        for &(raw, expected_lo, expected_hi) in &[
            (0.1f32, 0.48f32, 0.52f32),
            (9.9, 2.15, 2.25),
            (f32::NAN, 0.98, 1.02),
        ] {
            clamp_synth.trigger_cue(AudioCue::ui_pitched(SoundEvent::CaptureComplete, raw));
            let v = clamp_synth
                .voices
                .iter()
                .find(|v| v.active && v.event == SoundEvent::CaptureComplete)
                .expect("CaptureComplete voice should activate");
            let pm = v.pitch_mul;
            assert!(
                (expected_lo..=expected_hi).contains(&pm),
                "raw pitch_mul={raw} clamped to {pm:.3}, expected [{expected_lo}, {expected_hi}]"
            );
            let mut drain = vec![0.0f32; (SAMPLE_RATE * 0.7) as usize * 2];
            clamp_synth.render_block(&mut drain);
        }

        // 4. Higher-pitched kill HitConfirm arriving in same frame after non-lethal hit bypasses cooldown
        let mut cd_synth = SynthState::new();
        cd_synth.trigger_cue(AudioCue::ui_pitched(SoundEvent::HitConfirm, 1.05));
        cd_synth.trigger_cue(AudioCue::ui_pitched(SoundEvent::HitConfirm, 1.75));
        assert!(
            cd_synth
                .voices
                .iter()
                .any(|v| v.active && v.event == SoundEvent::HitConfirm && v.pitch_mul > 1.65),
            "finishing-blow 1.75x HitConfirm must bypass cooldown set by a lower-pitched hit"
        );
    }
}
