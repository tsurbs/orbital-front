use crate::campaign::{
    CampaignDiff, CampaignEndState, FlagshipStatus, FleetOrders, LightingMood, MAX_LANES,
    MAX_PLANETS, MAX_SITES_PER_PLANET, PlanetOwner, PlanetPerk, PlanetTier, PostBattleReport,
    SectorSize, SectorTopology, SiteRole,
};
use crate::math::{Vec2, Vec3};
use crate::terrain_math::{BiomeId, MAX_CORRIDORS, MAX_CPS, MapSize};
use crate::types::{
    AltitudeRegime, AwardTier, Faction, GamePhase, InfantryClass, SubsystemKind, WeaponVariant,
};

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

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IffMarker {
    pub screen_pos: Vec2,
    pub faction: Faction,
    pub health_frac: f32,
    pub distance_m: f32,
    pub is_vehicle: bool,
    pub is_aimed: bool,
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

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CombatAlert {
    pub text: &'static str,
    pub severity: AlertSeverity,
    pub pulse: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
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

#[inline]
fn str_slices_to_bytes<'a>(parts: &[&'a str]) -> ([&'a [u8]; 4], usize) {
    let mut out: [&[u8]; 4] = [&[]; 4];
    let n = parts.len().min(4);
    for i in 0..n {
        out[i] = parts[i].as_bytes();
    }
    (out, n)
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
        let (kb, kn) = str_slices_to_bytes(killer_parts);
        let (cb, cn) = str_slices_to_bytes(cause_parts);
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
        let (cb, cn) = str_slices_to_bytes(cause_parts);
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
    // Galactic Campaign HUD snapshot, orbital breakout & friendly patrol state (PRD 069 & PRD 070)
    pub campaign_has_save: bool,
    pub campaign_patrol: bool,
    pub orbital_escape_charge: f32,
    pub orbital_escape_ready: bool,
    pub warp_alpha: f32,
    pub campaign_hud: Option<Box<CampaignHud>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CampaignSiteHud {
    pub name_buf: [u8; 28],
    pub name_len: u8,
    pub role: SiteRole,
    pub map_size: MapSize,
    pub captured: bool,
    pub momentum: bool,
}

impl Default for CampaignSiteHud {
    fn default() -> Self {
        Self {
            name_buf: [0; 28],
            name_len: 0,
            role: SiteRole::CityMixed,
            map_size: MapSize::Medium,
            captured: false,
            momentum: false,
        }
    }
}

impl CampaignSiteHud {
    #[inline]
    pub fn name(&self) -> &str {
        let len = (self.name_len as usize).min(self.name_buf.len());
        core::str::from_utf8(&self.name_buf[..len]).unwrap_or("OUTPOST")
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CampaignPlanetHud {
    pub id: u8,
    pub map_pos: Vec2,
    pub screen_pos: Option<Vec2>,
    pub distance_m: f32,
    pub offscreen_angle: Option<f32>,
    pub name_buf: [u8; 24],
    pub name_len: u8,
    pub owner: PlanetOwner,
    pub tier: PlanetTier,
    pub biome: BiomeId,
    pub mood: LightingMood,
    pub perk: Option<PlanetPerk>,
    pub site_count: u8,
    pub sites: [CampaignSiteHud; MAX_SITES_PER_PLANET],
    pub dispatch: &'static str,
    pub drop_ready: bool,
    pub patrol_ready: bool,
    pub fortified: bool,
    pub is_enemy_homeworld: bool,
}

impl Default for CampaignPlanetHud {
    fn default() -> Self {
        Self {
            id: 0,
            map_pos: Vec2::new(0.5, 0.5),
            screen_pos: None,
            distance_m: 0.0,
            offscreen_angle: None,
            name_buf: [0; 24],
            name_len: 0,
            owner: PlanetOwner::Neutral,
            tier: PlanetTier::Frontier,
            biome: BiomeId::RedCanyon,
            mood: LightingMood::Day,
            perk: None,
            site_count: 1,
            sites: [CampaignSiteHud::default(); MAX_SITES_PER_PLANET],
            dispatch: "UNCLAIMED FRONTIER",
            drop_ready: false,
            patrol_ready: false,
            fortified: false,
            is_enemy_homeworld: false,
        }
    }
}

impl CampaignPlanetHud {
    #[inline]
    pub fn name(&self) -> &str {
        let len = (self.name_len as usize).min(self.name_buf.len());
        core::str::from_utf8(&self.name_buf[..len]).unwrap_or("SECTOR")
    }
}

/// Zero-allocation-at-draw-time snapshot of Galactic Campaign Entry, 2D Sector Map,
/// Repair/Unlocks/Orders Bay, Pause, and Debrief state (PRD 069).
#[derive(Debug, Clone)]
pub struct CampaignHud {
    pub active: bool,
    pub entry_open: bool,
    pub map_open: bool,
    pub confirm_overwrite: bool,
    pub has_save: bool,
    pub save_faction: Faction,
    pub save_size: SectorSize,
    pub save_diff: CampaignDiff,
    pub save_turn: u32,
    pub save_credits: u32,
    pub save_worlds_held: u8,
    pub save_worlds_total: u8,
    pub draft_size: SectorSize,
    pub draft_diff: CampaignDiff,
    pub draft_faction: Faction,
    pub draft_seed: u64,
    pub galaxy_seed: u64,
    pub topology: SectorTopology,
    pub size_class: SectorSize,
    pub diff: CampaignDiff,
    pub player_faction: Faction,
    pub turn: u32,
    pub credits: u32,
    pub player_worlds: u8,
    pub planet_count: u8,
    pub lane_count: u8,
    pub player_node: u8,
    pub enemy_node: u8,
    pub defense_node: Option<u8>,
    pub ai_target_node: Option<u8>,
    pub has_sensor_relay: bool,
    pub selected_node: u8,
    pub selected_site: u8,
    pub bay_tab: u8,
    pub hovered_node: Option<u8>,
    pub hovered_btn: Option<u8>,
    pub player_flagship: FlagshipStatus,
    pub enemy_flagship: FlagshipStatus,
    pub unlock_mask: u8,
    pub mk2_mask: u8,
    pub pending_orders: FleetOrders,
    pub end_state: CampaignEndState,
    pub last_report: Option<PostBattleReport>,
    pub planets: [CampaignPlanetHud; MAX_PLANETS],
    pub lanes: [(u8, u8); MAX_LANES],
    pub notice: &'static str,
    // 3D Sector Flight Hub telemetry & autopilot indicators (PRD 069 Slice 3)
    pub hub_speed: f32,
    pub hub_boosting: bool,
    pub hub_in_slipstream: bool,
    pub hub_approached_node: Option<u8>,
    pub hub_autopilot_target: Option<u8>,
    pub hub_autopilot_frac: f32,
}

impl Default for CampaignHud {
    fn default() -> Self {
        Self {
            active: false,
            entry_open: true,
            map_open: true,
            confirm_overwrite: false,
            has_save: false,
            save_faction: Faction::Vanguard,
            save_size: SectorSize::Medium,
            save_diff: CampaignDiff::Standard,
            save_turn: 0,
            save_credits: 250,
            save_worlds_held: 0,
            save_worlds_total: 0,
            draft_size: SectorSize::Medium,
            draft_diff: CampaignDiff::Standard,
            draft_faction: Faction::Vanguard,
            draft_seed: 0x000A_42F1,
            galaxy_seed: 0,
            topology: SectorTopology::TwinArmSpiral,
            size_class: SectorSize::Medium,
            diff: CampaignDiff::Standard,
            player_faction: Faction::Vanguard,
            turn: 0,
            credits: 250,
            player_worlds: 0,
            planet_count: 0,
            lane_count: 0,
            player_node: 0,
            enemy_node: 0,
            defense_node: None,
            ai_target_node: None,
            has_sensor_relay: false,
            selected_node: 0,
            selected_site: 0,
            bay_tab: 0,
            hovered_node: None,
            hovered_btn: None,
            player_flagship: FlagshipStatus::full(),
            enemy_flagship: FlagshipStatus::full(),
            unlock_mask: 0,
            mk2_mask: 0,
            pending_orders: FleetOrders::NONE,
            end_state: CampaignEndState::Ongoing,
            last_report: None,
            planets: [CampaignPlanetHud::default(); MAX_PLANETS],
            lanes: [(0, 0); MAX_LANES],
            notice: "",
            hub_speed: 0.0,
            hub_boosting: false,
            hub_in_slipstream: false,
            hub_approached_node: None,
            hub_autopilot_target: None,
            hub_autopilot_frac: 0.0,
        }
    }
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
            campaign_has_save: false,
            campaign_patrol: false,
            orbital_escape_charge: 0.0,
            orbital_escape_ready: false,
            warp_alpha: 0.0,
            campaign_hud: None,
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
