//! Dual-channel subtle trackpad & expressive controller/mobile haptic engine (PRD 046, 056, 062).
//!
//! Provides two strictly decoupled, zero-allocation priority/cooldown throttles:
//! - `HapticsThrottle` (Trackpad channel): ONLY accepts the original 11 `trackpad_enabled()` cues,
//!   preserving exact `GLOBAL_COOLDOWN_SEC = 0.125 s`, per-cue trackpad cooldowns, and
//!   `NSHapticFeedbackManager` detents with zero extra trackpad buzz.
//! - `RumbleThrottle` (Rich Rumble channel): accepts all 22 cues (original 11 + 11 rich combat,
//!   vehicle, movement, explosion, and objective cues) with a snappier `0.055 s` global cooldown
//!   and full `[0.0, 1.0]` expressive dynamic range for:
//!   - Native macOS controllers via `GCController.haptics()` + CoreHaptics `CHHapticEngine`.
//!   - Web controllers (`dual-rumble`) & Mobile Web (`navigator.vibrate`) via `pack_u32()`.
//!   - Native Android phones & controllers (`VibrationEffect`) via `pack_u32()`.
//!
//! Strictly a no-op in headless runs, `--no-haptics`, unit tests, and non-macOS native builds.

/// Minimum wall-clock interval between any two MacBook Force Touch trackpad actuations
/// (PRD 046 invariant — never changed by PRD 062).
pub const GLOBAL_COOLDOWN_SEC: f32 = 0.125;

/// Snappier wall-clock interval between expressive controller/mobile rumble cues (PRD 062).
pub const RUMBLE_GLOBAL_COOLDOWN_SEC: f32 = 0.055;

const COOLDOWN_EPS: f32 = 1e-5;

/// Threshold (ms) at or below which CoreHaptics emits a crisp transient tap
/// instead of a sustained continuous envelope.
const CORE_HAPTICS_TRANSIENT_MAX_MS: u16 = 40;

/// Platform-agnostic mapping of Apple's three `NSHapticFeedbackPattern` detents.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HapticPattern {
    Generic = 0,
    Alignment = 1,
    LevelChange = 2,
}

/// Same-frame cue preemption priority (`High` always wins over `Medium` and `Low`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HapticPriority {
    Low = 0,
    Medium = 1,
    High = 2,
}

/// Calibrated dual-motor controller & mobile rumble profile mapped 1:1 from `HapticCue`.
///
/// - `duration_ms`: pulse length in milliseconds (`1..=255`).
/// - `strong`: low-frequency heavy mass actuator magnitude in `[0.0, 1.0]`.
/// - `weak`: high-frequency crisp actuator magnitude in `[0.0, 1.0]`.
/// - `sharpness`: CoreHaptics sharpness bias in `[0.0, 1.0]` (`0.0` = deep thud, `1.0` = crisp snap).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RumbleSpec {
    pub duration_ms: u16,
    pub strong: f32,
    pub weak: f32,
    pub sharpness: f32,
}

impl RumbleSpec {
    /// Peak CoreHaptics intensity in `[0.0, 1.0]`.
    #[inline]
    pub const fn core_haptics_intensity(self) -> f32 {
        let peak = if self.strong > self.weak {
            self.strong
        } else {
            self.weak
        };
        if peak <= 0.0 {
            0.0
        } else if peak >= 1.0 {
            1.0
        } else {
            peak
        }
    }

    /// Returns `true` for ultra-crisp micro-taps (`<= 40 ms`) routed to CoreHaptics transient events.
    #[inline]
    pub const fn is_transient(self) -> bool {
        self.duration_ms <= CORE_HAPTICS_TRANSIENT_MAX_MS
    }
}

/// Player-only tactile cues:
/// - `0..=10`: original 11 Force Touch trackpad + controller/mobile cues (`trackpad_enabled() == true`).
/// - `11..=21`: 11 expanded rich rumble-only cues for controller & mobile modes (`trackpad_enabled() == false`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HapticCue {
    KillConfirm = 0,
    ShieldBreak = 1,
    CpCapture = 2,
    VehicleBoard = 3,
    HeavyDamage = 4,
    HeavyShot = 5,
    TargetLock = 6,
    WeaponOverheat = 7,
    HardLanding = 8,
    HitConfirm = 9,
    UiSelect = 10,
    // --- PRD 062 rich rumble-only cues (`trackpad_enabled() == false`) ---
    PrimaryShot = 11,
    VehicleFire = 12,
    OrdnanceLaunch = 13,
    HeadshotConfirm = 14,
    LightDamage = 15,
    ExplosionNear = 16,
    DashBurst = 17,
    JetpackPulse = 18,
    AfterburnerPulse = 19,
    SubsystemDestroy = 20,
    PlayerEliminated = 21,
}

/// Packs `(priority, trackpad_pattern, rumble_cd_5ms, trackpad_cd_cs)` into a compact `u32`.
const fn pack_meta(
    p: HapticPriority,
    pat: HapticPattern,
    trackpad_cd_cs: u8,
    rumble_cd_5ms: u8,
) -> u32 {
    ((p as u32) << 18)
        | ((pat as u32) << 16)
        | ((rumble_cd_5ms as u32) << 8)
        | (trackpad_cd_cs as u32)
}

const CUE_META: [u32; HapticCue::COUNT] = [
    // Original 11 trackpad + rumble cues (trackpad priority/pattern/cooldown 100% unchanged from PRD 046)
    pack_meta(HapticPriority::High, HapticPattern::LevelChange, 14, 20), // 0: KillConfirm (0.14s / 0.10s)
    pack_meta(HapticPriority::High, HapticPattern::LevelChange, 50, 64), // 1: ShieldBreak (0.50s / 0.32s)
    pack_meta(HapticPriority::High, HapticPattern::LevelChange, 50, 80), // 2: CpCapture (0.50s / 0.40s)
    pack_meta(HapticPriority::High, HapticPattern::LevelChange, 25, 40), // 3: VehicleBoard (0.25s / 0.20s)
    pack_meta(HapticPriority::Medium, HapticPattern::Generic, 26, 32), // 4: HeavyDamage (0.26s / 0.16s)
    pack_meta(HapticPriority::Medium, HapticPattern::Alignment, 22, 24), // 5: HeavyShot (0.22s / 0.12s)
    pack_meta(HapticPriority::Medium, HapticPattern::Alignment, 20, 32), // 6: TargetLock (0.20s / 0.16s)
    pack_meta(HapticPriority::Medium, HapticPattern::Alignment, 45, 70), // 7: WeaponOverheat (0.45s / 0.35s)
    pack_meta(HapticPriority::Medium, HapticPattern::Generic, 30, 44), // 8: HardLanding (0.30s / 0.22s)
    pack_meta(HapticPriority::Low, HapticPattern::Alignment, 18, 15), // 9: HitConfirm (0.18s / 0.075s)
    pack_meta(HapticPriority::Low, HapticPattern::Alignment, 10, 16), // 10: UiSelect (0.10s / 0.08s)
    // New 11 rich rumble-only cues (`trackpad_enabled() == false`)
    pack_meta(HapticPriority::Low, HapticPattern::Alignment, 0, 15), // 11: PrimaryShot (0.075s)
    pack_meta(HapticPriority::Medium, HapticPattern::Generic, 0, 19), // 12: VehicleFire (0.095s)
    pack_meta(HapticPriority::Medium, HapticPattern::Generic, 0, 36), // 13: OrdnanceLaunch (0.18s)
    pack_meta(HapticPriority::High, HapticPattern::LevelChange, 0, 24), // 14: HeadshotConfirm (0.12s)
    pack_meta(HapticPriority::Low, HapticPattern::Generic, 0, 32),      // 15: LightDamage (0.16s)
    pack_meta(HapticPriority::High, HapticPattern::Generic, 0, 48),     // 16: ExplosionNear (0.24s)
    pack_meta(HapticPriority::Medium, HapticPattern::Generic, 0, 36),   // 17: DashBurst (0.18s)
    pack_meta(HapticPriority::Low, HapticPattern::Generic, 0, 28),      // 18: JetpackPulse (0.14s)
    pack_meta(HapticPriority::Low, HapticPattern::Generic, 0, 30), // 19: AfterburnerPulse (0.15s)
    pack_meta(HapticPriority::High, HapticPattern::LevelChange, 0, 80), // 20: SubsystemDestroy (0.40s)
    pack_meta(HapticPriority::High, HapticPattern::Generic, 0, 100), // 21: PlayerEliminated (0.50s)
];

const RUMBLE_SPECS: [RumbleSpec; HapticCue::COUNT] = [
    // 0: KillConfirm
    RumbleSpec {
        duration_ms: 110,
        strong: 0.72,
        weak: 0.55,
        sharpness: 0.82,
    },
    // 1: ShieldBreak
    RumbleSpec {
        duration_ms: 140,
        strong: 0.85,
        weak: 0.72,
        sharpness: 0.68,
    },
    // 2: CpCapture
    RumbleSpec {
        duration_ms: 135,
        strong: 0.65,
        weak: 0.45,
        sharpness: 0.74,
    },
    // 3: VehicleBoard
    RumbleSpec {
        duration_ms: 80,
        strong: 0.55,
        weak: 0.28,
        sharpness: 0.58,
    },
    // 4: HeavyDamage
    RumbleSpec {
        duration_ms: 145,
        strong: 0.92,
        weak: 0.60,
        sharpness: 0.35,
    },
    // 5: HeavyShot
    RumbleSpec {
        duration_ms: 75,
        strong: 0.62,
        weak: 0.38,
        sharpness: 0.76,
    },
    // 6: TargetLock
    RumbleSpec {
        duration_ms: 40,
        strong: 0.0,
        weak: 0.32,
        sharpness: 0.92,
    },
    // 7: WeaponOverheat
    RumbleSpec {
        duration_ms: 105,
        strong: 0.38,
        weak: 0.62,
        sharpness: 0.85,
    },
    // 8: HardLanding
    RumbleSpec {
        duration_ms: 95,
        strong: 0.70,
        weak: 0.28,
        sharpness: 0.28,
    },
    // 9: HitConfirm
    RumbleSpec {
        duration_ms: 28,
        strong: 0.0,
        weak: 0.30,
        sharpness: 0.95,
    },
    // 10: UiSelect
    RumbleSpec {
        duration_ms: 22,
        strong: 0.0,
        weak: 0.18,
        sharpness: 0.95,
    },
    // 11: PrimaryShot (crisp rapid recoil tick)
    RumbleSpec {
        duration_ms: 22,
        strong: 0.14,
        weak: 0.28,
        sharpness: 0.88,
    },
    // 12: VehicleFire (deeper mechanical punch for Hover Tank & Starfighter cannons)
    RumbleSpec {
        duration_ms: 42,
        strong: 0.52,
        weak: 0.32,
        sharpness: 0.62,
    },
    // 13: OrdnanceLaunch (heavy launch kick for grenades/rockets/missiles/abilities)
    RumbleSpec {
        duration_ms: 65,
        strong: 0.68,
        weak: 0.42,
        sharpness: 0.58,
    },
    // 14: HeadshotConfirm (extra-crisp high-sharpness snap)
    RumbleSpec {
        duration_ms: 48,
        strong: 0.45,
        weak: 0.88,
        sharpness: 0.96,
    },
    // 15: LightDamage (light directional impact tap)
    RumbleSpec {
        duration_ms: 36,
        strong: 0.34,
        weak: 0.22,
        sharpness: 0.48,
    },
    // 16: ExplosionNear (deep seismic bass rumble)
    RumbleSpec {
        duration_ms: 155,
        strong: 0.90,
        weak: 0.30,
        sharpness: 0.22,
    },
    // 17: DashBurst (kinetic thump on dodge roll / jet-dash / barrel roll)
    RumbleSpec {
        duration_ms: 45,
        strong: 0.48,
        weak: 0.36,
        sharpness: 0.66,
    },
    // 18: JetpackPulse (subtle rhythmic thruster rumble)
    RumbleSpec {
        duration_ms: 35,
        strong: 0.22,
        weak: 0.18,
        sharpness: 0.42,
    },
    // 19: AfterburnerPulse (deep engine thrum pulse)
    RumbleSpec {
        duration_ms: 48,
        strong: 0.36,
        weak: 0.24,
        sharpness: 0.38,
    },
    // 20: SubsystemDestroy (massive heavy rumble)
    RumbleSpec {
        duration_ms: 210,
        strong: 1.00,
        weak: 0.65,
        sharpness: 0.45,
    },
    // 21: PlayerEliminated (dramatic deep fade impact)
    RumbleSpec {
        duration_ms: 190,
        strong: 0.92,
        weak: 0.40,
        sharpness: 0.25,
    },
];

#[inline]
const fn quantize_u8(v: f32) -> u8 {
    let clamped = if v <= 0.0 {
        0.0
    } else if v >= 1.0 {
        1.0
    } else {
        v
    };
    (clamped * 255.0 + 0.5) as u8
}

impl HapticCue {
    /// Exact count of MacBook Force Touch trackpad-enabled cues (PRD 046).
    pub const TRACKPAD_COUNT: usize = 11;

    /// Total count of cues across trackpad + rich rumble channels (fits in 8-bit `cue_tag` `1..=22`).
    pub const COUNT: usize = 22;

    pub const TRACKPAD_ALL: [Self; Self::TRACKPAD_COUNT] = [
        Self::KillConfirm,
        Self::ShieldBreak,
        Self::CpCapture,
        Self::VehicleBoard,
        Self::HeavyDamage,
        Self::HeavyShot,
        Self::TargetLock,
        Self::WeaponOverheat,
        Self::HardLanding,
        Self::HitConfirm,
        Self::UiSelect,
    ];

    pub const ALL: [Self; Self::COUNT] = [
        Self::KillConfirm,
        Self::ShieldBreak,
        Self::CpCapture,
        Self::VehicleBoard,
        Self::HeavyDamage,
        Self::HeavyShot,
        Self::TargetLock,
        Self::WeaponOverheat,
        Self::HardLanding,
        Self::HitConfirm,
        Self::UiSelect,
        Self::PrimaryShot,
        Self::VehicleFire,
        Self::OrdnanceLaunch,
        Self::HeadshotConfirm,
        Self::LightDamage,
        Self::ExplosionNear,
        Self::DashBurst,
        Self::JetpackPulse,
        Self::AfterburnerPulse,
        Self::SubsystemDestroy,
        Self::PlayerEliminated,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn from_index(idx: usize) -> Option<Self> {
        if idx < Self::COUNT {
            Some(Self::ALL[idx])
        } else {
            None
        }
    }

    /// Returns `true` ONLY for the original 11 PRD 046 Force Touch trackpad cues (`0..=10`).
    /// New rich controller/mobile cues (`11..=21`) strictly return `false` and never actuate the trackpad.
    #[inline]
    pub const fn trackpad_enabled(self) -> bool {
        (self as usize) < Self::TRACKPAD_COUNT
    }

    #[inline]
    pub const fn priority(self) -> HapticPriority {
        match (CUE_META[self as usize] >> 18) & 3 {
            2 => HapticPriority::High,
            1 => HapticPriority::Medium,
            _ => HapticPriority::Low,
        }
    }

    #[inline]
    pub const fn pattern(self) -> HapticPattern {
        match (CUE_META[self as usize] >> 16) & 3 {
            2 => HapticPattern::LevelChange,
            1 => HapticPattern::Alignment,
            _ => HapticPattern::Generic,
        }
    }

    /// Per-cue Force Touch trackpad cooldown in seconds (unchanged from PRD 046 for `0..=10`).
    #[inline]
    pub const fn cooldown_sec(self) -> f32 {
        ((CUE_META[self as usize] & 0xFF) as f32) * 0.01
    }

    /// Expressive per-cue controller & mobile rumble cooldown in seconds (PRD 062).
    #[inline]
    pub const fn rumble_cooldown_sec(self) -> f32 {
        (((CUE_META[self as usize] >> 8) & 0xFF) as f32) * 0.005
    }

    /// Returns the calibrated expressive dual-motor rumble profile for this cue.
    #[inline]
    pub const fn rumble_profile(self) -> RumbleSpec {
        RUMBLE_SPECS[self as usize]
    }

    /// Packs `(duration_ms, strong, weak, cue_id + 1)` into a zero-allocation `u32`
    /// for WASM & Android JNI C-ABI export (`0` unambiguously denotes no haptic event).
    #[inline]
    pub const fn pack_u32(self) -> u32 {
        let spec = self.rumble_profile();
        let dur = if spec.duration_ms > 255 {
            255u32
        } else {
            spec.duration_ms as u32
        };
        let strong_u8 = quantize_u8(spec.strong) as u32;
        let weak_u8 = quantize_u8(spec.weak) as u32;
        let cue_tag = (self as u32) + 1;
        dur | (strong_u8 << 8) | (weak_u8 << 16) | (cue_tag << 24)
    }

    /// Decodes a packed `u32` produced by `pack_u32` back into
    /// `(cue, duration_ms, strong, weak)` (`None` if `packed == 0` or invalid tag).
    #[inline]
    pub const fn unpack_u32(packed: u32) -> Option<(Self, u16, f32, f32)> {
        let tag = (packed >> 24) & 0xFF;
        if tag == 0 {
            return None;
        }
        let Some(cue) = Self::from_index((tag - 1) as usize) else {
            return None;
        };
        let duration_ms = (packed & 0xFF) as u16;
        let strong = (((packed >> 8) & 0xFF) as f32) / 255.0;
        let weak = (((packed >> 16) & 0xFF) as f32) / 255.0;
        Some((cue, duration_ms, strong, weak))
    }

    /// Merges `cue` into a single-slot per-tick/per-frame pending cue, keeping the
    /// highest-priority event (zero heap allocations).
    #[inline(never)]
    pub fn merge_pending(slot: &mut Option<Self>, cue: Self) {
        if slot.is_none_or(|cur| cue.priority() > cur.priority()) {
            *slot = Some(cue);
        }
    }

    /// Merges `cue` into a single-slot pending cue, allowing equal-priority climax cues
    /// (such as `PlayerEliminated` or `SubsystemDestroy`) to replace an earlier same-priority cue.
    #[inline(never)]
    pub fn merge_pending_tie_replace(slot: &mut Option<Self>, cue: Self) {
        if slot.is_none_or(|cur| cue.priority() >= cur.priority()) {
            *slot = Some(cue);
        }
    }
}

/// Zero-allocation per-tick dual-channel haptic latch produced by `Simulation`:
/// - `trackpad`: highest-priority `trackpad_enabled()` cue (100% identical to PRD 046).
/// - `rumble`: highest-priority cue across all 22 cues for controllers & mobile devices.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PendingHaptics {
    pub trackpad: Option<HapticCue>,
    pub rumble: Option<HapticCue>,
}

impl PendingHaptics {
    #[inline]
    pub const fn new() -> Self {
        Self {
            trackpad: None,
            rumble: None,
        }
    }

    #[inline]
    pub fn clear(&mut self) {
        self.trackpad = None;
        self.rumble = None;
    }

    /// Queues `cue` onto the rumble channel and, if `cue.trackpad_enabled()`, also onto trackpad.
    #[inline(never)]
    pub fn push(&mut self, cue: HapticCue) {
        if cue.trackpad_enabled() {
            HapticCue::merge_pending(&mut self.trackpad, cue);
        }
        HapticCue::merge_pending(&mut self.rumble, cue);
    }

    /// Queues `cue` strictly onto the rich rumble channel without touching the trackpad channel.
    #[inline(never)]
    pub fn push_rumble_only(&mut self, cue: HapticCue) {
        HapticCue::merge_pending(&mut self.rumble, cue);
    }

    /// Queues a climax rumble-only cue (replacing equal-priority rumble cues) without touching trackpad.
    #[inline(never)]
    pub fn push_rumble_override(&mut self, cue: HapticCue) {
        HapticCue::merge_pending_tie_replace(&mut self.rumble, cue);
    }

    /// Queues a PRD 046 trackpad cue alongside a distinct PRD 062 expressive rumble cue.
    #[inline(never)]
    pub fn push_dual(&mut self, trackpad_cue: HapticCue, rumble_cue: HapticCue) {
        if trackpad_cue.trackpad_enabled() {
            HapticCue::merge_pending(&mut self.trackpad, trackpad_cue);
        }
        HapticCue::merge_pending(&mut self.rumble, rumble_cue);
    }

    /// Queues a PRD 046 trackpad cue alongside a climax PRD 062 rumble cue (replaces rumble ties).
    #[inline(never)]
    pub fn push_dual_override(&mut self, trackpad_cue: HapticCue, rumble_cue: HapticCue) {
        if trackpad_cue.trackpad_enabled() {
            HapticCue::merge_pending(&mut self.trackpad, trackpad_cue);
        }
        HapticCue::merge_pending_tie_replace(&mut self.rumble, rumble_cue);
    }

    /// Merges another `PendingHaptics` into `self`, preserving channel separation.
    #[inline(never)]
    pub fn merge_from(&mut self, other: Self) {
        if let Some(c) = other.trackpad
            && c.trackpad_enabled()
        {
            HapticCue::merge_pending(&mut self.trackpad, c);
        }
        if let Some(c) = other.rumble {
            HapticCue::merge_pending(&mut self.rumble, c);
        }
    }
}

/// Pure-Rust, hardware-free Force Touch **trackpad** priority & cooldown state machine (PRD 046).
/// Strictly ignores any cue where `!cue.trackpad_enabled()` and keeps `GLOBAL_COOLDOWN_SEC = 0.125 s`.
#[derive(Debug, Clone)]
pub struct HapticsThrottle {
    enabled: bool,
    pending: Option<HapticCue>,
    global_cooldown: f32,
    cue_cooldowns: [f32; HapticCue::TRACKPAD_COUNT],
}

impl HapticsThrottle {
    pub const fn new(enabled: bool) -> Self {
        Self {
            enabled,
            pending: None,
            global_cooldown: 0.0,
            cue_cooldowns: [0.0; HapticCue::TRACKPAD_COUNT],
        }
    }

    #[inline]
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    #[inline]
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.pending = None;
        }
    }

    #[inline]
    pub const fn pending(&self) -> Option<HapticCue> {
        self.pending
    }

    /// Queues a trackpad-eligible player haptic cue for the current frame; highest priority wins.
    /// Rumble-only cues (`!cue.trackpad_enabled()`) are strictly ignored.
    #[inline]
    pub fn queue(&mut self, cue: HapticCue) {
        if self.enabled && cue.trackpad_enabled() {
            HapticCue::merge_pending(&mut self.pending, cue);
        }
    }

    /// Advances wall-clock cooldowns by `dt` seconds and resolves at most one
    /// winning trackpad cue for this frame.
    pub fn resolve_cue(&mut self, dt: f32) -> Option<HapticCue> {
        let step = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        self.global_cooldown = (self.global_cooldown - step).max(0.0);
        for cd in &mut self.cue_cooldowns {
            *cd = (*cd - step).max(0.0);
        }

        let cue = self.pending.take()?;
        if !self.enabled || !cue.trackpad_enabled() {
            return None;
        }
        let idx = cue.index();
        if self.global_cooldown > COOLDOWN_EPS || self.cue_cooldowns[idx] > COOLDOWN_EPS {
            return None;
        }
        self.global_cooldown = GLOBAL_COOLDOWN_SEC;
        self.cue_cooldowns[idx] = cue.cooldown_sec();
        Some(cue)
    }

    /// Advances wall-clock cooldowns by `dt` seconds and resolves at most one
    /// trackpad detent pattern to actuate for this frame.
    #[inline]
    pub fn resolve(&mut self, dt: f32) -> Option<HapticPattern> {
        self.resolve_cue(dt).map(HapticCue::pattern)
    }
}

/// Pure-Rust, hardware-free **controller & mobile rumble** priority & cooldown state machine (PRD 062).
/// Accepts ALL 22 `HapticCue` variants with snappier `RUMBLE_GLOBAL_COOLDOWN_SEC = 0.055 s` and
/// allows `High`-priority climax cues to bypass global cooldown after a `Low`/`Medium` tick
/// (while still honoring per-cue cooldowns).
#[derive(Debug, Clone)]
pub struct RumbleThrottle {
    enabled: bool,
    pending: Option<HapticCue>,
    global_cooldown: f32,
    last_fired_priority: HapticPriority,
    cue_cooldowns: [f32; HapticCue::COUNT],
}

impl RumbleThrottle {
    pub const fn new(enabled: bool) -> Self {
        Self {
            enabled,
            pending: None,
            global_cooldown: 0.0,
            last_fired_priority: HapticPriority::Low,
            cue_cooldowns: [0.0; HapticCue::COUNT],
        }
    }

    #[inline]
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    #[inline]
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.pending = None;
        }
    }

    #[inline]
    pub const fn pending(&self) -> Option<HapticCue> {
        self.pending
    }

    /// Queues any player haptic cue (trackpad-enabled or rich rumble-only); highest priority wins.
    #[inline]
    pub fn queue(&mut self, cue: HapticCue) {
        if self.enabled {
            HapticCue::merge_pending(&mut self.pending, cue);
        }
    }

    /// Advances wall-clock cooldowns by `dt` seconds and resolves at most one
    /// winning rumble cue for this frame.
    pub fn resolve_cue(&mut self, dt: f32) -> Option<HapticCue> {
        let step = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        self.global_cooldown = (self.global_cooldown - step).max(0.0);
        for cd in &mut self.cue_cooldowns {
            *cd = (*cd - step).max(0.0);
        }

        let cue = self.pending.take()?;
        if !self.enabled {
            return None;
        }
        let idx = cue.index();
        let bypass_global = cue.priority() == HapticPriority::High
            && self.last_fired_priority < HapticPriority::High;
        if (!bypass_global && self.global_cooldown > COOLDOWN_EPS)
            || self.cue_cooldowns[idx] > COOLDOWN_EPS
        {
            return None;
        }
        self.global_cooldown = RUMBLE_GLOBAL_COOLDOWN_SEC;
        self.last_fired_priority = cue.priority();
        self.cue_cooldowns[idx] = cue.rumble_cooldown_sec();
        Some(cue)
    }
}

/// Platform haptics controller wrapping independent `HapticsThrottle` (MacBook trackpad) and
/// `RumbleThrottle` (native macOS CoreHaptics controllers, Web controllers/mobile, Android
/// phones/controllers) plus the zero-allocation packed `u32` rumble latch.
#[derive(Debug)]
pub struct HapticsEngine {
    trackpad: HapticsThrottle,
    rumble: RumbleThrottle,
    headless: bool,
    pending_rumble_packed: u32,
    #[cfg(all(target_os = "macos", not(test)))]
    controller: Option<macos_controller_haptics::ControllerHaptics>,
}

impl HapticsEngine {
    pub const fn new(enabled: bool, headless: bool) -> Self {
        let active = enabled && !headless;
        Self {
            trackpad: HapticsThrottle::new(active),
            rumble: RumbleThrottle::new(active),
            headless,
            pending_rumble_packed: 0,
            #[cfg(all(target_os = "macos", not(test)))]
            controller: None,
        }
    }

    #[inline]
    pub const fn is_enabled(&self) -> bool {
        !self.headless && self.trackpad.is_enabled() && self.rumble.is_enabled()
    }

    #[inline]
    pub fn set_enabled(&mut self, enabled: bool) {
        let next = enabled && !self.headless;
        self.trackpad.set_enabled(next);
        self.rumble.set_enabled(next);
        if !next {
            self.pending_rumble_packed = 0;
            #[cfg(all(target_os = "macos", not(test)))]
            if let Some(ctrl) = self.controller.as_mut() {
                ctrl.stop();
            }
        }
    }

    /// Queues a single cue onto both channels (trackpad silently ignores `!trackpad_enabled()` cues).
    #[inline]
    pub fn queue(&mut self, cue: HapticCue) {
        if !self.headless {
            self.trackpad.queue(cue);
            self.rumble.queue(cue);
        }
    }

    /// Queues a dual-channel `PendingHaptics` snapshot produced by `Simulation::take_haptics()`.
    #[inline]
    pub fn queue_pending(&mut self, pending: PendingHaptics) {
        if !self.headless {
            if let Some(cue) = pending.trackpad {
                self.trackpad.queue(cue);
            }
            if let Some(cue) = pending.rumble {
                self.rumble.queue(cue);
            }
        }
    }

    /// Advances both channels by `dt`:
    /// - `trackpad.resolve_cue(dt)` drives `actuate_trackpad(...)` ONLY for the original 11 cues.
    /// - `rumble.resolve_cue(dt)` independently drives `macos_controller_haptics::actuate_controller(...)`
    ///   for all 22 cues on interactive macOS builds.
    #[inline(never)]
    pub fn flush(&mut self, dt: f32) -> Option<HapticPattern> {
        if self.headless {
            self.trackpad.set_enabled(false);
            self.rumble.set_enabled(false);
            self.pending_rumble_packed = 0;
            return None;
        }
        let trackpad_pat = self.trackpad.resolve_cue(dt).map(|cue| {
            let pat = cue.pattern();
            actuate_trackpad(pat);
            pat
        });
        let rumble_cue = self.rumble.resolve_cue(dt);
        #[cfg(all(target_os = "macos", not(test)))]
        if let Some(cue) = rumble_cue {
            macos_controller_haptics::actuate_controller(&mut self.controller, cue);
        }
        #[cfg(any(not(target_os = "macos"), test))]
        let _ = rumble_cue;
        trackpad_pat
    }

    /// Advances cooldown timers by `dt` and resolves at most one winning **rumble** cue without
    /// invoking native OS haptics (used by WebAssembly, Android JNI, and pure-Rust tests).
    /// Latches the packed `u32` rumble descriptor for `take_rumble_packed()`.
    #[inline(never)]
    pub fn flush_rumble(&mut self, dt: f32) -> Option<HapticCue> {
        if self.headless {
            self.trackpad.set_enabled(false);
            self.rumble.set_enabled(false);
            self.pending_rumble_packed = 0;
            return None;
        }
        let _ = self.trackpad.resolve_cue(dt);
        let cue = self.rumble.resolve_cue(dt)?;
        self.pending_rumble_packed = cue.pack_u32();
        Some(cue)
    }

    /// Returns and clears the latest packed `u32` rumble descriptor produced by
    /// `flush_rumble()` (`0` = none).
    #[inline]
    pub fn take_rumble_packed(&mut self) -> u32 {
        let packed = self.pending_rumble_packed;
        self.pending_rumble_packed = 0;
        packed
    }
}

#[cfg(all(target_os = "macos", not(test)))]
#[inline(never)]
fn actuate_trackpad(pattern: HapticPattern) {
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{
        NSHapticFeedbackManager, NSHapticFeedbackPattern, NSHapticFeedbackPerformanceTime,
        NSHapticFeedbackPerformer,
    };

    let ns_pattern = NSHapticFeedbackPattern(pattern as isize);

    autoreleasepool(|_| {
        let performer = NSHapticFeedbackManager::defaultPerformer();
        performer.performFeedbackPattern_performanceTime(
            ns_pattern,
            NSHapticFeedbackPerformanceTime::Now,
        );
    });
}

#[cfg(any(not(target_os = "macos"), test))]
#[inline]
fn actuate_trackpad(_pattern: HapticPattern) {}

#[cfg(all(target_os = "macos", not(test)))]
mod macos_controller_haptics {
    use core::ptr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use block2::RcBlock;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::ProtocolObject;
    use objc2::{AnyThread, msg_send, sel};
    use objc2_core_haptics::{
        CHHapticDynamicParameter, CHHapticEngine, CHHapticEngineStoppedReason, CHHapticEvent,
        CHHapticEventParameter, CHHapticEventParameterIDHapticIntensity,
        CHHapticEventParameterIDHapticSharpness, CHHapticEventTypeHapticContinuous,
        CHHapticEventTypeHapticTransient, CHHapticPattern, CHHapticPatternPlayer,
        CHHapticTimeImmediate,
    };
    use objc2_foundation::{NSArray, NSObjectProtocol};
    use objc2_game_controller::{
        GCController, GCDeviceHaptics, GCHapticsLocality, GCHapticsLocalityDefault,
    };

    use super::HapticCue;

    type PlayerObj = Retained<ProtocolObject<dyn CHHapticPatternPlayer>>;

    pub(super) struct ControllerHaptics {
        controller: Retained<GCController>,
        engine: Retained<CHHapticEngine>,
        needs_restart: Arc<AtomicBool>,
        needs_rebuild: Arc<AtomicBool>,
        _stopped_block: RcBlock<dyn Fn(CHHapticEngineStoppedReason)>,
        _reset_block: RcBlock<dyn Fn()>,
        patterns: [Option<Retained<CHHapticPattern>>; HapticCue::COUNT],
        players: [Option<PlayerObj>; HapticCue::COUNT],
    }

    impl core::fmt::Debug for ControllerHaptics {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.debug_struct("ControllerHaptics")
                .field("needs_restart", &self.needs_restart.load(Ordering::Relaxed))
                .field("needs_rebuild", &self.needs_rebuild.load(Ordering::Relaxed))
                .finish()
        }
    }

    impl Drop for ControllerHaptics {
        fn drop(&mut self) {
            autoreleasepool(|_| unsafe {
                self.engine.setStoppedHandler(ptr::null_mut());
                self.engine.setResetHandler(ptr::null_mut());
                self.engine.stopWithCompletionHandler(ptr::null_mut());
            });
        }
    }

    impl ControllerHaptics {
        pub(super) fn stop(&mut self) {
            self.clear_players();
            self.needs_restart.store(true, Ordering::Release);
            autoreleasepool(|_| unsafe {
                self.engine.stopWithCompletionHandler(ptr::null_mut());
            });
        }

        fn clear_players(&mut self) {
            for slot in &mut self.players {
                *slot = None;
            }
        }

        fn matches_controller(&self, ctrl: &GCController) -> bool {
            ptr::eq(Retained::as_ptr(&self.controller), ptr::from_ref(ctrl))
        }

        #[inline(never)]
        fn create_for(controller: Retained<GCController>) -> Option<Self> {
            unsafe {
                let haptics = controller.haptics()?;
                if !haptics.respondsToSelector(sel!(createEngineWithLocality:)) {
                    return None;
                }
                let engine = create_engine_with_locality(&haptics, GCHapticsLocalityDefault)?;
                engine.setPlaysHapticsOnly(true);
                engine.setAutoShutdownEnabled(true);

                let needs_restart = Arc::new(AtomicBool::new(false));
                let needs_rebuild = Arc::new(AtomicBool::new(false));

                let stop_restart = Arc::clone(&needs_restart);
                let stop_rebuild = Arc::clone(&needs_rebuild);
                let stopped_block = RcBlock::new(move |reason: CHHapticEngineStoppedReason| {
                    if reason == CHHapticEngineStoppedReason::GameControllerDisconnect
                        || reason == CHHapticEngineStoppedReason::EngineDestroyed
                    {
                        stop_rebuild.store(true, Ordering::Release);
                    } else {
                        stop_restart.store(true, Ordering::Release);
                    }
                });

                let reset_restart = Arc::clone(&needs_restart);
                let reset_block = RcBlock::new(move || {
                    reset_restart.store(true, Ordering::Release);
                });

                engine.setStoppedHandler(RcBlock::as_ptr(&stopped_block));
                engine.setResetHandler(RcBlock::as_ptr(&reset_block));

                if engine.startAndReturnError().is_err() {
                    engine.setStoppedHandler(ptr::null_mut());
                    engine.setResetHandler(ptr::null_mut());
                    return None;
                }

                Some(Self {
                    controller,
                    engine,
                    needs_restart,
                    needs_rebuild,
                    _stopped_block: stopped_block,
                    _reset_block: reset_block,
                    patterns: [const { None }; HapticCue::COUNT],
                    players: [const { None }; HapticCue::COUNT],
                })
            }
        }

        #[inline(never)]
        fn play_cue(&mut self, cue: HapticCue) -> bool {
            if self.needs_rebuild.load(Ordering::Acquire) {
                return false;
            }
            if self.needs_restart.swap(false, Ordering::AcqRel) {
                self.clear_players();
                if unsafe { self.engine.startAndReturnError() }.is_err() {
                    self.needs_rebuild.store(true, Ordering::Release);
                    return false;
                }
            }

            if self.try_start_cue(cue) {
                return true;
            }

            // Engine may have auto-shutdown or paused between cues: restart once and retry.
            self.clear_players();
            if unsafe { self.engine.startAndReturnError() }.is_err() {
                self.needs_rebuild.store(true, Ordering::Release);
                return false;
            }
            if self.try_start_cue(cue) {
                return true;
            }
            self.needs_rebuild.store(true, Ordering::Release);
            false
        }

        fn try_start_cue(&mut self, cue: HapticCue) -> bool {
            let idx = cue.index();
            if self.patterns[idx].is_none() {
                let Some(pat) = build_pattern(cue) else {
                    return false;
                };
                self.patterns[idx] = Some(pat);
            }
            if self.players[idx].is_none() {
                let Some(pat) = self.patterns[idx].as_deref() else {
                    return false;
                };
                let Ok(player) = (unsafe { self.engine.createPlayerWithPattern_error(pat) }) else {
                    return false;
                };
                self.players[idx] = Some(player);
            }
            let Some(player) = self.players[idx].as_deref() else {
                return false;
            };
            unsafe { player.startAtTime_error(CHHapticTimeImmediate) }.is_ok()
        }
    }

    #[inline]
    unsafe fn create_engine_with_locality(
        haptics: &GCDeviceHaptics,
        locality: &GCHapticsLocality,
    ) -> Option<Retained<CHHapticEngine>> {
        // `objc2-game-controller 0.3.2` gates `createEngineWithLocality:` to iOS/tvOS/visionOS,
        // although Apple exposes `-[GCDeviceHaptics createEngineWithLocality:]` on macOS 11+.
        unsafe { msg_send![haptics, createEngineWithLocality: locality] }
    }

    /// Builds a single CoreHaptics event (`duration_sec == 0.0` -> Transient, `> 0.0` -> Continuous).
    #[inline(never)]
    unsafe fn make_event(
        rel_time: f64,
        duration_sec: f64,
        intensity: f32,
        sharpness: f32,
    ) -> Retained<CHHapticEvent> {
        unsafe {
            let p_intensity = CHHapticEventParameter::initWithParameterID_value(
                CHHapticEventParameter::alloc(),
                CHHapticEventParameterIDHapticIntensity,
                intensity.clamp(0.0, 1.0),
            );
            let p_sharpness = CHHapticEventParameter::initWithParameterID_value(
                CHHapticEventParameter::alloc(),
                CHHapticEventParameterIDHapticSharpness,
                sharpness.clamp(0.0, 1.0),
            );
            let params = NSArray::from_slice(&[&*p_intensity, &*p_sharpness]);
            if duration_sec <= 0.0 {
                CHHapticEvent::initWithEventType_parameters_relativeTime(
                    CHHapticEvent::alloc(),
                    CHHapticEventTypeHapticTransient,
                    &params,
                    rel_time,
                )
            } else {
                CHHapticEvent::initWithEventType_parameters_relativeTime_duration(
                    CHHapticEvent::alloc(),
                    CHHapticEventTypeHapticContinuous,
                    &params,
                    rel_time,
                    duration_sec,
                )
            }
        }
    }

    /// Returns a 2-event CoreHaptics recipe `(rel_time_s, dur_s, intensity, sharpness)` for
    /// signature high-impact cues (`dur_s == 0.0` denotes a crisp transient event).
    const fn multi_event_recipe(cue: HapticCue) -> Option<[(f64, f64, f32, f32); 2]> {
        match cue {
            HapticCue::KillConfirm => Some([(0.0, 0.0, 0.80, 0.90), (0.055, 0.065, 0.72, 0.75)]),
            HapticCue::HeadshotConfirm => Some([(0.0, 0.0, 0.92, 0.98), (0.032, 0.0, 0.65, 0.92)]),
            HapticCue::ShieldBreak => Some([(0.0, 0.0, 0.95, 0.88), (0.035, 0.110, 0.82, 0.45)]),
            HapticCue::CpCapture => Some([(0.0, 0.0, 0.58, 0.72), (0.075, 0.070, 0.74, 0.82)]),
            HapticCue::SubsystemDestroy => {
                Some([(0.0, 0.095, 1.00, 0.62), (0.115, 0.105, 0.85, 0.30)])
            }
            HapticCue::PlayerEliminated => {
                Some([(0.0, 0.100, 0.92, 0.35), (0.105, 0.095, 0.48, 0.18)])
            }
            _ => None,
        }
    }

    #[inline(never)]
    fn build_pattern(cue: HapticCue) -> Option<Retained<CHHapticPattern>> {
        let spec = cue.rumble_profile();
        let intensity = spec.core_haptics_intensity();
        if intensity <= 0.0 || spec.duration_ms == 0 {
            return None;
        }
        unsafe {
            let dyn_params = NSArray::<CHHapticDynamicParameter>::new();
            if let Some([a, b]) = multi_event_recipe(cue) {
                let ev0 = make_event(a.0, a.1, a.2, a.3);
                let ev1 = make_event(b.0, b.1, b.2, b.3);
                let events = NSArray::from_slice(&[&*ev0, &*ev1]);
                CHHapticPattern::initWithEvents_parameters_error(
                    CHHapticPattern::alloc(),
                    &events,
                    &dyn_params,
                )
                .ok()
            } else {
                let dur = if spec.is_transient() {
                    0.0
                } else {
                    f64::from(spec.duration_ms) * 0.001
                };
                let ev = make_event(0.0, dur, intensity, spec.sharpness);
                let events = NSArray::from_slice(&[&*ev]);
                CHHapticPattern::initWithEvents_parameters_error(
                    CHHapticPattern::alloc(),
                    &events,
                    &dyn_params,
                )
                .ok()
            }
        }
    }

    fn find_haptic_controller() -> Option<Retained<GCController>> {
        unsafe {
            let controllers = GCController::controllers();
            controllers
                .iter()
                .find(|c| c.extendedGamepad().is_some() && c.haptics().is_some())
                .or_else(|| controllers.iter().find(|c| c.haptics().is_some()))
        }
    }

    #[inline(never)]
    pub(super) fn actuate_controller(slot: &mut Option<ControllerHaptics>, cue: HapticCue) {
        autoreleasepool(|_| {
            let Some(ctrl) = find_haptic_controller() else {
                *slot = None;
                return;
            };
            let need_new = match slot.as_ref() {
                Some(state) => {
                    !state.matches_controller(&ctrl) || state.needs_rebuild.load(Ordering::Acquire)
                }
                None => true,
            };
            if need_new {
                drop(slot.take());
                *slot = ControllerHaptics::create_for(ctrl);
            }
            if let Some(state) = slot.as_mut()
                && !state.play_cue(cue)
            {
                *slot = None;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_cooldown_blocks_buzz_between_distinct_cues() {
        let mut throttle = HapticsThrottle::new(true);

        throttle.queue(HapticCue::HeavyShot);
        assert_eq!(throttle.resolve(0.0), Some(HapticPattern::Alignment));

        // 0.05s and +0.07s (= 0.120s < 0.125s): still inside global cooldown
        throttle.queue(HapticCue::KillConfirm);
        assert_eq!(throttle.resolve(0.05), None);
        throttle.queue(HapticCue::ShieldBreak);
        assert_eq!(throttle.resolve(0.07), None);

        // +0.005s reaches exact 0.125s global cooldown boundary -> fires cleanly
        throttle.queue(HapticCue::VehicleBoard);
        assert_eq!(throttle.resolve(0.005), Some(HapticPattern::LevelChange));
    }

    #[test]
    fn hit_confirm_per_cue_cooldown_suppresses_rapid_fire_spam() {
        let mut throttle = HapticsThrottle::new(true);
        let mut fired = 0usize;

        // Simulate 1 second of 60 Hz continuous automatic-rifle hits (60 hits/sec)
        for frame in 0..60 {
            throttle.queue(HapticCue::HitConfirm);
            let dt = if frame == 0 { 0.0 } else { 1.0 / 60.0 };
            if let Some(pat) = throttle.resolve(dt) {
                assert_eq!(pat, HapticPattern::Alignment);
                fired += 1;
            }
        }
        // With 0.18s per-cue cooldown at 60 Hz (11 ticks = 0.1833s), expect 6 pulses max in 1.0s
        assert!(
            (5..=6).contains(&fired),
            "expected 5..=6 throttled HitConfirm pulses over 1s, got {fired}"
        );
    }

    #[test]
    fn same_frame_priority_preemption_prefers_kill_over_hit() {
        let mut throttle = HapticsThrottle::new(true);

        // HitConfirm (Low) followed by KillConfirm (High) on same tick -> LevelChange
        throttle.queue(HapticCue::HitConfirm);
        throttle.queue(HapticCue::KillConfirm);
        assert_eq!(throttle.pending(), Some(HapticCue::KillConfirm));
        assert_eq!(throttle.resolve(0.0), Some(HapticPattern::LevelChange));

        // Reverse order: KillConfirm (High) then HitConfirm (Low) -> High stays dominant
        throttle.queue(HapticCue::ShieldBreak);
        throttle.queue(HapticCue::HeavyDamage);
        throttle.queue(HapticCue::HitConfirm);
        assert_eq!(throttle.pending(), Some(HapticCue::ShieldBreak));
        assert_eq!(throttle.resolve(0.20), Some(HapticPattern::LevelChange));

        // Medium beats Low: HeavyDamage preempts HitConfirm
        throttle.queue(HapticCue::HitConfirm);
        throttle.queue(HapticCue::HeavyDamage);
        assert_eq!(throttle.pending(), Some(HapticCue::HeavyDamage));
        assert_eq!(throttle.resolve(0.20), Some(HapticPattern::Generic));
    }

    #[test]
    fn disabled_and_headless_modes_suppress_all_cues() {
        let mut disabled = HapticsThrottle::new(false);
        disabled.queue(HapticCue::KillConfirm);
        assert_eq!(disabled.pending(), None);
        assert_eq!(disabled.resolve(1.0), None);

        // Disabling mid-frame discards any already-queued cue
        let mut toggled = HapticsThrottle::new(true);
        toggled.queue(HapticCue::CpCapture);
        assert_eq!(toggled.pending(), Some(HapticCue::CpCapture));
        toggled.set_enabled(false);
        assert_eq!(toggled.pending(), None);
        assert_eq!(toggled.resolve(1.0), None);

        // Headless HapticsEngine strictly never resolves even if set_enabled(true) is called
        let mut headless = HapticsEngine::new(true, true);
        assert!(!headless.is_enabled());
        headless.set_enabled(true);
        assert!(!headless.is_enabled());
        headless.queue(HapticCue::KillConfirm);
        headless.queue(HapticCue::ExplosionNear);
        assert_eq!(headless.flush(1.0), None);
        assert_eq!(headless.flush_rumble(1.0), None);
        assert_eq!(headless.take_rumble_packed(), 0);
    }

    #[test]
    fn every_trackpad_cue_metadata_matches_prd_046_table_unchanged() {
        assert_eq!(GLOBAL_COOLDOWN_SEC, 0.125);
        assert_eq!(HapticCue::TRACKPAD_COUNT, 11);
        assert_eq!(HapticCue::COUNT, 22);

        let expected: [(HapticCue, HapticPriority, HapticPattern, f32); HapticCue::TRACKPAD_COUNT] = [
            (
                HapticCue::KillConfirm,
                HapticPriority::High,
                HapticPattern::LevelChange,
                0.14,
            ),
            (
                HapticCue::ShieldBreak,
                HapticPriority::High,
                HapticPattern::LevelChange,
                0.50,
            ),
            (
                HapticCue::CpCapture,
                HapticPriority::High,
                HapticPattern::LevelChange,
                0.50,
            ),
            (
                HapticCue::VehicleBoard,
                HapticPriority::High,
                HapticPattern::LevelChange,
                0.25,
            ),
            (
                HapticCue::HeavyDamage,
                HapticPriority::Medium,
                HapticPattern::Generic,
                0.26,
            ),
            (
                HapticCue::HeavyShot,
                HapticPriority::Medium,
                HapticPattern::Alignment,
                0.22,
            ),
            (
                HapticCue::TargetLock,
                HapticPriority::Medium,
                HapticPattern::Alignment,
                0.20,
            ),
            (
                HapticCue::WeaponOverheat,
                HapticPriority::Medium,
                HapticPattern::Alignment,
                0.45,
            ),
            (
                HapticCue::HardLanding,
                HapticPriority::Medium,
                HapticPattern::Generic,
                0.30,
            ),
            (
                HapticCue::HitConfirm,
                HapticPriority::Low,
                HapticPattern::Alignment,
                0.18,
            ),
            (
                HapticCue::UiSelect,
                HapticPriority::Low,
                HapticPattern::Alignment,
                0.10,
            ),
        ];
        for (i, (cue, prio, pat, cd)) in expected.into_iter().enumerate() {
            assert_eq!(cue.index(), i);
            assert!(cue.trackpad_enabled());
            assert_eq!(HapticCue::from_index(i), Some(cue));
            assert_eq!(cue.priority(), prio);
            assert_eq!(cue.pattern(), pat);
            assert!((cue.cooldown_sec() - cd).abs() < 1e-6);
        }
        assert_eq!(HapticCue::from_index(HapticCue::COUNT), None);
    }

    #[test]
    fn new_rich_rumble_cues_are_strictly_disabled_on_trackpad_and_fire_on_rumble() {
        let rich_only = [
            HapticCue::PrimaryShot,
            HapticCue::VehicleFire,
            HapticCue::OrdnanceLaunch,
            HapticCue::HeadshotConfirm,
            HapticCue::LightDamage,
            HapticCue::ExplosionNear,
            HapticCue::DashBurst,
            HapticCue::JetpackPulse,
            HapticCue::AfterburnerPulse,
            HapticCue::SubsystemDestroy,
            HapticCue::PlayerEliminated,
        ];
        assert_eq!(
            rich_only.len(),
            HapticCue::COUNT - HapticCue::TRACKPAD_COUNT
        );

        for cue in rich_only {
            assert!(
                !cue.trackpad_enabled(),
                "{cue:?} MUST have trackpad_enabled() == false"
            );

            // Trackpad throttle strictly ignores every new rich cue
            let mut tp = HapticsThrottle::new(true);
            tp.queue(cue);
            assert_eq!(tp.pending(), None, "trackpad throttle must ignore {cue:?}");
            assert_eq!(tp.resolve_cue(1.0), None);

            // HapticsEngine::flush() (trackpad return) strictly returns None for every new cue
            let mut eng_tp = HapticsEngine::new(true, false);
            eng_tp.queue(cue);
            assert_eq!(
                eng_tp.flush(1.0),
                None,
                "HapticsEngine::flush must never actuate trackpad for {cue:?}"
            );

            // HapticsEngine::flush_rumble() fires cleanly and packs non-zero u32
            let mut eng_rb = HapticsEngine::new(true, false);
            eng_rb.queue(cue);
            assert_eq!(eng_rb.flush_rumble(1.0), Some(cue));
            let packed = eng_rb.take_rumble_packed();
            assert_ne!(packed, 0, "packed u32 must be non-zero for {cue:?}");
            assert_eq!(packed, cue.pack_u32());
        }
    }

    #[test]
    fn trackpad_and_rumble_throttles_operate_independently() {
        let mut engine = HapticsEngine::new(true, false);

        // Dense PrimaryShot rumble ticks never touch trackpad global cooldown
        engine.queue(HapticCue::PrimaryShot);
        assert_eq!(engine.flush(0.0), None);

        // Immediately (0.01s later < 0.125s trackpad cooldown), trackpad cue STILL fires cleanly!
        engine.queue(HapticCue::HitConfirm);
        assert_eq!(engine.flush(0.01), Some(HapticPattern::Alignment));

        // Now trackpad is inside its 0.125s cooldown (0.06s < 0.125s), while rumble's 0.055s
        // cooldown has already elapsed -> rumble fires while trackpad stays quiet!
        let mut rb = RumbleThrottle::new(true);
        rb.queue(HapticCue::PrimaryShot);
        assert_eq!(rb.resolve_cue(0.0), Some(HapticCue::PrimaryShot));
        rb.queue(HapticCue::DashBurst);
        assert_eq!(rb.resolve_cue(0.04), None); // 0.04 < 0.055
        rb.queue(HapticCue::DashBurst);
        assert_eq!(rb.resolve_cue(0.02), Some(HapticCue::DashBurst)); // 0.06 >= 0.055
    }

    #[test]
    fn rumble_profiles_are_bounded_calibrated_and_match_prd_062_table() {
        for cue in HapticCue::ALL {
            let spec = cue.rumble_profile();
            assert!(
                (1..=255).contains(&spec.duration_ms),
                "dur out of bounds for {cue:?}"
            );
            assert!(
                (0.0..=1.0).contains(&spec.strong),
                "strong out of bounds for {cue:?}"
            );
            assert!(
                (0.0..=1.0).contains(&spec.weak),
                "weak out of bounds for {cue:?}"
            );
            assert!(
                (0.0..=1.0).contains(&spec.sharpness),
                "sharpness out of bounds for {cue:?}"
            );
            assert!(
                spec.core_haptics_intensity() > 0.0 && spec.core_haptics_intensity() <= 1.0,
                "invalid CoreHaptics intensity for {cue:?}"
            );
            assert!(
                cue.rumble_cooldown_sec() >= 0.07 && cue.rumble_cooldown_sec() <= 0.55,
                "unexpected rumble cooldown for {cue:?}: {}",
                cue.rumble_cooldown_sec()
            );
        }

        // Verify signature PRD 062 dynamic range highlights
        assert!((HapticCue::KillConfirm.rumble_profile().strong - 0.72).abs() < 1e-6);
        assert!((HapticCue::KillConfirm.rumble_profile().weak - 0.55).abs() < 1e-6);
        assert!((HapticCue::ShieldBreak.rumble_profile().strong - 0.85).abs() < 1e-6);
        assert!((HapticCue::ShieldBreak.rumble_profile().weak - 0.72).abs() < 1e-6);
        assert!((HapticCue::HeavyDamage.rumble_profile().strong - 0.92).abs() < 1e-6);
        assert!((HapticCue::HeavyDamage.rumble_profile().weak - 0.60).abs() < 1e-6);
        assert!((HapticCue::HeavyShot.rumble_profile().strong - 0.62).abs() < 1e-6);
        assert!((HapticCue::HeavyShot.rumble_profile().weak - 0.38).abs() < 1e-6);
        assert!((HapticCue::CpCapture.rumble_profile().strong - 0.65).abs() < 1e-6);
        assert!((HapticCue::CpCapture.rumble_profile().weak - 0.45).abs() < 1e-6);
        assert!((HapticCue::HardLanding.rumble_profile().strong - 0.70).abs() < 1e-6);
        assert!((HapticCue::HardLanding.rumble_profile().weak - 0.28).abs() < 1e-6);
        assert!((HapticCue::HitConfirm.rumble_profile().weak - 0.30).abs() < 1e-6);
        assert!((HapticCue::UiSelect.rumble_profile().weak - 0.18).abs() < 1e-6);
        assert!((HapticCue::ExplosionNear.rumble_profile().strong - 0.90).abs() < 1e-6);
        assert!((HapticCue::SubsystemDestroy.rumble_profile().strong - 1.00).abs() < 1e-6);
        assert!((HapticCue::PlayerEliminated.rumble_profile().strong - 0.92).abs() < 1e-6);
    }

    #[test]
    fn pack_u32_roundtrips_all_cues_with_zero_reserved_for_none() {
        assert_eq!(HapticCue::unpack_u32(0), None);
        assert_eq!(HapticCue::unpack_u32(23u32 << 24), None);
        assert_eq!(HapticCue::unpack_u32(255u32 << 24), None);

        for cue in HapticCue::ALL {
            let spec = cue.rumble_profile();
            let packed = cue.pack_u32();
            assert_ne!(packed, 0, "packed cue must never be 0 for {cue:?}");
            assert_eq!((packed >> 24) & 0xFF, (cue.index() as u32) + 1);
            assert_eq!(packed & 0xFF, u32::from(spec.duration_ms));

            let (dec_cue, dec_dur, dec_strong, dec_weak) =
                HapticCue::unpack_u32(packed).expect("valid packed cue must decode");
            assert_eq!(dec_cue, cue);
            assert_eq!(dec_dur, spec.duration_ms);
            assert!(
                (dec_strong - spec.strong).abs() <= 0.5 / 255.0 + 1e-6,
                "strong quantization drift for {cue:?}: {dec_strong} vs {}",
                spec.strong
            );
            assert!(
                (dec_weak - spec.weak).abs() <= 0.5 / 255.0 + 1e-6,
                "weak quantization drift for {cue:?}: {dec_weak} vs {}",
                spec.weak
            );
        }
    }

    #[test]
    fn engine_flush_rumble_and_take_rumble_packed_respect_priority_cooldown_and_toggle() {
        let mut engine = HapticsEngine::new(true, false);
        assert_eq!(engine.take_rumble_packed(), 0);

        // Same-frame priority preemption: KillConfirm beats HitConfirm
        engine.queue(HapticCue::HitConfirm);
        engine.queue(HapticCue::KillConfirm);
        assert_eq!(engine.flush_rumble(0.0), Some(HapticCue::KillConfirm));
        let packed = engine.take_rumble_packed();
        assert_eq!(packed, HapticCue::KillConfirm.pack_u32());
        // Single-shot consumption clears back to 0
        assert_eq!(engine.take_rumble_packed(), 0);

        // Rumble global cooldown (0.055s) blocks follow-up rumble at 0.04s
        engine.queue(HapticCue::ShieldBreak);
        assert_eq!(engine.flush_rumble(0.04), None);
        assert_eq!(engine.take_rumble_packed(), 0);

        // After 0.055s global cooldown elapses (+0.02s = 0.06s), new cue fires cleanly
        engine.queue(HapticCue::HeavyShot);
        assert_eq!(engine.flush_rumble(0.02), Some(HapticCue::HeavyShot));
        assert_eq!(engine.take_rumble_packed(), HapticCue::HeavyShot.pack_u32());

        // Disabling haptics (Pause [H] OFF) disables BOTH trackpad and rumble cleanly
        engine.queue(HapticCue::UiSelect);
        assert_eq!(engine.flush_rumble(0.20), Some(HapticCue::UiSelect));
        engine.set_enabled(false);
        assert!(!engine.is_enabled());
        assert_eq!(engine.take_rumble_packed(), 0);
        engine.queue(HapticCue::HeavyDamage);
        engine.queue(HapticCue::ExplosionNear);
        assert_eq!(engine.flush(0.50), None);
        engine.queue(HapticCue::HeavyDamage);
        engine.queue(HapticCue::ExplosionNear);
        assert_eq!(engine.flush_rumble(0.50), None);
        assert_eq!(engine.take_rumble_packed(), 0);

        // Re-enabling (Pause [H] ON) immediately allows UiSelect confirmation tick on both channels
        engine.set_enabled(true);
        assert!(engine.is_enabled());
        engine.queue(HapticCue::UiSelect);
        assert_eq!(engine.flush_rumble(0.50), Some(HapticCue::UiSelect));
        assert_eq!(engine.take_rumble_packed(), HapticCue::UiSelect.pack_u32());
        assert_eq!(engine.take_rumble_packed(), 0);
    }

    #[test]
    fn rumble_high_priority_bypasses_low_medium_global_cooldown_while_respecting_per_cue_cd() {
        let mut rb = RumbleThrottle::new(true);

        // Low-priority PrimaryShot fires -> arms 0.055s global cooldown
        rb.queue(HapticCue::PrimaryShot);
        assert_eq!(rb.resolve_cue(0.0), Some(HapticCue::PrimaryShot));

        // 1 frame later (16.7ms < 55ms), High-priority KillConfirm bypasses global cooldown!
        rb.queue(HapticCue::KillConfirm);
        assert_eq!(rb.resolve_cue(1.0 / 60.0), Some(HapticCue::KillConfirm));

        // 1 frame after a High cue, another High cue (ShieldBreak) is still gated by global cooldown
        rb.queue(HapticCue::ShieldBreak);
        assert_eq!(rb.resolve_cue(1.0 / 60.0), None);

        // After global cooldown elapses (0.06s), Medium VehicleFire fires -> arms 0.055s global cd
        rb.queue(HapticCue::VehicleFire);
        assert_eq!(rb.resolve_cue(0.06), Some(HapticCue::VehicleFire));

        // 1 frame later (total 0.093s since KillConfirm < 0.10s KillConfirm per-cue cd):
        // KillConfirm is still blocked by its own per-cue cooldown...
        rb.queue(HapticCue::KillConfirm);
        assert_eq!(rb.resolve_cue(1.0 / 60.0), None);

        // ...while a distinct High cue (HeadshotConfirm) immediately bypasses Medium's global cd!
        rb.queue(HapticCue::HeadshotConfirm);
        assert_eq!(rb.resolve_cue(0.0), Some(HapticCue::HeadshotConfirm));
    }
}
