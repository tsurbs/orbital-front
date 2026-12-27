use crate::math::{Mat4, Vec2, Vec3};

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
}

impl InfantryClass {
    pub const ALL: [Self; 4] = [Self::Trooper, Self::Heavy, Self::Marksman, Self::Engineer];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Trooper => "TROOPER",
            Self::Heavy => "HEAVY",
            Self::Marksman => "MARKSMAN",
            Self::Engineer => "ENGINEER",
        }
    }

    pub const fn max_health(self) -> f32 {
        match self {
            Self::Trooper => 100.0,
            Self::Heavy => 150.0,
            Self::Marksman => 85.0,
            Self::Engineer => 105.0,
        }
    }

    pub const fn max_shield(self) -> f32 {
        match self {
            Self::Trooper => 40.0,
            Self::Heavy => 65.0,
            Self::Marksman => 35.0,
            Self::Engineer => 55.0,
        }
    }

    pub const fn secondary_name(self) -> &'static str {
        match self {
            Self::Trooper => "THERMAL FRAG",
            Self::Heavy => "AV ROCKET",
            Self::Marksman => "RECON OVERCHARGE",
            Self::Engineer => "REPAIR BURST",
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
}

impl MeshId {
    pub const COUNT: usize = 24;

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
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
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
#[derive(Debug, Clone, Copy, Default)]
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
    pub fire_bloom: f32,
    pub can_switch_class: bool,
    pub nearest_pad_dist: Option<f32>,
    pub nearest_pad_angle_rad: f32,
    pub secondary_name: &'static str,
    pub cursor_locked: bool,
    // Seeded Procedural Maps metadata (PRD 011)
    pub map_seed: u64,
    pub sector_code: &'static str,
    pub sector_num: u8,
    pub biome_label: &'static str,
    pub archetype_label: &'static str,
}

impl Default for HudState {
    fn default() -> Self {
        Self {
            vanguard_tickets: 150,
            dominion_tickets: 150,
            max_tickets: 150,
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
            camera_up: Vec3::UP,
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
}

impl Key {
    pub const COUNT: usize = 39;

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
    pub scroll_delta: f32,
    #[allow(dead_code)]
    pub scroll_delta_x: f32,
    #[allow(dead_code)]
    pub has_precise_scroll: bool,
    pub window_width: u32,
    pub window_height: u32,
    pub cursor_locked: bool,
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
            scroll_delta: 0.0,
            scroll_delta_x: 0.0,
            has_precise_scroll: false,
            window_width: 1280,
            window_height: 720,
            cursor_locked: false,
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
        self.scroll_delta = 0.0;
        self.scroll_delta_x = 0.0;
    }

    /// Clears all held keys, mouse buttons, and per-frame deltas (e.g. when the window loses focus).
    #[allow(dead_code)]
    pub fn clear_held_inputs(&mut self) {
        self.begin_frame();
        self.keys_down = [false; Key::COUNT];
        self.mouse_left_down = false;
        self.mouse_right_down = false;
    }

    #[inline]
    pub fn set_key(&mut self, key: Key, down: bool) {
        let idx = key.index();
        if down && !self.keys_down[idx] {
            self.keys_pressed[idx] = true;
        }
        self.keys_down[idx] = down;
    }

    #[inline]
    pub fn set_mouse_left(&mut self, down: bool) {
        if down && !self.mouse_left_down {
            self.mouse_left_pressed = true;
        }
        self.mouse_left_down = down;
    }

    #[inline]
    pub fn set_mouse_right(&mut self, down: bool) {
        if down && !self.mouse_right_down {
            self.mouse_right_pressed = true;
        }
        self.mouse_right_down = down;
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
        self.mouse_left_down || self.is_down(Key::F)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn primary_fire_pressed(&self) -> bool {
        self.mouse_left_pressed || self.just_pressed(Key::F)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn secondary_aim_down(&self) -> bool {
        self.mouse_right_down || self.is_down(Key::Z) || self.is_down(Key::Alt)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn secondary_aim_pressed(&self) -> bool {
        self.mouse_right_pressed || self.just_pressed(Key::Z) || self.just_pressed(Key::Alt)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn secondary_missile_pressed(&self) -> bool {
        self.mouse_right_pressed || self.just_pressed(Key::Q) || self.just_pressed(Key::G)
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
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioCue {
    pub event: SoundEvent,
    pub gain: f32,
    pub pan: f32,
}

impl AudioCue {
    #[inline]
    pub const fn ui(event: SoundEvent) -> Self {
        Self {
            event,
            gain: 1.0,
            pan: 0.0,
        }
    }

    #[inline]
    pub const fn spatial(event: SoundEvent, gain: f32, pan: f32) -> Self {
        Self { event, gain, pan }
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
    pub muted: bool,
}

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
        assert_eq!(Key::M.index() + 1, Key::COUNT);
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
    }
}
