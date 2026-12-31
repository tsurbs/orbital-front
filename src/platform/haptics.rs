//! Subtle macOS Force Touch trackpad haptic feedback engine (PRD 046).
//!
//! Provides a pure-Rust, zero-allocation priority/cooldown throttle (`HapticsThrottle`)
//! paired with a safe `objc2-app-kit` `NSHapticFeedbackManager` actuation wrapper
//! (`HapticsEngine`) that is strictly a no-op in headless runs, `--no-haptics`,
//! unit tests, and non-macOS builds.

/// Minimum wall-clock interval between any two trackpad actuations so dense
/// combat never collapses into a continuous buzz.
pub const GLOBAL_COOLDOWN_SEC: f32 = 0.125;

const COOLDOWN_EPS: f32 = 1e-5;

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

/// Player-only tactile cues tuned for "slightly more tactile" subtle Force Touch feedback.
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

impl HapticCue {
    pub const COUNT: usize = 11;

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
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
    /// pattern to actuate for this frame.
    pub fn resolve(&mut self, dt: f32) -> Option<HapticPattern> {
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
        Some(cue.pattern())
    }
}

/// Platform haptics controller wrapping `HapticsThrottle` and safe macOS
/// `NSHapticFeedbackManager` actuation.
#[derive(Debug, Clone)]
pub struct HapticsEngine {
    throttle: HapticsThrottle,
    headless: bool,
}

impl HapticsEngine {
    pub const fn new(enabled: bool, headless: bool) -> Self {
        Self {
            throttle: HapticsThrottle::new(enabled && !headless),
            headless,
        }
    }

    #[inline]
    pub const fn is_enabled(&self) -> bool {
        !self.headless && self.throttle.is_enabled()
    }

    #[inline]
    pub fn set_enabled(&mut self, enabled: bool) {
        self.throttle.set_enabled(enabled && !self.headless);
    }

    #[inline]
    pub fn queue(&mut self, cue: HapticCue) {
        if !self.headless {
            self.throttle.queue(cue);
        }
    }

    /// Advances cooldown timers by `dt` and performs at most one native trackpad
    /// detent on interactive macOS builds.
    #[inline(never)]
    pub fn flush(&mut self, dt: f32) -> Option<HapticPattern> {
        if self.headless {
            self.throttle.set_enabled(false);
            return None;
        }
        let pattern = self.throttle.resolve(dt)?;
        actuate_platform(pattern);
        Some(pattern)
    }
}

#[cfg(all(target_os = "macos", not(test)))]
#[inline(never)]
fn actuate_platform(pattern: HapticPattern) {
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
fn actuate_platform(_pattern: HapticPattern) {}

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
            assert_eq!(cue.priority(), prio);
            assert_eq!(cue.pattern(), pat);
            assert!((cue.cooldown_sec() - cd).abs() < 1e-6);
        }
    }
}
