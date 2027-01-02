pub mod hud_state;
pub mod input;
#[cfg(test)]
mod tests;
pub mod ui_layout;

pub use hud_state::*;
pub use input::*;
pub use ui_layout::*;

use crate::math::{Mat4, Vec3};
use crate::terrain_math::MAX_CPS;

/// Virtual spawn-zone ID representing friendly `VCS RESOLUTE`'s orbital hangar deck.
pub const ORBITAL_SPAWN_ID: usize = MAX_CPS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Faction {
    #[default]
    Vanguard,
    Dominion,
    Neutral,
}

impl Faction {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Vanguard => "VANGUARD",
            Self::Dominion => "DOMINION",
            Self::Neutral => "NEUTRAL",
        }
    }

    pub const fn color(self) -> [f32; 4] {
        match self {
            Self::Vanguard => [0.22, 0.64, 1.0, 1.0],
            Self::Dominion => [1.0, 0.26, 0.26, 1.0],
            Self::Neutral => [0.92, 0.86, 0.62, 1.0],
        }
    }

    pub const fn enemy(self) -> Self {
        match self {
            Self::Vanguard => Self::Dominion,
            Self::Dominion => Self::Vanguard,
            Self::Neutral => Self::Neutral,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum InfantryClass {
    #[default]
    Trooper,
    Heavy,
    Marksman,
    Engineer,
    Jet,
    Infiltrator,
    Aegis,
}

impl InfantryClass {
    pub const ALL: [Self; 6] = [
        Self::Trooper,
        Self::Heavy,
        Self::Marksman,
        Self::Engineer,
        Self::Jet,
        Self::Infiltrator,
    ];

    /// Maps every class onto its `0..6` loadout/mastery slot (`Aegis` and `Infiltrator` share slot 5).
    #[inline]
    pub const fn slot_index(self) -> usize {
        match self {
            Self::Trooper => 0,
            Self::Heavy => 1,
            Self::Marksman => 2,
            Self::Engineer => 3,
            Self::Jet => 4,
            Self::Infiltrator | Self::Aegis => 5,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Trooper => "TROOPER",
            Self::Heavy => "HEAVY",
            Self::Marksman => "MARKSMAN",
            Self::Engineer => "ENGINEER",
            Self::Jet => "JET",
            Self::Infiltrator => "INFILTRATOR",
            Self::Aegis => "AEGIS WARDEN",
        }
    }

    pub const fn max_health(self) -> f32 {
        match self {
            Self::Trooper => 100.0,
            Self::Heavy => 150.0,
            Self::Marksman => 85.0,
            Self::Engineer => 105.0,
            Self::Jet => 115.0,
            Self::Infiltrator => 95.0,
            Self::Aegis => 135.0,
        }
    }

    pub const fn max_shield(self) -> f32 {
        match self {
            Self::Trooper => 40.0,
            Self::Heavy => 65.0,
            Self::Marksman => 35.0,
            Self::Engineer => 55.0,
            Self::Jet => 55.0,
            Self::Infiltrator => 45.0,
            Self::Aegis => 90.0,
        }
    }

    pub const fn secondary_name(self) -> &'static str {
        match self {
            Self::Trooper => "THERMAL FRAG",
            Self::Heavy => "AV ROCKET",
            Self::Marksman => "RECON OVERCHARGE",
            Self::Engineer => "REPAIR BURST",
            Self::Jet => "EMP MICRO-ROCKET",
            Self::Infiltrator => "OPTICAL CAMO",
            Self::Aegis => "DOME SHIELD",
        }
    }

    pub const fn unlock_threshold(self) -> u32 {
        match self {
            Self::Jet => 400,
            Self::Infiltrator | Self::Aegis => 750,
            _ => 0,
        }
    }
}

/// Per-class primary weapon slot (`PrimaryA` = default signature weapon, `PrimaryB` = alternate).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WeaponVariant {
    #[default]
    PrimaryA = 0,
    PrimaryB = 1,
}

impl WeaponVariant {
    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn toggle(self) -> Self {
        match self {
            Self::PrimaryA => Self::PrimaryB,
            Self::PrimaryB => Self::PrimaryA,
        }
    }
}

/// Live in-match weapon mastery award tier (`MK I` -> `MK II` -> `MK III ELITE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum AwardTier {
    #[default]
    Mk1 = 0,
    Mk2 = 1,
    Mk3 = 2,
}

impl AwardTier {
    pub const MK2_THRESHOLD: u32 = 250;
    pub const MK3_THRESHOLD: u32 = 600;

    #[inline]
    pub const fn from_mastery(pts: u32) -> Self {
        if pts >= Self::MK3_THRESHOLD {
            Self::Mk3
        } else if pts >= Self::MK2_THRESHOLD {
            Self::Mk2
        } else {
            Self::Mk1
        }
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            2.. => Self::Mk3,
            1 => Self::Mk2,
            _ => Self::Mk1,
        }
    }

    #[inline]
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Mk1 => "MK I",
            Self::Mk2 => "MK II",
            Self::Mk3 => "MK III",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AltitudeRegime {
    #[default]
    Ground,
    LowAtmosphere,
    CloudDeck,
    UpperAtmosphere,
    LowOrbit,
}

impl AltitudeRegime {
    pub fn from_altitude(altitude_m: f32) -> Self {
        if altitude_m < 160.0 {
            Self::Ground
        } else if altitude_m < 900.0 {
            Self::LowAtmosphere
        } else if altitude_m < 1700.0 {
            Self::CloudDeck
        } else if altitude_m < 3000.0 {
            Self::UpperAtmosphere
        } else {
            Self::LowOrbit
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Ground => "GROUND",
            Self::LowAtmosphere => "LOW ATMO",
            Self::CloudDeck => "CLOUD DECK",
            Self::UpperAtmosphere => "RE-ENTRY",
            Self::LowOrbit => "LOW ORBIT",
        }
    }

    pub const fn telemetry_key(self) -> &'static str {
        match self {
            Self::Ground => "ground",
            Self::LowAtmosphere => "low_atmosphere",
            Self::CloudDeck => "cloud_deck",
            Self::UpperAtmosphere => "upper_atmosphere",
            Self::LowOrbit => "low_orbit",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GamePhase {
    #[default]
    Title,
    Lobby,
    Campaign,
    Playing,
    Paused,
    Respawn,
    Victory,
    Defeat,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MeshId {
    Terrain = 0,
    TrooperBody = 1,
    TrooperHead = 2,
    TrooperLimb = 3,
    TrooperRifle = 4,
    VanguardFighter = 5,
    DominionFighter = 6,
    CapitalCruiserHull = 7,
    CapitalSubsystem = 8,
    CommandPostBase = 9,
    CommandPostBeacon = 10,
    Bunker = 11,
    Tower = 12,
    LandingPad = 13,
    Asteroid = 14,
    BlasterBolt = 15,
    ExplosionSphere = 16,
    CloudPuff = 17,
    Cube = 18,
    Cylinder = 19,
    Cone = 20,
    ShieldDome = 21,
    HoverTank = 22,
    PlanetSphere = 23,
    TreeTrunk = 24,
    PineCanopy = 25,
    BroadleafCanopy = 26,
    PalmCanopy = 27,
    DeadSnag = 28,
    ShrubCluster = 29,
    FallenLog = 30,
    TreeStump = 31,
    SupplyCrate = 32,
    FuelBarrel = 33,
    SandbagPile = 34,
    JerseyBarrier = 35,
    MetalFence = 36,
    AntennaMast = 37,
    CommDish = 38,
    LampPost = 39,
    TankWreck = 40,
    FighterWreck = 41,
    ShellCrater = 42,
    TechConsole = 43,
    HubPlanetRedCanyon = 44,
    HubPlanetCryoTundra = 45,
    HubPlanetVolcanicAsh = 46,
    HubPlanetVerdantHigh = 47,
    HubPlanetDuskSalt = 48,
}

impl MeshId {
    pub const COUNT: usize = 49;

    pub const ALL: [Self; Self::COUNT] = [
        Self::Terrain,
        Self::TrooperBody,
        Self::TrooperHead,
        Self::TrooperLimb,
        Self::TrooperRifle,
        Self::VanguardFighter,
        Self::DominionFighter,
        Self::CapitalCruiserHull,
        Self::CapitalSubsystem,
        Self::CommandPostBase,
        Self::CommandPostBeacon,
        Self::Bunker,
        Self::Tower,
        Self::LandingPad,
        Self::Asteroid,
        Self::BlasterBolt,
        Self::ExplosionSphere,
        Self::CloudPuff,
        Self::Cube,
        Self::Cylinder,
        Self::Cone,
        Self::ShieldDome,
        Self::HoverTank,
        Self::PlanetSphere,
        Self::TreeTrunk,
        Self::PineCanopy,
        Self::BroadleafCanopy,
        Self::PalmCanopy,
        Self::DeadSnag,
        Self::ShrubCluster,
        Self::FallenLog,
        Self::TreeStump,
        Self::SupplyCrate,
        Self::FuelBarrel,
        Self::SandbagPile,
        Self::JerseyBarrier,
        Self::MetalFence,
        Self::AntennaMast,
        Self::CommDish,
        Self::LampPost,
        Self::TankWreck,
        Self::FighterWreck,
        Self::ShellCrater,
        Self::TechConsole,
        Self::HubPlanetRedCanyon,
        Self::HubPlanetCryoTundra,
        Self::HubPlanetVolcanicAsh,
        Self::HubPlanetVerdantHigh,
        Self::HubPlanetDuskSalt,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Maps a planetary `BiomeId` to its dedicated 3D Sector Hub sphere mesh (`44..=48`).
    #[inline]
    pub const fn hub_planet(biome: crate::terrain_math::BiomeId) -> Self {
        match biome {
            crate::terrain_math::BiomeId::RedCanyon => Self::HubPlanetRedCanyon,
            crate::terrain_math::BiomeId::CryoTundra => Self::HubPlanetCryoTundra,
            crate::terrain_math::BiomeId::VolcanicAsh => Self::HubPlanetVolcanicAsh,
            crate::terrain_math::BiomeId::VerdantHigh => Self::HubPlanetVerdantHigh,
            crate::terrain_math::BiomeId::DuskSaltFlat => Self::HubPlanetDuskSalt,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

impl Vertex {
    #[inline]
    pub const fn new(position: [f32; 3], normal: [f32; 3], uv: [f32; 2], color: [f32; 4]) -> Self {
        Self {
            position,
            normal,
            uv,
            color,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MeshData {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

/// Per-instance render description passed from simulation to Metal renderer.
/// `material` layout: `[metallic, roughness, emissive, detail_id]`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct RenderInstance {
    pub mesh: MeshId,
    pub model: Mat4,
    pub color: [f32; 4],
    pub material: [f32; 4],
    pub cast_shadow: bool,
}

impl RenderInstance {
    #[inline]
    pub const fn new(
        mesh: MeshId,
        model: Mat4,
        color: [f32; 4],
        material: [f32; 4],
        cast_shadow: bool,
    ) -> Self {
        Self {
            mesh,
            model,
            color,
            material,
            cast_shadow,
        }
    }
}

/// Dynamic point light (`pos_radius = [x, y, z, radius]`, `color_intensity = [r, g, b, intensity]`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct PointLight {
    pub pos_radius: [f32; 4],
    pub color_intensity: [f32; 4],
}

impl PointLight {
    #[inline]
    pub const fn new(pos: Vec3, radius: f32, color: [f32; 3], intensity: f32) -> Self {
        Self {
            pos_radius: [pos.x, pos.y, pos.z, radius],
            color_intensity: [color[0], color[1], color[2], intensity],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubsystemKind {
    ShieldGenerator,
    Bridge,
    Engines,
    Turrets,
}

impl SubsystemKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::ShieldGenerator => "SHIELD GEN",
            Self::Bridge => "BRIDGE",
            Self::Engines => "ENGINES",
            Self::Turrets => "TURRETS",
        }
    }

    pub const fn core_label(self) -> &'static str {
        match self {
            Self::ShieldGenerator => "SHIELD CORE",
            Self::Bridge => "BRIDGE CORE",
            Self::Engines => "ENGINE CORE",
            Self::Turrets => "TURRET CORE",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SceneSnapshot {
    pub camera_eye: Vec3,
    pub camera_target: Vec3,
    pub camera_up: Vec3,
    pub camera_fov_deg: f32,
    pub camera_altitude: f32,
    pub sun_dir: Vec3,
    pub sun_color: [f32; 3],
    pub biome_uniforms: [[f32; 4]; 4],
    /// `[weather_kind, weather_intensity, lightning_flash, wetness]` (altitude-faded).
    pub weather_params: [f32; 4],
    /// `[wind_dir_x, wind_dir_z, wind_speed, grass_fade_end]` for vertex-stage grass sway.
    pub wind_params: [f32; 4],
    /// Up to 4 `[x, y, z, radius]` player/vehicle spheres that bend nearby grass away.
    pub grass_pushers: [[f32; 4]; 4],
    pub opaque: Vec<RenderInstance>,
    pub additive: Vec<RenderInstance>,
    pub lights: Vec<PointLight>,
    pub hud: HudState,
    pub time: f32,
    pub reentry_intensity: f32,
    pub damage_flash: f32,
    pub speed_factor: f32,
}

impl Default for SceneSnapshot {
    fn default() -> Self {
        Self {
            camera_eye: Vec3::new(0.0, 90.0, -240.0),
            camera_target: Vec3::new(0.0, 58.0, 0.0),
            camera_up: Vec3::Y,
            camera_fov_deg: 65.0,
            camera_altitude: 90.0,
            sun_dir: Vec3::new(0.55, 0.68, -0.48).normalize(),
            sun_color: [1.0, 0.94, 0.84],
            biome_uniforms: [
                [0.010, 0.088, 0.44, 1.00],
                [0.16, 0.34, 0.62, 0.00],
                [0.72, 0.52, 0.36, 0.00],
                [0.005, 0.028, 0.125, 0.43],
            ],
            weather_params: [0.0; 4],
            wind_params: [0.78, 0.62, 4.0, 116.0],
            grass_pushers: [[0.0; 4]; 4],
            opaque: Vec::new(),
            additive: Vec::new(),
            lights: Vec::new(),
            hud: HudState::default(),
            time: 0.0,
            reentry_intensity: 0.0,
            damage_flash: 0.0,
            speed_factor: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SoundEvent {
    BlasterFire,
    HeavyFire,
    SniperFire,
    Explosion,
    HitConfirm,
    CaptureTick,
    CaptureComplete,
    ShipBoard,
    MissileLaunch,
    ShieldHit,
    ReentryWhoosh,
    Victory,
    Defeat,
    Thunder,
    BlastDoor,
    ScatterFire,
    WeaponSpool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioCue {
    pub event: SoundEvent,
    pub gain: f32,
    pub pan: f32,
    pub pitch_mul: f32,
}

impl AudioCue {
    #[inline]
    pub const fn ui(event: SoundEvent) -> Self {
        Self::ui_pitched(event, 1.0)
    }

    #[inline]
    pub const fn ui_pitched(event: SoundEvent, pitch_mul: f32) -> Self {
        Self {
            event,
            gain: 1.0,
            pan: 0.0,
            pitch_mul,
        }
    }

    #[inline]
    pub const fn spatial(event: SoundEvent, gain: f32, pan: f32) -> Self {
        Self {
            event,
            gain,
            pan,
            pitch_mul: 1.0,
        }
    }

    #[inline(never)]
    pub fn push_ui(out: &mut Vec<Self>, event: SoundEvent) {
        Self::push_ui_pitched(out, event, 1.0);
    }

    #[inline(never)]
    pub fn push_ui_pitched(out: &mut Vec<Self>, event: SoundEvent, pitch_mul: f32) {
        out.push(Self::ui_pitched(event, pitch_mul));
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct EngineAudioState {
    pub in_ship: bool,
    pub throttle: f32,
    pub speed: f32,
    pub boosting: bool,
    pub altitude: f32,
    pub reentry_intensity: f32,
    pub weather_wind: f32,
    pub rain_level: f32,
    pub sheltered: bool,
    pub muted: bool,
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
#[derive(Debug, Clone)]
pub struct CaptureShot {
    pub name: String,
    pub description: String,
    pub snapshot: SceneSnapshot,
}
