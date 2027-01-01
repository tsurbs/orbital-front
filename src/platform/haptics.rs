//! Unified subtle trackpad & controller haptic feedback engine (PRD 046 & PRD 056).
//!
//! Provides a pure-Rust, zero-allocation priority/cooldown throttle (`HapticsThrottle`)
//! and calibrated dual-motor rumble table (`RumbleSpec`) paired with:
//! - Safe `objc2-app-kit` `NSHapticFeedbackManager` actuation for MacBook Force Touch trackpads.
//! - Safe `objc2-game-controller` + `objc2-core-haptics` `CHHapticEngine` actuation for native
//!   macOS Xbox / DualSense / MFi controllers.
//! - Zero-allocation packed `u32` rumble descriptors (`flush_rumble` / `take_rumble_packed`) for
//!   the browser WebAssembly W3C Gamepad Haptics frontend.
//!
//! Strictly a no-op in headless runs, `--no-haptics`, unit tests, and non-macOS native builds.

/// Minimum wall-clock interval between any two haptic actuations so dense
/// combat never collapses into a continuous buzz.
pub const GLOBAL_COOLDOWN_SEC: f32 = 0.125;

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

/// Calibrated dual-motor controller rumble profile mapped 1:1 from `HapticCue`.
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
    /// Peak CoreHaptics intensity in `[0.0, 1.0]` preserving the subtle calibrated hierarchy.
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

/// Player-only tactile cues tuned for "slightly more tactile" subtle Force Touch and controller feedback.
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
}

const fn pack_meta(p: HapticPriority, pat: HapticPattern, cd_cs: u8) -> u16 {
    ((p as u16) << 10) | ((pat as u16) << 8) | (cd_cs as u16)
}

const CUE_META: [u16; HapticCue::COUNT] = [
    pack_meta(HapticPriority::High, HapticPattern::LevelChange, 14), // KillConfirm
    pack_meta(HapticPriority::High, HapticPattern::LevelChange, 50), // ShieldBreak
    pack_meta(HapticPriority::High, HapticPattern::LevelChange, 50), // CpCapture
    pack_meta(HapticPriority::High, HapticPattern::LevelChange, 25), // VehicleBoard
    pack_meta(HapticPriority::Medium, HapticPattern::Generic, 26),   // HeavyDamage
    pack_meta(HapticPriority::Medium, HapticPattern::Alignment, 22), // HeavyShot
    pack_meta(HapticPriority::Medium, HapticPattern::Alignment, 20), // TargetLock
    pack_meta(HapticPriority::Medium, HapticPattern::Alignment, 45), // WeaponOverheat
    pack_meta(HapticPriority::Medium, HapticPattern::Generic, 30),   // HardLanding
    pack_meta(HapticPriority::Low, HapticPattern::Alignment, 18),    // HitConfirm
    pack_meta(HapticPriority::Low, HapticPattern::Alignment, 10),    // UiSelect
];

const RUMBLE_SPECS: [RumbleSpec; HapticCue::COUNT] = [
    // KillConfirm
    RumbleSpec {
        duration_ms: 95,
        strong: 0.55,
        weak: 0.35,
        sharpness: 0.80,
    },
    // ShieldBreak
    RumbleSpec {
        duration_ms: 120,
        strong: 0.65,
        weak: 0.55,
        sharpness: 0.65,
    },
    // CpCapture
    RumbleSpec {
        duration_ms: 110,
        strong: 0.45,
        weak: 0.30,
        sharpness: 0.70,
    },
    // VehicleBoard
    RumbleSpec {
        duration_ms: 70,
        strong: 0.40,
        weak: 0.20,
        sharpness: 0.60,
    },
    // HeavyDamage
    RumbleSpec {
        duration_ms: 130,
        strong: 0.75,
        weak: 0.45,
        sharpness: 0.35,
    },
    // HeavyShot
    RumbleSpec {
        duration_ms: 65,
        strong: 0.38,
        weak: 0.22,
        sharpness: 0.75,
    },
    // TargetLock
    RumbleSpec {
        duration_ms: 38,
        strong: 0.0,
        weak: 0.22,
        sharpness: 0.90,
    },
    // WeaponOverheat
    RumbleSpec {
        duration_ms: 90,
        strong: 0.25,
        weak: 0.45,
        sharpness: 0.85,
    },
    // HardLanding
    RumbleSpec {
        duration_ms: 85,
        strong: 0.50,
        weak: 0.18,
        sharpness: 0.30,
    },
    // HitConfirm
    RumbleSpec {
        duration_ms: 28,
        strong: 0.0,
        weak: 0.18,
        sharpness: 0.95,
    },
    // UiSelect
    RumbleSpec {
        duration_ms: 22,
        strong: 0.0,
        weak: 0.12,
        sharpness: 0.95,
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
    pub const COUNT: usize = 11;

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

    #[inline]
    pub const fn priority(self) -> HapticPriority {
        match (CUE_META[self as usize] >> 10) & 3 {
            2 => HapticPriority::High,
            1 => HapticPriority::Medium,
            _ => HapticPriority::Low,
        }
    }

    #[inline]
    pub const fn pattern(self) -> HapticPattern {
        match (CUE_META[self as usize] >> 8) & 3 {
            2 => HapticPattern::LevelChange,
            1 => HapticPattern::Alignment,
            _ => HapticPattern::Generic,
        }
    }

    #[inline]
    pub const fn cooldown_sec(self) -> f32 {
        ((CUE_META[self as usize] & 0xFF) as f32) * 0.01
    }

    /// Returns the calibrated subtle dual-motor rumble profile for this cue.
    #[inline]
    pub const fn rumble_profile(self) -> RumbleSpec {
        RUMBLE_SPECS[self as usize]
    }

    /// Packs `(duration_ms, strong, weak, cue_id + 1)` into a zero-allocation `u32`
    /// for WASM C-ABI export (`0` unambiguously denotes no haptic event).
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
}

/// Pure-Rust, hardware-free haptic priority & cooldown state machine.
#[derive(Debug, Clone)]
pub struct HapticsThrottle {
    enabled: bool,
    pending: Option<HapticCue>,
    global_cooldown: f32,
    cue_cooldowns: [f32; HapticCue::COUNT],
}

impl HapticsThrottle {
    pub const fn new(enabled: bool) -> Self {
        Self {
            enabled,
            pending: None,
            global_cooldown: 0.0,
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

    /// Queues a player haptic cue for the current frame; highest priority wins.
    #[inline]
    pub fn queue(&mut self, cue: HapticCue) {
        if self.enabled {
            HapticCue::merge_pending(&mut self.pending, cue);
        }
    }

    /// Advances wall-clock cooldowns by `dt` seconds and resolves at most one
    /// winning cue for this frame.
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

/// Platform haptics controller wrapping `HapticsThrottle`, native macOS trackpad
/// (`NSHapticFeedbackManager`) + controller (`CoreHaptics`) actuation, and the
/// zero-allocation packed `u32` Web rumble latch.
#[derive(Debug)]
pub struct HapticsEngine {
    throttle: HapticsThrottle,
    headless: bool,
    pending_rumble_packed: u32,
    #[cfg(all(target_os = "macos", not(test)))]
    controller: Option<macos_controller_haptics::ControllerHaptics>,
}

impl HapticsEngine {
    pub const fn new(enabled: bool, headless: bool) -> Self {
        Self {
            throttle: HapticsThrottle::new(enabled && !headless),
            headless,
            pending_rumble_packed: 0,
            #[cfg(all(target_os = "macos", not(test)))]
            controller: None,
        }
    }

    #[inline]
    pub const fn is_enabled(&self) -> bool {
        !self.headless && self.throttle.is_enabled()
    }

    #[inline]
    pub fn set_enabled(&mut self, enabled: bool) {
        let next = enabled && !self.headless;
        self.throttle.set_enabled(next);
        if !next {
            self.pending_rumble_packed = 0;
            #[cfg(all(target_os = "macos", not(test)))]
            if let Some(ctrl) = self.controller.as_mut() {
                ctrl.stop();
            }
        }
    }

    #[inline]
    pub fn queue(&mut self, cue: HapticCue) {
        if !self.headless {
            self.throttle.queue(cue);
        }
    }

    /// Advances cooldown timers by `dt` and performs at most one native trackpad
    /// detent plus connected controller CoreHaptics pulse on interactive macOS builds.
    #[inline(never)]
    pub fn flush(&mut self, dt: f32) -> Option<HapticPattern> {
        if self.headless {
            self.throttle.set_enabled(false);
            self.pending_rumble_packed = 0;
            return None;
        }
        let cue = self.throttle.resolve_cue(dt)?;
        let pattern = cue.pattern();
        actuate_trackpad(pattern);
        #[cfg(all(target_os = "macos", not(test)))]
        macos_controller_haptics::actuate_controller(&mut self.controller, cue);
        Some(pattern)
    }

    /// Advances cooldown timers by `dt` and resolves at most one winning cue without
    /// invoking native OS haptics (used by the WebAssembly frontend and pure-Rust tests).
    /// Latches the packed `u32` rumble descriptor for `take_rumble_packed()`.
    #[inline(never)]
    pub fn flush_rumble(&mut self, dt: f32) -> Option<HapticCue> {
        if self.headless {
            self.throttle.set_enabled(false);
            self.pending_rumble_packed = 0;
            return None;
        }
        let cue = self.throttle.resolve_cue(dt)?;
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

    #[inline(never)]
    fn build_pattern(cue: HapticCue) -> Option<Retained<CHHapticPattern>> {
        let spec = cue.rumble_profile();
        let intensity = spec.core_haptics_intensity();
        if intensity <= 0.0 || spec.duration_ms == 0 {
            return None;
        }
        unsafe {
            let p_intensity = CHHapticEventParameter::initWithParameterID_value(
                CHHapticEventParameter::alloc(),
                CHHapticEventParameterIDHapticIntensity,
                intensity,
            );
            let p_sharpness = CHHapticEventParameter::initWithParameterID_value(
                CHHapticEventParameter::alloc(),
                CHHapticEventParameterIDHapticSharpness,
                spec.sharpness.clamp(0.0, 1.0),
            );
            let params = NSArray::from_slice(&[&*p_intensity, &*p_sharpness]);
            let event = if spec.is_transient() {
                CHHapticEvent::initWithEventType_parameters_relativeTime(
                    CHHapticEvent::alloc(),
                    CHHapticEventTypeHapticTransient,
                    &params,
                    0.0,
                )
            } else {
                CHHapticEvent::initWithEventType_parameters_relativeTime_duration(
                    CHHapticEvent::alloc(),
                    CHHapticEventTypeHapticContinuous,
                    &params,
                    0.0,
                    f64::from(spec.duration_ms) * 0.001,
                )
            };
            let events = NSArray::from_slice(&[&*event]);
            let dyn_params = NSArray::<CHHapticDynamicParameter>::new();
            CHHapticPattern::initWithEvents_parameters_error(
                CHHapticPattern::alloc(),
                &events,
                &dyn_params,
            )
            .ok()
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

        // Medium beats Low: HeavyShot preempts UiSelect/HitConfirm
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
        assert_eq!(headless.flush(1.0), None);
        assert_eq!(headless.flush_rumble(1.0), None);
        assert_eq!(headless.take_rumble_packed(), 0);
    }

    #[test]
    fn every_cue_metadata_matches_prd_046_table() {
        let expected: [(HapticCue, HapticPriority, HapticPattern, f32); HapticCue::COUNT] = [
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
            assert_eq!(HapticCue::from_index(i), Some(cue));
            assert_eq!(cue.priority(), prio);
            assert_eq!(cue.pattern(), pat);
            assert!((cue.cooldown_sec() - cd).abs() < 1e-6);
        }
        assert_eq!(HapticCue::from_index(HapticCue::COUNT), None);
    }

    #[test]
    fn rumble_profiles_are_bounded_calibrated_and_match_prd_056_table() {
        let expected: [(HapticCue, u16, f32, f32, f32, bool); HapticCue::COUNT] = [
            (HapticCue::KillConfirm, 95, 0.55, 0.35, 0.80, false),
            (HapticCue::ShieldBreak, 120, 0.65, 0.55, 0.65, false),
            (HapticCue::CpCapture, 110, 0.45, 0.30, 0.70, false),
            (HapticCue::VehicleBoard, 70, 0.40, 0.20, 0.60, false),
            (HapticCue::HeavyDamage, 130, 0.75, 0.45, 0.35, false),
            (HapticCue::HeavyShot, 65, 0.38, 0.22, 0.75, false),
            (HapticCue::TargetLock, 38, 0.0, 0.22, 0.90, true),
            (HapticCue::WeaponOverheat, 90, 0.25, 0.45, 0.85, false),
            (HapticCue::HardLanding, 85, 0.50, 0.18, 0.30, false),
            (HapticCue::HitConfirm, 28, 0.0, 0.18, 0.95, true),
            (HapticCue::UiSelect, 22, 0.0, 0.12, 0.95, true),
        ];

        for (cue, dur, strong, weak, sharpness, transient) in expected {
            let spec = cue.rumble_profile();
            assert_eq!(spec.duration_ms, dur);
            assert!((spec.strong - strong).abs() < 1e-6);
            assert!((spec.weak - weak).abs() < 1e-6);
            assert!((spec.sharpness - sharpness).abs() < 1e-6);
            assert!((1..=255).contains(&spec.duration_ms));
            assert!((0.0..=1.0).contains(&spec.strong));
            assert!((0.0..=1.0).contains(&spec.weak));
            assert!((0.0..=1.0).contains(&spec.sharpness));
            assert!(
                spec.core_haptics_intensity() > 0.0 && spec.core_haptics_intensity() <= 0.75,
                "subtle calibration requires peak intensity in (0, 0.75], got {}",
                spec.core_haptics_intensity()
            );
            assert_eq!(spec.is_transient(), transient);
        }
    }

    #[test]
    fn pack_u32_roundtrips_all_cues_with_zero_reserved_for_none() {
        assert_eq!(HapticCue::unpack_u32(0), None);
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

        // Global cooldown (0.125s) blocks follow-up rumble
        engine.queue(HapticCue::ShieldBreak);
        assert_eq!(engine.flush_rumble(0.08), None);
        assert_eq!(engine.take_rumble_packed(), 0);

        // After global cooldown elapses, new cue fires cleanly
        engine.queue(HapticCue::HeavyShot);
        assert_eq!(engine.flush_rumble(0.05), Some(HapticCue::HeavyShot));
        assert_eq!(engine.take_rumble_packed(), HapticCue::HeavyShot.pack_u32());

        // Disabling haptics (Pause [H] OFF) clears pending latched rumble and blocks new cues
        engine.queue(HapticCue::UiSelect);
        assert_eq!(engine.flush_rumble(0.20), Some(HapticCue::UiSelect));
        engine.set_enabled(false);
        assert_eq!(engine.take_rumble_packed(), 0);
        engine.queue(HapticCue::HeavyDamage);
        assert_eq!(engine.flush_rumble(0.50), None);
        assert_eq!(engine.take_rumble_packed(), 0);

        // Re-enabling (Pause [H] ON) immediately allows UiSelect confirmation tick
        engine.set_enabled(true);
        engine.queue(HapticCue::UiSelect);
        assert_eq!(engine.flush_rumble(0.50), Some(HapticCue::UiSelect));
        assert_eq!(engine.take_rumble_packed(), HapticCue::UiSelect.pack_u32());
        assert_eq!(engine.take_rumble_packed(), 0);
    }
}
