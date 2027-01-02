use crate::math::{Mat4, Vec2, Vec3};
use crate::platform::gamepad::{GamepadButton, GamepadSnapshot, GamepadState};

use crate::terrain_math::{MAX_CORRIDORS, MAX_CPS};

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
}

impl MeshId {
    pub const COUNT: usize = 44;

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
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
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
pub struct CommandPostHud {
    pub id: usize,
    pub name: &'static str,
    pub world_pos: Vec3,
    pub screen_pos: Option<Vec3>,
    pub owner: Faction,
    /// `-1.0` = fully Dominion, `0.0` = Neutral, `+1.0` = fully Vanguard.
    pub capture_progress: f32,
    pub contested: bool,
}

#[derive(Debug, Clone)]
pub struct SubsystemHud {
    pub kind: SubsystemKind,
    pub faction: Faction,
    pub world_pos: Vec3,
    pub screen_pos: Option<Vec3>,
    pub health: f32,
    pub max_health: f32,
    pub destroyed: bool,
}

#[derive(Debug, Clone)]
pub struct CapitalShipHud {
    pub name: &'static str,
    pub faction: Faction,
    pub hull: f32,
    pub max_hull: f32,
    pub shield: f32,
    pub max_shield: f32,
    pub subsystems: Vec<SubsystemHud>,
}

impl Default for CapitalShipHud {
    fn default() -> Self {
        Self {
            name: "",
            faction: Faction::Neutral,
            hull: 1000.0,
            max_hull: 1000.0,
            shield: 500.0,
            max_shield: 500.0,
            subsystems: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct KillFeedEntry {
    pub text: String,
    pub faction: Faction,
    pub age_sec: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RadarBlipKind {
    Infantry,
    Starfighter,
    HoverTank,
    CommandPost,
    CapitalShip,
    Subsystem,
}

#[derive(Debug, Clone, Copy)]
pub struct RadarBlip {
    pub rel_x: f32,
    pub rel_z: f32,
    pub rel_y: f32,
    pub faction: Faction,
    pub kind: RadarBlipKind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RespawnMapDot {
    pub map_pos: Vec2,
    pub faction: Faction,
    pub kind: RadarBlipKind,
}

/// Lightweight 2D floorplan room/corridor footprint shared by `ArchitectureWorld` (world XZ)
/// and `HudState::respawn_floorplan` (normalized `[0..1] x [0..1]` Tactical Map coords).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloorplanRect {
    pub min_x: f32,
    pub min_z: f32,
    pub max_x: f32,
    pub max_z: f32,
    pub kind: u8,
}

/// Live timed Blast Door status projected for corner minimap and expanded tactical map (PRD 029).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlastDoorHud {
    pub x: f32,
    pub z: f32,
    pub half_w: f32,
    pub axis_x: bool,
    /// `0` = Closed (Red), `1` = Opening/Closing (Amber), `2` = Open (Cyan).
    pub status: u8,
    pub open_frac: f32,
}

/// Lightweight oriented 2D footprint in player-heading radar space for capital cruiser
/// interiors (`0..=4`), outdoor buildings (`5`), and landing pads (`6`) (PRD 029).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MinimapBox {
    pub rel_x: f32,
    pub rel_z: f32,
    pub half_x: f32,
    pub half_z: f32,
    pub ux: f32,
    pub uy: f32,
    pub kind: u8,
}

/// Shared pure-math logical layout and pixel-accurate hit-testing for `GamePhase::Respawn`.
pub mod respawn_layout {
    use super::{ORBITAL_SPAWN_ID, WeaponVariant};
    use crate::math::{Vec2, clamp};

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct UiRect {
        pub x: f32,
        pub y: f32,
        pub w: f32,
        pub h: f32,
    }

    impl UiRect {
        #[inline]
        pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
            Self { x, y, w, h }
        }

        #[inline]
        pub fn contains(self, p: Vec2) -> bool {
            p.x >= self.x && p.x <= self.x + self.w && p.y >= self.y && p.y <= self.y + self.h
        }

        #[inline]
        pub fn center(self) -> Vec2 {
            Vec2::new(self.x + self.w * 0.5, self.y + self.h * 0.5)
        }
    }

    #[derive(Debug, Clone, Copy)]
    pub struct RespawnLayout {
        pub scale: f32,
        pub modal: UiRect,
        pub switch_side_btn: UiRect,
        pub killer_card: Option<UiRect>,
        pub map_panel: UiRect,
        pub map_canvas: UiRect,
        pub orbital_badge: UiRect,
        pub zone_info: UiRect,
        pub class_cards: [UiRect; 6],
        pub weapon_strip: UiRect,
        pub weapon_btn_a: UiRect,
        pub weapon_btn_b: UiRect,
        pub deploy_btn: UiRect,
    }

    impl RespawnLayout {
        /// Computes exact logical 720p coordinates matching `HudBuilder`'s scaling.
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            Self::from_logical_for(vw, vh, scale, false)
        }

        /// Computes exact logical 720p coordinates with optional top "ELIMINATED BY" banner card (PRD 049).
        #[inline(never)]
        pub fn from_logical_for(vw: f32, vh: f32, scale: f32, has_killer: bool) -> Self {
            let mw = 760.0;
            let (mh, col_off) = if has_killer {
                (534.0, 108.0)
            } else {
                (476.0, 50.0)
            };
            let mx = (vw - mw) * 0.5;
            let my = ((vh + 104.0 - mh) * 0.5).max(110.0);
            let switch_side_btn = UiRect::new(mx + mw - 228.0, my + 8.0, 210.0, 28.0);
            let killer_card = if has_killer {
                Some(UiRect::new(mx + 16.0, my + 50.0, mw - 32.0, 48.0))
            } else {
                None
            };

            let col_y = my + col_off;
            let map_panel = UiRect::new(mx + 16.0, col_y, 420.0, 410.0);
            let map_canvas = UiRect::new(map_panel.x + 8.0, map_panel.y + 24.0, 404.0, 360.0);
            let orbital_badge = UiRect::new(
                map_canvas.x + map_canvas.w - 150.0,
                map_canvas.y + 6.0,
                144.0,
                34.0,
            );

            let rx = mx + 450.0;
            let rw = 294.0;
            let zone_info = UiRect::new(rx, col_y, rw, 68.0);
            let card_y0 = col_y + 88.0;
            let cw = 143.0;
            let ch = 72.0;
            let gx = 8.0;
            let gy = 6.0;
            let class_cards = core::array::from_fn(|i| {
                let col = (i % 2) as f32;
                let row = (i / 2) as f32;
                UiRect::new(rx + col * (cw + gx), card_y0 + row * (ch + gy), cw, ch)
            });
            let weapon_strip = UiRect::new(rx, col_y + 322.0, rw, 36.0);
            let bw = 144.0;
            let weapon_btn_a = UiRect::new(rx, weapon_strip.y + 14.0, bw, 22.0);
            let weapon_btn_b = UiRect::new(rx + bw + 6.0, weapon_strip.y + 14.0, bw, 22.0);
            let deploy_btn = UiRect::new(rx, col_y + 364.0, rw, 46.0);

            Self {
                scale,
                modal: UiRect::new(mx, my, mw, mh),
                switch_side_btn,
                killer_card,
                map_panel,
                map_canvas,
                orbital_badge,
                zone_info,
                class_cards,
                weapon_strip,
                weapon_btn_a,
                weapon_btn_b,
                deploy_btn,
            }
        }

        /// Builds the layout directly from drawable device-pixel dimensions.
        #[inline(never)]
        pub fn from_screen(width_px: f32, height_px: f32) -> Self {
            Self::from_screen_for(width_px, height_px, false)
        }

        /// Builds the layout from drawable device-pixel dimensions with optional killer banner card.
        #[inline(never)]
        pub fn from_screen_for(width_px: f32, height_px: f32, has_killer: bool) -> Self {
            let w = if width_px > 64.0 { width_px } else { 1280.0 };
            let h = if height_px > 64.0 { height_px } else { 720.0 };
            let s = clamp(h / 720.0, 0.75, 2.5);
            Self::from_logical_for(w / s, h / s, s, has_killer)
        }

        #[inline]
        pub fn to_logical(&self, mouse_px: Vec2) -> Vec2 {
            mouse_px / self.scale.max(0.01)
        }

        /// Projects a normalized `[0..1] x [0..1]` map point into logical coordinates inside `map_canvas`.
        #[inline]
        pub fn map_point(&self, norm: Vec2) -> Vec2 {
            Vec2::new(
                self.map_canvas.x + norm.x * self.map_canvas.w,
                self.map_canvas.y + norm.y * self.map_canvas.h,
            )
        }

        /// Returns a CP node's center in device pixels.
        #[inline]
        pub fn cp_center_px(&self, norm: Vec2) -> Vec2 {
            self.map_point(norm) * self.scale
        }

        /// Returns the `VCS RESOLUTE` orbital badge center in device pixels.
        #[inline]
        pub fn orbital_center_px(&self) -> Vec2 {
            self.orbital_badge.center() * self.scale
        }

        /// Hit-tests `mp_logical` against the orbital hangar badge and all active CP map nodes (`3..=9`).
        #[inline(never)]
        pub fn hit_test_spawn(
            &self,
            mp_logical: Vec2,
            cp_map_pos: &[Vec2],
            orbital_available: bool,
        ) -> Option<usize> {
            if orbital_available && self.orbital_badge.contains(mp_logical) {
                return Some(ORBITAL_SPAWN_ID);
            }
            const HIT_R_SQ: f32 = 22.0 * 22.0;
            let mut best: Option<(usize, f32)> = None;
            for (i, &norm) in cp_map_pos.iter().enumerate() {
                let d2 = (self.map_point(norm) - mp_logical).length_squared();
                if d2 <= HIT_R_SQ && best.is_none_or(|(_, bd)| d2 < bd) {
                    best = Some((i, d2));
                }
            }
            best.map(|(i, _)| i)
        }

        /// Hit-tests `mp_logical` against the 6 infantry class cards (`2x3` grid).
        #[inline(never)]
        pub fn hit_test_class(&self, mp_logical: Vec2) -> Option<usize> {
            for (i, rect) in self.class_cards.iter().enumerate() {
                if rect.contains(mp_logical) {
                    return Some(i);
                }
            }
            None
        }

        /// Hit-tests `mp_logical` against the 2-primary weapon selector strip buttons.
        #[inline]
        pub fn hit_test_weapon(&self, mp_logical: Vec2) -> Option<WeaponVariant> {
            if self.weapon_btn_a.contains(mp_logical) {
                Some(WeaponVariant::PrimaryA)
            } else if self.weapon_btn_b.contains(mp_logical) {
                Some(WeaponVariant::PrimaryB)
            } else {
                None
            }
        }

        /// Hit-tests `mp_logical` against the bottom `[DEPLOY]` button.
        #[inline]
        pub fn hit_test_deploy(&self, mp_logical: Vec2) -> bool {
            self.deploy_btn.contains(mp_logical)
        }

        /// Hit-tests `mp_logical` against the online header `[F] SWITCH SIDE` pill (PRD 053).
        #[inline]
        pub fn hit_test_switch_side(&self, mp_logical: Vec2) -> bool {
            self.switch_side_btn.contains(mp_logical)
        }
    }
}

/// Shared pure-math logical layout and pixel-accurate hit-testing for `GamePhase::Paused`
/// and `GamePhase::Victory | GamePhase::Defeat` action buttons (PRD 030).
pub mod menu_layout {
    pub use super::respawn_layout::UiRect;
    use crate::math::{Vec2, clamp};

    #[inline]
    fn screen_metrics(width_px: f32, height_px: f32) -> (f32, f32, f32) {
        let w = if width_px > 64.0 { width_px } else { 1280.0 };
        let h = if height_px > 64.0 { height_px } else { 720.0 };
        let s = clamp(h / 720.0, 0.75, 2.5);
        (w / s, h / s, s)
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PauseButton {
        Resume = 0,
        Controls = 1,
        Haptics = 2,
        Restart = 3,
        MainMenu = 4,
    }

    #[derive(Debug, Clone, Copy)]
    pub struct PauseMenuLayout {
        pub scale: f32,
        pub card: UiRect,
        pub resume_btn: UiRect,
        pub controls_btn: UiRect,
        pub haptics_btn: UiRect,
        pub restart_btn: UiRect,
        pub main_menu_btn: UiRect,
    }

    impl PauseMenuLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            let cx = vw * 0.5;
            let cw = 620.0;
            let ch = 370.0;
            let py = ((vh - ch) * 0.5).max(108.0);
            let bw = 360.0;
            let bx = cx - bw * 0.5;
            Self {
                scale,
                card: UiRect::new(cx - cw * 0.5, py, cw, ch),
                resume_btn: UiRect::new(bx, py + 76.0, bw, 42.0),
                controls_btn: UiRect::new(bx, py + 128.0, bw, 38.0),
                haptics_btn: UiRect::new(bx, py + 176.0, bw, 38.0),
                restart_btn: UiRect::new(bx, py + 224.0, bw, 38.0),
                main_menu_btn: UiRect::new(bx, py + 272.0, bw, 38.0),
            }
        }

        #[inline(never)]
        pub fn from_screen(width_px: f32, height_px: f32) -> Self {
            let (vw, vh, s) = screen_metrics(width_px, height_px);
            Self::from_logical(vw, vh, s)
        }

        #[inline]
        pub fn to_logical(&self, mouse_px: Vec2) -> Vec2 {
            mouse_px / self.scale.max(0.01)
        }

        #[inline]
        pub fn button_rect(&self, btn: PauseButton) -> UiRect {
            match btn {
                PauseButton::Resume => self.resume_btn,
                PauseButton::Controls => self.controls_btn,
                PauseButton::Haptics => self.haptics_btn,
                PauseButton::Restart => self.restart_btn,
                PauseButton::MainMenu => self.main_menu_btn,
            }
        }

        #[inline]
        pub fn button_center_px(&self, btn: PauseButton) -> Vec2 {
            self.button_rect(btn).center() * self.scale
        }

        #[inline(never)]
        pub fn hit_test(&self, mp_logical: Vec2) -> Option<PauseButton> {
            if self.resume_btn.contains(mp_logical) {
                Some(PauseButton::Resume)
            } else if self.controls_btn.contains(mp_logical) {
                Some(PauseButton::Controls)
            } else if self.haptics_btn.contains(mp_logical) {
                Some(PauseButton::Haptics)
            } else if self.restart_btn.contains(mp_logical) {
                Some(PauseButton::Restart)
            } else if self.main_menu_btn.contains(mp_logical) {
                Some(PauseButton::MainMenu)
            } else {
                None
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum EndgameButton {
        Rematch = 0,
        MainMenu = 1,
    }

    #[derive(Debug, Clone, Copy)]
    pub struct EndgameLayout {
        pub scale: f32,
        pub banner: UiRect,
        pub rematch_btn: UiRect,
        pub main_menu_btn: UiRect,
    }

    impl EndgameLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            let cx = vw * 0.5;
            let bh = 240.0;
            let by = vh * 0.5 - bh * 0.5;
            let bw = 250.0;
            let gap = 24.0;
            let btn_y = by + 162.0;
            let btn_h = 44.0;
            Self {
                scale,
                banner: UiRect::new(0.0, by, vw, bh),
                rematch_btn: UiRect::new(cx - bw - gap * 0.5, btn_y, bw, btn_h),
                main_menu_btn: UiRect::new(cx + gap * 0.5, btn_y, bw, btn_h),
            }
        }

        #[inline(never)]
        pub fn from_screen(width_px: f32, height_px: f32) -> Self {
            let (vw, vh, s) = screen_metrics(width_px, height_px);
            Self::from_logical(vw, vh, s)
        }

        #[inline]
        pub fn to_logical(&self, mouse_px: Vec2) -> Vec2 {
            mouse_px / self.scale.max(0.01)
        }

        #[inline]
        pub fn button_rect(&self, btn: EndgameButton) -> UiRect {
            match btn {
                EndgameButton::Rematch => self.rematch_btn,
                EndgameButton::MainMenu => self.main_menu_btn,
            }
        }

        #[inline]
        pub fn button_center_px(&self, btn: EndgameButton) -> Vec2 {
            self.button_rect(btn).center() * self.scale
        }

        #[inline]
        pub fn hit_test(&self, mp_logical: Vec2) -> Option<EndgameButton> {
            if self.rematch_btn.contains(mp_logical) {
                Some(EndgameButton::Rematch)
            } else if self.main_menu_btn.contains(mp_logical) {
                Some(EndgameButton::MainMenu)
            } else {
                None
            }
        }
    }

    /// Shared map configuration tile identifiers used by both Single-Player Title (`1x6` strip)
    /// and Multiplayer Intermission (`2x3` grid) (PRD 063).
    #[repr(u8)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum MapConfigField {
        Mode = 0,
        Size = 1,
        Terrain = 2,
        Biome = 3,
        Weather = 4,
        Seed = 5,
    }

    impl MapConfigField {
        pub const COUNT: usize = 6;
        pub const ALL: [Self; Self::COUNT] = [
            Self::Mode,
            Self::Size,
            Self::Terrain,
            Self::Biome,
            Self::Weather,
            Self::Seed,
        ];

        #[inline]
        pub const fn index(self) -> usize {
            self as usize
        }
    }

    /// Shared 6-tile map configuration grid embedded by both `TitleLayout` and `IntermissionLayout` (PRD 063).
    #[derive(Debug, Clone, Copy)]
    pub struct MapConfigGrid {
        pub tiles: [UiRect; MapConfigField::COUNT],
    }

    impl MapConfigGrid {
        /// Builds a 2-column × 3-row tile grid (used by Multiplayer Intermission).
        #[inline(never)]
        pub fn grid_2x3(x: f32, y: f32, col_w: f32, row_h: f32, gap_x: f32, gap_y: f32) -> Self {
            let tiles = core::array::from_fn(|i| {
                let col = (i % 2) as f32;
                let row = (i / 2) as f32;
                UiRect::new(
                    x + col * (col_w + gap_x),
                    y + row * (row_h + gap_y),
                    col_w,
                    row_h,
                )
            });
            Self { tiles }
        }

        /// Builds a single-row 1×6 horizontal tile strip (used by Single-Player Title).
        #[inline(never)]
        pub fn strip_1x6(x: f32, y: f32, total_w: f32, row_h: f32, gap_x: f32) -> Self {
            let n = MapConfigField::COUNT as f32;
            let tile_w = (total_w - gap_x * (n - 1.0)) / n;
            let tiles = core::array::from_fn(|i| {
                UiRect::new(x + (i as f32) * (tile_w + gap_x), y, tile_w, row_h)
            });
            Self { tiles }
        }

        #[inline]
        pub const fn rect(self, field: MapConfigField) -> UiRect {
            self.tiles[field.index()]
        }

        #[inline(never)]
        pub fn hit_test(self, mp_logical: Vec2) -> Option<MapConfigField> {
            MapConfigField::ALL
                .into_iter()
                .find(|&field| self.tiles[field.index()].contains(mp_logical))
        }

        #[inline]
        pub fn field_center_px(self, field: MapConfigField, scale: f32) -> Vec2 {
            self.rect(field).center() * scale
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum TitleButton {
        Online,
        Controls,
        SwitchSide,
        MapField(MapConfigField),
        Deploy,
    }

    impl TitleButton {
        #[inline]
        pub const fn as_u8(self) -> u8 {
            match self {
                Self::Online => 0,
                Self::Controls => 1,
                Self::SwitchSide => 2,
                Self::Deploy => 3,
                Self::MapField(field) => 10 + (field as u8),
            }
        }

        #[inline]
        pub const fn hovered_map_field(hovered_menu_btn: Option<u8>) -> Option<MapConfigField> {
            match hovered_menu_btn {
                Some(10) => Some(MapConfigField::Mode),
                Some(11) => Some(MapConfigField::Size),
                Some(12) => Some(MapConfigField::Terrain),
                Some(13) => Some(MapConfigField::Biome),
                Some(14) => Some(MapConfigField::Weather),
                Some(15) => Some(MapConfigField::Seed),
                _ => None,
            }
        }
    }

    /// Pure-math logical layout and pixel-accurate hit-testing for `GamePhase::Title` (PRD 063).
    #[derive(Debug, Clone, Copy)]
    pub struct TitleLayout {
        pub scale: f32,
        pub side_btn: UiRect,
        pub controls_btn: UiRect,
        pub online_btn: UiRect,
        pub map_grid: MapConfigGrid,
        pub deploy_btn: UiRect,
    }

    impl TitleLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            let side_btn = UiRect::new(16.0, 14.0, 208.0, 44.0);
            let controls_btn = UiRect::new(16.0, 94.0, 208.0, 36.0);
            let online_btn = UiRect::new(vw - 224.0, 14.0, 208.0, 44.0);

            let compact = vw < 1040.0;
            let side_margin = if compact { 16.0 } else { 20.0 };
            let gap_x = if compact { 8.0 } else { 10.0 };
            let total_w = (vw - 2.0 * side_margin).min(1212.0);
            let strip_x = (vw - total_w) * 0.5;
            let map_grid = MapConfigGrid::strip_1x6(strip_x, vh - 166.0, total_w, 46.0, gap_x);

            let deploy_w = 420.0;
            let deploy_btn = UiRect::new((vw - deploy_w) * 0.5, vh - 108.0, deploy_w, 46.0);

            Self {
                scale,
                side_btn,
                controls_btn,
                online_btn,
                map_grid,
                deploy_btn,
            }
        }

        #[inline(never)]
        pub fn from_screen(width_px: f32, height_px: f32) -> Self {
            let (vw, vh, s) = screen_metrics(width_px, height_px);
            Self::from_logical(vw, vh, s)
        }

        #[inline]
        pub fn to_logical(&self, mouse_px: Vec2) -> Vec2 {
            mouse_px / self.scale.max(0.01)
        }

        #[inline]
        pub const fn button_rect(&self, btn: TitleButton) -> UiRect {
            match btn {
                TitleButton::Online => self.online_btn,
                TitleButton::Controls => self.controls_btn,
                TitleButton::SwitchSide => self.side_btn,
                TitleButton::MapField(field) => self.map_grid.rect(field),
                TitleButton::Deploy => self.deploy_btn,
            }
        }

        #[inline]
        pub fn button_center_px(&self, btn: TitleButton) -> Vec2 {
            self.button_rect(btn).center() * self.scale
        }

        #[inline(never)]
        pub fn hit_test(&self, mp_logical: Vec2) -> Option<TitleButton> {
            if self.online_btn.contains(mp_logical) {
                Some(TitleButton::Online)
            } else if self.controls_btn.contains(mp_logical) {
                Some(TitleButton::Controls)
            } else if self.side_btn.contains(mp_logical) {
                Some(TitleButton::SwitchSide)
            } else if let Some(field) = self.map_grid.hit_test(mp_logical) {
                Some(TitleButton::MapField(field))
            } else if self.deploy_btn.contains(mp_logical) {
                Some(TitleButton::Deploy)
            } else {
                None
            }
        }
    }

    /// Top-right clickable `[P] ONLINE` button on `GamePhase::Title` (symmetric with top-left `SIDE:` button).
    #[inline]
    pub fn title_online_rect(vw: f32) -> UiRect {
        TitleLayout::from_logical(vw, 720.0, 1.0).online_btn
    }

    #[inline(never)]
    pub fn hit_test_title_online(width_px: f32, height_px: f32, mouse_px: Vec2) -> bool {
        let layout = TitleLayout::from_screen(width_px, height_px);
        layout.online_btn.contains(layout.to_logical(mouse_px))
    }

    /// Top-left clickable `[K] CONTROLS` button on `GamePhase::Title` (cleanly below `SIDE:` & `[F] SWITCH SIDE`).
    #[inline]
    pub fn title_controls_rect(vw: f32, vh: f32) -> UiRect {
        TitleLayout::from_logical(vw, vh, 1.0).controls_btn
    }

    #[inline(never)]
    pub fn hit_test_title_controls(width_px: f32, height_px: f32, mouse_px: Vec2) -> bool {
        let layout = TitleLayout::from_screen(width_px, height_px);
        layout.controls_btn.contains(layout.to_logical(mouse_px))
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ControlsHit {
        Tab(u8),
        Row(u8),
        SensMinus,
        SensPlus,
        DeadzoneMinus,
        DeadzonePlus,
        InvertYToggle,
        AimAssistMinus,
        AimAssistPlus,
        AimAssistCycle,
        ResetDefaults,
        Back,
    }

    impl ControlsHit {
        #[inline]
        pub const fn as_u8(self) -> u8 {
            match self {
                Self::Tab(i) => i,
                Self::Row(i) => 10 + i,
                Self::SensMinus => 20,
                Self::SensPlus => 21,
                Self::DeadzoneMinus => 22,
                Self::DeadzonePlus => 23,
                Self::InvertYToggle => 24,
                Self::AimAssistMinus => 25,
                Self::AimAssistPlus => 26,
                Self::AimAssistCycle => 27,
                Self::ResetDefaults => 30,
                Self::Back => 31,
            }
        }
    }

    /// Pure-math layout and hit-testing for the GPU Controls Remapping Overlay (PRD 055, PRD 060 & PRD 064).
    #[derive(Debug, Clone, Copy)]
    pub struct ControlsLayout {
        pub scale: f32,
        pub show_kbm_tab: bool,
        pub modal: UiRect,
        pub tabs: [UiRect; 3],
        pub action_rows: [UiRect; 10],
        pub tuning_cards: [UiRect; 4],
        pub sens_minus: UiRect,
        pub sens_plus: UiRect,
        pub deadzone_minus: UiRect,
        pub deadzone_plus: UiRect,
        pub invert_toggle: UiRect,
        pub aim_assist_minus: UiRect,
        pub aim_assist_value: UiRect,
        pub aim_assist_plus: UiRect,
        pub reset_btn: UiRect,
        pub back_btn: UiRect,
    }

    impl ControlsLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            Self::from_logical_for(vw, vh, scale, true)
        }

        #[inline(never)]
        pub fn from_logical_for(vw: f32, vh: f32, scale: f32, show_kbm_tab: bool) -> Self {
            let mw = 760.0;
            let mh = 544.0;
            let mx = (vw - mw) * 0.5;
            let my = ((vh + 104.0 - mh) * 0.5).max(106.0);
            let inner_x = mx + 22.0;
            let inner_w = mw - 44.0; // 716.0

            let tab_gap = 10.0;
            let tab_y = my + 62.0;
            let tabs = if show_kbm_tab {
                let tab_w = 232.0;
                core::array::from_fn(|i| {
                    UiRect::new(inner_x + (i as f32) * (tab_w + tab_gap), tab_y, tab_w, 34.0)
                })
            } else {
                let tab_w = (inner_w - tab_gap) * 0.5; // 353.0
                [
                    UiRect::new(inner_x, tab_y, tab_w, 34.0),
                    UiRect::new(0.0, 0.0, 0.0, 0.0),
                    UiRect::new(inner_x + tab_w + tab_gap, tab_y, tab_w, 34.0),
                ]
            };

            let row_y0 = my + 110.0;
            let action_rows = core::array::from_fn(|i| {
                UiRect::new(inner_x, row_y0 + (i as f32) * 36.0, inner_w, 32.0)
            });

            let tuning_cards = [
                UiRect::new(inner_x, my + 110.0, inner_w, 72.0),
                UiRect::new(inner_x, my + 190.0, inner_w, 72.0),
                UiRect::new(inner_x, my + 270.0, inner_w, 68.0),
                UiRect::new(inner_x, my + 346.0, inner_w, 76.0),
            ];
            let ctrl_right = inner_x + inner_w - 16.0;
            let sens_plus = UiRect::new(ctrl_right - 44.0, tuning_cards[0].y + 18.0, 44.0, 36.0);
            let sens_minus = UiRect::new(ctrl_right - 188.0, tuning_cards[0].y + 18.0, 44.0, 36.0);
            let deadzone_plus =
                UiRect::new(ctrl_right - 44.0, tuning_cards[1].y + 18.0, 44.0, 36.0);
            let deadzone_minus =
                UiRect::new(ctrl_right - 188.0, tuning_cards[1].y + 18.0, 44.0, 36.0);
            let invert_toggle =
                UiRect::new(ctrl_right - 188.0, tuning_cards[2].y + 16.0, 188.0, 36.0);
            let aim_assist_minus =
                UiRect::new(ctrl_right - 188.0, tuning_cards[3].y + 20.0, 40.0, 36.0);
            let aim_assist_plus =
                UiRect::new(ctrl_right - 40.0, tuning_cards[3].y + 20.0, 40.0, 36.0);
            let aim_assist_value = UiRect::new(
                aim_assist_minus.x + aim_assist_minus.w + 6.0,
                tuning_cards[3].y + 20.0,
                aim_assist_plus.x - (aim_assist_minus.x + aim_assist_minus.w + 12.0),
                36.0,
            );

            let footer_y = my + 490.0;
            let reset_btn = UiRect::new(inner_x, footer_y, 196.0, 36.0);
            let back_btn = UiRect::new(mx + mw - 170.0, footer_y, 148.0, 36.0);

            Self {
                scale,
                show_kbm_tab,
                modal: UiRect::new(mx, my, mw, mh),
                tabs,
                action_rows,
                tuning_cards,
                sens_minus,
                sens_plus,
                deadzone_minus,
                deadzone_plus,
                invert_toggle,
                aim_assist_minus,
                aim_assist_value,
                aim_assist_plus,
                reset_btn,
                back_btn,
            }
        }

        #[inline(never)]
        pub fn from_screen(width_px: f32, height_px: f32) -> Self {
            Self::from_screen_for(width_px, height_px, true)
        }

        #[inline(never)]
        pub fn from_screen_for(width_px: f32, height_px: f32, show_kbm_tab: bool) -> Self {
            let (vw, vh, s) = screen_metrics(width_px, height_px);
            Self::from_logical_for(vw, vh, s, show_kbm_tab)
        }

        #[inline]
        pub fn to_logical(&self, mouse_px: Vec2) -> Vec2 {
            mouse_px / self.scale.max(0.01)
        }

        #[inline(never)]
        pub fn hit_test(&self, mp_logical: Vec2, tab: u8) -> Option<ControlsHit> {
            for (i, r) in self.tabs.iter().enumerate() {
                if i == 1 && !self.show_kbm_tab {
                    continue;
                }
                if r.contains(mp_logical) {
                    return Some(ControlsHit::Tab(i as u8));
                }
            }
            if self.reset_btn.contains(mp_logical) {
                return Some(ControlsHit::ResetDefaults);
            }
            if self.back_btn.contains(mp_logical) {
                return Some(ControlsHit::Back);
            }
            if tab == 2 {
                if self.sens_minus.contains(mp_logical) {
                    return Some(ControlsHit::SensMinus);
                }
                if self.sens_plus.contains(mp_logical) {
                    return Some(ControlsHit::SensPlus);
                }
                if self.deadzone_minus.contains(mp_logical) {
                    return Some(ControlsHit::DeadzoneMinus);
                }
                if self.deadzone_plus.contains(mp_logical) {
                    return Some(ControlsHit::DeadzonePlus);
                }
                if self.invert_toggle.contains(mp_logical) {
                    return Some(ControlsHit::InvertYToggle);
                }
                if self.aim_assist_minus.contains(mp_logical) {
                    return Some(ControlsHit::AimAssistMinus);
                }
                if self.aim_assist_plus.contains(mp_logical) {
                    return Some(ControlsHit::AimAssistPlus);
                }
                if self.aim_assist_value.contains(mp_logical) {
                    return Some(ControlsHit::AimAssistCycle);
                }
            } else {
                for (i, r) in self.action_rows.iter().enumerate() {
                    if r.contains(mp_logical) {
                        return Some(ControlsHit::Row(i as u8));
                    }
                }
            }
            None
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum LobbyButton {
        QuickPlay = 0,
        HostRoom = 1,
        JoinCode = 2,
        CodeInput = 3,
        Faction = 4,
        Refresh = 5,
        Back = 6,
    }

    /// Pure-math layout and hit-testing for `GamePhase::Lobby` (PRD 048).
    #[derive(Debug, Clone, Copy)]
    pub struct LobbyLayout {
        pub scale: f32,
        pub modal: UiRect,
        pub faction_btn: UiRect,
        pub quick_play_btn: UiRect,
        pub host_room_btn: UiRect,
        pub code_input_rect: UiRect,
        pub join_code_btn: UiRect,
        pub back_btn: UiRect,
        pub browser_panel: UiRect,
        pub refresh_btn: UiRect,
        pub room_rows: [UiRect; 8],
    }

    impl LobbyLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            let mw = 840.0;
            let mh = 500.0;
            let mx = (vw - mw) * 0.5;
            let my = ((vh - mh) * 0.5).max(58.0);

            let faction_btn = UiRect::new(mx + 20.0, my + 60.0, 250.0, 28.0);
            let lx = mx + 20.0;
            let lw = 276.0;
            let quick_play_btn = UiRect::new(lx, my + 104.0, lw, 46.0);
            let host_room_btn = UiRect::new(lx, my + 162.0, lw, 46.0);
            let code_input_rect = UiRect::new(lx, my + 244.0, 178.0, 38.0);
            let join_code_btn = UiRect::new(lx + 186.0, my + 244.0, 90.0, 38.0);
            let back_btn = UiRect::new(lx, my + 412.0, lw, 38.0);

            let rx = mx + 312.0;
            let rw = 508.0;
            let browser_panel = UiRect::new(rx, my + 104.0, rw, 346.0);
            let refresh_btn = UiRect::new(rx + rw - 116.0, my + 110.0, 106.0, 24.0);
            let row_y0 = my + 160.0;
            let room_rows = core::array::from_fn(|i| {
                UiRect::new(rx + 10.0, row_y0 + (i as f32) * 34.0, rw - 20.0, 30.0)
            });

            Self {
                scale,
                modal: UiRect::new(mx, my, mw, mh),
                faction_btn,
                quick_play_btn,
                host_room_btn,
                code_input_rect,
                join_code_btn,
                back_btn,
                browser_panel,
                refresh_btn,
                room_rows,
            }
        }

        #[inline(never)]
        pub fn from_screen(width_px: f32, height_px: f32) -> Self {
            let (vw, vh, s) = screen_metrics(width_px, height_px);
            Self::from_logical(vw, vh, s)
        }

        #[inline]
        pub fn to_logical(&self, mouse_px: Vec2) -> Vec2 {
            mouse_px / self.scale.max(0.01)
        }

        #[inline(never)]
        pub fn hit_test_button(&self, mp_logical: Vec2) -> Option<LobbyButton> {
            if self.quick_play_btn.contains(mp_logical) {
                Some(LobbyButton::QuickPlay)
            } else if self.host_room_btn.contains(mp_logical) {
                Some(LobbyButton::HostRoom)
            } else if self.join_code_btn.contains(mp_logical) {
                Some(LobbyButton::JoinCode)
            } else if self.code_input_rect.contains(mp_logical) {
                Some(LobbyButton::CodeInput)
            } else if self.faction_btn.contains(mp_logical) {
                Some(LobbyButton::Faction)
            } else if self.refresh_btn.contains(mp_logical) {
                Some(LobbyButton::Refresh)
            } else if self.back_btn.contains(mp_logical) {
                Some(LobbyButton::Back)
            } else {
                None
            }
        }

        #[inline(never)]
        pub fn hit_test_room(&self, mp_logical: Vec2, count: usize) -> Option<usize> {
            for (i, rect) in self.room_rows.iter().take(count.min(8)).enumerate() {
                if rect.contains(mp_logical) {
                    return Some(i);
                }
            }
            None
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum OnlinePauseButton {
        Resume = 0,
        SwitchSide = 1,
        Controls = 2,
        Haptics = 3,
        LeaveMatch = 4,
    }

    /// Pure-math layout and hit-testing for `GamePhase::Paused` while online (PRD 048 & PRD 053).
    #[derive(Debug, Clone, Copy)]
    pub struct OnlinePauseLayout {
        pub scale: f32,
        pub card: UiRect,
        pub resume_btn: UiRect,
        pub switch_side_btn: UiRect,
        pub controls_btn: UiRect,
        pub haptics_btn: UiRect,
        pub leave_btn: UiRect,
        pub map_lock_note: UiRect,
        pub roster_panel: UiRect,
    }

    impl OnlinePauseLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            let cw = 840.0;
            let ch = 446.0;
            let cx = (vw - cw) * 0.5;
            let py = ((vh - ch) * 0.5).max(108.0);
            let lx = cx + 24.0;
            let lw = 280.0;
            Self {
                scale,
                card: UiRect::new(cx, py, cw, ch),
                resume_btn: UiRect::new(lx, py + 74.0, lw, 40.0),
                switch_side_btn: UiRect::new(lx, py + 122.0, lw, 40.0),
                controls_btn: UiRect::new(lx, py + 170.0, lw, 38.0),
                haptics_btn: UiRect::new(lx, py + 216.0, lw, 36.0),
                leave_btn: UiRect::new(lx, py + 260.0, lw, 40.0),
                map_lock_note: UiRect::new(lx, py + 310.0, lw, 68.0),
                roster_panel: UiRect::new(cx + 324.0, py + 74.0, 492.0, 304.0),
            }
        }

        #[inline(never)]
        pub fn from_screen(width_px: f32, height_px: f32) -> Self {
            let (vw, vh, s) = screen_metrics(width_px, height_px);
            Self::from_logical(vw, vh, s)
        }

        #[inline]
        pub fn to_logical(&self, mouse_px: Vec2) -> Vec2 {
            mouse_px / self.scale.max(0.01)
        }

        #[inline(never)]
        pub fn hit_test(&self, mp_logical: Vec2) -> Option<OnlinePauseButton> {
            if self.resume_btn.contains(mp_logical) {
                Some(OnlinePauseButton::Resume)
            } else if self.switch_side_btn.contains(mp_logical) {
                Some(OnlinePauseButton::SwitchSide)
            } else if self.controls_btn.contains(mp_logical) {
                Some(OnlinePauseButton::Controls)
            } else if self.haptics_btn.contains(mp_logical) {
                Some(OnlinePauseButton::Haptics)
            } else if self.leave_btn.contains(mp_logical) {
                Some(OnlinePauseButton::LeaveMatch)
            } else {
                None
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum IntermissionButton {
        Mode = 0,
        Size = 1,
        Terrain = 2,
        Biome = 3,
        Weather = 4,
        Seed = 5,
        SwitchSide = 6,
        Ready = 7,
        LeaveMatch = 8,
    }

    impl IntermissionButton {
        #[inline]
        pub const fn from_map_field(field: MapConfigField) -> Self {
            match field {
                MapConfigField::Mode => Self::Mode,
                MapConfigField::Size => Self::Size,
                MapConfigField::Terrain => Self::Terrain,
                MapConfigField::Biome => Self::Biome,
                MapConfigField::Weather => Self::Weather,
                MapConfigField::Seed => Self::Seed,
            }
        }

        #[inline]
        pub const fn hovered_map_field(hovered_menu_btn: Option<u8>) -> Option<MapConfigField> {
            match hovered_menu_btn {
                Some(0) => Some(MapConfigField::Mode),
                Some(1) => Some(MapConfigField::Size),
                Some(2) => Some(MapConfigField::Terrain),
                Some(3) => Some(MapConfigField::Biome),
                Some(4) => Some(MapConfigField::Weather),
                Some(5) => Some(MapConfigField::Seed),
                _ => None,
            }
        }
    }

    /// Pure-math layout and hit-testing for Online Between-Rounds Intermission (PRD 053 & PRD 063).
    #[derive(Debug, Clone, Copy)]
    pub struct IntermissionLayout {
        pub scale: f32,
        pub modal: UiRect,
        pub summary_bar: UiRect,
        pub map_grid: MapConfigGrid,
        pub switch_side_btn: UiRect,
        pub ready_btn: UiRect,
        pub leave_btn: UiRect,
        pub roster_panel: UiRect,
        pub notice_bar: UiRect,
    }

    impl IntermissionLayout {
        #[inline(never)]
        pub fn from_logical(vw: f32, vh: f32, scale: f32) -> Self {
            let mw = 920.0;
            let mh = 520.0;
            let mx = (vw - mw) * 0.5;
            let my = ((vh + 104.0 - mh) * 0.5).max(108.0);
            let lx = mx + 20.0;
            let map_grid = MapConfigGrid::grid_2x3(lx, my + 142.0, 238.0, 44.0, 10.0, 10.0);
            Self {
                scale,
                modal: UiRect::new(mx, my, mw, mh),
                summary_bar: UiRect::new(mx + 20.0, my + 82.0, mw - 40.0, 30.0),
                map_grid,
                switch_side_btn: UiRect::new(lx, my + 312.0, 486.0, 46.0),
                ready_btn: UiRect::new(lx, my + 372.0, 310.0, 48.0),
                leave_btn: UiRect::new(lx + 322.0, my + 372.0, 164.0, 48.0),
                roster_panel: UiRect::new(mx + 524.0, my + 122.0, 376.0, 298.0),
                notice_bar: UiRect::new(mx + 20.0, my + 434.0, mw - 40.0, 28.0),
            }
        }

        #[inline(never)]
        pub fn from_screen(width_px: f32, height_px: f32) -> Self {
            let (vw, vh, s) = screen_metrics(width_px, height_px);
            Self::from_logical(vw, vh, s)
        }

        #[inline]
        pub fn to_logical(&self, mouse_px: Vec2) -> Vec2 {
            mouse_px / self.scale.max(0.01)
        }

        #[inline(never)]
        pub fn hit_test(&self, mp_logical: Vec2) -> Option<IntermissionButton> {
            if let Some(field) = self.map_grid.hit_test(mp_logical) {
                return Some(IntermissionButton::from_map_field(field));
            }
            if self.switch_side_btn.contains(mp_logical) {
                Some(IntermissionButton::SwitchSide)
            } else if self.ready_btn.contains(mp_logical) {
                Some(IntermissionButton::Ready)
            } else if self.leave_btn.contains(mp_logical) {
                Some(IntermissionButton::LeaveMatch)
            } else {
                None
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TelemetrySnapshot {
    pub fps: f32,
    pub frame_ms: f32,
    pub p50_ms: f32,
    pub p95_ms: f32,
    pub p99_ms: f32,
    pub sim_ms: f32,
    pub render_ms: f32,
    pub draw_calls: u32,
    pub instances: u32,
    pub altitude_m: f32,
    pub regime: AltitudeRegime,
    pub player_pos: Vec3,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveCaptureHud {
    pub cp_id: usize,
    pub name: &'static str,
    pub owner: Faction,
    /// Signed capture progress: `-1.0` = Dominion, `0.0` = Neutral, `+1.0` = Vanguard.
    pub progress: f32,
    pub contested: bool,
    pub friendly_count: u8,
    pub enemy_count: u8,
}

impl Default for ActiveCaptureHud {
    fn default() -> Self {
        Self {
            cp_id: 0,
            name: "",
            owner: Faction::Neutral,
            progress: 0.0,
            contested: false,
            friendly_count: 0,
            enemy_count: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DamageIndicator {
    /// Bearing to attacker relative to player facing:
    /// `0` = front/top, `+PI/2` = right, `+-PI` = behind/bottom, `-PI/2` = left.
    pub rel_angle_rad: f32,
    /// Remaining intensity in `[0.0, 1.0]`, fading smoothly over `1.4s`.
    pub intensity: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetInfoHud {
    pub name: &'static str,
    pub faction: Faction,
    pub health_frac: f32,
    pub shield_frac: f32,
    pub distance_m: f32,
    /// Closing speed in `m/s` (`+` = closing, `-` = separating).
    pub closing_speed: f32,
    pub is_subsystem: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IffMarker {
    pub screen_pos: Vec2,
    pub faction: Faction,
    pub health_frac: f32,
    pub distance_m: f32,
    pub is_vehicle: bool,
    pub is_aimed: bool,
}

impl Default for TargetInfoHud {
    fn default() -> Self {
        Self {
            name: "",
            faction: Faction::Neutral,
            health_frac: 1.0,
            shield_frac: 1.0,
            distance_m: 0.0,
            closing_speed: 0.0,
            is_subsystem: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OffscreenMarkerKind {
    #[default]
    LockedTarget,
    ContestedCp,
    CapitalCruiser,
    NearestPad,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OffscreenMarker {
    /// Screen-edge direction angle (clockwise from top: `0` = top, `+PI/2` = right, `+-PI` = bottom, `-PI/2` = left).
    pub angle_rad: f32,
    pub faction: Faction,
    pub kind: OffscreenMarkerKind,
    pub label: &'static str,
    pub distance_m: f32,
}

impl Default for OffscreenMarker {
    fn default() -> Self {
        Self {
            angle_rad: 0.0,
            faction: Faction::Neutral,
            kind: OffscreenMarkerKind::LockedTarget,
            label: "",
            distance_m: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AlertSeverity {
    #[default]
    Info,
    Warning,
    Critical,
    Award,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CombatAlert {
    pub text: &'static str,
    pub severity: AlertSeverity,
    pub pulse: f32,
}

impl Default for CombatAlert {
    fn default() -> Self {
        Self {
            text: "",
            severity: AlertSeverity::Info,
            pulse: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScorePopup {
    pub text: &'static str,
    pub points: i32,
    pub age_sec: f32,
    pub faction: Faction,
}

/// Zero-allocation floating callsign nametag for a visible remote human player (PRD 048).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RemoteNametag {
    pub screen_pos: Vec2,
    pub callsign: [u8; 16],
    pub faction: Faction,
    pub health_frac: f32,
    pub distance_m: f32,
    pub is_vehicle: bool,
}

/// Zero-allocation scoreboard row for the Online Pause Menu human player roster (PRD 048).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MpRosterRow {
    pub callsign: [u8; 16],
    pub faction: u8,
    pub kills: u16,
    pub deaths: u16,
    pub ping_ms: u16,
    pub is_local: bool,
}

/// Authoritative online room map config, lock status, and intermission countdown (PRD 053).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MpRoomConfig {
    pub seed: u32,
    pub biome: u8,
    pub archetype: u8,
    pub density: u8,
    pub map_size: u8,
    pub weather: u8,
    pub map_locked: bool,
    pub intermission_secs: u8,
    pub ready_count: u8,
    pub total_players: u8,
    pub local_ready: bool,
}

impl Default for MpRoomConfig {
    fn default() -> Self {
        Self {
            seed: 42,
            biome: 0,
            archetype: 0,
            density: 1,
            map_size: 1,
            weather: 0,
            map_locked: false,
            intermission_secs: 0,
            ready_count: 0,
            total_players: 0,
            local_ready: false,
        }
    }
}

/// Zero-allocation Live Room Browser entry rendered in `GamePhase::Lobby` (PRD 048).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LobbyRoomRow {
    pub code: [u8; 6],
    pub biome: u8,
    pub density: u8,
    pub map_size: u8,
    pub players: u8,
    pub max_players: u8,
    pub vanguard_tickets: u16,
    pub dominion_tickets: u16,
    pub phase: u8,
}

/// Snapshot of Online Multiplayer Lobby state passed to `HudBuilder` (PRD 048).
#[derive(Debug, Clone)]
pub struct LobbyHudState {
    pub server_online: bool,
    pub server_checking: bool,
    pub server_rtt_ms: u16,
    pub server_rooms: u16,
    pub server_players: u16,
    pub callsign: [u8; 16],
    pub faction_pref: u8,
    pub code_input: [u8; 6],
    pub code_len: u8,
    pub code_focused: bool,
    pub status_text: [u8; 48],
    pub is_error: bool,
    pub connecting: bool,
    pub rooms: Vec<LobbyRoomRow>,
    pub hovered_btn: Option<u8>,
    pub hovered_room: Option<usize>,
}

impl Default for LobbyHudState {
    fn default() -> Self {
        Self {
            server_online: false,
            server_checking: false,
            server_rtt_ms: 0,
            server_rooms: 0,
            server_players: 0,
            callsign: [0; 16],
            faction_pref: 2,
            code_input: [0; 6],
            code_len: 0,
            code_focused: false,
            status_text: [0; 48],
            is_error: false,
            connecting: false,
            rooms: Vec::new(),
            hovered_btn: None,
            hovered_room: None,
        }
    }
}

/// Zero-allocation fixed-size death killer attribution displayed on the Redeployment overlay (PRD 049).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeathAttribution {
    pub active: bool,
    pub killer_name: [u8; 32],
    pub killer_len: u8,
    pub cause_label: [u8; 28],
    pub cause_len: u8,
    pub killer_faction: Faction,
    pub headshot: bool,
    pub is_human_player: bool,
}

impl Default for DeathAttribution {
    fn default() -> Self {
        Self {
            active: false,
            killer_name: [0; 32],
            killer_len: 0,
            cause_label: [0; 28],
            cause_len: 0,
            killer_faction: Faction::Neutral,
            headshot: false,
            is_human_player: false,
        }
    }
}

#[inline]
const fn sanitize_death_ascii_byte(b: u8) -> Option<u8> {
    if b >= b'a' && b <= b'z' {
        Some(b - 32)
    } else if b >= 32 && b <= 95 {
        Some(b)
    } else if b == b'\t' {
        Some(b' ')
    } else {
        None
    }
}

#[inline(never)]
fn encode_death_ascii_slices<const N: usize>(parts: &[&[u8]]) -> ([u8; N], u8) {
    let mut out = [0u8; N];
    let mut len = 0usize;
    let mut started = false;
    for &part in parts {
        for &b in part {
            if b == 0 {
                break;
            }
            let Some(clean) = sanitize_death_ascii_byte(b) else {
                continue;
            };
            if !started && clean == b' ' {
                continue;
            }
            started = true;
            if len >= N {
                break;
            }
            out[len] = clean;
            len += 1;
        }
        if len >= N {
            break;
        }
    }
    while len > 0 && out[len - 1] == b' ' {
        len -= 1;
        out[len] = 0;
    }
    (out, len as u8)
}

impl DeathAttribution {
    /// Builds an active killer attribution from plain strings, sanitized to pure uppercase ASCII (`32..=95`).
    #[inline(never)]
    pub fn new(
        killer: &str,
        cause: &str,
        faction: Faction,
        headshot: bool,
        is_human: bool,
    ) -> Self {
        Self::from_byte_slices(
            &[killer.as_bytes()],
            &[cause.as_bytes()],
            faction,
            headshot,
            is_human,
        )
    }

    /// Builds an active killer attribution by concatenating slices directly into fixed ASCII buffers (zero heap alloc).
    #[inline(never)]
    pub fn from_parts(
        killer_parts: &[&str],
        cause_parts: &[&str],
        faction: Faction,
        headshot: bool,
        is_human: bool,
    ) -> Self {
        let mut kb: [&[u8]; 4] = [&[]; 4];
        let kn = killer_parts.len().min(4);
        for i in 0..kn {
            kb[i] = killer_parts[i].as_bytes();
        }
        let mut cb: [&[u8]; 4] = [&[]; 4];
        let cn = cause_parts.len().min(4);
        for i in 0..cn {
            cb[i] = cause_parts[i].as_bytes();
        }
        Self::from_byte_slices(&kb[..kn], &cb[..cn], faction, headshot, is_human)
    }

    /// Builds an active killer attribution from a zero-padded wire callsign slice + cause parts (zero heap alloc).
    #[inline(never)]
    pub fn from_fixed_killer(
        killer_raw: &[u8],
        cause_parts: &[&str],
        faction: Faction,
        headshot: bool,
        is_human: bool,
    ) -> Self {
        let mut cb: [&[u8]; 4] = [&[]; 4];
        let cn = cause_parts.len().min(4);
        for i in 0..cn {
            cb[i] = cause_parts[i].as_bytes();
        }
        Self::from_byte_slices(&[killer_raw], &cb[..cn], faction, headshot, is_human)
    }

    #[inline(never)]
    fn from_byte_slices(
        killer_parts: &[&[u8]],
        cause_parts: &[&[u8]],
        faction: Faction,
        headshot: bool,
        is_human: bool,
    ) -> Self {
        let (killer_name, killer_len) = encode_death_ascii_slices::<32>(killer_parts);
        let (cause_label, cause_len) = encode_death_ascii_slices::<28>(cause_parts);
        Self {
            active: true,
            killer_name,
            killer_len,
            cause_label,
            cause_len,
            killer_faction: faction,
            headshot,
            is_human_player: is_human,
        }
    }

    #[inline]
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    #[inline]
    pub fn killer_bytes(&self) -> &[u8] {
        &self.killer_name[..(self.killer_len as usize).min(self.killer_name.len())]
    }

    #[inline]
    pub fn cause_bytes(&self) -> &[u8] {
        &self.cause_label[..(self.cause_len as usize).min(self.cause_label.len())]
    }

    #[inline]
    pub fn killer_str(&self) -> &str {
        core::str::from_utf8(self.killer_bytes()).unwrap_or("")
    }

    #[inline]
    pub fn cause_str(&self) -> &str {
        core::str::from_utf8(self.cause_bytes()).unwrap_or("")
    }
}

impl Default for ScorePopup {
    fn default() -> Self {
        Self {
            text: "",
            points: 0,
            age_sec: 0.0,
            faction: Faction::Vanguard,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HudState {
    pub vanguard_tickets: i32,
    pub dominion_tickets: i32,
    pub max_tickets: i32,
    pub player_faction: Faction,
    pub command_posts: Vec<CommandPostHud>,
    pub vanguard_cruiser: CapitalShipHud,
    pub dominion_cruiser: CapitalShipHud,
    pub player_health: f32,
    pub player_max_health: f32,
    pub player_shield: f32,
    pub player_max_shield: f32,
    pub weapon_heat: f32,
    pub weapon_overheated: bool,
    pub ammo: i32,
    pub secondary_cooldown: f32,
    pub player_class: InfantryClass,
    pub in_ship: bool,
    pub in_tank: bool,
    pub first_person: bool,
    pub speed: f32,
    pub altitude: f32,
    pub regime: AltitudeRegime,
    pub boost: f32,
    pub missile_lock: f32,
    pub has_manual_lock: bool,
    pub target_screen_pos: Option<Vec2>,
    pub lead_pip_screen_pos: Option<Vec2>,
    pub interact_prompt: Option<String>,
    pub hit_marker: f32,
    pub kill_marker: f32,
    pub kill_feed: Vec<KillFeedEntry>,
    pub game_phase: GamePhase,
    pub respawn_timer: f32,
    pub selected_spawn_cp: usize,
    pub player_kills: u32,
    pub player_captures: u32,
    pub player_subsystems_destroyed: u32,
    pub radar_range: f32,
    pub radar_blips: Vec<RadarBlip>,
    pub telemetry_snapshot: TelemetrySnapshot,
    pub show_telemetry: bool,
    // Dynamic Tactical HUD Overhaul (PRD 007)
    pub camera_yaw_rad: f32,
    pub camera_pitch_rad: f32,
    pub ship_roll_rad: f32,
    pub vertical_speed: f32,
    pub throttle: f32,
    pub is_boosting: bool,
    pub in_hangar: bool,
    pub velocity_screen_pos: Option<Vec2>,
    pub vanguard_ticket_bleed: bool,
    pub dominion_ticket_bleed: bool,
    pub active_capture: Option<ActiveCaptureHud>,
    pub damage_indicators: Vec<DamageIndicator>,
    pub target_info: Option<TargetInfoHud>,
    pub iff_markers: Vec<IffMarker>,
    pub offscreen_markers: Vec<OffscreenMarker>,
    pub combat_alerts: Vec<CombatAlert>,
    pub score_popups: Vec<ScorePopup>,
    pub stamina: f32,
    pub ads_factor: f32,
    /// Live optical rangefinder distance in meters (`0.0` = no target/surface within 600 m).
    pub scope_range_m: f32,
    /// True while Marksman Recon Overcharge surge is active (PRD 054).
    pub recon_overcharge_active: bool,
    pub fire_bloom: f32,
    pub can_switch_class: bool,
    pub nearest_pad_dist: Option<f32>,
    pub nearest_pad_angle_rad: f32,
    pub secondary_name: &'static str,
    pub cursor_locked: bool,
    // Seeded Procedural Maps metadata (PRD 011 & PRD 026)
    pub map_seed: u64,
    pub sector_code: &'static str,
    pub sector_num: u8,
    pub biome_label: &'static str,
    pub archetype_label: &'static str,
    pub layout_label: &'static str,
    // Interactive Tactical Respawn Map state (PRD 017 & PRD 026, populated only during GamePhase::Respawn)
    pub respawn_cp_map_pos: [Vec2; MAX_CPS],
    pub respawn_cp_count: usize,
    pub respawn_corridors: [(Vec2, Vec2); MAX_CORRIDORS],
    pub respawn_corridor_count: usize,
    pub respawn_dots: Vec<RespawnMapDot>,
    pub respawn_floorplan: Vec<FloorplanRect>,
    pub is_indoor_base: bool,
    pub hovered_spawn_id: Option<usize>,
    pub hovered_menu_btn: Option<u8>,
    pub orbital_spawn_available: bool,
    pub weather_label: &'static str,
    pub density_label: &'static str,
    pub map_size_label: &'static str,
    // Performance-Unlocked Bonus Classes state (PRD 021)
    pub player_score: u32,
    pub cloak_frac: f32,
    pub jet_fuel: f32,
    pub unlocked_jet: bool,
    pub unlocked_infiltrator: bool,
    // Live Indoor Floorplan Minimap & Expandable Full-Map Tactical Overlay (PRD 029)
    pub map_expanded: bool,
    pub radar_player_pos: Vec2,
    pub player_map_pos: Vec2,
    pub map_extent: f32,
    pub floorplan_rects: Vec<FloorplanRect>,
    pub blast_doors: Vec<BlastDoorHud>,
    pub minimap_boxes: Vec<MinimapBox>,
    pub map_buildings: Vec<FloorplanRect>,
    pub hangar_mouths: [Option<(Vec2, Vec2, Faction)>; 2],
    // Native Xbox Controller & Input-Mode HUD prompts (PRD 034 & PRD 064)
    pub gamepad_connected: bool,
    pub using_gamepad: bool,
    pub using_touch: bool,
    pub has_hardware_keyboard: bool,
    // Multi-Dimensional Weapon Arsenal & Live Award Upgrades (PRD 033)
    pub weapon_variant: WeaponVariant,
    pub weapon_name: &'static str,
    pub weapon_tier: AwardTier,
    pub weapon_mastery_pts: u32,
    pub weapon_charge: f32,
    pub weapon_charge_is_spool: bool,
    pub class_weapon_variants: [WeaponVariant; 6],
    pub class_mastery: [u32; 6],
    // Physical Shields & Asymmetric Faction Elite Classes (PRD 039)
    pub riot_shield_hp: f32,
    pub riot_shield_max_hp: f32,
    pub riot_shield_active: bool,
    pub dome_shield_hp: f32,
    pub dome_shield_max_hp: f32,
    pub dome_shield_ttl: f32,
    pub dome_shield_max_ttl: f32,
    // macOS Force Touch trackpad haptics toggle state (PRD 046)
    pub haptics_enabled: bool,
    // Google Cloud Multiplayer HUD, Nametags, Roster & Online Lobby (PRD 048 & PRD 053)
    pub mp_online: bool,
    pub mp_room_code: [u8; 6],
    pub mp_player_count: u8,
    pub mp_ping_ms: u16,
    pub mp_nametags: Vec<RemoteNametag>,
    pub mp_roster: Vec<MpRosterRow>,
    pub mp_room_config: MpRoomConfig,
    pub mp_notice_text: [u8; 48],
    pub mp_notice_is_error: bool,
    pub mp_notice_active: bool,
    pub lobby: LobbyHudState,
    // Redeployment killer attribution card state (PRD 049)
    pub death_info: DeathAttribution,
    // Mappable controls & live remapping overlay state (PRD 055)
    pub controls: crate::controls::ControlBindings,
    pub controls_open: bool,
    pub controls_tab: u8,
    pub controls_selected_row: u8,
    pub controls_listening: Option<u8>,
    pub controls_hovered: Option<u8>,
    pub controls_notice: &'static str,
}

impl Default for HudState {
    fn default() -> Self {
        Self {
            vanguard_tickets: 150,
            dominion_tickets: 150,
            max_tickets: 150,
            player_faction: Faction::Vanguard,
            command_posts: Vec::new(),
            vanguard_cruiser: CapitalShipHud {
                name: "VCS RESOLUTE",
                faction: Faction::Vanguard,
                ..CapitalShipHud::default()
            },
            dominion_cruiser: CapitalShipHud {
                name: "IDS SOVEREIGN",
                faction: Faction::Dominion,
                ..CapitalShipHud::default()
            },
            player_health: 100.0,
            player_max_health: 100.0,
            player_shield: 40.0,
            player_max_shield: 40.0,
            weapon_heat: 0.0,
            weapon_overheated: false,
            ammo: 4,
            secondary_cooldown: 0.0,
            player_class: InfantryClass::Trooper,
            in_ship: false,
            in_tank: false,
            first_person: false,
            speed: 0.0,
            altitude: 24.0,
            regime: AltitudeRegime::Ground,
            boost: 1.0,
            missile_lock: 0.0,
            has_manual_lock: false,
            target_screen_pos: None,
            lead_pip_screen_pos: None,
            interact_prompt: None,
            hit_marker: 0.0,
            kill_marker: 0.0,
            kill_feed: Vec::new(),
            game_phase: GamePhase::Title,
            respawn_timer: 0.0,
            selected_spawn_cp: 0,
            player_kills: 0,
            player_captures: 0,
            player_subsystems_destroyed: 0,
            radar_range: 350.0,
            radar_blips: Vec::new(),
            telemetry_snapshot: TelemetrySnapshot::default(),
            show_telemetry: false,
            camera_yaw_rad: 0.0,
            camera_pitch_rad: 0.0,
            ship_roll_rad: 0.0,
            vertical_speed: 0.0,
            throttle: 0.0,
            is_boosting: false,
            in_hangar: false,
            velocity_screen_pos: None,
            vanguard_ticket_bleed: false,
            dominion_ticket_bleed: false,
            active_capture: None,
            damage_indicators: Vec::new(),
            target_info: None,
            iff_markers: Vec::new(),
            offscreen_markers: Vec::new(),
            combat_alerts: Vec::new(),
            score_popups: Vec::new(),
            stamina: 1.0,
            ads_factor: 0.0,
            scope_range_m: 0.0,
            recon_overcharge_active: false,
            fire_bloom: 0.0,
            can_switch_class: false,
            nearest_pad_dist: None,
            nearest_pad_angle_rad: 0.0,
            secondary_name: InfantryClass::Trooper.secondary_name(),
            cursor_locked: false,
            map_seed: 42,
            sector_code: "KESTREL",
            sector_num: 42,
            biome_label: "RED CANYON",
            archetype_label: "CANYON CITADEL",
            layout_label: "",
            respawn_cp_map_pos: [Vec2::ZERO; MAX_CPS],
            respawn_cp_count: 5,
            respawn_corridors: [(Vec2::ZERO, Vec2::ZERO); MAX_CORRIDORS],
            respawn_corridor_count: 6,
            respawn_dots: Vec::new(),
            respawn_floorplan: Vec::new(),
            is_indoor_base: false,
            hovered_spawn_id: None,
            hovered_menu_btn: None,
            orbital_spawn_available: false,
            weather_label: "CLEAR SKIES",
            density_label: "MIXED",
            map_size_label: "MEDIUM",
            player_score: 0,
            cloak_frac: 0.0,
            jet_fuel: 1.0,
            unlocked_jet: false,
            unlocked_infiltrator: false,
            map_expanded: false,
            radar_player_pos: Vec2::ZERO,
            player_map_pos: Vec2::new(0.5, 0.5),
            map_extent: 420.0,
            floorplan_rects: Vec::new(),
            blast_doors: Vec::new(),
            minimap_boxes: Vec::new(),
            map_buildings: Vec::new(),
            hangar_mouths: [None, None],
            gamepad_connected: false,
            using_gamepad: false,
            using_touch: false,
            has_hardware_keyboard: true,
            weapon_variant: WeaponVariant::PrimaryA,
            weapon_name: "PULSE RIFLE",
            weapon_tier: AwardTier::Mk1,
            weapon_mastery_pts: 0,
            weapon_charge: 0.0,
            weapon_charge_is_spool: false,
            class_weapon_variants: [WeaponVariant::PrimaryA; 6],
            class_mastery: [0; 6],
            riot_shield_hp: 0.0,
            riot_shield_max_hp: 0.0,
            riot_shield_active: false,
            dome_shield_hp: 0.0,
            dome_shield_max_hp: 0.0,
            dome_shield_ttl: 0.0,
            dome_shield_max_ttl: 0.0,
            haptics_enabled: true,
            mp_online: false,
            mp_room_code: [0; 6],
            mp_player_count: 0,
            mp_ping_ms: 0,
            mp_nametags: Vec::new(),
            mp_roster: Vec::new(),
            mp_room_config: MpRoomConfig::default(),
            mp_notice_text: [0; 48],
            mp_notice_is_error: false,
            mp_notice_active: false,
            lobby: LobbyHudState::default(),
            death_info: DeathAttribution::default(),
            controls: crate::controls::ControlBindings::defaults(),
            controls_open: false,
            controls_tab: 0,
            controls_selected_row: 0,
            controls_listening: None,
            controls_hovered: None,
            controls_notice: "",
        }
    }
}

impl HudState {
    /// True when the player is actively using touch without a gamepad, so HUD screens
    /// suppress all keyboard key hints and render clean touch-native labels (PRD 064).
    #[inline]
    pub const fn is_touch_only(&self) -> bool {
        self.using_touch && !self.using_gamepad
    }

    /// True when desktop/keyboard UI (such as the `KEYBOARD & MOUSE` Controls tab) should be shown.
    #[inline]
    pub const fn show_keyboard_ui(&self) -> bool {
        !self.using_touch || self.has_hardware_keyboard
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

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    W = 0,
    A = 1,
    S = 2,
    D = 3,
    Q = 4,
    E = 5,
    R = 6,
    V = 7,
    C = 8,
    G = 9,
    Space = 10,
    Shift = 11,
    Ctrl = 12,
    Tab = 13,
    Enter = 14,
    Escape = 15,
    F3 = 16,
    Num1 = 17,
    Num2 = 18,
    Num3 = 19,
    Num4 = 20,
    Left = 21,
    Right = 22,
    Up = 23,
    Down = 24,
    F = 25,
    I = 26,
    J = 27,
    K = 28,
    L = 29,
    Z = 30,
    Alt = 31,
    BracketLeft = 32,
    BracketRight = 33,
    T = 34,
    P = 35,
    N = 36,
    B = 37,
    M = 38,
    Num5 = 39,
    Num6 = 40,
    H = 41,
    X = 42,
}

impl Key {
    pub const COUNT: usize = 43;

    pub const ALL: [Self; Self::COUNT] = [
        Self::W,
        Self::A,
        Self::S,
        Self::D,
        Self::Q,
        Self::E,
        Self::R,
        Self::V,
        Self::C,
        Self::G,
        Self::Space,
        Self::Shift,
        Self::Ctrl,
        Self::Tab,
        Self::Enter,
        Self::Escape,
        Self::F3,
        Self::Num1,
        Self::Num2,
        Self::Num3,
        Self::Num4,
        Self::Left,
        Self::Right,
        Self::Up,
        Self::Down,
        Self::F,
        Self::I,
        Self::J,
        Self::K,
        Self::L,
        Self::Z,
        Self::Alt,
        Self::BracketLeft,
        Self::BracketRight,
        Self::T,
        Self::P,
        Self::N,
        Self::B,
        Self::M,
        Self::Num5,
        Self::Num6,
        Self::H,
        Self::X,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }
}

#[derive(Debug, Clone)]
pub struct InputState {
    pub keys_down: [bool; Key::COUNT],
    pub keys_pressed: [bool; Key::COUNT],
    pub mouse_delta: Vec2,
    pub mouse_pos: Vec2,
    pub mouse_left_down: bool,
    pub mouse_left_pressed: bool,
    pub mouse_right_down: bool,
    pub mouse_right_pressed: bool,
    pub mouse_middle_down: bool,
    pub mouse_middle_pressed: bool,
    pub scroll_delta: f32,
    #[allow(dead_code)]
    pub scroll_delta_x: f32,
    #[allow(dead_code)]
    pub has_precise_scroll: bool,
    pub window_width: u32,
    pub window_height: u32,
    pub cursor_locked: bool,
    pub gamepad: GamepadState,
    pub gamepad_connected: bool,
    pub using_gamepad: bool,
    /// True when the active input mode is mobile touch (Web PWA touch or Native Android touch).
    pub using_touch: bool,
    /// True on desktop/macOS or when a physical hardware keyboard is connected/used on mobile (PRD 064).
    pub has_hardware_keyboard: bool,
    /// Smooth analog touch-joystick movement (`x = strafe`, `y = forward`) in unit disk (PRD 057).
    pub touch_move: Vec2,
    // Fixed-size zero-alloc ASCII text input for Online Lobby room-code typing (PRD 048)
    pub typed_chars: [u8; 8],
    pub typed_len: u8,
    pub backspace_pressed: bool,
}

impl Default for InputState {
    fn default() -> Self {
        Self {
            keys_down: [false; Key::COUNT],
            keys_pressed: [false; Key::COUNT],
            mouse_delta: Vec2::ZERO,
            mouse_pos: Vec2::ZERO,
            mouse_left_down: false,
            mouse_left_pressed: false,
            mouse_right_down: false,
            mouse_right_pressed: false,
            mouse_middle_down: false,
            mouse_middle_pressed: false,
            scroll_delta: 0.0,
            scroll_delta_x: 0.0,
            has_precise_scroll: false,
            window_width: 1280,
            window_height: 720,
            cursor_locked: false,
            gamepad: GamepadState::default(),
            gamepad_connected: false,
            using_gamepad: false,
            using_touch: false,
            has_hardware_keyboard: !cfg!(target_os = "android"),
            touch_move: Vec2::ZERO,
            typed_chars: [0; 8],
            typed_len: 0,
            backspace_pressed: false,
        }
    }
}

impl InputState {
    /// Clears one-frame transient flags (`pressed`, `mouse_delta`, `scroll_delta`, `scroll_delta_x`).
    /// Note: `has_precise_scroll` stays latched once precise trackpad scrolling is observed.
    pub fn begin_frame(&mut self) {
        self.keys_pressed = [false; Key::COUNT];
        self.mouse_delta = Vec2::ZERO;
        self.mouse_left_pressed = false;
        self.mouse_right_pressed = false;
        self.mouse_middle_pressed = false;
        self.scroll_delta = 0.0;
        self.scroll_delta_x = 0.0;
        self.gamepad.clear_edges();
        self.typed_len = 0;
        self.backspace_pressed = false;
    }

    /// Appends a sanitized uppercase ASCII room/callsign character (`A-Z`, `0-9`, `-`, `_`).
    #[inline]
    pub fn push_typed_ascii(&mut self, b: u8) {
        let clean = match b {
            b'a'..=b'z' => b - 32,
            b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' => b,
            _ => return,
        };
        let idx = self.typed_len as usize;
        if idx < self.typed_chars.len() {
            self.typed_chars[idx] = clean;
            self.typed_len += 1;
        }
    }

    #[inline]
    pub fn typed_slice(&self) -> &[u8] {
        &self.typed_chars[..(self.typed_len as usize).min(self.typed_chars.len())]
    }

    /// Clears all held keys, mouse buttons, and per-frame deltas (e.g. when the window loses focus).
    #[allow(dead_code)]
    pub fn clear_held_inputs(&mut self) {
        self.begin_frame();
        self.keys_down = [false; Key::COUNT];
        self.mouse_left_down = false;
        self.mouse_right_down = false;
        self.mouse_middle_down = false;
        self.gamepad.clear_held();
        self.touch_move = Vec2::ZERO;
    }

    /// Returns `true` when aim assist is permitted (Controller or Mobile Touch; never Mouse/KB).
    #[inline]
    pub fn aim_assist_eligible(&self) -> bool {
        self.using_gamepad || self.using_touch
    }

    /// Updates physical hardware keyboard presence/activity (PRD 064).
    /// When `connected` is `true`, clears `using_touch` so keyboard prompts & Controls tab appear.
    /// When `connected` is `false`, clears `has_hardware_keyboard` and restores touch mode if no gamepad is active.
    #[allow(dead_code)]
    #[inline]
    pub fn set_hardware_keyboard(&mut self, connected: bool) {
        self.has_hardware_keyboard = connected;
        if connected {
            self.using_touch = false;
            self.using_gamepad = false;
        } else if !self.using_gamepad {
            self.using_touch = true;
        }
    }

    /// Updates touch input-mode flag (`true` enters touch mode and clears `using_gamepad`;
    /// `false` clears `using_touch` for genuine desktop mouse/keyboard input).
    #[inline]
    pub fn set_touch_mode(&mut self, active: bool) {
        if active {
            self.using_touch = true;
            self.using_gamepad = false;
        } else {
            self.using_touch = false;
        }
    }

    /// Sets smooth analog mobile touch-joystick movement (`strafe` right +, `forward` up +)
    /// without tripping `using_gamepad` so HUD prompts never flicker to Xbox glyphs.
    #[allow(dead_code)]
    #[inline]
    pub fn set_touch_move(&mut self, active: bool, strafe: f32, forward: f32) {
        if !active {
            self.touch_move = Vec2::ZERO;
            return;
        }
        self.using_touch = true;
        self.using_gamepad = false;
        let sx = if strafe.is_finite() {
            strafe.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let sy = if forward.is_finite() {
            forward.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let mut v = Vec2::new(sx, sy);
        let len_sq = v.length_squared();
        if len_sq > 1.0 {
            v /= len_sq.sqrt();
        }
        self.touch_move = v;
    }

    /// Applies a polled (or virtual test) Xbox controller snapshot and updates input-mode flags.
    #[inline(never)]
    pub fn apply_gamepad_snapshot(&mut self, snap: &GamepadSnapshot) {
        let active = self.gamepad.update(snap);
        self.gamepad_connected = self.gamepad.connected;
        if !self.gamepad_connected {
            self.using_gamepad = false;
        } else if active {
            self.using_gamepad = true;
            self.using_touch = false;
        }
    }

    #[inline]
    pub fn set_key(&mut self, key: Key, down: bool) {
        let idx = key.index();
        if down && !self.keys_down[idx] {
            self.keys_pressed[idx] = true;
        }
        if down {
            self.using_gamepad = false;
        }
        self.keys_down[idx] = down;
    }

    #[inline]
    pub fn set_mouse_left(&mut self, down: bool) {
        if down && !self.mouse_left_down {
            self.mouse_left_pressed = true;
        }
        if down {
            self.using_gamepad = false;
        }
        self.mouse_left_down = down;
    }

    #[inline]
    pub fn set_mouse_right(&mut self, down: bool) {
        if down && !self.mouse_right_down {
            self.mouse_right_pressed = true;
        }
        if down {
            self.using_gamepad = false;
        }
        self.mouse_right_down = down;
    }

    #[inline]
    pub fn set_mouse_middle(&mut self, down: bool) {
        if down && !self.mouse_middle_down {
            self.mouse_middle_pressed = true;
        }
        if down {
            self.using_gamepad = false;
        }
        self.mouse_middle_down = down;
    }

    #[inline]
    pub fn is_down(&self, key: Key) -> bool {
        self.keys_down[key.index()]
    }

    #[inline]
    pub fn just_pressed(&self, key: Key) -> bool {
        self.keys_pressed[key.index()]
    }

    #[allow(dead_code)]
    #[inline]
    pub fn primary_fire_down(&self) -> bool {
        self.mouse_left_down || self.is_down(Key::F) || self.gamepad.down(GamepadButton::Rt)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn primary_fire_pressed(&self) -> bool {
        self.mouse_left_pressed
            || self.just_pressed(Key::F)
            || self.gamepad.pressed(GamepadButton::Rt)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn secondary_aim_down(&self) -> bool {
        self.mouse_right_down
            || self.is_down(Key::Z)
            || self.is_down(Key::Alt)
            || self.gamepad.down(GamepadButton::Lt)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn secondary_aim_pressed(&self) -> bool {
        self.mouse_right_pressed
            || self.just_pressed(Key::Z)
            || self.just_pressed(Key::Alt)
            || self.gamepad.pressed(GamepadButton::Lt)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn secondary_missile_pressed(&self) -> bool {
        self.mouse_right_pressed
            || self.just_pressed(Key::Q)
            || self.just_pressed(Key::G)
            || self.gamepad.pressed(GamepadButton::Rb)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn interact_pressed(&self) -> bool {
        self.just_pressed(Key::E) || self.gamepad.pressed(GamepadButton::X)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn target_lock_pressed(&self) -> bool {
        self.just_pressed(Key::X) || self.gamepad.pressed(GamepadButton::Y)
    }

    /// Returns `(yaw_right, pitch_up)` in `[-1.0, 1.0]` combining Arrow keys and `I/J/K/L`.
    #[allow(dead_code)]
    #[inline]
    pub fn look_keyboard_axis(&self) -> Vec2 {
        let right = if self.is_down(Key::Right) || self.is_down(Key::L) {
            1.0
        } else {
            0.0
        };
        let left = if self.is_down(Key::Left) || self.is_down(Key::J) {
            1.0
        } else {
            0.0
        };
        let up = if self.is_down(Key::Up) || self.is_down(Key::I) {
            1.0
        } else {
            0.0
        };
        let down = if self.is_down(Key::Down) || self.is_down(Key::K) {
            1.0
        } else {
            0.0
        };
        Vec2::new(right - left, up - down)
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
        Self {
            event,
            gain: 1.0,
            pan: 0.0,
            pitch_mul: 1.0,
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mesh_id_indices_match_all_array() {
        for (idx, mesh) in MeshId::ALL.iter().enumerate() {
            assert_eq!(mesh.index(), idx);
        }
        assert_eq!(MeshId::ALL.len(), MeshId::COUNT);
    }

    #[test]
    fn altitude_regime_transitions_match_prd() {
        assert_eq!(AltitudeRegime::from_altitude(20.0), AltitudeRegime::Ground);
        assert_eq!(
            AltitudeRegime::from_altitude(500.0),
            AltitudeRegime::LowAtmosphere
        );
        assert_eq!(
            AltitudeRegime::from_altitude(1250.0),
            AltitudeRegime::CloudDeck
        );
        assert_eq!(
            AltitudeRegime::from_altitude(2400.0),
            AltitudeRegime::UpperAtmosphere
        );
        assert_eq!(
            AltitudeRegime::from_altitude(3600.0),
            AltitudeRegime::LowOrbit
        );
    }

    #[test]
    fn input_state_edge_triggering_works() {
        let mut input = InputState::default();
        input.set_key(Key::E, true);
        assert!(input.is_down(Key::E));
        assert!(input.just_pressed(Key::E));
        input.begin_frame();
        assert!(input.is_down(Key::E));
        assert!(!input.just_pressed(Key::E));
        input.set_key(Key::E, false);
        assert!(!input.is_down(Key::E));
    }

    #[test]
    fn input_state_trackpad_helpers_scroll_reset_and_focus_clear_work() {
        let mut input = InputState::default();
        assert_eq!(Key::X.index() + 1, Key::COUNT);
        assert!(!input.has_precise_scroll);
        assert_eq!(input.scroll_delta_x, 0.0);

        // Clickless primary fire via F and keyboard ADS via Z / Alt
        input.set_key(Key::F, true);
        assert!(input.primary_fire_down());
        assert!(input.primary_fire_pressed());
        input.set_key(Key::Alt, true);
        assert!(input.secondary_aim_down());
        assert!(input.secondary_aim_pressed());
        input.set_key(Key::Q, true);
        assert!(input.secondary_missile_pressed());

        // Arrow + I/J/K/L look axes
        input.set_key(Key::I, true);
        input.set_key(Key::J, true);
        assert_eq!(input.look_keyboard_axis(), Vec2::new(-1.0, 1.0));
        input.set_key(Key::L, true);
        assert_eq!(input.look_keyboard_axis(), Vec2::new(0.0, 1.0));
        input.set_key(Key::K, true);
        assert_eq!(input.look_keyboard_axis(), Vec2::new(0.0, 0.0));

        // Scroll deltas reset on begin_frame while has_precise_scroll stays latched
        input.scroll_delta = 1.5;
        input.scroll_delta_x = -0.75;
        input.has_precise_scroll = true;
        input.begin_frame();
        assert_eq!(input.scroll_delta, 0.0);
        assert_eq!(input.scroll_delta_x, 0.0);
        assert!(input.has_precise_scroll);
        assert!(input.primary_fire_down());
        assert!(!input.primary_fire_pressed());
        assert!(input.secondary_aim_down());
        assert!(!input.secondary_aim_pressed());

        // Focus loss clears held keys/buttons/deltas while preserving has_precise_scroll
        input.set_mouse_left(true);
        input.set_mouse_right(true);
        input.mouse_delta = Vec2::new(12.0, -4.0);
        input.scroll_delta = 2.0;
        input.scroll_delta_x = 1.0;
        input.clear_held_inputs();
        assert!(!input.primary_fire_down());
        assert!(!input.secondary_aim_down());
        assert!(!input.mouse_left_down);
        assert!(!input.mouse_right_down);
        assert_eq!(input.mouse_delta, Vec2::ZERO);
        assert_eq!(input.scroll_delta, 0.0);
        assert_eq!(input.scroll_delta_x, 0.0);
        assert!(input.has_precise_scroll);
    }

    #[test]
    fn hud_state_dynamic_defaults_and_class_ordnance_names_are_valid() {
        let hud = HudState::default();
        assert_eq!(hud.stamina, 1.0);
        assert_eq!(hud.ads_factor, 0.0);
        assert_eq!(hud.scope_range_m, 0.0);
        assert!(!hud.recon_overcharge_active);
        assert_eq!(hud.fire_bloom, 0.0);
        assert!(!hud.vanguard_ticket_bleed);
        assert!(!hud.dominion_ticket_bleed);
        assert!(!hud.can_switch_class);
        assert!(!hud.cursor_locked);
        assert!(hud.active_capture.is_none());
        assert!(hud.target_info.is_none());
        assert!(hud.velocity_screen_pos.is_none());
        assert!(hud.nearest_pad_dist.is_none());
        assert!(hud.damage_indicators.is_empty());
        assert!(hud.offscreen_markers.is_empty());
        assert!(hud.combat_alerts.is_empty());
        assert!(hud.score_popups.is_empty());
        assert_eq!(hud.secondary_name, "THERMAL FRAG");
        for cls in InfantryClass::ALL {
            assert!(!cls.secondary_name().is_empty());
            assert!(cls.secondary_name().is_ascii());
        }
        assert!(hud.respawn_dots.is_empty());
        assert!(hud.hovered_spawn_id.is_none());
        assert!(!hud.orbital_spawn_available);
    }

    #[test]
    fn respawn_layout_hit_testing_matches_across_resolutions_and_retina_scales() {
        let cp_norm = [
            Vec2::new(0.50, 0.18),
            Vec2::new(0.22, 0.42),
            Vec2::new(0.50, 0.50),
            Vec2::new(0.78, 0.58),
            Vec2::new(0.50, 0.82),
        ];
        for &(w, h) in &[
            (1280.0f32, 720.0f32),
            (1920.0, 1080.0),
            (2560.0, 1440.0),
            (3024.0, 1964.0),
        ] {
            let layout = respawn_layout::RespawnLayout::from_screen(w, h);
            assert!(
                layout.modal.y >= 110.0,
                "modal must sit cleanly below top Conquest bar at {w}x{h}"
            );
            assert!(layout.map_panel.x + layout.map_panel.w < layout.zone_info.x);
            assert!(layout.zone_info.y + layout.zone_info.h < layout.class_cards[0].y);
            assert!(layout.class_cards[5].y + layout.class_cards[5].h < layout.deploy_btn.y);
            for i in 0..6 {
                for j in (i + 1)..6 {
                    let a = layout.class_cards[i];
                    let b = layout.class_cards[j];
                    let overlap =
                        a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y;
                    assert!(!overlap, "class cards {i} and {j} must not overlap");
                }
            }

            for (i, &n) in cp_norm.iter().enumerate() {
                let px = layout.cp_center_px(n);
                let mp = layout.to_logical(px);
                assert_eq!(layout.hit_test_spawn(mp, &cp_norm, true), Some(i));
            }
            let orb_mp = layout.to_logical(layout.orbital_center_px());
            assert_eq!(
                layout.hit_test_spawn(orb_mp, &cp_norm, true),
                Some(ORBITAL_SPAWN_ID)
            );
            assert_eq!(layout.hit_test_spawn(orb_mp, &cp_norm, false), None);

            for (i, rect) in layout.class_cards.iter().enumerate() {
                let mp = layout.to_logical(rect.center() * layout.scale);
                assert_eq!(layout.hit_test_class(mp), Some(i));
            }
            assert!(layout.class_cards[5].y + layout.class_cards[5].h < layout.weapon_strip.y);
            assert!(layout.weapon_strip.y + layout.weapon_strip.h < layout.deploy_btn.y);
            assert!(layout.weapon_btn_a.x + layout.weapon_btn_a.w < layout.weapon_btn_b.x);
            let wa_mp = layout.to_logical(layout.weapon_btn_a.center() * layout.scale);
            let wb_mp = layout.to_logical(layout.weapon_btn_b.center() * layout.scale);
            assert_eq!(layout.hit_test_weapon(wa_mp), Some(WeaponVariant::PrimaryA));
            assert_eq!(layout.hit_test_weapon(wb_mp), Some(WeaponVariant::PrimaryB));

            let dep_mp = layout.to_logical(layout.deploy_btn.center() * layout.scale);
            assert!(layout.hit_test_deploy(dep_mp));
        }
    }

    #[test]
    fn menu_layouts_hit_test_accurately_across_standard_and_retina_resolutions() {
        use menu_layout::{EndgameButton, EndgameLayout, PauseButton, PauseMenuLayout};
        for &(w, h) in &[
            (1280.0f32, 720.0f32),
            (1920.0, 1080.0),
            (2560.0, 1440.0),
            (2880.0, 1800.0),
            (3024.0, 1964.0),
        ] {
            let pl = PauseMenuLayout::from_screen(w, h);
            assert!(pl.resume_btn.y + pl.resume_btn.h < pl.controls_btn.y);
            assert!(pl.controls_btn.y + pl.controls_btn.h < pl.haptics_btn.y);
            assert!(pl.haptics_btn.y + pl.haptics_btn.h < pl.restart_btn.y);
            assert!(pl.restart_btn.y + pl.restart_btn.h < pl.main_menu_btn.y);
            assert!(pl.main_menu_btn.y + pl.main_menu_btn.h < pl.card.y + pl.card.h);
            for btn in [
                PauseButton::Resume,
                PauseButton::Controls,
                PauseButton::Haptics,
                PauseButton::Restart,
                PauseButton::MainMenu,
            ] {
                let mp = pl.to_logical(pl.button_center_px(btn));
                assert_eq!(pl.hit_test(mp), Some(btn));
            }
            assert_eq!(pl.hit_test(Vec2::new(4.0, 4.0)), None);

            // Controls overlay layout non-overlap and hit-testing across all 3 tabs
            let cl = menu_layout::ControlsLayout::from_screen(w, h);
            let vw = w / cl.scale;
            let vh = h / cl.scale;
            assert!(cl.modal.x >= 0.0 && cl.modal.x + cl.modal.w <= vw);
            assert!(cl.modal.y >= 106.0 && cl.modal.y + cl.modal.h <= vh);
            for (t, tab_rect) in cl.tabs.iter().enumerate() {
                let mp = cl.to_logical(tab_rect.center() * cl.scale);
                assert_eq!(
                    cl.hit_test(mp, 0),
                    Some(menu_layout::ControlsHit::Tab(t as u8))
                );
            }
            for (r, row_rect) in cl.action_rows.iter().enumerate() {
                let mp = cl.to_logical(row_rect.center() * cl.scale);
                assert_eq!(
                    cl.hit_test(mp, 0),
                    Some(menu_layout::ControlsHit::Row(r as u8))
                );
                assert_eq!(
                    cl.hit_test(mp, 1),
                    Some(menu_layout::ControlsHit::Row(r as u8))
                );
                if r + 1 < cl.action_rows.len() {
                    assert!(row_rect.y + row_rect.h < cl.action_rows[r + 1].y);
                }
            }
            assert!(cl.tabs[0].y + cl.tabs[0].h < cl.action_rows[0].y);
            assert!(cl.action_rows[9].y + cl.action_rows[9].h < cl.reset_btn.y);
            assert!(cl.reset_btn.x + cl.reset_btn.w < cl.back_btn.x);
            assert_eq!(
                cl.hit_test(cl.to_logical(cl.sens_minus.center() * cl.scale), 2),
                Some(menu_layout::ControlsHit::SensMinus)
            );
            assert_eq!(
                cl.hit_test(cl.to_logical(cl.sens_plus.center() * cl.scale), 2),
                Some(menu_layout::ControlsHit::SensPlus)
            );
            assert_eq!(
                cl.hit_test(cl.to_logical(cl.deadzone_minus.center() * cl.scale), 2),
                Some(menu_layout::ControlsHit::DeadzoneMinus)
            );
            assert_eq!(
                cl.hit_test(cl.to_logical(cl.deadzone_plus.center() * cl.scale), 2),
                Some(menu_layout::ControlsHit::DeadzonePlus)
            );
            assert_eq!(
                cl.hit_test(cl.to_logical(cl.invert_toggle.center() * cl.scale), 2),
                Some(menu_layout::ControlsHit::InvertYToggle)
            );
            assert_eq!(
                cl.hit_test(cl.to_logical(cl.aim_assist_minus.center() * cl.scale), 2),
                Some(menu_layout::ControlsHit::AimAssistMinus)
            );
            assert_eq!(
                cl.hit_test(cl.to_logical(cl.aim_assist_value.center() * cl.scale), 2),
                Some(menu_layout::ControlsHit::AimAssistCycle)
            );
            assert_eq!(
                cl.hit_test(cl.to_logical(cl.aim_assist_plus.center() * cl.scale), 2),
                Some(menu_layout::ControlsHit::AimAssistPlus)
            );
            for i in 0..cl.tuning_cards.len() {
                if i + 1 < cl.tuning_cards.len() {
                    assert!(cl.tuning_cards[i].y + cl.tuning_cards[i].h < cl.tuning_cards[i + 1].y);
                }
            }
            assert!(cl.tuning_cards[3].y + cl.tuning_cards[3].h < cl.reset_btn.y);
            assert_eq!(
                cl.hit_test(cl.to_logical(cl.reset_btn.center() * cl.scale), 0),
                Some(menu_layout::ControlsHit::ResetDefaults)
            );
            assert_eq!(
                cl.hit_test(cl.to_logical(cl.back_btn.center() * cl.scale), 0),
                Some(menu_layout::ControlsHit::Back)
            );

            // Title [K] CONTROLS pill clears top [P] ONLINE and stays inside viewport
            let tc = menu_layout::title_controls_rect(vw, vh);
            assert!(tc.x >= 0.0 && tc.x + tc.w <= vw && tc.y >= 0.0 && tc.y + tc.h <= vh);
            assert!(menu_layout::hit_test_title_controls(
                w,
                h,
                tc.center() * cl.scale
            ));

            let el = EndgameLayout::from_screen(w, h);
            assert!(el.rematch_btn.x + el.rematch_btn.w < el.main_menu_btn.x);
            assert!(el.rematch_btn.y + el.rematch_btn.h < el.banner.y + el.banner.h);
            for btn in [EndgameButton::Rematch, EndgameButton::MainMenu] {
                let mp = el.to_logical(el.button_center_px(btn));
                assert_eq!(el.hit_test(mp), Some(btn));
            }
            assert_eq!(el.hit_test(Vec2::new(4.0, 4.0)), None);
        }
    }

    #[test]
    fn lobby_online_pause_layouts_and_text_input_helpers_are_clean_and_non_overlapping() {
        use menu_layout::{LobbyButton, LobbyLayout, OnlinePauseButton, OnlinePauseLayout};

        let mut input = InputState::default();
        for &b in b"aB-9_!~ \n" {
            input.push_typed_ascii(b);
        }
        assert_eq!(input.typed_slice(), b"AB-9_");
        input.backspace_pressed = true;
        input.begin_frame();
        assert!(input.typed_slice().is_empty());
        assert!(!input.backspace_pressed);

        let rects_overlap = |a: menu_layout::UiRect, b: menu_layout::UiRect| {
            a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y
        };

        for &(w, h) in &[
            (1280.0f32, 720.0f32),
            (1920.0, 1080.0),
            (2560.0, 1440.0),
            (3024.0, 1964.0),
        ] {
            let ll = LobbyLayout::from_screen(w, h);
            let buttons = [
                (ll.quick_play_btn, LobbyButton::QuickPlay),
                (ll.host_room_btn, LobbyButton::HostRoom),
                (ll.code_input_rect, LobbyButton::CodeInput),
                (ll.join_code_btn, LobbyButton::JoinCode),
                (ll.faction_btn, LobbyButton::Faction),
                (ll.refresh_btn, LobbyButton::Refresh),
                (ll.back_btn, LobbyButton::Back),
            ];
            for i in 0..buttons.len() {
                for j in (i + 1)..buttons.len() {
                    assert!(
                        !rects_overlap(buttons[i].0, buttons[j].0),
                        "lobby buttons {i} and {j} must not overlap at {w}x{h}"
                    );
                }
                let mp = ll.to_logical(buttons[i].0.center() * ll.scale);
                assert_eq!(ll.hit_test_button(mp), Some(buttons[i].1));
            }
            for i in 0..8 {
                let mp = ll.to_logical(ll.room_rows[i].center() * ll.scale);
                assert_eq!(ll.hit_test_room(mp, 8), Some(i));
            }

            let op = OnlinePauseLayout::from_screen(w, h);
            let op_rects = [
                op.resume_btn,
                op.switch_side_btn,
                op.controls_btn,
                op.haptics_btn,
                op.leave_btn,
                op.map_lock_note,
                op.roster_panel,
            ];
            for i in 0..op_rects.len() {
                for j in (i + 1)..op_rects.len() {
                    assert!(
                        !rects_overlap(op_rects[i], op_rects[j]),
                        "online pause rects {i} and {j} must not overlap at {w}x{h}"
                    );
                }
            }
            for (r, btn) in [
                (op.resume_btn, OnlinePauseButton::Resume),
                (op.switch_side_btn, OnlinePauseButton::SwitchSide),
                (op.controls_btn, OnlinePauseButton::Controls),
                (op.haptics_btn, OnlinePauseButton::Haptics),
                (op.leave_btn, OnlinePauseButton::LeaveMatch),
            ] {
                let mp = op.to_logical(r.center() * op.scale);
                assert_eq!(op.hit_test(mp), Some(btn));
            }

            let il = menu_layout::IntermissionLayout::from_screen(w, h);
            let vw = w / il.scale;
            let vh = h / il.scale;
            assert!(
                il.modal.y >= 108.0,
                "intermission modal must clear top Conquest bar at {w}x{h}"
            );
            assert!(il.modal.x >= 0.0 && il.modal.x + il.modal.w <= vw);
            assert!(il.modal.y + il.modal.h <= vh);
            let il_rects = [
                il.summary_bar,
                il.map_grid.rect(menu_layout::MapConfigField::Mode),
                il.map_grid.rect(menu_layout::MapConfigField::Size),
                il.map_grid.rect(menu_layout::MapConfigField::Terrain),
                il.map_grid.rect(menu_layout::MapConfigField::Biome),
                il.map_grid.rect(menu_layout::MapConfigField::Weather),
                il.map_grid.rect(menu_layout::MapConfigField::Seed),
                il.switch_side_btn,
                il.ready_btn,
                il.leave_btn,
                il.roster_panel,
                il.notice_bar,
            ];
            for i in 0..il_rects.len() {
                let r = il_rects[i];
                assert!(
                    r.x >= il.modal.x && r.x + r.w <= il.modal.x + il.modal.w,
                    "intermission rect {i} overflowed X at {w}x{h}"
                );
                assert!(
                    r.y >= il.modal.y && r.y + r.h <= il.modal.y + il.modal.h,
                    "intermission rect {i} overflowed Y at {w}x{h}"
                );
                for j in (i + 1)..il_rects.len() {
                    assert!(
                        !rects_overlap(il_rects[i], il_rects[j]),
                        "intermission rects {i} and {j} overlap at {w}x{h}"
                    );
                }
            }
            for field in menu_layout::MapConfigField::ALL {
                let mp = il.to_logical(il.map_grid.field_center_px(field, il.scale));
                assert_eq!(il.map_grid.hit_test(mp), Some(field));
                assert_eq!(
                    il.hit_test(mp),
                    Some(menu_layout::IntermissionButton::from_map_field(field))
                );
                assert_eq!(
                    menu_layout::IntermissionButton::hovered_map_field(Some(
                        menu_layout::IntermissionButton::from_map_field(field) as u8
                    )),
                    Some(field)
                );
            }
            for (r, btn) in [
                (
                    il.switch_side_btn,
                    menu_layout::IntermissionButton::SwitchSide,
                ),
                (il.ready_btn, menu_layout::IntermissionButton::Ready),
                (il.leave_btn, menu_layout::IntermissionButton::LeaveMatch),
            ] {
                let mp = il.to_logical(r.center() * il.scale);
                assert_eq!(il.hit_test(mp), Some(btn));
            }

            // Online Respawn header [F] SWITCH SIDE pill clears killer card & all child panels
            let rl = respawn_layout::RespawnLayout::from_screen_for(w, h, true);
            let kc = rl.killer_card.expect("killer card");
            assert!(!rects_overlap(rl.switch_side_btn, kc));
            assert!(!rects_overlap(rl.switch_side_btn, rl.map_panel));
            assert!(!rects_overlap(rl.switch_side_btn, rl.zone_info));
            assert!(rl.switch_side_btn.y + rl.switch_side_btn.h < rl.modal.y + 42.0);
            assert!(rl.hit_test_switch_side(rl.to_logical(rl.switch_side_btn.center() * rl.scale)));
        }
    }

    #[test]
    fn death_attribution_ascii_sanitization_truncation_and_clear() {
        let def = DeathAttribution::default();
        assert!(!def.active);
        assert_eq!(def.killer_len, 0);
        assert_eq!(def.cause_len, 0);
        assert_eq!(def.killer_str(), "");
        assert_eq!(def.cause_str(), "");
        assert!(!def.headshot);
        assert!(!def.is_human_player);
        assert_eq!(def.killer_faction, Faction::Neutral);

        // Lowercase folding, tab -> space, stripping non-ASCII / control / >95 bytes, trim ends
        let mut da = DeathAttribution::new(
            "  red_baron\t\x07{ACE}~  ",
            "  longshot\x1f rifle | mk3  ",
            Faction::Dominion,
            true,
            true,
        );
        assert!(da.active);
        assert_eq!(da.killer_str(), "RED_BARON ACE");
        assert_eq!(da.cause_str(), "LONGSHOT RIFLE  MK3");
        assert!(da.killer_bytes().iter().all(|b| (32..=95).contains(b)));
        assert!(da.cause_bytes().iter().all(|b| (32..=95).contains(b)));
        assert_eq!(da.killer_faction, Faction::Dominion);
        assert!(da.headshot);
        assert!(da.is_human_player);

        // Exact buffer truncation at 32 (killer) and 28 (cause) with trailing space trim
        let long_killer = "DOMINION SUPER HEAVY COMMANDER EXTRA LONG NAME";
        let long_cause = "EXPERIMENTAL PLASMA CANNON OVERCHARGE";
        let trunc = DeathAttribution::new(long_killer, long_cause, Faction::Vanguard, false, false);
        assert!(trunc.killer_len <= 32);
        assert!(trunc.cause_len <= 28);
        assert_eq!(trunc.killer_str(), "DOMINION SUPER HEAVY COMMANDER E");
        assert_eq!(trunc.cause_str(), "EXPERIMENTAL PLASMA CANNON O");
        assert!(trunc.killer_bytes().iter().all(|b| (32..=95).contains(b)));
        assert!(trunc.cause_bytes().iter().all(|b| (32..=95).contains(b)));

        // Zero-padded fixed wire callsign stops cleanly at NUL
        let mut raw_wire = [0u8; 16];
        raw_wire[..9].copy_from_slice(b"red_baron");
        raw_wire[10..16].copy_from_slice(b"IGNORE");
        let wire_da = DeathAttribution::from_fixed_killer(
            &raw_wire,
            &["DOMINION", " ", "STARFIGHTER"],
            Faction::Dominion,
            true,
            true,
        );
        assert_eq!(wire_da.killer_str(), "RED_BARON");
        assert_eq!(wire_da.cause_str(), "DOMINION STARFIGHTER");

        da.clear();
        assert!(!da.active);
        assert_eq!(da.killer_len, 0);
        assert_eq!(da.cause_len, 0);
    }

    #[test]
    fn respawn_layout_with_killer_card_is_non_overlapping_and_hit_tests_cleanly() {
        let rects_overlap = |a: respawn_layout::UiRect, b: respawn_layout::UiRect| {
            a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y
        };
        let cp_norm = [
            Vec2::new(0.50, 0.18),
            Vec2::new(0.22, 0.42),
            Vec2::new(0.50, 0.50),
            Vec2::new(0.78, 0.58),
            Vec2::new(0.50, 0.82),
        ];

        for &(w, h) in &[
            (1280.0f32, 720.0f32),
            (1920.0, 1080.0),
            (2560.0, 1440.0),
            (3024.0, 1964.0),
        ] {
            let l = respawn_layout::RespawnLayout::from_screen_for(w, h, true);
            let vw = w / l.scale;
            let vh = h / l.scale;
            let kc = l.killer_card.expect("killer card rect must be present");

            // Strictly inside viewport and below Top Conquest bar (bottom = 99)
            assert!(
                l.modal.y >= 110.0,
                "modal must clear top Conquest bar at {w}x{h}"
            );
            assert!(l.modal.x >= 0.0 && l.modal.x + l.modal.w <= vw);
            assert!(l.modal.y + l.modal.h <= vh);

            // Strictly below REDEPLOYMENT header divider (modal.y + 42) and above columns
            assert!(kc.y >= l.modal.y + 46.0);
            assert!(kc.x >= l.modal.x + 12.0 && kc.x + kc.w <= l.modal.x + l.modal.w - 12.0);
            assert!(kc.y + kc.h + 6.0 <= l.map_panel.y);
            assert!(kc.y + kc.h + 6.0 <= l.zone_info.y);

            // Pairwise non-overlap across every child region
            let all_rects = [
                kc,
                l.map_panel,
                l.zone_info,
                l.class_cards[0],
                l.class_cards[1],
                l.class_cards[2],
                l.class_cards[3],
                l.class_cards[4],
                l.class_cards[5],
                l.weapon_strip,
                l.deploy_btn,
            ];
            for i in 0..all_rects.len() {
                let r = all_rects[i];
                assert!(
                    r.x >= l.modal.x && r.x + r.w <= l.modal.x + l.modal.w,
                    "rect {i} overflowed modal X at {w}x{h}"
                );
                assert!(
                    r.y >= l.modal.y && r.y + r.h <= l.modal.y + l.modal.h,
                    "rect {i} overflowed modal Y at {w}x{h}"
                );
                for j in (i + 1)..all_rects.len() {
                    assert!(
                        !rects_overlap(all_rects[i], all_rects[j]),
                        "respawn rects {i} and {j} overlap at {w}x{h}"
                    );
                }
            }

            // Hit-testing stays pixel-accurate when killer card shifts columns down
            for (i, &n) in cp_norm.iter().enumerate() {
                let mp = l.to_logical(l.cp_center_px(n));
                assert_eq!(l.hit_test_spawn(mp, &cp_norm, true), Some(i));
            }
            for (i, rect) in l.class_cards.iter().enumerate() {
                let mp = l.to_logical(rect.center() * l.scale);
                assert_eq!(l.hit_test_class(mp), Some(i));
            }
            assert!(l.hit_test_deploy(l.to_logical(l.deploy_btn.center() * l.scale)));
        }
    }

    #[test]
    fn title_layout_shared_map_config_grid_is_non_overlapping_and_touch_friendly() {
        use menu_layout::{MapConfigField, TitleButton, TitleLayout, UiRect};

        let rects_overlap = |a: UiRect, b: UiRect| {
            a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y
        };

        for &(w, h) in &[
            (800.0f32, 600.0f32),
            (1280.0, 720.0),
            (1920.0, 1080.0),
            (2400.0, 1080.0),
            (2560.0, 1440.0),
            (2880.0, 1800.0),
            (3024.0, 1964.0),
        ] {
            let tl = TitleLayout::from_screen(w, h);
            let vw = w / tl.scale;
            let vh = h / tl.scale;

            let all_rects = [
                tl.side_btn,
                tl.controls_btn,
                tl.online_btn,
                tl.map_grid.rect(MapConfigField::Mode),
                tl.map_grid.rect(MapConfigField::Size),
                tl.map_grid.rect(MapConfigField::Terrain),
                tl.map_grid.rect(MapConfigField::Biome),
                tl.map_grid.rect(MapConfigField::Weather),
                tl.map_grid.rect(MapConfigField::Seed),
                tl.deploy_btn,
            ];

            for (i, r) in all_rects.iter().enumerate() {
                assert!(
                    r.x >= 0.0 && r.x + r.w <= vw && r.y >= 0.0 && r.y + r.h <= vh,
                    "title rect {i} ({r:?}) out of bounds [{vw}x{vh}] at {w}x{h}"
                );
                for (j, other) in all_rects.iter().enumerate().skip(i + 1) {
                    assert!(
                        !rects_overlap(*r, *other),
                        "title rects {i} and {j} overlap at {w}x{h}"
                    );
                }
            }

            // Touch target dimensions: >= 44 logical px tall for every map tile, side_btn, online_btn, deploy_btn
            assert!(tl.side_btn.h >= 44.0);
            assert!(tl.online_btn.h >= 44.0);
            assert!(tl.deploy_btn.h >= 44.0);
            assert!(tl.side_btn.y + tl.side_btn.h < tl.controls_btn.y);
            assert!(
                tl.controls_btn.y >= 90.0,
                "controls_btn must clear Sector Summary Banner"
            );
            for field in MapConfigField::ALL {
                let r = tl.map_grid.rect(field);
                assert!(r.h >= 44.0, "map tile {field:?} too short at {w}x{h}");
                if vw >= 1252.0 {
                    assert!(
                        r.w >= 192.0,
                        "map tile {field:?} width {:.1} < 192 at {w}x{h}",
                        r.w
                    );
                }
                assert!(
                    r.y + r.h < tl.deploy_btn.y,
                    "map tile {field:?} must sit cleanly above deploy_btn at {w}x{h}"
                );
                let mp = tl.to_logical(tl.map_grid.field_center_px(field, tl.scale));
                assert_eq!(tl.map_grid.hit_test(mp), Some(field));
                assert_eq!(tl.hit_test(mp), Some(TitleButton::MapField(field)));
                assert_eq!(
                    TitleButton::hovered_map_field(Some(TitleButton::MapField(field).as_u8())),
                    Some(field)
                );
            }

            // Bottom-right Android/Web PERF pill clearance (`x = vw - 110..vw, y = vh - 60..vh`)
            let perf_pill = UiRect::new(vw - 110.0, vh - 60.0, 110.0, 60.0);
            for field in MapConfigField::ALL {
                assert!(
                    !rects_overlap(tl.map_grid.rect(field), perf_pill),
                    "map tile {field:?} overlaps PERF pill at {w}x{h}"
                );
            }
            assert!(
                !rects_overlap(tl.deploy_btn, perf_pill),
                "deploy_btn overlaps PERF pill at {w}x{h}"
            );

            // Live 3D battlefield center vista stays completely unobstructed (`y = 140..vh - 178`)
            let center_vista = UiRect::new(0.0, 140.0, vw, vh - 178.0 - 140.0);
            for (i, r) in all_rects.iter().enumerate() {
                assert!(
                    !rects_overlap(*r, center_vista),
                    "title rect {i} intrudes on 3D center vista at {w}x{h}"
                );
            }

            // Exact hit-testing for all TitleButton variants and dead-zone miss protection
            for btn in [
                TitleButton::Online,
                TitleButton::Controls,
                TitleButton::SwitchSide,
                TitleButton::Deploy,
            ] {
                let mp = tl.to_logical(tl.button_center_px(btn));
                assert_eq!(tl.hit_test(mp), Some(btn));
            }
            assert!(menu_layout::hit_test_title_online(
                w,
                h,
                tl.button_center_px(TitleButton::Online)
            ));
            assert!(menu_layout::hit_test_title_controls(
                w,
                h,
                tl.button_center_px(TitleButton::Controls)
            ));
            // Dead space in the live 3D battlefield center returns None (touch-safe miss protection)
            assert_eq!(tl.hit_test(Vec2::new(vw * 0.5, vh * 0.5)), None);
        }
    }
}
