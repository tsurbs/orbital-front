use crate::math::{Aabb, Quat, QuatExt, Vec3, clamp};
use crate::terrain_math::{CommandPostSpec, LandingPadSpec};
use crate::types::{AwardTier, Faction, InfantryClass, MeshId, SubsystemKind, WeaponVariant};

pub const CAPITAL_SHIELD_MAX: f32 = 800.0;
pub const CAPITAL_HULL_MAX: f32 = 2000.0;
pub const MAX_SECONDARY_AMMO: i32 = 4;
pub const MAX_CLOAK_DURATION: f32 = 6.0;
pub const CLOAK_DETECT_DIST: f32 = 8.0;

#[derive(Debug, Clone)]
pub struct CommandPostState {
    pub spec: CommandPostSpec,
    pub position: Vec3,
    pub owner: Faction,
    /// `-1.0` = Dominion, `0.0` = Neutral, `+1.0` = Vanguard.
    pub capture_progress: f32,
    pub contested: bool,
    pub capture_tick_accum: f32,
}

#[derive(Debug, Clone)]
pub struct LandingPadState {
    pub spec: LandingPadSpec,
    pub position: Vec3,
    pub yaw: f32,
}

#[derive(Debug, Clone)]
pub struct StructureProp {
    pub mesh: MeshId,
    pub position: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    pub color: [f32; 4],
    pub material: [f32; 4],
    pub aabb: Aabb,
    pub blocks_movement: bool,
}

#[derive(Debug, Clone)]
pub struct CloudBank {
    pub position: Vec3,
    pub scale: Vec3,
    pub rotation: Quat,
    pub drift_vel: Vec3,
    pub color: [f32; 4],
}

#[derive(Debug, Clone)]
pub struct AsteroidProp {
    pub position: Vec3,
    pub scale: Vec3,
    pub rotation: Quat,
    pub spin_axis: Vec3,
    pub spin_speed: f32,
    pub radius: f32,
    pub color: [f32; 4],
}

#[derive(Debug, Clone)]
pub struct SubsystemState {
    pub kind: SubsystemKind,
    pub faction: Faction,
    pub local_offset: Vec3,
    pub scale: Vec3,
    pub radius: f32,
    pub health: f32,
    pub max_health: f32,
    pub destroyed: bool,
    pub hit_flash: f32,
    pub smoke_timer: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExteriorTurretKind {
    HeavyTurbolaser,
    PointDefense,
}

impl ExteriorTurretKind {
    #[inline]
    pub const fn max_health(self) -> f32 {
        match self {
            Self::HeavyTurbolaser => 240.0,
            Self::PointDefense => 180.0,
        }
    }

    #[inline]
    pub const fn range(self) -> f32 {
        match self {
            Self::HeavyTurbolaser => 980.0,
            Self::PointDefense => 560.0,
        }
    }

    #[inline]
    pub const fn bolt_speed(self) -> f32 {
        match self {
            Self::HeavyTurbolaser => 440.0,
            Self::PointDefense => 560.0,
        }
    }
}

pub const EXTERIOR_TURRET_COUNT: usize = 10;
pub const EXTERIOR_TURRET_HIT_RADIUS: f32 = 5.5;

#[derive(Debug, Clone, Copy)]
pub struct ExteriorTurret {
    pub kind: ExteriorTurretKind,
    pub local_pos: Vec3,
    pub local_normal: Vec3,
    pub aim_dir: Vec3,
    pub health: f32,
    pub max_health: f32,
    pub destroyed: bool,
    pub cooldown: f32,
    pub burst_left: u8,
    pub muzzle_flash: f32,
    pub hit_flash: f32,
    pub smoke_timer: f32,
}

#[derive(Debug, Clone)]
pub struct CapitalShip {
    pub id: usize,
    pub name: &'static str,
    pub faction: Faction,
    pub position: Vec3,
    pub base_rotation: Quat,
    pub rotation: Quat,
    pub list_angle: f32,
    pub hull: f32,
    pub max_hull: f32,
    pub shield: f32,
    pub max_shield: f32,
    pub shield_regen_rate: f32,
    pub shield_regen_delay: f32,
    pub shield_flash: f32,
    pub subsystems: [SubsystemState; 4],
    pub turrets: [ExteriorTurret; EXTERIOR_TURRET_COUNT],
    pub hangar_local_min: Vec3,
    pub hangar_local_max: Vec3,
    pub hangar_deck_local_y: f32,
    pub broadside_cooldown: f32,
    pub flak_cooldown: f32,
    pub scramble_cooldown: f32,
    pub hull_breakup_timer: f32,
    pub breakup_stage_accum: f32,
    pub engine_smoke_timer: f32,
    pub prev_sub_alive_mask: u8,
    pub player_contributed: bool,
    pub destroyed_notified: bool,
}

impl CapitalShip {
    pub fn new(
        id: usize,
        name: &'static str,
        faction: Faction,
        position: Vec3,
        target: Vec3,
    ) -> Self {
        let mut flat_dir = target - position;
        flat_dir.y = 0.0;
        let base_rotation = Quat::looking_to(flat_dir.normalize_or_zero(), Vec3::Y);
        let profile = crate::sim::cruiser_ops::FlagshipProfile::for_faction(faction);

        const SUB_CFG: [(SubsystemKind, [f32; 3], f32, f32); 4] = [
            (
                SubsystemKind::ShieldGenerator,
                [0.0, 36.0, 26.0],
                1.15,
                22.0,
            ),
            (SubsystemKind::Bridge, [0.0, 56.0, 104.0], 1.25, 24.0),
            (SubsystemKind::Engines, [0.0, 4.0, 198.0], 1.35, 28.0),
            (SubsystemKind::Turrets, [0.0, 24.0, -76.0], 1.05, 22.0),
        ];
        let subsystems = core::array::from_fn(|i| {
            let (kind, off, sc, radius) = SUB_CFG[i];
            let hp = profile.subsystem_hp[i];
            SubsystemState {
                kind,
                faction,
                local_offset: Vec3::from_array(off),
                scale: Vec3::splat(sc),
                radius,
                health: hp,
                max_health: hp,
                destroyed: false,
                hit_flash: 0.0,
                smoke_timer: 0.0,
            }
        });

        const TURRET_MOUNTS: [([f32; 3], [f32; 3]); EXTERIOR_TURRET_COUNT] = [
            ([0.0, 20.0, -132.0], [0.0, 1.0, 0.0]),
            ([0.0, 42.2, 74.0], [0.0, 1.0, 0.0]),
            ([-74.0, 25.0, 134.0], [-0.78, 0.62, 0.0]),
            ([74.0, 25.0, 134.0], [0.78, 0.62, 0.0]),
            ([0.0, -21.5, -86.0], [0.0, -1.0, 0.0]),
            ([0.0, -28.0, 122.0], [0.0, -1.0, 0.0]),
            ([-24.0, 33.1, 44.0], [0.0, 1.0, 0.0]),
            ([25.0, 58.3, 128.0], [0.0, 1.0, 0.0]),
            ([-34.0, 24.2, 184.0], [-0.22, 0.72, 0.66]),
            ([46.0, 24.25, -2.0], [0.55, 0.835, 0.0]),
        ];
        let turrets = core::array::from_fn(|i| {
            let kind = profile.turret_kinds[i];
            let (pos, norm) = TURRET_MOUNTS[i];
            let local_normal = Vec3::from_array(norm).normalize_or_zero();
            let max_health = kind.max_health();
            ExteriorTurret {
                kind,
                local_pos: Vec3::from_array(pos),
                local_normal,
                aim_dir: base_rotation.mul_vec3(local_normal).normalize_or_zero(),
                health: max_health,
                max_health,
                destroyed: false,
                cooldown: 0.65 + (i as f32) * 0.09,
                burst_left: 0,
                muzzle_flash: 0.0,
                hit_flash: 0.0,
                smoke_timer: 0.0,
            }
        });

        Self {
            id,
            name,
            faction,
            position,
            base_rotation,
            rotation: base_rotation,
            list_angle: 0.0,
            hull: profile.max_hull,
            max_hull: profile.max_hull,
            shield: profile.max_shield,
            max_shield: profile.max_shield,
            shield_regen_rate: profile.shield_regen_rate,
            shield_regen_delay: 0.0,
            shield_flash: 0.0,
            subsystems,
            turrets,
            hangar_local_min: Vec3::new(-42.0, -20.0, -24.0),
            hangar_local_max: Vec3::new(42.0, 8.0, 68.0),
            hangar_deck_local_y: -15.5,
            broadside_cooldown: 0.6 + (id as f32) * 0.45,
            flak_cooldown: 1.2,
            scramble_cooldown: crate::sim::cruiser_ops::SCRAMBLE_INITIAL_GRACE_SEC,
            hull_breakup_timer: 0.0,
            breakup_stage_accum: 0.0,
            engine_smoke_timer: 0.0,
            prev_sub_alive_mask: 0x0F,
            player_contributed: false,
            destroyed_notified: false,
        }
    }

    #[inline]
    pub fn local_to_world(&self, local: Vec3) -> Vec3 {
        self.position + self.rotation.mul_vec3(local)
    }

    #[inline]
    pub fn world_to_local(&self, world: Vec3) -> Vec3 {
        self.rotation.conjugate().mul_vec3(world - self.position)
    }

    #[inline]
    pub fn subsystem_world_pos(&self, idx: usize) -> Vec3 {
        self.local_to_world(self.subsystems[idx].local_offset)
    }

    #[inline]
    pub fn turret_world_pos(&self, idx: usize) -> Vec3 {
        self.local_to_world(self.turrets[idx].local_pos)
    }

    #[inline]
    pub fn turret_world_normal(&self, idx: usize) -> Vec3 {
        self.rotation
            .mul_vec3(self.turrets[idx].local_normal)
            .normalize_or_zero()
    }

    #[inline]
    pub fn turrets_powered(&self) -> bool {
        self.hull > 0.0 && self.turrets_alive()
    }

    #[inline]
    pub fn living_turret_count(&self) -> usize {
        self.turrets.iter().filter(|t| !t.destroyed).count()
    }

    /// Exact local-space center of each walkable Internal Subsystem Core (PRD 024).
    /// Single source of truth shared by rendering, hit detection, splash, repair & HUD waypoints.
    #[inline]
    pub const fn internal_subsystem_local_pos(kind: SubsystemKind) -> Vec3 {
        match kind {
            SubsystemKind::ShieldGenerator => Vec3::new(-23.0, -12.0, -55.0),
            SubsystemKind::Turrets => Vec3::new(23.0, -12.0, -55.0),
            SubsystemKind::Bridge => Vec3::new(0.0, -12.0, -100.0),
            SubsystemKind::Engines => Vec3::new(0.0, -12.0, 112.0),
        }
    }

    /// Hit-sphere radius around each Internal Subsystem Core (larger than its solid pylon OBB).
    #[inline]
    pub const fn internal_subsystem_hit_radius(kind: SubsystemKind) -> f32 {
        match kind {
            SubsystemKind::ShieldGenerator | SubsystemKind::Turrets => 5.0,
            SubsystemKind::Bridge => 5.2,
            SubsystemKind::Engines => 5.5,
        }
    }

    #[inline]
    pub fn internal_subsystem_world_pos(&self, kind: SubsystemKind) -> Vec3 {
        self.local_to_world(Self::internal_subsystem_local_pos(kind))
    }

    #[inline]
    pub fn internal_subsystem_world_pos_idx(&self, idx: usize) -> Vec3 {
        self.internal_subsystem_world_pos(self.subsystems[idx].kind)
    }

    #[inline]
    pub fn hangar_center_world(&self) -> Vec3 {
        self.local_to_world(Vec3::new(0.0, self.hangar_deck_local_y + 2.4, 22.0))
    }

    #[inline]
    pub fn is_in_hangar(&self, world_pos: Vec3) -> bool {
        let local = self.world_to_local(world_pos);
        local.x >= self.hangar_local_min.x
            && local.x <= self.hangar_local_max.x
            && local.y >= self.hangar_local_min.y
            && local.y <= self.hangar_local_max.y
            && local.z >= self.hangar_local_min.z
            && local.z <= self.hangar_local_max.z
    }

    /// True if cruiser-local `local` lies inside either the Fore Engineering/Command Wing
    /// or the Aft Reactor Wing (`y in [-17.5..-7.0]`).
    #[inline(never)]
    pub fn is_in_interior_wing_local(local: Vec3) -> bool {
        if local.y < -17.5 || local.y > -7.0 {
            return false;
        }
        let ax = local.x.abs();
        (ax <= 10.5 && local.z >= -80.5 && local.z <= -21.5)
            || ((9.5..=32.5).contains(&ax) && local.z >= -72.5 && local.z <= -37.5)
            || (ax <= 18.5 && local.z >= -112.5 && local.z <= -79.5)
            || (ax <= 10.5 && local.z >= 65.5 && local.z <= 86.5)
            || (ax <= 24.5 && local.z >= 85.5 && local.z <= 132.5)
    }

    /// True if `world_pos` is anywhere inside the Hangar Bay OR walkable Fore/Aft interior wings.
    #[inline(never)]
    pub fn is_in_interior(&self, world_pos: Vec3) -> bool {
        self.is_in_hangar(world_pos)
            || Self::is_in_interior_wing_local(self.world_to_local(world_pos))
    }

    /// Exact world Y of a cruiser-local horizontal plane (`y = plane_local_y`) at `world_pos`,
    /// staying mathematically exact even when `list_angle` tilts the damaged hull.
    #[inline]
    fn plane_world_y(&self, plane_local_y: f32, world_pos: Vec3) -> f32 {
        let n = self.rotation.mul_vec3(Vec3::Y);
        if n.y.abs() < 1e-4 {
            return self.position.y + plane_local_y;
        }
        let plane_pt = self.local_to_world(Vec3::new(0.0, plane_local_y, 0.0));
        plane_pt.y - (n.x * (world_pos.x - plane_pt.x) + n.z * (world_pos.z - plane_pt.z)) / n.y
    }

    #[inline]
    pub fn hangar_deck_world_y(&self, world_pos: Vec3) -> Option<f32> {
        let local = self.world_to_local(world_pos);
        if local.x >= self.hangar_local_min.x - 2.0
            && local.x <= self.hangar_local_max.x + 2.0
            && local.z >= self.hangar_local_min.z - 2.0
            && local.z <= self.hangar_local_max.z + 2.0
            && local.y >= self.hangar_deck_local_y - 6.0
            && local.y <= self.hangar_local_max.y + 4.0
        {
            Some(self.plane_world_y(self.hangar_deck_local_y, world_pos))
        } else {
            None
        }
    }

    /// Seamless deck support elevation across both the Hangar Bay and Fore/Aft interior wings.
    #[inline(never)]
    pub fn interior_deck_world_y(&self, world_pos: Vec3) -> Option<f32> {
        if let Some(y) = self.hangar_deck_world_y(world_pos) {
            return Some(y);
        }
        let local = self.world_to_local(world_pos);
        if local.y >= self.hangar_deck_local_y - 6.0
            && local.y <= -6.0
            && Self::is_in_interior_wing_local(Vec3::new(local.x, -12.0, local.z))
        {
            Some(self.plane_world_y(self.hangar_deck_local_y, world_pos))
        } else {
            None
        }
    }

    /// Overhead interior ceiling limit (`-7.5` in Fore/Aft wings, `+8.0` in Hangar Bay).
    #[inline(never)]
    pub fn interior_ceiling_world_y(&self, world_pos: Vec3) -> Option<f32> {
        let local = self.world_to_local(world_pos);
        if local.y < self.hangar_deck_local_y - 2.0 || local.y > self.hangar_local_max.y + 1.0 {
            return None;
        }
        if Self::is_in_interior_wing_local(Vec3::new(local.x, -12.0, local.z)) {
            Some(self.plane_world_y(-7.5, world_pos))
        } else if local.x.abs() <= self.hangar_local_max.x
            && local.z >= self.hangar_local_min.z
            && local.z <= self.hangar_local_max.z
        {
            Some(self.plane_world_y(self.hangar_local_max.y, world_pos))
        } else {
            None
        }
    }

    #[inline]
    pub fn shield_generator_alive(&self) -> bool {
        !self.subsystems[0].destroyed
    }

    #[inline]
    pub fn bridge_alive(&self) -> bool {
        !self.subsystems[1].destroyed
    }

    #[inline]
    pub fn engines_alive(&self) -> bool {
        !self.subsystems[2].destroyed
    }

    #[inline]
    pub fn turrets_alive(&self) -> bool {
        !self.subsystems[3].destroyed
    }

    #[inline]
    pub fn all_subsystems_destroyed(&self) -> bool {
        self.subsystems.iter().all(|s| s.destroyed)
    }

    #[inline]
    pub fn living_subsystem_count(&self) -> usize {
        self.subsystems.iter().filter(|s| !s.destroyed).count()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InfantryAiState {
    AdvanceToObjective,
    CapturePost,
    EngageTarget,
    TakeCoverStrafe,
}

#[derive(Debug, Clone)]
pub struct Trooper {
    pub id: u32,
    pub is_player: bool,
    pub faction: Faction,
    pub class: InfantryClass,
    pub weapon_variant: WeaponVariant,
    pub spool_frac: f32,
    pub charge_frac: f32,
    pub burst_shots_left: u8,
    pub burst_shot_timer: f32,
    pub gun_side: f32,
    pub last_loud_fire_timer: f32,
    pub alive: bool,
    pub respawn_timer: f32,
    pub position: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub grounded: bool,
    pub health: f32,
    pub max_health: f32,
    pub shield: f32,
    pub max_shield: f32,
    pub shield_regen_delay: f32,
    pub weapon_heat: f32,
    pub overheated: bool,
    pub fire_cooldown: f32,
    pub secondary_cooldown: f32,
    pub ammo: i32,
    pub dodge_timer: f32,
    pub dodge_dir: Vec3,
    pub sprinting: bool,
    pub aiming: bool,
    pub jet_fuel: f32,
    pub cloak_timer: f32,
    // Directional forearm riot shield state (PRD 039)
    pub riot_shield_hp: f32,
    pub riot_shield_max_hp: f32,
    pub riot_shield_regen_delay: f32,
    pub riot_shield_flash: f32,
    pub walk_phase: f32,
    pub hit_flash: f32,
    pub spawn_invuln_timer: f32,
    pub resupply_timer: f32,
    // Movement feel & procedural animation state (PRD 008)
    pub legs_yaw: f32,
    pub recoil_timer: f32,
    pub muzzle_flash_timer: f32,
    pub landing_squash: f32,
    pub jet_active: bool,
    pub air_time: f32,
    pub coyote_timer: f32,
    pub jump_buffer: f32,
    pub last_fire_cd: f32,
    pub in_ship_id: Option<u32>,
    pub in_tank_id: Option<u32>,
    pub on_cruiser_hangar: Option<usize>,
    /// Assigned home Capital Cruiser for interior Marine Defenders (`None` for ground troops/player).
    pub cruiser_home: Option<usize>,
    // AI fields
    pub ai_state: InfantryAiState,
    pub target_cp: usize,
    pub strafe_sign: f32,
    pub decision_timer: f32,
    pub burst_remaining: u8,
    pub burst_pause: f32,
    pub patrol_offset: Vec3,
    pub detour_side: i8,
    pub detour_timer: f32,
    pub stuck_timer: f32,
    pub stuck_anchor: Vec3,
    pub escape_dir: Vec3,
    pub escape_timer: f32,
    pub jet_hop_timer: f32,
}

impl Trooper {
    pub fn new(
        id: u32,
        is_player: bool,
        faction: Faction,
        class: InfantryClass,
        pos: Vec3,
    ) -> Self {
        let initial_yaw = if faction == Faction::Vanguard {
            core::f32::consts::PI
        } else {
            0.0
        };
        let profile = crate::world::factions::FactionProfile::for_faction(faction);
        let max_health = class.max_health() * profile.hp_mul;
        let max_shield = class.max_shield() * profile.shield_mul;
        Self {
            id,
            is_player,
            faction,
            class,
            weapon_variant: if is_player {
                WeaponVariant::PrimaryA
            } else {
                crate::sim::weapons::ai_variant_for_trooper(id, class)
            },
            spool_frac: 0.0,
            charge_frac: 0.0,
            burst_shots_left: 0,
            burst_shot_timer: 0.0,
            gun_side: 1.0,
            last_loud_fire_timer: 0.0,
            alive: true,
            respawn_timer: 0.0,
            position: pos,
            velocity: Vec3::ZERO,
            yaw: initial_yaw,
            pitch: 0.0,
            grounded: true,
            health: max_health,
            max_health,
            shield: max_shield,
            max_shield,
            shield_regen_delay: 0.0,
            riot_shield_hp: crate::sim::shields::riot_shield_max_for(class, false),
            riot_shield_max_hp: crate::sim::shields::riot_shield_max_for(class, false),
            riot_shield_regen_delay: 0.0,
            riot_shield_flash: 0.0,
            weapon_heat: 0.0,
            overheated: false,
            fire_cooldown: 0.0,
            secondary_cooldown: 0.0,
            ammo: MAX_SECONDARY_AMMO,
            dodge_timer: 0.0,
            dodge_dir: Vec3::ZERO,
            sprinting: false,
            aiming: false,
            jet_fuel: 1.0,
            cloak_timer: 0.0,
            walk_phase: 0.0,
            hit_flash: 0.0,
            spawn_invuln_timer: 0.0,
            resupply_timer: 0.0,
            legs_yaw: initial_yaw,
            recoil_timer: 0.0,
            muzzle_flash_timer: 0.0,
            landing_squash: 0.0,
            jet_active: false,
            air_time: 0.0,
            coyote_timer: 0.0,
            jump_buffer: 0.0,
            last_fire_cd: 0.0,
            in_ship_id: None,
            in_tank_id: None,
            on_cruiser_hangar: None,
            cruiser_home: None,
            ai_state: InfantryAiState::AdvanceToObjective,
            target_cp: 2,
            strafe_sign: if id.is_multiple_of(2) { 1.0 } else { -1.0 },
            decision_timer: 0.1 * ((id % 7) as f32),
            burst_remaining: 4,
            burst_pause: 0.0,
            patrol_offset: Vec3::ZERO,
            detour_side: 0,
            detour_timer: 0.0,
            stuck_timer: 0.0,
            stuck_anchor: pos,
            escape_dir: Vec3::ZERO,
            escape_timer: 0.0,
            jet_hop_timer: 0.0,
        }
    }

    pub fn apply_class(&mut self, class: InfantryClass) {
        self.class = class;
        if !self.is_player {
            self.weapon_variant = crate::sim::weapons::ai_variant_for_trooper(self.id, class);
        }
        let profile = crate::world::factions::FactionProfile::for_faction(self.faction);
        self.max_health = class.max_health() * profile.hp_mul;
        self.max_shield = class.max_shield() * profile.shield_mul;
        self.health = self.max_health;
        self.shield = self.max_shield;
        self.init_riot_shield();
        self.weapon_heat = 0.0;
        self.overheated = false;
        self.fire_cooldown = 0.0;
        self.spool_frac = 0.0;
        self.charge_frac = 0.0;
        self.burst_shots_left = 0;
        self.burst_shot_timer = 0.0;
        self.ammo = MAX_SECONDARY_AMMO;
        self.resupply_timer = 0.0;
        self.cloak_timer = 0.0;
    }

    /// Initializes/refills the trooper's forearm riot shield for its current class and marine role.
    #[inline]
    pub fn init_riot_shield(&mut self) {
        let max_hp =
            crate::sim::shields::riot_shield_max_for(self.class, self.cruiser_home.is_some());
        self.riot_shield_max_hp = max_hp;
        self.riot_shield_hp = max_hp;
        self.riot_shield_regen_delay = 0.0;
        self.riot_shield_flash = 0.0;
    }

    #[inline]
    pub fn is_cloaked(&self) -> bool {
        self.cloak_timer > 0.0
    }

    #[inline]
    pub fn is_hidden_from_at(&self, dist: f32) -> bool {
        self.cloak_timer > 0.0 && dist > CLOAK_DETECT_DIST
    }

    #[inline]
    pub fn in_vehicle(&self) -> bool {
        self.in_ship_id.is_some() || self.in_tank_id.is_some()
    }

    #[inline]
    pub fn forward_horizontal(&self) -> Vec3 {
        let (s, c) = self.yaw.sin_cos();
        Vec3::new(-s, 0.0, -c)
    }

    #[inline]
    pub fn right_horizontal(&self) -> Vec3 {
        let (s, c) = self.yaw.sin_cos();
        Vec3::new(c, 0.0, -s)
    }

    #[inline]
    pub fn aim_dir(&self) -> Vec3 {
        let rot = Quat::from_euler_yxz(self.yaw, self.pitch, 0.0);
        rot.forward()
    }

    #[inline]
    pub fn eye_pos(&self) -> Vec3 {
        self.position + Vec3::new(0.0, 1.62, 0.0)
    }

    #[inline]
    pub fn move_speed(&self) -> f32 {
        let base = match self.class {
            InfantryClass::Trooper => 12.0,
            InfantryClass::Heavy => 10.0,
            InfantryClass::Marksman => 12.6,
            InfantryClass::Engineer => 13.2,
            InfantryClass::Jet => 12.8,
            InfantryClass::Infiltrator => 13.8,
            InfantryClass::Aegis => 11.4,
        };
        let spec = crate::sim::weapons::weapon_spec(self.class, self.weapon_variant);
        let firing_mul =
            if spec.move_speed_mul < 0.99 && (self.spool_frac > 0.15 || self.recoil_timer > 0.0) {
                spec.move_speed_mul
            } else {
                1.0
            };
        let speed = base * firing_mul;
        if self.aiming {
            speed * 0.62
        } else if self.sprinting {
            let profile = crate::world::factions::FactionProfile::for_faction(self.faction);
            speed * 1.48 * profile.sprint_mul
        } else {
            speed
        }
    }

    /// Applies damage to shields first, then health. Returns `(shield_hit, killed)`.
    pub fn take_damage(&mut self, amount: f32) -> (bool, bool) {
        self.take_damage_with_shield_mul(amount, 1.0)
    }

    /// Applies damage with an optional shield multiplier (e.g. `1.5x` for EMP ordnance).
    pub fn take_damage_with_shield_mul(&mut self, amount: f32, shield_mul: f32) -> (bool, bool) {
        self.take_damage_with_effects(amount, shield_mul, false, 0.0)
    }

    /// Applies damage with shield multiplier, optional shield bypass (MK III Disruptor ambush HS),
    /// and optional EMP shield-regen stall extension.
    #[inline(never)]
    pub fn take_damage_with_effects(
        &mut self,
        amount: f32,
        shield_mul: f32,
        bypass_shield: bool,
        emp_stall_sec: f32,
    ) -> (bool, bool) {
        if !self.alive || self.spawn_invuln_timer > 0.0 {
            return (false, false);
        }
        self.cloak_timer = 0.0;
        let base_delay =
            crate::world::factions::FactionProfile::for_faction(self.faction).shield_regen_delay;
        self.shield_regen_delay = self
            .shield_regen_delay
            .max(base_delay + emp_stall_sec.max(0.0));
        self.hit_flash = 0.22;
        let (shield_hit, killed) = if bypass_shield {
            self.health = (self.health - amount).max(0.0);
            (false, self.health <= 0.0)
        } else {
            absorb_shield_health_mul(&mut self.health, &mut self.shield, amount, shield_mul)
        };
        if killed {
            self.alive = false;
            self.respawn_timer = if self.is_player { 3.5 } else { 4.5 };
        }
        (shield_hit, killed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PilotKind {
    Parked,
    Player,
    Ai,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardingKind {
    BoardParked,
    HijackEnemy,
    CommandAlliedAi,
    TransferAlliedAi,
}

impl BoardingKind {
    pub const fn prompt(self) -> &'static str {
        match self {
            Self::BoardParked => "[E] BOARD STARFIGHTER",
            Self::HijackEnemy => "[E] HIJACK ENEMY STARFIGHTER",
            Self::CommandAlliedAi => "[E] TAKE COMMAND OF ALLIED STARFIGHTER",
            Self::TransferAlliedAi => "[E] TRANSFER TO ALLIED STARFIGHTER",
        }
    }

    pub const fn fighter_prompt(self, class: FighterClass) -> &'static str {
        match (self, class) {
            (Self::BoardParked, FighterClass::Interceptor) => "[E] BOARD INTERCEPTOR",
            (Self::BoardParked, FighterClass::Striker) => "[E] BOARD STRIKER",
            (Self::BoardParked, FighterClass::Bomber) => "[E] BOARD BOMBER",
            (Self::HijackEnemy, FighterClass::Interceptor) => "[E] HIJACK ENEMY INTERCEPTOR",
            (Self::HijackEnemy, FighterClass::Striker) => "[E] HIJACK ENEMY STRIKER",
            (Self::HijackEnemy, FighterClass::Bomber) => "[E] HIJACK ENEMY BOMBER",
            (Self::CommandAlliedAi, FighterClass::Interceptor) => "[E] TAKE COMMAND OF INTERCEPTOR",
            (Self::CommandAlliedAi, FighterClass::Striker) => "[E] TAKE COMMAND OF STRIKER",
            (Self::CommandAlliedAi, FighterClass::Bomber) => "[E] TAKE COMMAND OF BOMBER",
            (Self::TransferAlliedAi, FighterClass::Interceptor) => "[E] TRANSFER TO INTERCEPTOR",
            (Self::TransferAlliedAi, FighterClass::Striker) => "[E] TRANSFER TO STRIKER",
            (Self::TransferAlliedAi, FighterClass::Bomber) => "[E] TRANSFER TO BOMBER",
        }
    }

    pub const fn tank_prompt(self) -> &'static str {
        match self {
            Self::BoardParked => "[E] BOARD HOVER TANK",
            Self::HijackEnemy => "[E] HIJACK ENEMY HOVER TANK",
            Self::CommandAlliedAi | Self::TransferAlliedAi => "[E] TAKE COMMAND OF HOVER TANK",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoardingCandidate {
    pub ship_idx: usize,
    pub kind: BoardingKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TankBoardingCandidate {
    pub tank_idx: usize,
    pub kind: BoardingKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FighterClass {
    Interceptor = 0,
    #[default]
    Striker = 1,
    Bomber = 2,
}

impl FighterClass {
    pub const ALL: [Self; 3] = [Self::Interceptor, Self::Striker, Self::Bomber];

    #[inline]
    pub const fn short_name(self) -> &'static str {
        match self {
            Self::Interceptor => "INTERCEPTOR",
            Self::Striker => "STRIKER",
            Self::Bomber => "BOMBER",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FighterAiRole {
    OrbitalDogfight,
    CruiserAssault,
    GroundStrafe,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockTarget {
    Starfighter(u32),
    CruiserSubsystem(usize, usize),
    CruiserInternalSubsystem(usize, usize),
    CruiserTurret(usize, usize),
    CruiserHull(usize),
    HoverTank(u32),
    Trooper(u32),
}

#[derive(Debug, Clone)]
pub struct Starfighter {
    pub id: u32,
    pub faction: Faction,
    pub chassis_faction: Faction,
    pub class: FighterClass,
    pub pilot: PilotKind,
    pub alive: bool,
    pub respawn_timer: f32,
    pub home_pad: Option<usize>,
    pub home_cruiser: Option<usize>,
    pub home_indoor_bay: Option<usize>,
    pub position: Vec3,
    pub velocity: Vec3,
    pub rotation: Quat,
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
    pub visual_bank: f32,
    pub yaw_rate: f32,
    pub pitch_rate: f32,
    pub throttle: f32,
    pub speed: f32,
    pub boost: f32,
    pub boosting: bool,
    pub dodge_roll_timer: f32,
    pub dodge_roll_dir: f32,
    pub health: f32,
    pub max_health: f32,
    pub shield: f32,
    pub max_shield: f32,
    pub shield_regen_delay: f32,
    pub weapon_heat: f32,
    pub overheated: bool,
    pub fire_cooldown: f32,
    pub missile_cooldown: f32,
    pub missile_lock: f32,
    pub locked_target: Option<LockTarget>,
    pub lock_lost_timer: f32,
    pub lock_tone_played: bool,
    pub reentry_intensity: f32,
    pub hit_flash: f32,
    pub scrape_cooldown: f32,
    pub muzzle_flash_timer: f32,
    pub last_fire_cd: f32,
    pub gun_side: f32,
    // AI fields
    pub ai_role: FighterAiRole,
    pub orbit_angle: f32,
    pub strafe_cp: usize,
    pub decision_timer: f32,
    pub evade_timer: f32,
}

impl Starfighter {
    pub fn new_parked(
        id: u32,
        faction: Faction,
        pos: Vec3,
        rotation: Quat,
        home_pad: Option<usize>,
        home_cruiser: Option<usize>,
    ) -> Self {
        Self::new_parked_classed(
            id,
            faction,
            FighterClass::Striker,
            pos,
            rotation,
            home_pad,
            home_cruiser,
        )
    }

    pub fn new_parked_classed(
        id: u32,
        faction: Faction,
        class: FighterClass,
        pos: Vec3,
        rotation: Quat,
        home_pad: Option<usize>,
        home_cruiser: Option<usize>,
    ) -> Self {
        let fwd = rotation.forward();
        let yaw = (-fwd.x).atan2(-fwd.z);
        let st = crate::sim::vehicle_specs::effective_fighter_stats(class, faction);
        Self {
            id,
            faction,
            chassis_faction: faction,
            class,
            pilot: PilotKind::Parked,
            alive: true,
            respawn_timer: 0.0,
            home_pad,
            home_cruiser,
            home_indoor_bay: None,
            position: pos,
            velocity: Vec3::ZERO,
            rotation,
            yaw,
            pitch: 0.0,
            roll: 0.0,
            visual_bank: 0.0,
            yaw_rate: 0.0,
            pitch_rate: 0.0,
            throttle: 0.0,
            speed: 0.0,
            boost: 1.0,
            boosting: false,
            dodge_roll_timer: 0.0,
            dodge_roll_dir: 1.0,
            health: st.max_health,
            max_health: st.max_health,
            shield: st.max_shield,
            max_shield: st.max_shield,
            shield_regen_delay: 0.0,
            weapon_heat: 0.0,
            overheated: false,
            fire_cooldown: 0.0,
            missile_cooldown: 0.0,
            missile_lock: 0.0,
            locked_target: None,
            lock_lost_timer: 0.0,
            lock_tone_played: false,
            reentry_intensity: 0.0,
            hit_flash: 0.0,
            scrape_cooldown: 0.0,
            muzzle_flash_timer: 0.0,
            last_fire_cd: 0.0,
            gun_side: 1.0,
            ai_role: FighterAiRole::OrbitalDogfight,
            orbit_angle: 0.0,
            strafe_cp: 2,
            decision_timer: 0.0,
            evade_timer: 0.0,
        }
    }

    pub fn new_ai(
        id: u32,
        faction: Faction,
        pos: Vec3,
        role: FighterAiRole,
        orbit_angle: f32,
        strafe_cp: usize,
    ) -> Self {
        let class = crate::sim::vehicle_specs::ai_role_fighter_class(role, id as usize);
        Self::new_ai_classed(id, faction, class, pos, role, orbit_angle, strafe_cp)
    }

    pub fn new_ai_classed(
        id: u32,
        faction: Faction,
        class: FighterClass,
        pos: Vec3,
        role: FighterAiRole,
        orbit_angle: f32,
        strafe_cp: usize,
    ) -> Self {
        let mut f = Self::new_parked_classed(id, faction, class, pos, Quat::IDENTITY, None, None);
        f.pilot = PilotKind::Ai;
        f.ai_role = role;
        f.orbit_angle = orbit_angle;
        f.strafe_cp = strafe_cp;
        f.throttle = 0.72;
        f.speed =
            125.0 * crate::sim::vehicle_specs::effective_fighter_stats(class, faction).speed_mul;
        let dir = Vec3::new(-orbit_angle.sin(), 0.0, orbit_angle.cos()).normalize_or_zero();
        f.rotation = Quat::looking_to(dir, Vec3::Y);
        f.velocity = f.rotation.forward() * f.speed;
        f.yaw = (-dir.x).atan2(-dir.z);
        f
    }

    #[inline]
    pub fn mesh_id(&self) -> MeshId {
        match self.chassis_faction {
            Faction::Dominion => MeshId::DominionFighter,
            _ => MeshId::VanguardFighter,
        }
    }

    pub fn take_damage(&mut self, amount: f32) -> (bool, bool) {
        if !self.alive {
            return (false, false);
        }
        self.shield_regen_delay = 3.5;
        self.hit_flash = 0.25;
        let (shield_hit, killed) = absorb_shield_health(&mut self.health, &mut self.shield, amount);
        if killed {
            self.alive = false;
            self.respawn_timer = if self.pilot == PilotKind::Parked {
                12.0
            } else {
                8.0
            };
        }
        (shield_hit, killed)
    }

    pub fn repair(&mut self, amount: f32) {
        self.health = clamp(self.health + amount, 0.0, self.max_health);
        self.shield = clamp(self.shield + amount * 0.75, 0.0, self.max_shield);
    }
}

#[derive(Debug, Clone)]
pub struct HoverTank {
    pub id: u32,
    pub faction: Faction,
    pub chassis_faction: Faction,
    pub pilot: PilotKind,
    pub home_cp: Option<usize>,
    pub alive: bool,
    pub respawn_timer: f32,
    pub position: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub turret_yaw: f32,
    pub turret_pitch: f32,
    pub prev_yaw: f32,
    pub visual_bank: f32,
    pub slope_pitch: f32,
    pub slope_roll: f32,
    pub health: f32,
    pub max_health: f32,
    pub shield: f32,
    pub max_shield: f32,
    pub shield_regen_delay: f32,
    pub fire_cooldown: f32,
    pub coax_cooldown: f32,
    pub missile_cooldown: f32,
    pub weapon_heat: f32,
    pub overheated: bool,
    pub boost: f32,
    pub boosting: bool,
    pub recoil_timer: f32,
    pub muzzle_flash_timer: f32,
    pub patrol_phase: f32,
    pub hit_flash: f32,
    pub detour_side: i8,
    pub detour_timer: f32,
    pub reverse_timer: f32,
    pub stuck_timer: f32,
    pub stuck_anchor: Vec3,
    pub escape_dir: Vec3,
    pub escape_timer: f32,
}

impl HoverTank {
    pub fn new_parked(
        id: u32,
        faction: Faction,
        pos: Vec3,
        yaw: f32,
        home_cp: Option<usize>,
    ) -> Self {
        let spec = crate::sim::vehicle_specs::tank_spec(faction);
        Self {
            id,
            faction,
            chassis_faction: faction,
            pilot: PilotKind::Parked,
            home_cp,
            alive: true,
            respawn_timer: 0.0,
            position: pos,
            velocity: Vec3::ZERO,
            yaw,
            turret_yaw: yaw,
            turret_pitch: 0.0,
            prev_yaw: yaw,
            visual_bank: 0.0,
            slope_pitch: 0.0,
            slope_roll: 0.0,
            health: spec.max_health,
            max_health: spec.max_health,
            shield: spec.max_shield,
            max_shield: spec.max_shield,
            shield_regen_delay: 0.0,
            fire_cooldown: 0.0,
            coax_cooldown: 0.0,
            missile_cooldown: 0.0,
            weapon_heat: 0.0,
            overheated: false,
            boost: 1.0,
            boosting: false,
            recoil_timer: 0.0,
            muzzle_flash_timer: 0.0,
            patrol_phase: 0.0,
            hit_flash: 0.0,
            detour_side: 0,
            detour_timer: 0.0,
            reverse_timer: 0.0,
            stuck_timer: 0.0,
            stuck_anchor: pos,
            escape_dir: Vec3::ZERO,
            escape_timer: 0.0,
        }
    }

    pub fn new_ai(id: u32, faction: Faction, pos: Vec3, patrol_phase: f32) -> Self {
        let initial_yaw = if faction == Faction::Vanguard {
            core::f32::consts::PI
        } else {
            0.0
        };
        let mut t = Self::new_parked(id, faction, pos, initial_yaw, None);
        t.pilot = PilotKind::Ai;
        t.patrol_phase = patrol_phase;
        t.fire_cooldown = 0.9;
        t
    }

    pub fn take_damage(&mut self, amount: f32) -> (bool, bool) {
        if !self.alive {
            return (false, false);
        }
        self.shield_regen_delay =
            crate::sim::vehicle_specs::tank_spec(self.chassis_faction).shield_regen_delay;
        self.hit_flash = 0.25;
        let (shield_hit, killed) = absorb_shield_health(&mut self.health, &mut self.shield, amount);
        if killed {
            self.alive = false;
            self.respawn_timer = 16.0;
        }
        (shield_hit, killed)
    }

    pub fn repair(&mut self, amount: f32) {
        self.health = clamp(self.health + amount, 0.0, self.max_health);
        self.shield = clamp(self.shield + amount * 0.75, 0.0, self.max_shield);
    }
}

#[inline(never)]
fn absorb_shield_health(health: &mut f32, shield: &mut f32, amount: f32) -> (bool, bool) {
    absorb_shield_health_mul(health, shield, amount, 1.0)
}

#[inline(never)]
fn absorb_shield_health_mul(
    health: &mut f32,
    shield: &mut f32,
    amount: f32,
    shield_mul: f32,
) -> (bool, bool) {
    let mut rem = amount;
    let shield_hit = *shield > 0.0;
    if shield_hit {
        let mul = shield_mul.max(0.01);
        let eff_shield_dmg = rem * mul;
        let abs = (*shield).min(eff_shield_dmg);
        *shield -= abs;
        rem = (rem - abs / mul).max(0.0);
    }
    if rem > 0.0 {
        *health = (*health - rem).max(0.0);
    }
    (shield_hit, *health <= 0.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectileKind {
    InfantryBlaster,
    HeavyBolt,
    SniperBolt,
    ScatterPellet,
    SuppressedBolt,
    Grenade,
    Rocket,
    EmpRocket,
    FighterLaser,
    Missile,
    ProtonTorpedo,
    TankShell,
    Turbolaser,
    /// Multi-dimensional PRD 033 infantry primary shot with runtime bounce/pierce/flag state.
    WeaponShot {
        weapon_id: u8,
        tier: u8,
        bounces_left: u8,
        pierce_left: u8,
        flags: u8,
        last_hit_id: u8,
    },
}

/// 1-byte shooter origin tag carried on every `Projectile` for exact killer attribution (PRD 049).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProjectileSource {
    #[default]
    Inferred = 0,
    InfantryTrooper = 1,
    InfantryHeavy = 2,
    InfantryMarksman = 3,
    InfantryEngineer = 4,
    InfantryJet = 5,
    InfantryInfiltrator = 6,
    InfantryAegis = 7,
    CruiserMarine = 8,
    HoverTank = 9,
    StarfighterInterceptor = 10,
    StarfighterStriker = 11,
    StarfighterBomber = 12,
    CruiserTurretHeavy = 13,
    CruiserTurretPointDef = 14,
    CruiserBroadside = 15,
    SelfPlayer = 16,
}

impl ProjectileSource {
    #[inline]
    pub const fn from_infantry_class(class: InfantryClass) -> Self {
        match class {
            InfantryClass::Trooper => Self::InfantryTrooper,
            InfantryClass::Heavy => Self::InfantryHeavy,
            InfantryClass::Marksman => Self::InfantryMarksman,
            InfantryClass::Engineer => Self::InfantryEngineer,
            InfantryClass::Jet => Self::InfantryJet,
            InfantryClass::Infiltrator => Self::InfantryInfiltrator,
            InfantryClass::Aegis => Self::InfantryAegis,
        }
    }

    #[inline]
    pub const fn from_fighter_class(class: FighterClass) -> Self {
        match class {
            FighterClass::Interceptor => Self::StarfighterInterceptor,
            FighterClass::Striker => Self::StarfighterStriker,
            FighterClass::Bomber => Self::StarfighterBomber,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Projectile {
    pub position: Vec3,
    pub origin: Vec3,
    pub velocity: Vec3,
    pub faction: Faction,
    pub kind: ProjectileKind,
    pub owner_is_player: bool,
    pub source: ProjectileSource,
    pub damage: f32,
    pub splash_radius: f32,
    pub ttl: f32,
    pub max_ttl: f32,
    pub scale: Vec3,
    pub color: [f32; 4],
    pub homing_target: Option<LockTarget>,
}

impl Projectile {
    /// Effective damage after range falloff.
    #[inline(never)]
    pub fn effective_damage(&self, hit_pos: Vec3) -> f32 {
        match self.kind {
            ProjectileKind::WeaponShot { weapon_id, .. } => {
                let spec = crate::sim::weapons::spec_by_id(weapon_id);
                crate::sim::weapons::effective_damage_at_dist(
                    spec,
                    self.damage,
                    self.origin.distance(hit_pos),
                )
            }
            ProjectileKind::ScatterPellet => {
                let dist = self.origin.distance(hit_pos);
                let t = clamp((dist - 28.0) / 37.0, 0.0, 1.0);
                self.damage * (1.0 - 0.65 * t)
            }
            _ => self.damage,
        }
    }

    /// True for direct infantry bolts eligible for precision headshots.
    #[inline]
    pub fn can_headshot(&self) -> bool {
        match self.kind {
            ProjectileKind::WeaponShot { weapon_id, .. } => {
                let spec = crate::sim::weapons::spec_by_id(weapon_id);
                spec.headshot_mul > 1.0
                    && spec.behavior != crate::sim::weapons::FireBehavior::ArcMortar
            }
            _ => {
                self.splash_radius <= 0.0
                    && matches!(
                        self.kind,
                        ProjectileKind::InfantryBlaster
                            | ProjectileKind::HeavyBolt
                            | ProjectileKind::SniperBolt
                            | ProjectileKind::ScatterPellet
                            | ProjectileKind::SuppressedBolt
                    )
            }
        }
    }

    /// Precision headshot multiplier.
    #[inline]
    pub fn headshot_multiplier(&self) -> f32 {
        match self.kind {
            ProjectileKind::WeaponShot { weapon_id, .. } => {
                crate::sim::weapons::spec_by_id(weapon_id).headshot_mul
            }
            ProjectileKind::SniperBolt => 1.6,
            ProjectileKind::SuppressedBolt => 1.5,
            _ => 1.4,
        }
    }

    /// Bonus damage multiplier vs shields.
    #[inline]
    pub fn shield_multiplier(&self) -> f32 {
        match self.kind {
            ProjectileKind::WeaponShot { weapon_id, .. } => {
                crate::sim::weapons::spec_by_id(weapon_id).shield_mul
            }
            ProjectileKind::EmpRocket => 1.5,
            _ => 1.0,
        }
    }

    /// Anti-armor multiplier vs Hover Tanks.
    #[inline]
    pub fn armor_multiplier_tank(&self) -> f32 {
        match self.kind {
            ProjectileKind::WeaponShot {
                weapon_id, tier, ..
            } => crate::sim::weapons::effective_armor_mul(
                crate::sim::weapons::spec_by_id(weapon_id),
                AwardTier::from_u8(tier),
            ),
            ProjectileKind::ProtonTorpedo => {
                crate::sim::vehicle_specs::PROTON_TORPEDO_ANTI_ARMOR_MUL
            }
            ProjectileKind::Rocket => 2.0,
            ProjectileKind::TankShell | ProjectileKind::EmpRocket => 1.5,
            ProjectileKind::Missile | ProjectileKind::SuppressedBolt => 1.35,
            _ => 1.0,
        }
    }

    /// Anti-armor multiplier vs Starfighters.
    #[inline]
    pub fn armor_multiplier_ship(&self) -> f32 {
        match self.kind {
            ProjectileKind::WeaponShot {
                weapon_id, tier, ..
            } => crate::sim::weapons::effective_armor_mul(
                crate::sim::weapons::spec_by_id(weapon_id),
                AwardTier::from_u8(tier),
            ),
            ProjectileKind::Rocket => 2.0,
            ProjectileKind::EmpRocket => 1.5,
            ProjectileKind::ProtonTorpedo => 1.35,
            _ => 1.0,
        }
    }

    /// Bonus damage multiplier vs Capital Cruiser Subsystems and Exterior Auto-Turrets.
    #[inline]
    pub fn subsystem_multiplier(&self) -> f32 {
        match self.kind {
            ProjectileKind::WeaponShot {
                weapon_id, tier, ..
            } => crate::sim::weapons::effective_armor_mul(
                crate::sim::weapons::spec_by_id(weapon_id),
                AwardTier::from_u8(tier),
            ),
            ProjectileKind::ProtonTorpedo => {
                crate::sim::vehicle_specs::PROTON_TORPEDO_ANTI_ARMOR_MUL
            }
            ProjectileKind::EmpRocket => 1.5,
            ProjectileKind::Missile | ProjectileKind::SuppressedBolt => 1.35,
            _ => 1.0,
        }
    }

    /// Downward ballistic gravity (`m/s^2`) for grenades and Plasma Mortar shells.
    #[inline]
    pub fn gravity(&self) -> f32 {
        match self.kind {
            ProjectileKind::Grenade => 24.0,
            ProjectileKind::WeaponShot { weapon_id, .. } => {
                crate::sim::weapons::spec_by_id(weapon_id).gravity
            }
            _ => 0.0,
        }
    }

    /// Extra shield-regen stall duration (seconds) applied on hit.
    #[inline]
    pub fn emp_stall_sec(&self) -> f32 {
        match self.kind {
            ProjectileKind::WeaponShot {
                weapon_id, tier, ..
            } => crate::sim::weapons::effective_emp_stall(
                crate::sim::weapons::spec_by_id(weapon_id),
                AwardTier::from_u8(tier),
            ),
            _ => 0.0,
        }
    }

    /// True if this projectile belongs to a suppressed stealth weapon.
    #[inline]
    pub fn is_suppressed(&self) -> bool {
        match self.kind {
            ProjectileKind::SuppressedBolt => true,
            ProjectileKind::WeaponShot { weapon_id, .. } => {
                crate::sim::weapons::spec_by_id(weapon_id).suppressed
            }
            _ => false,
        }
    }

    /// True if this projectile is a Heavy Plasma Mortar shell.
    #[inline]
    pub fn is_arc_mortar(&self) -> bool {
        matches!(
            self.kind,
            ProjectileKind::WeaponShot { weapon_id, .. }
                if crate::sim::weapons::spec_by_id(weapon_id).behavior
                    == crate::sim::weapons::FireBehavior::ArcMortar
        )
    }

    /// Returns `WeaponShot::flags` bitmask (`0` for non-WeaponShot projectiles).
    #[inline]
    pub const fn weapon_flags(&self) -> u8 {
        match self.kind {
            ProjectileKind::WeaponShot { flags, .. } => flags,
            _ => 0,
        }
    }

    /// True when fired from an `MK III` elite award weapon.
    #[inline]
    pub const fn is_mk3(&self) -> bool {
        matches!(self.kind, ProjectileKind::WeaponShot { tier: 2.., .. })
    }
}

#[derive(Debug, Clone)]
pub struct Explosion {
    pub position: Vec3,
    pub age: f32,
    pub duration: f32,
    pub max_radius: f32,
    pub color: [f32; 4],
    pub light_intensity: f32,
}
