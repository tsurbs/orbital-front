//! Multi-dimensional class primary weapon arsenal (12 primaries: 2 per class)
//! and live in-match `MK I -> MK II -> MK III ELITE` award progression (PRD 033).

use crate::math::{Vec3, clamp, lerp};
use crate::types::{AudioCue, AwardTier, Faction, InfantryClass, SoundEvent, WeaponVariant};
use crate::world::{Projectile, ProjectileKind, ProjectileSource, World};

pub const WEAPON_COUNT: usize = 14;

/// `ProjectileKind::WeaponShot::flags` bitmask constants.
pub const FLAG_AMBUSH: u8 = 1 << 0;
pub const FLAG_CHARGED: u8 = 1 << 1;
pub const FLAG_SHIELD_BYPASS_HS: u8 = 1 << 2;
pub const FLAG_MK3_RAPID_VENT: u8 = 1 << 3;
pub const FLAG_MK3_AERIAL_SURGE: u8 = 1 << 4;
pub const FLAG_MK3_PHANTOM_RESET: u8 = 1 << 5;
pub const FLAG_MK3_SPARK_SPLASH: u8 = 1 << 6;

/// Intra-burst spacing for 3-round / 4-round burst weapons (seconds).
pub const BURST_SHOT_INTERVAL: f32 = 0.055;
/// Base Rotary Chaingun spool-up time at `MK I` (seconds).
pub const ROTARY_SPOOL_MK1: f32 = 0.42;
/// Base Charge Rail Rifle ADS charge time at `MK I` (seconds).
pub const RAIL_CHARGE_MK1: f32 = 1.00;
/// Minimum Charge Rail charge fraction to activate corridor piercing rail beam.
pub const RAIL_PIERCE_CHARGE_MIN: f32 = 0.85;
/// Plasma Mortar downward gravity (`m/s^2`).
pub const PLASMA_MORTAR_GRAVITY: f32 = 16.0;
/// Arc Scattergun pellet count per blast (1 center + 6 hexagonal cone ring).
pub const SCATTER_PELLET_COUNT: usize = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FireBehavior {
    Auto,
    AdsBurst3,
    Burst3,
    SpoolRotary,
    ChargeRail,
    ScatterPellet,
    ArcMortar,
    TwinAlternating,
    SemiAuto,
}

#[derive(Debug, Clone, Copy)]
pub struct WeaponSpec {
    pub id: u8,
    pub class: InfantryClass,
    pub variant: WeaponVariant,
    pub name: &'static str,
    pub short_name: &'static str,
    pub mk2_alert: &'static str,
    pub mk3_alert: &'static str,
    pub behavior: FireBehavior,
    pub damage: f32,
    pub speed: f32,
    pub cooldown: f32,
    pub heat: f32,
    pub spread_hip: f32,
    pub spread_ads: f32,
    pub airborne_spread_mul: f32,
    pub move_speed_mul: f32,
    pub recoil_bloom: f32,
    pub recoil_pitch: f32,
    pub headshot_mul: f32,
    pub shield_mul: f32,
    pub armor_mul: f32,
    pub falloff_start: f32,
    pub falloff_end: f32,
    pub falloff_min: f32,
    pub gravity: f32,
    pub splash_radius: f32,
    pub ttl: f32,
    pub emp_stall_sec: f32,
    pub suppressed: bool,
    pub ambush_mul: f32,
    pub scale: [f32; 3],
    pub color_vanguard: [f32; 4],
    pub color_dominion: [f32; 4],
    pub sound: SoundEvent,
    pub sound_pitch: f32,
}

impl WeaponSpec {
    /// True only for heavy / single-shot ordnance primaries (railgun, sniper DMR,
    /// hand-cannon, scattergun/shotgun, mortar) — never automatic or rapid-burst primaries.
    #[inline]
    pub const fn is_heavy_shot(&self) -> bool {
        matches!(
            self.behavior,
            FireBehavior::ChargeRail
                | FireBehavior::ScatterPellet
                | FireBehavior::ArcMortar
                | FireBehavior::SemiAuto
        )
    }
}

pub const WEAPON_SPECS: [WeaponSpec; WEAPON_COUNT] = [
    // 0: Trooper Primary A — PULSE RIFLE
    WeaponSpec {
        id: 0,
        class: InfantryClass::Trooper,
        variant: WeaponVariant::PrimaryA,
        name: "PULSE RIFLE",
        short_name: "PULSE RIFLE",
        mk2_alert: "WEAPON UPGRADED // MK II PULSE RIFLE",
        mk3_alert: "ELITE AWARD // MK III PULSE RIFLE",
        behavior: FireBehavior::AdsBurst3,
        damage: 27.0,
        speed: 275.0,
        cooldown: 0.14,
        heat: 0.068,
        spread_hip: 0.014,
        spread_ads: 0.004,
        airborne_spread_mul: 1.0,
        move_speed_mul: 1.0,
        recoil_bloom: 0.24,
        recoil_pitch: 0.015,
        headshot_mul: 1.45,
        shield_mul: 1.0,
        armor_mul: 1.0,
        falloff_start: 65.0,
        falloff_end: 125.0,
        falloff_min: 0.72,
        gravity: 0.0,
        splash_radius: 0.0,
        ttl: 1.8,
        emp_stall_sec: 0.0,
        suppressed: false,
        ambush_mul: 1.0,
        scale: [0.72, 0.72, 1.58],
        color_vanguard: [0.24, 0.90, 1.0, 1.0],
        color_dominion: [1.0, 0.26, 0.24, 1.0],
        sound: SoundEvent::BlasterFire,
        sound_pitch: 1.0,
    },
    // 1: Trooper Primary B — BREACHER CARBINE
    WeaponSpec {
        id: 1,
        class: InfantryClass::Trooper,
        variant: WeaponVariant::PrimaryB,
        name: "BREACHER CARBINE",
        short_name: "BREACHER CARBINE",
        mk2_alert: "WEAPON UPGRADED // MK II BREACHER CARBINE",
        mk3_alert: "ELITE AWARD // MK III BREACHER CARBINE",
        behavior: FireBehavior::Auto,
        damage: 21.0,
        speed: 250.0,
        cooldown: 0.095,
        heat: 0.052,
        spread_hip: 0.022,
        spread_ads: 0.010,
        airborne_spread_mul: 1.0,
        move_speed_mul: 1.0,
        recoil_bloom: 0.22,
        recoil_pitch: 0.013,
        headshot_mul: 1.40,
        shield_mul: 1.30,
        armor_mul: 1.0,
        falloff_start: 42.0,
        falloff_end: 85.0,
        falloff_min: 0.42,
        gravity: 0.0,
        splash_radius: 0.0,
        ttl: 1.4,
        emp_stall_sec: 0.0,
        suppressed: false,
        ambush_mul: 1.0,
        scale: [0.66, 0.66, 1.35],
        color_vanguard: [0.34, 0.96, 0.92, 1.0],
        color_dominion: [1.0, 0.34, 0.20, 1.0],
        sound: SoundEvent::BlasterFire,
        sound_pitch: 1.14,
    },
    // 2: Heavy Primary A — ROTARY CHAINGUN
    WeaponSpec {
        id: 2,
        class: InfantryClass::Heavy,
        variant: WeaponVariant::PrimaryA,
        name: "ROTARY CHAINGUN",
        short_name: "ROTARY CHAINGUN",
        mk2_alert: "WEAPON UPGRADED // MK II ROTARY CHAINGUN",
        mk3_alert: "ELITE AWARD // MK III ROTARY CHAINGUN",
        behavior: FireBehavior::SpoolRotary,
        damage: 17.0,
        speed: 245.0,
        cooldown: 0.069,
        heat: 0.036,
        spread_hip: 0.030,
        spread_ads: 0.015,
        airborne_spread_mul: 1.0,
        move_speed_mul: 0.75,
        recoil_bloom: 0.18,
        recoil_pitch: 0.011,
        headshot_mul: 1.35,
        shield_mul: 1.25,
        armor_mul: 1.25,
        falloff_start: 55.0,
        falloff_end: 115.0,
        falloff_min: 0.62,
        gravity: 0.0,
        splash_radius: 0.0,
        ttl: 1.8,
        emp_stall_sec: 0.0,
        suppressed: false,
        ambush_mul: 1.0,
        scale: [0.80, 0.80, 1.55],
        color_vanguard: [0.22, 0.82, 1.0, 1.0],
        color_dominion: [1.0, 0.24, 0.22, 1.0],
        sound: SoundEvent::HeavyFire,
        sound_pitch: 1.04,
    },
    // 3: Heavy Primary B — PLASMA MORTAR
    WeaponSpec {
        id: 3,
        class: InfantryClass::Heavy,
        variant: WeaponVariant::PrimaryB,
        name: "PLASMA MORTAR",
        short_name: "PLASMA MORTAR",
        mk2_alert: "WEAPON UPGRADED // MK II PLASMA MORTAR",
        mk3_alert: "ELITE AWARD // MK III PLASMA MORTAR",
        behavior: FireBehavior::ArcMortar,
        damage: 68.0,
        speed: 46.0,
        cooldown: 0.68,
        heat: 0.24,
        spread_hip: 0.010,
        spread_ads: 0.005,
        airborne_spread_mul: 1.0,
        move_speed_mul: 1.0,
        recoil_bloom: 0.36,
        recoil_pitch: 0.026,
        headshot_mul: 1.0,
        shield_mul: 1.15,
        armor_mul: 1.35,
        falloff_start: 0.0,
        falloff_end: 0.0,
        falloff_min: 1.0,
        gravity: PLASMA_MORTAR_GRAVITY,
        splash_radius: 4.5,
        ttl: 3.4,
        emp_stall_sec: 0.0,
        suppressed: false,
        ambush_mul: 1.0,
        scale: [0.95, 0.95, 0.95],
        color_vanguard: [0.28, 0.94, 1.0, 1.0],
        color_dominion: [1.0, 0.44, 0.14, 1.0],
        sound: SoundEvent::HeavyFire,
        sound_pitch: 0.78,
    },
    // 4: Marksman Primary A — CHARGE RAIL RIFLE
    WeaponSpec {
        id: 4,
        class: InfantryClass::Marksman,
        variant: WeaponVariant::PrimaryA,
        name: "CHARGE RAIL RIFLE",
        short_name: "CHARGE RAIL",
        mk2_alert: "WEAPON UPGRADED // MK II CHARGE RAIL RIFLE",
        mk3_alert: "ELITE AWARD // MK III CHARGE RAIL RIFLE",
        behavior: FireBehavior::ChargeRail,
        damage: 58.0,
        speed: 480.0,
        cooldown: 0.56,
        heat: 0.26,
        spread_hip: 0.012,
        spread_ads: 0.0006,
        airborne_spread_mul: 1.0,
        move_speed_mul: 1.0,
        recoil_bloom: 0.44,
        recoil_pitch: 0.032,
        headshot_mul: 1.80,
        shield_mul: 1.0,
        armor_mul: 1.15,
        falloff_start: 0.0,
        falloff_end: 0.0,
        falloff_min: 1.0,
        gravity: 0.0,
        splash_radius: 0.0,
        ttl: 2.4,
        emp_stall_sec: 0.0,
        suppressed: false,
        ambush_mul: 1.0,
        scale: [0.68, 0.68, 3.0],
        color_vanguard: [0.55, 0.98, 1.0, 1.0],
        color_dominion: [1.0, 0.45, 0.22, 1.0],
        sound: SoundEvent::SniperFire,
        sound_pitch: 1.0,
    },
    // 5: Marksman Primary B — MARKSMAN DMR
    WeaponSpec {
        id: 5,
        class: InfantryClass::Marksman,
        variant: WeaponVariant::PrimaryB,
        name: "MARKSMAN DMR",
        short_name: "MARKSMAN DMR",
        mk2_alert: "WEAPON UPGRADED // MK II MARKSMAN DMR",
        mk3_alert: "ELITE AWARD // MK III MARKSMAN DMR",
        behavior: FireBehavior::SemiAuto,
        damage: 42.0,
        speed: 440.0,
        cooldown: 0.24,
        heat: 0.14,
        spread_hip: 0.014,
        spread_ads: 0.0008,
        airborne_spread_mul: 1.0,
        move_speed_mul: 1.0,
        recoil_bloom: 0.28,
        recoil_pitch: 0.020,
        headshot_mul: 1.65,
        shield_mul: 1.0,
        armor_mul: 1.0,
        falloff_start: 0.0,
        falloff_end: 0.0,
        falloff_min: 1.0,
        gravity: 0.0,
        splash_radius: 0.0,
        ttl: 2.2,
        emp_stall_sec: 0.0,
        suppressed: false,
        ambush_mul: 1.0,
        scale: [0.62, 0.62, 2.3],
        color_vanguard: [0.40, 0.94, 1.0, 1.0],
        color_dominion: [1.0, 0.36, 0.22, 1.0],
        sound: SoundEvent::SniperFire,
        sound_pitch: 1.24,
    },
    // 6: Engineer Primary A — ARC SCATTERGUN
    WeaponSpec {
        id: 6,
        class: InfantryClass::Engineer,
        variant: WeaponVariant::PrimaryA,
        name: "ARC SCATTERGUN",
        short_name: "ARC SCATTERGUN",
        mk2_alert: "WEAPON UPGRADED // MK II ARC SCATTERGUN",
        mk3_alert: "ELITE AWARD // MK III ARC SCATTERGUN",
        behavior: FireBehavior::ScatterPellet,
        damage: 16.5,
        speed: 215.0,
        cooldown: 0.56,
        heat: 0.22,
        spread_hip: 0.012,
        spread_ads: 0.006,
        airborne_spread_mul: 1.0,
        move_speed_mul: 1.0,
        recoil_bloom: 0.38,
        recoil_pitch: 0.026,
        headshot_mul: 1.40,
        shield_mul: 1.0,
        armor_mul: 1.0,
        falloff_start: 26.0,
        falloff_end: 56.0,
        falloff_min: 0.30,
        gravity: 0.0,
        splash_radius: 0.0,
        ttl: 1.15,
        emp_stall_sec: 0.0,
        suppressed: false,
        ambush_mul: 1.0,
        scale: [0.60, 0.60, 1.12],
        color_vanguard: [0.32, 0.94, 1.0, 1.0],
        color_dominion: [1.0, 0.30, 0.22, 1.0],
        sound: SoundEvent::ScatterFire,
        sound_pitch: 1.0,
    },
    // 7: Engineer Primary B — ION DISRUPTOR SMG
    WeaponSpec {
        id: 7,
        class: InfantryClass::Engineer,
        variant: WeaponVariant::PrimaryB,
        name: "ION DISRUPTOR SMG",
        short_name: "ION DISRUPTOR",
        mk2_alert: "WEAPON UPGRADED // MK II ION DISRUPTOR SMG",
        mk3_alert: "ELITE AWARD // MK III ION DISRUPTOR SMG",
        behavior: FireBehavior::Auto,
        damage: 20.0,
        speed: 265.0,
        cooldown: 0.105,
        heat: 0.056,
        spread_hip: 0.020,
        spread_ads: 0.008,
        airborne_spread_mul: 1.0,
        move_speed_mul: 1.0,
        recoil_bloom: 0.20,
        recoil_pitch: 0.012,
        headshot_mul: 1.35,
        shield_mul: 1.45,
        armor_mul: 1.45,
        falloff_start: 48.0,
        falloff_end: 95.0,
        falloff_min: 0.55,
        gravity: 0.0,
        splash_radius: 0.0,
        ttl: 1.5,
        emp_stall_sec: 0.0,
        suppressed: false,
        ambush_mul: 1.0,
        scale: [0.64, 0.64, 1.42],
        color_vanguard: [0.22, 0.72, 1.0, 1.0],
        color_dominion: [0.88, 0.32, 1.0, 1.0],
        sound: SoundEvent::BlasterFire,
        sound_pitch: 1.26,
    },
    // 8: Jet Primary A — TWIN PULSE BLASTERS
    WeaponSpec {
        id: 8,
        class: InfantryClass::Jet,
        variant: WeaponVariant::PrimaryA,
        name: "TWIN PULSE BLASTERS",
        short_name: "TWIN BLASTERS",
        mk2_alert: "WEAPON UPGRADED // MK II TWIN PULSE BLASTERS",
        mk3_alert: "ELITE AWARD // MK III TWIN PULSE BLASTERS",
        behavior: FireBehavior::TwinAlternating,
        damage: 23.0,
        speed: 305.0,
        cooldown: 0.105,
        heat: 0.052,
        spread_hip: 0.008,
        spread_ads: 0.003,
        airborne_spread_mul: 0.0,
        move_speed_mul: 1.0,
        recoil_bloom: 0.14,
        recoil_pitch: 0.010,
        headshot_mul: 1.40,
        shield_mul: 1.0,
        armor_mul: 1.0,
        falloff_start: 60.0,
        falloff_end: 120.0,
        falloff_min: 0.68,
        gravity: 0.0,
        splash_radius: 0.0,
        ttl: 1.8,
        emp_stall_sec: 0.0,
        suppressed: false,
        ambush_mul: 1.0,
        scale: [0.66, 0.66, 1.50],
        color_vanguard: [0.36, 0.96, 1.0, 1.0],
        color_dominion: [1.0, 0.32, 0.24, 1.0],
        sound: SoundEvent::BlasterFire,
        sound_pitch: 1.18,
    },
    // 9: Jet Primary B — ARC-BURST CARBINE
    WeaponSpec {
        id: 9,
        class: InfantryClass::Jet,
        variant: WeaponVariant::PrimaryB,
        name: "ARC-BURST CARBINE",
        short_name: "ARC-BURST",
        mk2_alert: "WEAPON UPGRADED // MK II ARC-BURST CARBINE",
        mk3_alert: "ELITE AWARD // MK III ARC-BURST CARBINE",
        behavior: FireBehavior::Burst3,
        damage: 21.0,
        speed: 295.0,
        cooldown: 0.26,
        heat: 0.054,
        spread_hip: 0.007,
        spread_ads: 0.003,
        airborne_spread_mul: 0.0,
        move_speed_mul: 1.0,
        recoil_bloom: 0.15,
        recoil_pitch: 0.011,
        headshot_mul: 1.40,
        shield_mul: 1.25,
        armor_mul: 1.10,
        falloff_start: 58.0,
        falloff_end: 115.0,
        falloff_min: 0.65,
        gravity: 0.0,
        splash_radius: 0.0,
        ttl: 1.8,
        emp_stall_sec: 1.8,
        suppressed: false,
        ambush_mul: 1.0,
        scale: [0.64, 0.64, 1.48],
        color_vanguard: [0.30, 0.88, 1.0, 1.0],
        color_dominion: [1.0, 0.38, 0.52, 1.0],
        sound: SoundEvent::BlasterFire,
        sound_pitch: 1.28,
    },
    // 10: Infiltrator Primary A — SUPPRESSED SMG
    WeaponSpec {
        id: 10,
        class: InfantryClass::Infiltrator,
        variant: WeaponVariant::PrimaryA,
        name: "SUPPRESSED SMG",
        short_name: "SUPPRESSED SMG",
        mk2_alert: "WEAPON UPGRADED // MK II SUPPRESSED SMG",
        mk3_alert: "ELITE AWARD // MK III SUPPRESSED SMG",
        behavior: FireBehavior::Auto,
        damage: 21.0,
        speed: 290.0,
        cooldown: 0.088,
        heat: 0.048,
        spread_hip: 0.015,
        spread_ads: 0.006,
        airborne_spread_mul: 1.0,
        move_speed_mul: 1.0,
        recoil_bloom: 0.14,
        recoil_pitch: 0.009,
        headshot_mul: 1.55,
        shield_mul: 1.0,
        armor_mul: 1.10,
        falloff_start: 46.0,
        falloff_end: 90.0,
        falloff_min: 0.55,
        gravity: 0.0,
        splash_radius: 0.0,
        ttl: 1.6,
        emp_stall_sec: 0.0,
        suppressed: true,
        ambush_mul: 1.35,
        scale: [0.52, 0.52, 1.25],
        color_vanguard: [0.54, 0.74, 1.0, 1.0],
        color_dominion: [0.92, 0.28, 0.44, 1.0],
        sound: SoundEvent::BlasterFire,
        sound_pitch: 1.38,
    },
    // 11: Infiltrator Primary B — DISRUPTOR PISTOL
    WeaponSpec {
        id: 11,
        class: InfantryClass::Infiltrator,
        variant: WeaponVariant::PrimaryB,
        name: "DISRUPTOR PISTOL",
        short_name: "DISRUPTOR PISTOL",
        mk2_alert: "WEAPON UPGRADED // MK II DISRUPTOR PISTOL",
        mk3_alert: "ELITE AWARD // MK III DISRUPTOR PISTOL",
        behavior: FireBehavior::SemiAuto,
        damage: 44.0,
        speed: 340.0,
        cooldown: 0.28,
        heat: 0.14,
        spread_hip: 0.010,
        spread_ads: 0.002,
        airborne_spread_mul: 1.0,
        move_speed_mul: 1.0,
        recoil_bloom: 0.26,
        recoil_pitch: 0.020,
        headshot_mul: 1.85,
        shield_mul: 1.0,
        armor_mul: 1.40,
        falloff_start: 55.0,
        falloff_end: 110.0,
        falloff_min: 0.65,
        gravity: 0.0,
        splash_radius: 0.0,
        ttl: 1.8,
        emp_stall_sec: 0.0,
        suppressed: true,
        ambush_mul: 1.35,
        scale: [0.60, 0.60, 1.68],
        color_vanguard: [0.64, 0.84, 1.0, 1.0],
        color_dominion: [1.0, 0.32, 0.56, 1.0],
        sound: SoundEvent::SniperFire,
        sound_pitch: 1.42,
    },
    // 12: Aegis Primary A — AEGIS CARBINE
    WeaponSpec {
        id: 12,
        class: InfantryClass::Aegis,
        variant: WeaponVariant::PrimaryA,
        name: "AEGIS CARBINE",
        short_name: "AEGIS CARBINE",
        mk2_alert: "WEAPON UPGRADED // MK II AEGIS CARBINE",
        mk3_alert: "ELITE AWARD // MK III AEGIS CARBINE",
        behavior: FireBehavior::Auto,
        damage: 23.0,
        speed: 268.0,
        cooldown: 0.115,
        heat: 0.056,
        spread_hip: 0.015,
        spread_ads: 0.005,
        airborne_spread_mul: 1.0,
        move_speed_mul: 1.0,
        recoil_bloom: 0.18,
        recoil_pitch: 0.012,
        headshot_mul: 1.45,
        shield_mul: 1.15,
        armor_mul: 1.05,
        falloff_start: 52.0,
        falloff_end: 105.0,
        falloff_min: 0.62,
        gravity: 0.0,
        splash_radius: 0.0,
        ttl: 1.7,
        emp_stall_sec: 0.0,
        suppressed: false,
        ambush_mul: 1.0,
        scale: [0.68, 0.68, 1.52],
        color_vanguard: [0.28, 0.90, 1.0, 1.0],
        color_dominion: [1.0, 0.30, 0.24, 1.0],
        sound: SoundEvent::BlasterFire,
        sound_pitch: 1.08,
    },
    // 13: Aegis Primary B — BREACHER SHOT
    WeaponSpec {
        id: 13,
        class: InfantryClass::Aegis,
        variant: WeaponVariant::PrimaryB,
        name: "BREACHER SHOT",
        short_name: "BREACHER SHOT",
        mk2_alert: "WEAPON UPGRADED // MK II BREACHER SHOT",
        mk3_alert: "ELITE AWARD // MK III BREACHER SHOT",
        behavior: FireBehavior::ScatterPellet,
        damage: 17.5,
        speed: 225.0,
        cooldown: 0.58,
        heat: 0.21,
        spread_hip: 0.010,
        spread_ads: 0.005,
        airborne_spread_mul: 1.0,
        move_speed_mul: 1.0,
        recoil_bloom: 0.34,
        recoil_pitch: 0.024,
        headshot_mul: 1.40,
        shield_mul: 1.10,
        armor_mul: 1.15,
        falloff_start: 28.0,
        falloff_end: 58.0,
        falloff_min: 0.34,
        gravity: 0.0,
        splash_radius: 0.0,
        ttl: 1.2,
        emp_stall_sec: 0.0,
        suppressed: false,
        ambush_mul: 1.0,
        scale: [0.64, 0.64, 1.18],
        color_vanguard: [0.30, 0.96, 1.0, 1.0],
        color_dominion: [1.0, 0.34, 0.20, 1.0],
        sound: SoundEvent::ScatterFire,
        sound_pitch: 0.94,
    },
];

#[inline]
pub const fn weapon_id(class: InfantryClass, variant: WeaponVariant) -> u8 {
    ((class as u8) * 2) + (variant as u8)
}

#[inline]
pub const fn spec_by_id(id: u8) -> &'static WeaponSpec {
    &WEAPON_SPECS[(id as usize) % WEAPON_COUNT]
}

#[inline]
pub const fn weapon_spec(class: InfantryClass, variant: WeaponVariant) -> &'static WeaponSpec {
    spec_by_id(weapon_id(class, variant))
}

#[inline]
pub const fn tier_damage_mul(tier: AwardTier) -> f32 {
    match tier {
        AwardTier::Mk1 => 1.00,
        AwardTier::Mk2 => 1.08,
        AwardTier::Mk3 => 1.12,
    }
}

#[inline]
pub const fn tier_spread_mul(tier: AwardTier) -> f32 {
    match tier {
        AwardTier::Mk1 => 1.00,
        AwardTier::Mk2 => 0.85,
        AwardTier::Mk3 => 0.78,
    }
}

#[inline]
pub const fn tier_cool_mul(tier: AwardTier) -> f32 {
    match tier {
        AwardTier::Mk1 => 1.00,
        AwardTier::Mk2 => 1.12,
        AwardTier::Mk3 => 1.20,
    }
}

/// Rotary Chaingun spool-up duration (`0.42 s` MK I, `0.37 s` MK II, `0.25 s` MK III).
#[inline]
pub const fn spool_duration(tier: AwardTier) -> f32 {
    match tier {
        AwardTier::Mk1 => ROTARY_SPOOL_MK1,
        AwardTier::Mk2 => 0.37,
        AwardTier::Mk3 => 0.25,
    }
}

/// Charge Rail Rifle ADS charge duration (`1.0 s` MK I, `0.88 s` MK II, `0.65 s` MK III = 35% faster).
#[inline]
pub const fn charge_duration(tier: AwardTier) -> f32 {
    match tier {
        AwardTier::Mk1 => RAIL_CHARGE_MK1,
        AwardTier::Mk2 => 0.88,
        AwardTier::Mk3 => 0.65,
    }
}

#[inline]
pub fn effective_cooldown(spec: &WeaponSpec, tier: AwardTier) -> f32 {
    if spec.behavior == FireBehavior::ArcMortar && tier == AwardTier::Mk3 {
        spec.cooldown * 0.84
    } else {
        spec.cooldown
    }
}

#[inline]
pub fn effective_speed(spec: &WeaponSpec, tier: AwardTier, charge: f32) -> f32 {
    if spec.behavior == FireBehavior::ChargeRail {
        lerp(spec.speed, 680.0, clamp(charge, 0.0, 1.0))
    } else if spec.id == 0 && tier == AwardTier::Mk3 {
        // Pulse Rifle MK III: superheated velocity (+22%)
        spec.speed * 1.22
    } else {
        spec.speed
    }
}

#[inline]
pub fn effective_damage_base(spec: &WeaponSpec, tier: AwardTier, charge: f32) -> f32 {
    let base = if spec.behavior == FireBehavior::ChargeRail {
        spec.damage + 52.0 * clamp(charge, 0.0, 1.0)
    } else {
        spec.damage
    };
    base * tier_damage_mul(tier)
}

#[inline(never)]
pub fn effective_damage_at_dist(spec: &WeaponSpec, shot_dmg: f32, dist: f32) -> f32 {
    if spec.falloff_start <= 0.0 || spec.falloff_end <= spec.falloff_start {
        return shot_dmg;
    }
    let t = clamp(
        (dist - spec.falloff_start) / (spec.falloff_end - spec.falloff_start),
        0.0,
        1.0,
    );
    shot_dmg * lerp(1.0, spec.falloff_min, t)
}

#[inline]
pub fn effective_splash(spec: &WeaponSpec, tier: AwardTier) -> f32 {
    if spec.behavior == FireBehavior::ArcMortar {
        if tier == AwardTier::Mk3 { 5.8 } else { 4.5 }
    } else if spec.id == 0 && tier == AwardTier::Mk3 {
        // Pulse Rifle MK III: minor superheated impact spark splash (2.2 m)
        2.2
    } else {
        spec.splash_radius
    }
}

#[inline]
pub fn effective_armor_mul(spec: &WeaponSpec, tier: AwardTier) -> f32 {
    if spec.id == 2 && tier == AwardTier::Mk3 {
        // Rotary Chaingun MK III: +15% anti-armor
        spec.armor_mul * 1.15
    } else {
        spec.armor_mul
    }
}

#[inline]
pub fn effective_emp_stall(spec: &WeaponSpec, tier: AwardTier) -> f32 {
    if tier == AwardTier::Mk3 {
        match spec.id {
            5 => return 2.0, // Marksman DMR MK III
            7 => return 2.5, // Ion Disruptor SMG MK III
            _ => {}
        }
    }
    spec.emp_stall_sec
}

#[inline]
pub const fn effective_bounces(spec: &WeaponSpec, tier: AwardTier) -> u8 {
    match spec.behavior {
        FireBehavior::ArcMortar => 1,
        FireBehavior::ScatterPellet if matches!(tier, AwardTier::Mk3) => 1,
        _ => 0,
    }
}

#[inline]
pub fn effective_pierce(spec: &WeaponSpec, charge: f32) -> u8 {
    if spec.behavior == FireBehavior::ChargeRail && charge >= RAIL_PIERCE_CHARGE_MIN {
        3
    } else {
        0
    }
}

#[inline]
pub const fn effective_burst_count(spec: &WeaponSpec, tier: AwardTier, aiming: bool) -> u8 {
    match spec.behavior {
        FireBehavior::AdsBurst3 if aiming => 3,
        FireBehavior::Burst3 => {
            if matches!(tier, AwardTier::Mk3) {
                4
            } else {
                3
            }
        }
        _ => 1,
    }
}

#[inline]
pub fn bolt_color(spec: &WeaponSpec, faction: Faction, tier: AwardTier, charged: bool) -> [f32; 4] {
    if tier == AwardTier::Mk3 {
        // Superheated MK III tracer palettes: fiery gold for heavy/kinetic, golden-cyan for precision/energy
        if matches!(spec.id, 1..=3) {
            return [1.0, 0.78, 0.20, 1.0];
        }
        return [0.68, 1.0, 0.86, 1.0];
    }
    if charged && spec.behavior == FireBehavior::ChargeRail {
        return if faction == Faction::Dominion {
            [1.0, 0.66, 0.24, 1.0]
        } else {
            [0.75, 1.0, 0.94, 1.0]
        };
    }
    if faction == Faction::Dominion {
        spec.color_dominion
    } else {
        spec.color_vanguard
    }
}

#[inline]
pub const fn build_weapon_flags(
    spec: &WeaponSpec,
    tier: AwardTier,
    ambush: bool,
    charged: bool,
) -> u8 {
    let mut f = 0u8;
    if ambush {
        f |= FLAG_AMBUSH;
    }
    if charged {
        f |= FLAG_CHARGED;
    }
    if matches!(tier, AwardTier::Mk3) {
        match spec.id {
            0 => f |= FLAG_MK3_SPARK_SPLASH,
            1 => f |= FLAG_MK3_RAPID_VENT,
            8 => f |= FLAG_MK3_AERIAL_SURGE,
            10 => f |= FLAG_MK3_PHANTOM_RESET,
            11 => f |= FLAG_SHIELD_BYPASS_HS,
            _ => {}
        }
    }
    f
}

/// 7-pellet conical shotgun pattern (1 center + 6 hexagonal ring offsets).
#[inline]
pub const fn scatter_pellet_offset(idx: usize) -> (f32, f32) {
    const RING: [(f32, f32); SCATTER_PELLET_COUNT] = [
        (0.0, 0.0),
        (0.044, 0.0),
        (-0.044, 0.0),
        (0.022, 0.038),
        (-0.022, 0.038),
        (0.022, -0.038),
        (-0.022, -0.038),
    ];
    RING[idx % SCATTER_PELLET_COUNT]
}

/// Deterministic AI primary variant selection so squads field a lively mix of Primary A & Primary B.
#[inline]
pub const fn ai_variant_for_trooper(trooper_id: u32, class: InfantryClass) -> WeaponVariant {
    let mix = trooper_id.wrapping_add(class as u32);
    if mix.is_multiple_of(3) {
        WeaponVariant::PrimaryB
    } else {
        WeaponVariant::PrimaryA
    }
}

/// Returns the one-shot golden upgrade alert string when crossing into `MK II` or `MK III`.
#[inline]
pub const fn upgrade_alert_for(spec: &WeaponSpec, new_tier: AwardTier) -> &'static str {
    match new_tier {
        AwardTier::Mk2 => spec.mk2_alert,
        AwardTier::Mk3 => spec.mk3_alert,
        AwardTier::Mk1 => "",
    }
}

/// Result of advancing a player primary weapon's trigger/spool/charge/burst state for one tick.
#[derive(Debug, Clone, Copy, Default)]
pub struct TriggerOutcome {
    pub fire_now: bool,
    pub charge_used: f32,
    pub emit_spool_cue: bool,
    pub spool_pitch: f32,
}

/// Advances spool-up, ADS charge, burst queue, and semi-auto/auto trigger logic for the player.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub fn step_player_trigger(
    dt: f32,
    spec: &WeaponSpec,
    tier: AwardTier,
    wants_fire: bool,
    just_pressed_fire: bool,
    aiming: bool,
    overheated: bool,
    fire_cooldown: &mut f32,
    spool_frac: &mut f32,
    charge_frac: &mut f32,
    burst_shots_left: &mut u8,
    burst_shot_timer: &mut f32,
    spool_audio_timer: &mut f32,
) -> TriggerOutcome {
    let mut out = TriggerOutcome::default();
    *spool_audio_timer = (*spool_audio_timer - dt).max(0.0);

    // Decay unused gauge cleanly when switching weapons
    if spec.behavior != FireBehavior::SpoolRotary {
        *spool_frac = 0.0;
    }
    if spec.behavior != FireBehavior::ChargeRail {
        *charge_frac = 0.0;
    }

    // Continue an active multi-round burst (AdsBurst3 / Burst3)
    if *burst_shots_left > 0 {
        *burst_shot_timer = (*burst_shot_timer - dt).max(0.0);
        if *burst_shot_timer <= 0.0 && !overheated {
            *burst_shots_left -= 1;
            out.fire_now = true;
            if *burst_shots_left > 0 {
                *burst_shot_timer = BURST_SHOT_INTERVAL;
            } else {
                *fire_cooldown = if spec.behavior == FireBehavior::AdsBurst3 {
                    0.26
                } else {
                    effective_cooldown(spec, tier)
                };
            }
        } else if overheated {
            *burst_shots_left = 0;
        }
        return out;
    }

    match spec.behavior {
        FireBehavior::SpoolRotary => {
            let dur = spool_duration(tier).max(0.05);
            if wants_fire && !overheated {
                let prev = *spool_frac;
                *spool_frac = (*spool_frac + dt / dur).min(1.0);
                if *spool_frac < 0.999 && *spool_audio_timer <= 0.0 {
                    out.emit_spool_cue = true;
                    out.spool_pitch = lerp(0.85, 1.55, *spool_frac);
                    *spool_audio_timer = 0.11;
                }
                if (*spool_frac >= 0.999 || prev >= 0.999) && *fire_cooldown <= 0.0 {
                    out.fire_now = true;
                    *fire_cooldown = effective_cooldown(spec, tier);
                }
            } else {
                *spool_frac = (*spool_frac - dt / 0.55).max(0.0);
            }
        }
        FireBehavior::ChargeRail => {
            let dur = charge_duration(tier).max(0.1);
            if aiming && !overheated {
                *charge_frac = (*charge_frac + dt / dur).min(1.0);
            } else {
                *charge_frac = (*charge_frac - dt * 2.2).max(0.0);
            }
            if wants_fire && !overheated && *fire_cooldown <= 0.0 {
                out.fire_now = true;
                out.charge_used = *charge_frac;
                *charge_frac = 0.0;
                *fire_cooldown = effective_cooldown(spec, tier);
            }
        }
        FireBehavior::AdsBurst3 | FireBehavior::Burst3 => {
            if wants_fire && !overheated && *fire_cooldown <= 0.0 {
                let count = effective_burst_count(spec, tier, aiming);
                out.fire_now = true;
                if count > 1 {
                    *burst_shots_left = count - 1;
                    *burst_shot_timer = BURST_SHOT_INTERVAL;
                } else {
                    *fire_cooldown = effective_cooldown(spec, tier);
                }
            }
        }
        FireBehavior::SemiAuto => {
            let cd = effective_cooldown(spec, tier);
            let can_trigger = just_pressed_fire || (wants_fire && *fire_cooldown <= 0.0);
            if can_trigger && !overheated && *fire_cooldown <= 0.0 {
                out.fire_now = true;
                // Rhythmic tap achieves full `cd` (`0.24 s`), holding stays trackpad-accessible
                *fire_cooldown = if just_pressed_fire { cd } else { cd * 1.25 };
            }
        }
        FireBehavior::Auto
        | FireBehavior::ScatterPellet
        | FireBehavior::ArcMortar
        | FireBehavior::TwinAlternating => {
            if wants_fire && !overheated && *fire_cooldown <= 0.0 {
                out.fire_now = true;
                *fire_cooldown = effective_cooldown(spec, tier);
            }
        }
    }

    out
}

/// Spawns primary weapon projectile(s) for player or AI using the unified 12-weapon spec table.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub fn spawn_weapon_shots(
    world: &mut World,
    spec: &WeaponSpec,
    tier: AwardTier,
    faction: Faction,
    owner_is_player: bool,
    muzzle: Vec3,
    aim: Vec3,
    right_h: Vec3,
    ads_factor: f32,
    fire_bloom: f32,
    airborne: bool,
    ambush: bool,
    charge: f32,
    seed_bits: u32,
) -> AudioCue {
    let profile = crate::world::factions::FactionProfile::for_faction(faction);
    let charged = spec.behavior == FireBehavior::ChargeRail && charge >= RAIL_PIERCE_CHARGE_MIN;
    let speed = effective_speed(spec, tier, charge);
    let mut dmg = effective_damage_base(spec, tier, charge) * profile.damage_mul;
    if ambush {
        dmg *= spec.ambush_mul;
    }
    let splash = effective_splash(spec, tier);
    let bounces = effective_bounces(spec, tier);
    let pierce = effective_pierce(spec, charge);
    let flags = build_weapon_flags(spec, tier, ambush, charged);
    let color = bolt_color(spec, faction, tier, charged);
    let mut scale = Vec3::from_array(spec.scale);
    if charged {
        scale = Vec3::new(scale.x * 1.35, scale.y * 1.35, scale.z * 1.45);
    } else if tier == AwardTier::Mk3 {
        scale = Vec3::new(scale.x * 1.12, scale.y * 1.12, scale.z * 1.15);
    }

    let kind = ProjectileKind::WeaponShot {
        weapon_id: spec.id,
        tier: tier as u8,
        bounces_left: bounces,
        pierce_left: pierce,
        flags,
        last_hit_id: u8::MAX,
    };

    let up_aim = right_h.cross(aim).normalize_or_zero();
    let mut base_spread = lerp(
        spec.spread_hip,
        spec.spread_ads,
        clamp(ads_factor, 0.0, 1.0),
    ) * tier_spread_mul(tier)
        * profile.spread_mul;
    if spec.class == InfantryClass::Marksman && ads_factor > 0.65 {
        base_spread = base_spread.min(0.0008);
    }
    let air_extra = if airborne {
        0.018 * spec.airborne_spread_mul
    } else {
        0.0
    };
    let bloom_scale = if spec.airborne_spread_mul == 0.0 && airborne {
        0.0
    } else {
        clamp(0.35 + fire_bloom * 0.65, 0.35, 1.0)
    };
    let spread = (base_spread + air_extra) * bloom_scale;

    let count = if spec.behavior == FireBehavior::ScatterPellet {
        SCATTER_PELLET_COUNT
    } else {
        1
    };

    for i in 0..count {
        let dir = if spec.behavior == FireBehavior::ScatterPellet {
            let (ox, oy) = scatter_pellet_offset(i);
            let cone_mul = tier_spread_mul(tier) * profile.spread_mul;
            (aim + right_h * (ox * cone_mul) + up_aim * (oy * cone_mul)).normalize_or_zero()
        } else if spread > 1e-4 {
            let h = seed_bits
                .wrapping_add((i as u32).wrapping_mul(0x9E37_79B9))
                .wrapping_mul(0x85EB_CA6B);
            let u1 = ((h & 0xFFFF) as f32) * (2.0 / 65535.0) - 1.0;
            let u2 = (((h >> 16) & 0xFFFF) as f32) * (2.0 / 65535.0) - 1.0;
            (aim + right_h * (u1 * spread) + up_aim * (u2 * spread)).normalize_or_zero()
        } else {
            aim
        };

        let vel = if spec.behavior == FireBehavior::ArcMortar {
            dir * speed + Vec3::Y * 6.0
        } else {
            dir * speed
        };

        world.spawn_projectile(Projectile {
            position: muzzle,
            origin: muzzle,
            velocity: vel,
            faction,
            kind,
            owner_is_player,
            source: if owner_is_player {
                ProjectileSource::SelfPlayer
            } else {
                ProjectileSource::from_infantry_class(spec.class)
            },
            damage: dmg,
            splash_radius: splash,
            ttl: spec.ttl,
            max_ttl: spec.ttl,
            scale,
            color,
            homing_target: None,
        });
    }

    let tier_pitch = match tier {
        AwardTier::Mk1 => 1.0,
        AwardTier::Mk2 => 1.05,
        AwardTier::Mk3 => 1.13,
    };
    let charge_pitch = if charged { 0.88 } else { 1.0 };
    AudioCue::ui_pitched(spec.sound, spec.sound_pitch * tier_pitch * charge_pitch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_twelve_weapon_specs_are_valid_distinct_and_pure_ascii() {
        assert_eq!(WEAPON_SPECS.len(), 14);
        for (idx, spec) in WEAPON_SPECS.iter().enumerate() {
            assert_eq!(spec.id as usize, idx);
            let expected_class = if idx >= 12 {
                InfantryClass::Aegis
            } else {
                InfantryClass::ALL[idx / 2]
            };
            let expected_var = if idx % 2 == 0 {
                WeaponVariant::PrimaryA
            } else {
                WeaponVariant::PrimaryB
            };
            assert_eq!(spec.class, expected_class);
            assert_eq!(spec.variant, expected_var);
            assert_eq!(weapon_id(expected_class, expected_var) as usize, idx);
            assert_eq!(weapon_spec(expected_class, expected_var).id, spec.id);

            // Pure uppercase ASCII (32..=95) HUD safety check
            for label in [spec.name, spec.short_name, spec.mk2_alert, spec.mk3_alert] {
                assert!(!label.is_empty());
                assert!(
                    label.bytes().all(|b| (32..=95).contains(&b)),
                    "non-uppercase-ASCII glyph in '{label}'"
                );
            }
            assert!(
                spec.short_name.len() <= 16,
                "short_name '{}' too wide for compact button",
                spec.short_name
            );
            assert!(spec.damage.is_finite() && spec.damage > 0.0);
            assert!(spec.speed.is_finite() && spec.speed > 0.0);
            assert!(spec.cooldown.is_finite() && spec.cooldown > 0.0);
            assert!(spec.heat.is_finite() && spec.heat > 0.0 && spec.heat < 1.0);
            assert!(spec.headshot_mul >= 1.0 && spec.shield_mul >= 1.0 && spec.armor_mul >= 1.0);
            assert!(spec.ttl > 0.5);
        }

        // Every class's Primary A and Primary B must differ meaningfully
        for cls in InfantryClass::ALL
            .into_iter()
            .chain(core::iter::once(InfantryClass::Aegis))
        {
            let a = weapon_spec(cls, WeaponVariant::PrimaryA);
            let b = weapon_spec(cls, WeaponVariant::PrimaryB);
            assert_ne!(a.name, b.name);
            assert!(
                a.behavior != b.behavior
                    || (a.damage - b.damage).abs() > 2.0
                    || (a.shield_mul - b.shield_mul).abs() > 0.1
            );
        }
    }

    #[test]
    fn rotary_spool_rail_charge_and_tier_thresholds_match_spec() {
        // AwardTier threshold boundary verification
        assert_eq!(AwardTier::from_mastery(0), AwardTier::Mk1);
        assert_eq!(AwardTier::from_mastery(249), AwardTier::Mk1);
        assert_eq!(AwardTier::from_mastery(250), AwardTier::Mk2);
        assert_eq!(AwardTier::from_mastery(599), AwardTier::Mk2);
        assert_eq!(AwardTier::from_mastery(600), AwardTier::Mk3);

        // Rotary Chaingun: 0.42s MK1 spool vs 0.25s MK3 spool, 0.75x move speed, +25% shield/armor
        let rotary = weapon_spec(InfantryClass::Heavy, WeaponVariant::PrimaryA);
        assert!((spool_duration(AwardTier::Mk1) - 0.42).abs() < 1e-4);
        assert!((spool_duration(AwardTier::Mk3) - 0.25).abs() < 1e-4);
        assert!((rotary.move_speed_mul - 0.75).abs() < 1e-4);
        assert!((rotary.shield_mul - 1.25).abs() < 1e-4);
        assert!((effective_armor_mul(rotary, AwardTier::Mk3) - 1.25 * 1.15).abs() < 1e-4);

        let (mut cd, mut spool, mut charge, mut burst, mut btimer, mut sat) =
            (0.0, 0.0, 0.0, 0, 0.0, 0.0);
        // Should not fire before 0.42s spool completes
        for _ in 0..20 {
            let r = step_player_trigger(
                1.0 / 60.0,
                rotary,
                AwardTier::Mk1,
                true,
                false,
                false,
                false,
                &mut cd,
                &mut spool,
                &mut charge,
                &mut burst,
                &mut btimer,
                &mut sat,
            );
            assert!(!r.fire_now, "rotary fired early at spool={spool}");
        }
        // Finish spool -> fires rapidly!
        let mut fired = 0u32;
        for _ in 0..10 {
            cd = (cd - 1.0 / 60.0).max(0.0);
            let r = step_player_trigger(
                1.0 / 60.0,
                rotary,
                AwardTier::Mk1,
                true,
                false,
                false,
                false,
                &mut cd,
                &mut spool,
                &mut charge,
                &mut burst,
                &mut btimer,
                &mut sat,
            );
            if r.fire_now {
                fired += 1;
            }
        }
        assert!(spool >= 0.999 && fired >= 1);

        // Charge Rail Rifle: 1.0s MK1 vs 0.65s MK3 (35% faster), 3-enemy pierce when charged
        let rail = weapon_spec(InfantryClass::Marksman, WeaponVariant::PrimaryA);
        assert!((charge_duration(AwardTier::Mk1) - 1.0).abs() < 1e-4);
        assert!((charge_duration(AwardTier::Mk3) - 0.65).abs() < 1e-4);
        assert_eq!(effective_pierce(rail, 0.0), 0);
        assert_eq!(effective_pierce(rail, 1.0), 3);

        // Falloff curves: Breacher Carbine >42m, Arc Scattergun >26m
        let breacher = weapon_spec(InfantryClass::Trooper, WeaponVariant::PrimaryB);
        assert!((effective_damage_at_dist(breacher, 21.0, 30.0) - 21.0).abs() < 1e-4);
        assert!(effective_damage_at_dist(breacher, 21.0, 75.0) < 13.0);

        let scatter = weapon_spec(InfantryClass::Engineer, WeaponVariant::PrimaryA);
        assert!((effective_damage_at_dist(scatter, 16.5, 20.0) - 16.5).abs() < 1e-4);
        assert!(effective_damage_at_dist(scatter, 16.5, 60.0) < 5.5);
        assert_eq!(effective_bounces(scatter, AwardTier::Mk1), 0);
        assert_eq!(effective_bounces(scatter, AwardTier::Mk3), 1);

        // Plasma Mortar: 4.5m -> 5.8m at MK3 + faster cycle
        let mortar = weapon_spec(InfantryClass::Heavy, WeaponVariant::PrimaryB);
        assert!((effective_splash(mortar, AwardTier::Mk1) - 4.5).abs() < 1e-4);
        assert!((effective_splash(mortar, AwardTier::Mk3) - 5.8).abs() < 1e-4);
        assert!(effective_cooldown(mortar, AwardTier::Mk3) < mortar.cooldown);
        assert_eq!(effective_bounces(mortar, AwardTier::Mk1), 1);

        // Arc-Burst Carbine: 3 rounds MK1 -> 4 rounds MK3
        let arc_burst = weapon_spec(InfantryClass::Jet, WeaponVariant::PrimaryB);
        assert_eq!(effective_burst_count(arc_burst, AwardTier::Mk1, false), 3);
        assert_eq!(effective_burst_count(arc_burst, AwardTier::Mk3, false), 4);
    }
}
