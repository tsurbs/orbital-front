pub mod architecture;
pub mod cover;
pub mod dressing;
pub mod entities;
pub mod factions;
pub mod floorplan;
pub mod foliage;
pub mod outpost;
pub mod weather;

use crate::math::{Aabb, PI, Quat, QuatExt, Rng, TAU, Vec2, Vec3, clamp};
use crate::physics::{self, TerrainCollider};
use crate::terrain_math::{AsteroidPattern, MapOverrides, MapSpec};
use crate::types::{Faction, InfantryClass, MeshId, RenderInstance};

pub use crate::types::FloorplanRect;
pub use architecture::{
    ArchBox, ArchBoxKind, ArchitectureWorld, BlastDoor, BlastDoorState, BuildingInstance,
    HangarBaySpec, NavGraph, NavNode,
};
pub use cover::{SIGHTLINE_EYE_H, SIGHTLINE_MAX_M, SightlineStats, route_sightline_stats};
pub use dressing::{ArtifactKind, DressingArtifact, DressingCollider, DressingWorld};
pub use entities::*;
pub use factions::{
    DOMINION_PROFILE, FactionProfile, MARINE_PATROL_PAIRS, MARINE_SLOTS, MAX_BONUS_AI_PER_SIDE,
    NEUTRAL_PROFILE, RosterConfig, VANGUARD_PROFILE, ai_class_for_slot, faction_full_name,
    flagship_index, flagship_name, parse_faction_cli, roster_for_size, sanitize_playable,
    toggle_playable,
};
pub use foliage::{FoliageBush, NaturalObstacle, NaturalObstacleKind, VisualCullMeta};
pub use outpost::{OutpostMeta, OutpostRampSpec};
pub use weather::WeatherState;

/// Giant curved planet backdrop centered beneath the sculpted terrain apron.
pub const PLANET_CENTER: Vec3 = Vec3::new(0.0, -12_060.0, 0.0);
pub const PLANET_RADIUS: f32 = 12_000.0;

/// Core unified continuous space-to-ground world state.
pub struct World {
    pub seed: u64,
    pub map: MapSpec,
    pub terrain: TerrainCollider,
    pub command_posts: Vec<CommandPostState>,
    pub landing_pads: Vec<LandingPadState>,
    pub arch: ArchitectureWorld,
    pub weather: WeatherState,
    pub structures: Vec<StructureProp>,
    pub natural_obstacles: Vec<NaturalObstacle>,
    pub foliage_bushes: Vec<FoliageBush>,
    pub natural_visuals: Vec<RenderInstance>,
    pub natural_visual_meta: Vec<VisualCullMeta>,
    pub dressing: DressingWorld,
    pub clouds: Vec<CloudBank>,
    pub asteroids: Vec<AsteroidProp>,
    pub capital_ships: Vec<CapitalShip>,
    pub troopers: Vec<Trooper>,
    pub starfighters: Vec<Starfighter>,
    pub hover_tanks: Vec<HoverTank>,
    pub projectiles: Vec<Projectile>,
    pub explosions: Vec<Explosion>,
    pub dome_shields: Vec<crate::sim::shields::DomeShield>,
    pub next_entity_id: u32,
}

impl World {
    pub fn new(seed: u64) -> Self {
        Self::from_map(MapSpec::generate(seed, MapOverrides::default()))
    }

    #[inline(never)]
    pub fn from_map(map: MapSpec) -> Self {
        let seed = map.seed;
        let mut rng_props = Rng::from_seed(seed ^ 0x574F_524C_445F_3031);
        let mut rng_units = Rng::from_seed(seed ^ 0x574F_524C_445F_554E);

        let is_indoor = map.is_indoor();
        let terrain = TerrainCollider::from_map(&map);
        let arch = ArchitectureWorld::generate(&map, &mut rng_props);

        let mut command_posts = Vec::with_capacity(map.cp_count);
        for &spec in map.cps() {
            let y = if is_indoor {
                arch.ground_floor_y(spec.x, spec.z)
                    .unwrap_or(spec.target_height)
            } else {
                map.terrain_height(spec.x, spec.z)
            };
            let progress = match spec.initial_faction {
                Faction::Vanguard => 1.0,
                Faction::Dominion => -1.0,
                Faction::Neutral => 0.0,
            };
            command_posts.push(CommandPostState {
                spec,
                position: Vec3::new(spec.x, y, spec.z),
                owner: spec.initial_faction,
                capture_progress: progress,
                contested: false,
                capture_tick_accum: 0.0,
            });
        }

        let mut landing_pads = Vec::with_capacity(if is_indoor { 0 } else { 6 });
        if !is_indoor {
            for spec in map.landing_pads {
                let y = map.terrain_height(spec.x, spec.z);
                landing_pads.push(LandingPadState {
                    spec,
                    position: Vec3::new(spec.x, y, spec.z),
                    yaw: spec.yaw,
                });
            }
        }

        let weather = WeatherState::from_map(&map);
        let structures = if is_indoor {
            Vec::new()
        } else {
            build_fortifications(&map, &command_posts, &arch, &mut rng_props)
        };
        let nat = foliage::generate_natural_obstacles(&map, &arch, &structures);
        let natural_obstacles = nat.obstacles;
        let foliage_bushes = nat.bushes;
        let natural_visuals = nat.visuals;
        let natural_visual_meta = nat.visual_meta;
        let dressing =
            DressingWorld::generate(&map, &command_posts, &arch, &structures, &natural_obstacles);
        let clouds = build_cloud_deck(&map, &mut rng_props);
        let capital_ships = vec![
            CapitalShip::new(
                0,
                "VCS RESOLUTE",
                Faction::Vanguard,
                map.orbital.vanguard_pos,
                map.orbital.dominion_pos,
            ),
            CapitalShip::new(
                1,
                "IDS SOVEREIGN",
                Faction::Dominion,
                map.orbital.dominion_pos,
                map.orbital.vanguard_pos,
            ),
        ];
        let asteroids = build_asteroids(&map, &mut rng_props, &capital_ships);

        let mut world = Self {
            seed,
            map,
            terrain,
            command_posts,
            landing_pads,
            arch,
            weather,
            structures,
            natural_obstacles,
            foliage_bushes,
            natural_visuals,
            natural_visual_meta,
            dressing,
            clouds,
            asteroids,
            capital_ships,
            troopers: Vec::with_capacity(64),
            starfighters: Vec::with_capacity(32),
            hover_tanks: Vec::with_capacity(8),
            projectiles: Vec::with_capacity(192),
            explosions: Vec::with_capacity(48),
            dome_shields: Vec::with_capacity(8),
            next_entity_id: 1,
        };

        world.populate_initial_units(&mut rng_units);
        world
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_entity_id;
        self.next_entity_id += 1;
        id
    }

    fn populate_initial_units(&mut self, rng: &mut Rng) {
        let cp_count = self.command_posts.len();
        let van_home_cp = self.map.vanguard_home_cp();
        let dom_home_cp = self.map.dominion_home_cp();
        let center_cp = self.map.center_cp_idx();
        let cp_van = self.command_posts[van_home_cp].position;
        let cp_dom = self.command_posts[dom_home_cp].position;
        let cp_mid = self.command_posts[center_cp].position;

        let van_to_center =
            Vec3::new(cp_mid.x - cp_van.x, 0.0, cp_mid.z - cp_van.z).normalize_or_zero();
        let van_yaw = (-van_to_center.x).atan2(-van_to_center.z);
        let dom_to_center =
            Vec3::new(cp_mid.x - cp_dom.x, 0.0, cp_mid.z - cp_dom.z).normalize_or_zero();
        let dom_yaw = (-dom_to_center.x).atan2(-dom_to_center.z);

        // 1. Player Trooper (index 0) — spawns at chosen playable faction's Home CP / Hangar
        let is_indoor = self.arch.is_indoor_base;
        let roster = roster_for_size(self.map.map_size, is_indoor);
        let player_faction = sanitize_playable(Some(self.map.player_faction));
        let (player_home_cp, player_cp_pos, player_fwd, player_yaw_default) =
            if player_faction == Faction::Dominion {
                (dom_home_cp, cp_dom, dom_to_center, dom_yaw)
            } else {
                (van_home_cp, cp_van, van_to_center, van_yaw)
            };
        let player_right = Vec3::new(-player_fwd.z, 0.0, player_fwd.x);
        let player_spawn = if is_indoor {
            // Spawn inside player's Launch Hangar Bay beside the parked Starfighter!
            let bay_pos = self
                .arch
                .hangar_bays
                .iter()
                .flatten()
                .find(|b| b.faction == player_faction)
                .map(|b| {
                    let side = Vec3::new(-b.launch_dir.z, 0.0, b.launch_dir.x).normalize_or_zero();
                    let cand = b.ship_spawn + side * 8.5;
                    Vec3::new(cand.x, self.ground_support_y(cand.x, cand.z), cand.z)
                })
                .unwrap_or_else(|| {
                    Vec3::new(
                        player_cp_pos.x - 8.5,
                        self.ground_support_y(player_cp_pos.x - 8.5, player_cp_pos.z - 2.0),
                        player_cp_pos.z - 2.0,
                    )
                });
            if self.arch.ground_floor_y(bay_pos.x, bay_pos.z).is_some()
                && !self.overlaps_any_structure(bay_pos, 1.0, 1.85)
            {
                bay_pos
            } else {
                self.safe_spawn_point_for_cp(player_home_cp, player_fwd, player_faction, 0.0)
            }
        } else {
            let player_pref_dir = (player_fwd * 0.16 + player_right * 0.987).normalize_or_zero();
            self.safe_spawn_point_for_cp(player_home_cp, player_pref_dir, player_faction, 0.0)
        };
        let p_to_c = Vec3::new(cp_mid.x - player_spawn.x, 0.0, cp_mid.z - player_spawn.z)
            .normalize_or_zero();
        let player_yaw = if p_to_c.length_squared() > 1e-4 {
            (-p_to_c.x).atan2(-p_to_c.z)
        } else {
            player_yaw_default
        };
        let mut player = Trooper::new(
            self.alloc_id(),
            true,
            player_faction,
            InfantryClass::Trooper,
            player_spawn,
        );
        player.yaw = player_yaw;
        player.legs_yaw = player_yaw;
        self.troopers.push(player);

        // 2. Autonomous AI Infantry scaled by MapSize (PRD 038)
        //    Distributed across ALL owned CPs & fanned out to distinct non-owned fronts!
        let ai_per_side = roster.ground_ai_per_side;
        for side in 0..2 {
            let (fac, fwd_dir, yaw, home_cp) = if side == 0 {
                (Faction::Vanguard, van_to_center, van_yaw, van_home_cp)
            } else {
                (Faction::Dominion, dom_to_center, dom_yaw, dom_home_cp)
            };
            let mut owned_cps = [0usize; crate::terrain_math::MAX_CPS];
            let mut owned_n = 0usize;
            let mut target_cps = [0usize; crate::terrain_math::MAX_CPS];
            let mut target_n = 0usize;
            for (ci, cp) in self.command_posts.iter().enumerate().take(cp_count) {
                if cp.owner == fac {
                    owned_cps[owned_n] = ci;
                    owned_n += 1;
                } else {
                    target_cps[target_n] = ci;
                    target_n += 1;
                }
            }
            if owned_n == 0 {
                owned_cps[0] = home_cp;
                owned_n = 1;
            }
            if target_n == 0 {
                target_cps[0] = center_cp;
                target_n = 1;
            }
            for i in 0..ai_per_side {
                let class = ai_class_for_slot(fac, i);
                let target_cp = target_cps[i % target_n];
                // Anchor every initial ground AI trooper strictly to one of its faction's
                // owned starting Command Posts (round-robin; never neutral or mid-field).
                let spawn_cp = owned_cps[i % owned_n];
                let sp_pos = self.command_posts[spawn_cp].position;
                let tgt_pos = self.command_posts[target_cp].position;
                let pref =
                    Vec3::new(tgt_pos.x - sp_pos.x, 0.0, tgt_pos.z - sp_pos.z).normalize_or_zero();
                let pref = if pref.length_squared() > 1e-4 {
                    pref
                } else {
                    fwd_dir
                };
                let pos = self.initial_cp_spawn_point(spawn_cp, pref, i);
                let face_yaw = if pref.length_squared() > 1e-4 {
                    (-pref.x).atan2(-pref.z)
                } else {
                    yaw
                };
                let mut t = Trooper::new(self.alloc_id(), false, fac, class, pos);
                t.target_cp = target_cp;
                t.yaw = face_yaw;
                t.legs_yaw = face_yaw;
                let pr = if is_indoor { 4.5 } else { 10.0 };
                t.patrol_offset = Vec3::new(rng.range_f32(-pr, pr), 0.0, rng.range_f32(-pr, pr));
                self.troopers.push(t);
            }
        }

        // 2b. MapSize-scaled Cruiser Marine Defenders (3/5/6 per ship) guarding Hangar doorways,
        //     Fore Spine, Port Shield Chamber, Command Vault & Aft Reactor Bay (PRD 024 & PRD 038).
        let marines_per_ship = roster.cruiser_marines_per_ship.min(MARINE_SLOTS.len());
        for ci in 0..self.capital_ships.len() {
            let ship_fac = self.capital_ships[ci].faction;
            for (slot_i, &(lpos, cls)) in MARINE_SLOTS.iter().take(marines_per_ship).enumerate() {
                let wpos = self.capital_ships[ci].local_to_world(Vec3::from_array(lpos));
                let mut m = Trooper::new(self.alloc_id(), false, ship_fac, cls, wpos);
                m.cruiser_home = Some(ci);
                m.on_cruiser_hangar = Some(ci);
                m.init_riot_shield();
                m.ai_state = InfantryAiState::CapturePost;
                m.target_cp = slot_i;
                self.troopers.push(m);
            }
        }

        // 3. Parked flyable starfighters on all 6 ground Landing Pads (class mix per faction)
        let mut fac_pad_counts = [0usize; 3];
        for pad_idx in 0..self.landing_pads.len() {
            let pad_pos = self.landing_pads[pad_idx].position;
            let owner_cp = self.landing_pads[pad_idx]
                .spec
                .owner_cp
                .min(cp_count.saturating_sub(1));
            let faction = self.command_posts[owner_cp].owner;
            let per_fac_idx = fac_pad_counts[faction as usize];
            fac_pad_counts[faction as usize] += 1;
            let fclass = crate::sim::vehicle_specs::pad_fighter_class(faction, per_fac_idx);
            let to_center =
                Vec3::new(cp_mid.x - pad_pos.x, 0.0, cp_mid.z - pad_pos.z).normalize_or_zero();
            let rot = Quat::looking_to(to_center, Vec3::Y);
            let ship_pos = pad_pos + Vec3::new(0.0, 2.4, 0.0);
            let id = self.alloc_id();
            self.starfighters.push(Starfighter::new_parked_classed(
                id,
                faction,
                fclass,
                ship_pos,
                rot,
                Some(pad_idx),
                None,
            ));
        }

        // 3b. Parked flyable starfighters inside Indoor Base Launch Hangar Bays (facing straight out!)
        let mut bay_fac_counts = [0usize; 3];
        for bay_idx in 0..self.arch.hangar_bays.len() {
            let Some(bay) = self.arch.hangar_bays[bay_idx] else {
                continue;
            };
            let per_fac_idx = bay_fac_counts[bay.faction as usize];
            bay_fac_counts[bay.faction as usize] += 1;
            let fclass = crate::sim::vehicle_specs::pad_fighter_class(bay.faction, per_fac_idx);
            let rot = Quat::looking_to(bay.launch_dir, Vec3::Y);
            let id = self.alloc_id();
            let mut ship = Starfighter::new_parked_classed(
                id,
                bay.faction,
                fclass,
                bay.ship_spawn,
                rot,
                None,
                None,
            );
            ship.home_indoor_bay = Some(bay_idx);
            self.starfighters.push(ship);
        }

        // Also place 1 parked flyable starfighter inside each Capital Cruiser's open hangar bay,
        // facing straight out the wide-open Starboard (`+X`) hangar exit (Vanguard Bomber / Dominion Interceptor)!
        for ship_idx in 0..self.capital_ships.len() {
            let faction = self.capital_ships[ship_idx].faction;
            let fclass = crate::sim::vehicle_specs::cruiser_hangar_fighter_class(faction);
            let pos = self.capital_ships[ship_idx].hangar_center_world();
            let exit_dir = self.capital_ships[ship_idx].rotation.right();
            let rot = Quat::looking_to(exit_dir, Vec3::Y);
            let id = self.alloc_id();
            self.starfighters.push(Starfighter::new_parked_classed(
                id,
                faction,
                fclass,
                pos,
                rot,
                None,
                Some(ship_idx),
            ));
        }

        // 4. MapSize-scaled Autonomous AI Starfighters (6/8/10 per side)
        let orb_mid = (self.capital_ships[0].position + self.capital_ships[1].position) * 0.5;
        let fighters_per_side = roster.ai_fighters_per_side;
        for f_idx in 0..2 {
            let faction = if f_idx == 0 {
                Faction::Vanguard
            } else {
                Faction::Dominion
            };
            for i in 0..fighters_per_side {
                let role = match i % 6 {
                    0 | 1 => FighterAiRole::OrbitalDogfight,
                    2 | 3 => FighterAiRole::CruiserAssault,
                    _ => FighterAiRole::GroundStrafe,
                };
                let fclass = crate::sim::vehicle_specs::ai_role_fighter_class(role, i);
                let angle =
                    (i as f32) * (TAU / (fighters_per_side.max(1) as f32)) + (f_idx as f32) * 0.55;
                let pos = match role {
                    FighterAiRole::OrbitalDogfight | FighterAiRole::CruiserAssault => {
                        let r = 280.0 + ((i % 4) as f32) * 55.0;
                        Vec3::new(
                            orb_mid.x + angle.cos() * r,
                            orb_mid.y + (((i % 4) as f32) - 1.5) * 70.0,
                            orb_mid.z + angle.sin() * r,
                        )
                    }
                    FighterAiRole::GroundStrafe => {
                        let r = 200.0 + ((i % 2) as f32) * 85.0;
                        Vec3::new(
                            cp_mid.x + angle.cos() * r,
                            cp_mid.y + 240.0 + (f_idx as f32) * 45.0,
                            cp_mid.z + angle.sin() * r,
                        )
                    }
                };
                let strafe_cp = match (f_idx, i % 3) {
                    (0, 0) => center_cp,
                    (0, 1) => dom_home_cp.saturating_sub(1),
                    (0, _) => dom_home_cp,
                    (1, 0) => center_cp,
                    (1, 1) => 1.min(dom_home_cp),
                    _ => van_home_cp,
                };
                let id = self.alloc_id();
                self.starfighters.push(Starfighter::new_ai_classed(
                    id, faction, fclass, pos, role, angle, strafe_cp,
                ));
            }
        }

        // 5. MapSize-scaled Hover Tanks (outdoor combined-arms only; disabled in pure IndoorBase mode)
        if !is_indoor {
            let liq_floor = self.map.liquid_level.unwrap_or(f32::NEG_INFINITY);
            for (idx, (fac, base_phase)) in [(Faction::Vanguard, 0.0f32), (Faction::Dominion, PI)]
                .into_iter()
                .enumerate()
            {
                let lane = self.map.tank_lanes[idx];
                const LATERAL_OFFSETS: [f32; 7] = [0.0, 12.0, -12.0, 20.0, -20.0, 28.0, -28.0];
                for ti in 0..roster.ai_tanks_per_side {
                    let mut chosen_pos: Option<Vec3> = None;
                    'search: for w_off in 0..lane.len() {
                        let wi = (ti + w_off) % lane.len();
                        let wp = lane[wi];
                        let next_wp = lane[(wi + 1) % lane.len()];
                        let perp = {
                            let d = (next_wp - wp).normalize_or_zero();
                            Vec2::new(-d.y, d.x)
                        };
                        for &lat in &LATERAL_OFFSETS {
                            let sx = clamp(wp.x + perp.x * lat, -1080.0, 1080.0);
                            let sz = clamp(wp.y + perp.y * lat, -1080.0, 1080.0);
                            if self.map.terrain_normal(sx, sz).y < 0.78 {
                                continue;
                            }
                            let gy = self.map.terrain_height(sx, sz).max(liq_floor);
                            let ground_pos = Vec3::new(sx, gy, sz);
                            let cand = Vec3::new(sx, gy + 1.45, sz);
                            let too_close = self
                                .hover_tanks
                                .iter()
                                .any(|t| t.alive && t.position.distance_squared(cand) < 110.25);
                            if too_close
                                || self.arch.overlaps_footprint(sx, sz, 9.0)
                                || self.overlaps_any_structure(ground_pos, 4.4, 3.6)
                            {
                                continue;
                            }
                            chosen_pos = Some(cand);
                            break 'search;
                        }
                    }
                    let pos = chosen_pos.unwrap_or_else(|| {
                        let wp = lane[ti % lane.len()];
                        let gy = self.map.terrain_height(wp.x, wp.y).max(liq_floor);
                        let mut res =
                            self.resolve_structure_collision(Vec3::new(wp.x, gy, wp.y), 4.4, 3.6);
                        res.y = self.ground_support_y(res.x, res.z).max(liq_floor) + 1.45;
                        res
                    });
                    let id = self.alloc_id();
                    let phase = base_phase + (ti as f32) * 2.1;
                    self.hover_tanks
                        .push(HoverTank::new_ai(id, fac, pos, phase));
                }
            }
            for (fac, home_cp) in [
                (Faction::Vanguard, van_home_cp),
                (Faction::Dominion, dom_home_cp),
            ] {
                for _ in 0..roster.parked_tanks_per_side {
                    let (pos, yaw) = self.parked_tank_spawn(home_cp);
                    let id = self.alloc_id();
                    self.hover_tanks
                        .push(HoverTank::new_parked(id, fac, pos, yaw, Some(home_cp)));
                }
            }
        }
    }

    /// Computes an unobstructed corridor-shoulder parking spot (`ground_support_y + 1.45 m`)
    /// near `cp_idx` clear of structures, landing pads, and CP plinths.
    #[inline(never)]
    pub fn parked_tank_spawn(&self, cp_idx: usize) -> (Vec3, f32) {
        const SHOULDER_OFFSETS: [(f32, f32); 18] = [
            (22.0, 14.0),
            (22.0, -14.0),
            (28.0, 18.0),
            (28.0, -18.0),
            (36.0, 16.0),
            (36.0, -16.0),
            (18.0, 22.0),
            (18.0, -22.0),
            (44.0, 16.0),
            (44.0, -16.0),
            (30.0, 28.0),
            (30.0, -28.0),
            (14.0, 26.0),
            (14.0, -26.0),
            (-16.0, 24.0),
            (-16.0, -24.0),
            (50.0, 20.0),
            (50.0, -20.0),
        ];
        let cp = &self.command_posts[cp_idx.min(self.command_posts.len() - 1)];
        let center_idx = self.map.center_cp_idx();
        let cp2 = self
            .command_posts
            .get(center_idx)
            .map_or(Vec3::ZERO, |c| c.position);
        let fwd = Vec3::new(cp2.x - cp.position.x, 0.0, cp2.z - cp.position.z).normalize_or_zero();
        let right = Vec3::new(-fwd.z, 0.0, fwd.x);
        let yaw = (-fwd.x).atan2(-fwd.z);

        for &ai_sep in &[28.0f32, 16.0, 11.0] {
            for &(df, dr) in &SHOULDER_OFFSETS {
                let x = clamp(cp.position.x + fwd.x * df + right.x * dr, -1080.0, 1080.0);
                let z = clamp(cp.position.z + fwd.z * df + right.z * dr, -1080.0, 1080.0);
                if self.map.terrain_normal(x, z).y < 0.80 {
                    continue;
                }
                if self
                    .map
                    .liquid_level
                    .is_some_and(|ly| self.map.terrain_height(x, z) < ly + 0.8)
                {
                    continue;
                }
                let clear_pads = self.landing_pads.iter().all(|pad| {
                    let dx = x - pad.position.x;
                    let dz = z - pad.position.z;
                    dx * dx + dz * dz >= (pad.spec.radius + 7.5).powi(2)
                });
                if !clear_pads {
                    continue;
                }
                let clear_tanks = self.hover_tanks.iter().all(|t| {
                    if !t.alive {
                        return true;
                    }
                    let dx = x - t.position.x;
                    let dz = z - t.position.z;
                    let min_d = if t.pilot == PilotKind::Ai {
                        ai_sep
                    } else {
                        11.5
                    };
                    dx * dx + dz * dz >= min_d * min_d
                });
                if !clear_tanks {
                    continue;
                }
                let gy = self.ground_support_y(x, z);
                let ground_pos = Vec3::new(x, gy, z);
                if !self.arch.overlaps_footprint(x, z, 6.5)
                    && !self.overlaps_any_structure(ground_pos, 4.4, 3.6)
                {
                    return (Vec3::new(x, gy + 1.45, z), yaw);
                }
            }
        }

        // Open-ring fallback around Home CP strictly outside buildings and structures
        for r in [16.0f32, 24.0, 32.0, 42.0] {
            for k in 0..16 {
                let a = (k as f32) * (TAU / 16.0);
                let x = clamp(cp.position.x + a.cos() * r, -1080.0, 1080.0);
                let z = clamp(cp.position.z + a.sin() * r, -1080.0, 1080.0);
                let gy = self.ground_support_y(x, z);
                let ground_pos = Vec3::new(x, gy, z);
                if !self.arch.overlaps_footprint(x, z, 5.2)
                    && !self.overlaps_any_structure(ground_pos, 4.4, 3.6)
                {
                    return (Vec3::new(x, gy + 1.45, z), yaw);
                }
            }
        }

        let fx = clamp(
            cp.position.x + fwd.x * 20.0 + right.x * 12.0,
            -1080.0,
            1080.0,
        );
        let fz = clamp(
            cp.position.z + fwd.z * 20.0 + right.z * 12.0,
            -1080.0,
            1080.0,
        );
        let mut resolved = self.resolve_structure_collision(
            Vec3::new(fx, self.ground_support_y(fx, fz), fz),
            4.4,
            3.6,
        );
        resolved.y = self.ground_support_y(resolved.x, resolved.z) + 1.45;
        (resolved, yaw)
    }

    pub fn spawn_point_for_cp(&self, cp_idx: usize, offset: Vec3) -> Vec3 {
        let cp = &self.command_posts[cp_idx.min(self.command_posts.len() - 1)];
        let x = cp.position.x + offset.x;
        let z = cp.position.z + offset.z;
        Vec3::new(x, self.ground_support_y(x, z), z)
    }

    /// Returns `true` if a cylinder at `pos` overlaps any solid `StructureProp` or architectural wall.
    #[inline(never)]
    pub fn overlaps_any_structure(&self, pos: Vec3, pad: f32, height: f32) -> bool {
        for prop in &self.structures {
            if !prop.blocks_movement {
                continue;
            }
            if pos.y > prop.aabb.max.y || pos.y + height < prop.aabb.min.y {
                continue;
            }
            if pos.x >= prop.aabb.min.x - pad
                && pos.x <= prop.aabb.max.x + pad
                && pos.z >= prop.aabb.min.z - pad
                && pos.z <= prop.aabb.max.z + pad
            {
                return true;
            }
        }
        for obs in &self.natural_obstacles {
            if physics::natural_obstacle_capsule_contact(obs, pos, height, pad).is_some() {
                return true;
            }
        }
        for col in &self.dressing.colliders {
            let max_r = col.bound_radius + pad + height * 0.5;
            if pos.distance_squared(col.bound_center) <= max_r * max_r
                && col.obb.capsule_contact(pos, height, pad).is_some()
            {
                return true;
            }
        }
        self.arch.overlaps_solid(pos, pad, height)
    }

    /// Finds a collision-free walkable match-start spawn right around `cp_idx` (`~5..14 m`),
    /// spreading initial squadmates cleanly around their owned starting Command Post (PRD 030).
    #[inline(never)]
    fn initial_cp_spawn_point(&self, cp_idx: usize, preferred_dir: Vec3, slot_idx: usize) -> Vec3 {
        let Some(cp) = self
            .command_posts
            .get(cp_idx)
            .or_else(|| self.command_posts.first())
        else {
            return Vec3::ZERO;
        };
        let is_indoor = self.arch.is_indoor_base;
        let pref_xz = Vec2::new(preferred_dir.x, preferred_dir.z).normalize_or_zero();
        let base_angle = if pref_xz.length_squared() > 1e-4 {
            pref_xz.y.atan2(pref_xz.x)
        } else {
            0.0
        } + (slot_idx as f32) * 0.91;

        let rings: &[f32] = if is_indoor {
            &[6.5, 9.5, 12.0, 5.2]
        } else {
            &[7.0, 10.0, 12.8, 5.4]
        };
        let pad = if is_indoor { 0.85 } else { 1.0 };

        let mut best_pos: Option<Vec3> = None;
        let mut best_score = f32::NEG_INFINITY;
        for &r in rings {
            for k in 0..12 {
                let a = base_angle + (k as f32) * (TAU / 12.0);
                let (sa, ca) = a.sin_cos();
                let x = clamp(cp.position.x + ca * r, -1080.0, 1080.0);
                let z = clamp(cp.position.z + sa * r, -1080.0, 1080.0);
                if is_indoor {
                    if self.arch.ground_floor_y(x, z).is_none() {
                        continue;
                    }
                } else if self.map.terrain_normal(x, z).y < 0.80 {
                    continue;
                }
                let cand = Vec3::new(x, self.ground_support_y(x, z), z);
                if !is_indoor && self.map.liquid_level.is_some_and(|ly| cand.y < ly + 0.5) {
                    continue;
                }
                if self.overlaps_any_structure(cand, pad, 1.85) {
                    continue;
                }
                if is_indoor
                    && self
                        .arch
                        .hangar_bays
                        .iter()
                        .flatten()
                        .any(|b| b.ship_spawn.distance_squared(cand) < 56.25)
                {
                    continue;
                }
                let mut min_ally_d = 12.0f32;
                for t in &self.troopers {
                    if t.alive && t.cruiser_home.is_none() {
                        min_ally_d = min_ally_d.min(cand.distance(t.position));
                    }
                }
                let align = ca * pref_xz.x + sa * pref_xz.y;
                let score = min_ally_d.min(4.0) * 12.0 + align * 3.0;
                if score > best_score {
                    best_score = score;
                    best_pos = Some(cand);
                }
            }
            if best_pos.is_some() && best_score >= 22.0 {
                break;
            }
        }
        if let Some(pos) = best_pos {
            return pos;
        }

        // Relaxed walkability pass strictly within 5..13.5 m of the CP pad
        for &r in &[5.5f32, 8.5, 11.5, 13.5] {
            for k in 0..16 {
                let a = base_angle + (k as f32) * (TAU / 16.0);
                let (sa, ca) = a.sin_cos();
                let x = clamp(cp.position.x + ca * r, -1080.0, 1080.0);
                let z = clamp(cp.position.z + sa * r, -1080.0, 1080.0);
                if is_indoor && self.arch.ground_floor_y(x, z).is_none() {
                    continue;
                }
                let cand = Vec3::new(x, self.ground_support_y(x, z), z);
                if !self.overlaps_any_structure(cand, 0.45, 1.85) {
                    return cand;
                }
            }
        }

        let (sb, cb) = base_angle.sin_cos();
        let raw = Vec3::new(
            cp.position.x + cb * 6.0,
            self.ground_support_y(cp.position.x + cb * 6.0, cp.position.z + sb * 6.0),
            cp.position.z + sb * 6.0,
        );
        let mut resolved = self.resolve_structure_collision(raw, 1.0, 1.85);
        resolved.y = self.ground_support_y(resolved.x, resolved.z);
        resolved
    }

    /// Computes a safe, enemy-aware spawn point and forward facing direction at `cp_idx`.
    #[inline(never)]
    pub fn frontline_spawn_for_cp(
        &self,
        cp_idx: usize,
        faction: Faction,
        rng_seed_angle: f32,
    ) -> (Vec3, Vec3) {
        let Some(cp) = self
            .command_posts
            .get(cp_idx)
            .or(self.command_posts.first())
        else {
            return (Vec3::ZERO, Vec3::NEG_Z);
        };
        let mut best_focus: Option<(Vec3, f32)> = None;
        for (i, other) in self.command_posts.iter().enumerate() {
            if i == cp_idx || other.owner == faction {
                continue;
            }
            let d2 = other.position.distance_squared(cp.position);
            if best_focus.is_none_or(|(_, bd)| d2 < bd) {
                best_focus = Some((other.position, d2));
            }
        }
        let focus = best_focus.map(|(p, _)| p).unwrap_or_else(|| {
            let fallback_idx = if faction == Faction::Vanguard {
                self.map.dominion_home_cp()
            } else {
                self.map.vanguard_home_cp()
            };
            self.command_posts
                .get(fallback_idx)
                .map_or(Vec3::ZERO, |c| c.position)
        });
        let pref_dir =
            Vec3::new(focus.x - cp.position.x, 0.0, focus.z - cp.position.z).normalize_or_zero();
        let pos = self.safe_spawn_point_for_cp(cp_idx, pref_dir, faction, rng_seed_angle);
        let face_dir = Vec3::new(focus.x - pos.x, 0.0, focus.z - pos.z).normalize_or_zero();
        (pos, face_dir)
    }

    /// Evaluates obstacle-free, level, enemy-aware candidates around `cp_idx` (`r = 16..30m`) and
    /// guarantees zero overlap with any `StructureProp` AABB.
    #[inline(never)]
    pub fn safe_spawn_point_for_cp(
        &self,
        cp_idx: usize,
        preferred_dir: Vec3,
        faction: Faction,
        rng_seed_angle: f32,
    ) -> Vec3 {
        let Some(cp) = self
            .command_posts
            .get(cp_idx)
            .or_else(|| self.command_posts.last())
        else {
            return Vec3::ZERO;
        };
        let pref_xz = Vec2::new(preferred_dir.x, preferred_dir.z).normalize_or_zero();
        let base_angle = if pref_xz.length_squared() > 1e-4 {
            pref_xz.y.atan2(pref_xz.x)
        } else {
            rng_seed_angle
        };

        let mut best_pos: Option<Vec3> = None;
        let mut best_score = f32::NEG_INFINITY;
        let is_indoor = self.arch.is_indoor_base;
        let rings: &[f32] = if is_indoor {
            &[6.2, 9.2, 4.0]
        } else {
            &[15.5, 11.5, 8.0]
        };

        for &ring_r in rings {
            for k in 0..8 {
                let a = base_angle + (k as f32) * (TAU / 8.0) + rng_seed_angle * 0.12;
                let (sa, ca) = a.sin_cos();
                let r = if is_indoor {
                    ring_r + if k % 2 == 0 { 1.4 } else { -0.6 }
                } else {
                    ring_r + if k % 2 == 0 { 2.5 } else { -0.8 }
                };
                let x = clamp(cp.position.x + ca * r, -1080.0, 1080.0);
                let z = clamp(cp.position.z + sa * r, -1080.0, 1080.0);
                if is_indoor {
                    if self.arch.ground_floor_y(x, z).is_none() {
                        continue;
                    }
                } else if self.map.terrain_normal(x, z).y < 0.84 {
                    continue;
                }
                let cand = Vec3::new(x, self.ground_support_y(x, z), z);
                if !is_indoor && self.map.liquid_level.is_some_and(|ly| cand.y < ly + 0.8) {
                    continue;
                }
                let pad = if is_indoor { 1.05 } else { 1.6 };
                if self.overlaps_any_structure(cand, pad, 1.85) {
                    continue;
                }
                if is_indoor
                    && self
                        .starfighters
                        .iter()
                        .any(|s| s.alive && s.position.distance_squared(cand) < 64.0)
                {
                    continue;
                }

                let mut min_enemy_d = 400.0f32;
                for t in &self.troopers {
                    if t.alive
                        && !t.in_vehicle()
                        && t.faction != faction
                        && t.faction != Faction::Neutral
                    {
                        min_enemy_d = min_enemy_d.min(cand.distance(t.position));
                    }
                }
                for tank in &self.hover_tanks {
                    if tank.alive && tank.faction != faction && tank.faction != Faction::Neutral {
                        min_enemy_d = min_enemy_d.min(cand.distance(tank.position));
                    }
                }
                let score = min_enemy_d.min(120.0) + (ca * pref_xz.x + sa * pref_xz.y) * 18.0;
                if score > best_score {
                    best_score = score;
                    best_pos = Some(cand);
                }
            }
            if best_pos.is_some() {
                break;
            }
        }

        let (sb, cb) = base_angle.sin_cos();
        let fallback_r = if is_indoor { 4.2 } else { 10.5 };
        let raw = best_pos.unwrap_or_else(|| {
            let x = cp.position.x + cb * fallback_r;
            let z = cp.position.z + sb * fallback_r;
            Vec3::new(x, self.ground_support_y(x, z), z)
        });
        let mut resolved = self.resolve_structure_collision(raw, 1.2, 1.85);
        resolved.y = self.ground_support_y(resolved.x, resolved.z);
        resolved
    }

    /// Fast slab ray-vs-OBB + local-OBB architecture + exact rendered terrain crest visibility test.
    #[inline(never)]
    pub fn has_line_of_sight(&self, a: Vec3, b: Vec3) -> bool {
        let delta = b - a;
        let dist = delta.length();
        if dist < 1e-3 {
            return true;
        }
        let dir = delta / dist;

        if a.y < 320.0 || b.y < 320.0 {
            if self.arch.raycast(a, dir, dist - 0.05, false).is_some() {
                return false;
            }
            let seg_min = a.min(b);
            let seg_max = a.max(b);
            for prop in &self.structures {
                if !prop.blocks_movement || (prop.aabb.max.y - prop.aabb.min.y) < 1.1 {
                    continue;
                }
                if seg_max.x < prop.aabb.min.x
                    || seg_min.x > prop.aabb.max.x
                    || seg_max.z < prop.aabb.min.z
                    || seg_min.z > prop.aabb.max.z
                    || seg_max.y < prop.aabb.min.y
                    || seg_min.y > prop.aabb.max.y
                {
                    continue;
                }
                if let Some((t, _)) = physics::structure_obb(prop).ray_intersect(a, dir, dist)
                    && t < dist - 0.05
                {
                    return false;
                }
            }
            for obs in &self.natural_obstacles {
                let r = obs.bound_radius;
                if obs.bound_center.x + r < seg_min.x
                    || obs.bound_center.x - r > seg_max.x
                    || obs.bound_center.z + r < seg_min.z
                    || obs.bound_center.z - r > seg_max.z
                {
                    continue;
                }
                if let Some((t, _)) =
                    physics::raycast_natural_obstacle(obs, a, dir, dist - 0.05, 0.0, false)
                    && t < dist - 0.05
                {
                    return false;
                }
            }
            for col in &self.dressing.colliders {
                if !col.blocks_los {
                    continue;
                }
                let oc = col.bound_center - a;
                let proj = clamp(oc.dot(dir), 0.0, dist);
                let closest = a + dir * proj;
                let cr = col.bound_radius + 0.25;
                if closest.distance_squared(col.bound_center) > cr * cr {
                    continue;
                }
                if let Some((t, _)) = col.obb.ray_intersect(a, dir, dist - 0.05)
                    && t < dist - 0.05
                {
                    return false;
                }
            }
            for bush in &self.foliage_bushes {
                if !bush.blocks_los {
                    continue;
                }
                let ctr = Vec3::new(
                    bush.position.x,
                    bush.position.y + bush.height * 0.48,
                    bush.position.z,
                );
                let r = bush.radius * 0.82;
                let r2 = r * r;
                if a.distance_squared(ctr) > r2 && b.distance_squared(ctr) > r2 {
                    let oc = ctr - a;
                    let proj = oc.dot(dir);
                    if proj > 0.0 && proj < dist - 0.05 {
                        let closest = a + dir * proj;
                        if closest.distance_squared(ctr) < r2 {
                            return false;
                        }
                    }
                }
            }
        }

        if a.y > 2800.0 && b.y > 2800.0 {
            for ship in &self.capital_ships {
                if (ship.is_in_interior(a) || ship.is_in_interior(b))
                    && physics::raycast_cruiser_interior(
                        ship,
                        a,
                        dir,
                        (dist - 0.1).max(0.0),
                        0.0,
                        true,
                    )
                    .is_some()
                {
                    return false;
                }
            }
        }

        !(a.y < 1400.0
            && b.y < 1400.0
            && self
                .terrain
                .raycast(&self.map, a, dir, (dist - 0.1).max(0.0), -0.35)
                .is_some())
    }

    /// Swept segment impact test against all architectural walls/roofs/sills and solid structure OBBs.
    /// Returns the nearest `(hit_point, world_normal)` along segment `[a, b]`.
    #[inline(never)]
    pub fn raycast_solid_hit(&self, a: Vec3, b: Vec3) -> Option<(Vec3, Vec3)> {
        let delta = b - a;
        let dist = delta.length();
        if dist < 1e-5 {
            return None;
        }
        let dir = delta / dist;
        let mut best_t = dist;
        let mut best_n = Vec3::Y;
        let mut hit = false;

        if let Some((t, n)) = self.arch.raycast(a, dir, best_t, true) {
            best_t = t;
            best_n = n;
            hit = true;
        }
        let seg_min = a.min(b);
        let seg_max = a.max(b);
        for prop in &self.structures {
            if !prop.blocks_movement {
                continue;
            }
            if seg_max.x < prop.aabb.min.x
                || seg_min.x > prop.aabb.max.x
                || seg_max.z < prop.aabb.min.z
                || seg_min.z > prop.aabb.max.z
                || seg_max.y < prop.aabb.min.y
                || seg_min.y > prop.aabb.max.y
            {
                continue;
            }
            if let Some((t, n)) = physics::structure_obb(prop).ray_intersect(a, dir, best_t)
                && t <= best_t
            {
                best_t = t;
                best_n = n;
                hit = true;
            }
        }
        for obs in &self.natural_obstacles {
            let r = obs.bound_radius;
            if obs.bound_center.x + r < seg_min.x
                || obs.bound_center.x - r > seg_max.x
                || obs.bound_center.z + r < seg_min.z
                || obs.bound_center.z - r > seg_max.z
            {
                continue;
            }
            if let Some((t, n)) = physics::raycast_natural_obstacle(obs, a, dir, best_t, 0.0, false)
                && t <= best_t
            {
                best_t = t;
                best_n = n;
                hit = true;
            }
        }
        for col in &self.dressing.colliders {
            let oc = col.bound_center - a;
            let proj = clamp(oc.dot(dir), 0.0, best_t);
            let closest = a + dir * proj;
            let cr = col.bound_radius + 0.25;
            if closest.distance_squared(col.bound_center) > cr * cr {
                continue;
            }
            if let Some((t, n)) = col.obb.ray_intersect(a, dir, best_t)
                && t <= best_t
            {
                best_t = t;
                best_n = n;
                hit = true;
            }
        }
        hit.then_some((a + dir * best_t, best_n))
    }

    /// Spring-arm camera occlusion pullback fraction in `[0.12..1.0]` from `pivot` to `desired_eye`.
    #[inline]
    pub fn raycast_camera_fraction(&self, pivot: Vec3, desired_eye: Vec3) -> f32 {
        physics::raycast_camera_fraction(self, pivot, desired_eye)
    }

    /// Lowest architectural or Capital Cruiser interior ceiling underside directly above `pos`.
    #[inline]
    pub fn ceiling_limit_y(&self, pos: Vec3, radius: f32) -> Option<f32> {
        if pos.y > 2800.0 {
            for ship in &self.capital_ships {
                if let Some(ceil_y) = ship.interior_ceiling_world_y(pos) {
                    return Some(ceil_y);
                }
            }
            return None;
        }
        self.arch.ceiling_limit_y(pos, radius)
    }

    /// Exact rendered-mesh ground elevation including sloped landing pad decks (`+0.80m`)
    /// and single-level interior floors.
    pub fn ground_support_y(&self, x: f32, z: f32) -> f32 {
        let mut h = self.terrain.height(&self.map, x, z);
        if let Some(pad_y) = physics::landing_pad_support_y(self, x, z) {
            h = h.max(pad_y);
        }
        if let Some(floor_y) = self.arch.ground_floor_y(x, z) {
            h = h.max(floor_y);
        }
        h
    }

    /// Returns `(support_y, Option<cruiser_index>)` supporting an infantry unit at `pos`.
    pub fn support_surface_y(&self, pos: Vec3) -> (f32, Option<usize>) {
        if pos.y > 2800.0 {
            for (idx, ship) in self.capital_ships.iter().enumerate() {
                if let Some(deck_y) = ship.interior_deck_world_y(pos) {
                    return (deck_y, Some(idx));
                }
            }
        }
        (self.ground_support_y(pos.x, pos.z), None)
    }

    /// Resolves static capsule overlap against fortifications (exact OBBs) and indoor architecture.
    #[inline]
    pub fn resolve_structure_collision(&self, pos: Vec3, radius: f32, height: f32) -> Vec3 {
        physics::resolve_static_capsule(self, pos, radius, height)
    }

    /// Finds the highest-priority boardable starfighter for a player on foot:
    /// 1. Any empty (`Parked`) ship within 22 m (friendly/neutral board or enemy hijack).
    /// 2. Any nearby allied AI ship within 35 m, or aimed within 75 m (`dot >= 0.94`).
    /// 3. Remote transfer to nearest allied AI ship while on a friendly pad or in a friendly hangar.
    ///
    /// Strictly NEVER matches an occupied (`Ai`) enemy starfighter.
    #[inline(never)]
    pub fn find_boarding_candidate(
        &self,
        pos: Vec3,
        aim_dir: Vec3,
        faction: Faction,
    ) -> Option<BoardingCandidate> {
        // Priority 1: Nearest empty (parked) ship within 22 m (33 m hijack for Infiltrator!)
        let hijack_mul = if self
            .troopers
            .first()
            .is_some_and(|p| p.class == InfantryClass::Infiltrator)
        {
            1.5
        } else {
            1.0
        };
        let mut best_parked: Option<(usize, f32, BoardingKind)> = None;
        for (idx, ship) in self.starfighters.iter().enumerate() {
            if !ship.alive || ship.pilot != PilotKind::Parked {
                continue;
            }
            let is_enemy = ship.faction != faction && ship.faction != Faction::Neutral;
            let max_d = if is_enemy { 22.0 * hijack_mul } else { 22.0 };
            let d = ship.position.distance(pos);
            if d <= max_d && best_parked.is_none_or(|(_, bd, _)| d < bd) {
                let kind = if is_enemy {
                    BoardingKind::HijackEnemy
                } else {
                    BoardingKind::BoardParked
                };
                best_parked = Some((idx, d, kind));
            }
        }
        if let Some((ship_idx, _, kind)) = best_parked {
            return Some(BoardingCandidate { ship_idx, kind });
        }

        // Priority 2: Nearby allied AI-piloted ship (<= 35 m or aimed <= 75 m with dot >= 0.94)
        let eye = pos + Vec3::new(0.0, 1.62, 0.0);
        let mut best_allied: Option<(usize, f32)> = None;
        let mut nearest_allied_any: Option<(usize, f32)> = None;
        for (idx, ship) in self.starfighters.iter().enumerate() {
            if !ship.alive || ship.pilot != PilotKind::Ai || ship.faction != faction {
                continue;
            }
            let d = ship.position.distance(pos);
            if nearest_allied_any.is_none_or(|(_, bd)| d < bd) {
                nearest_allied_any = Some((idx, d));
            }
            let aimed_in_range = d <= 75.0
                && d > 1e-3
                && aim_dir.dot((ship.position - eye).normalize_or_zero()) >= 0.94;
            if (d <= 35.0 || aimed_in_range) && best_allied.is_none_or(|(_, bd)| d < bd) {
                best_allied = Some((idx, d));
            }
        }
        if let Some((ship_idx, _)) = best_allied {
            return Some(BoardingCandidate {
                ship_idx,
                kind: BoardingKind::CommandAlliedAi,
            });
        }

        // Priority 3: Empty friendly Landing Pad or friendly Capital Cruiser hangar -> transfer to allied AI ship
        let on_friendly_pad = self.landing_pads.iter().any(|pad| {
            self.command_posts[pad.spec.owner_cp].owner == faction
                && pos.distance(pad.position) <= pad.spec.radius + 4.0
        });
        let in_friendly_hangar = self
            .cruiser_hangar_containing(pos)
            .is_some_and(|ci| self.capital_ships[ci].faction == faction)
            || self
                .arch
                .indoor_hangar_containing(pos)
                .and_then(|bi| self.arch.hangar_bays[bi])
                .is_some_and(|bay| bay.faction == faction);
        if on_friendly_pad || in_friendly_hangar {
            return nearest_allied_any.map(|(ship_idx, _)| BoardingCandidate {
                ship_idx,
                kind: BoardingKind::TransferAlliedAi,
            });
        }
        None
    }

    /// Returns `Some(cruiser_idx)` if `world_pos` is inside any cruiser's open hangar bay.
    pub fn cruiser_hangar_containing(&self, world_pos: Vec3) -> Option<usize> {
        if world_pos.y < 2900.0 {
            return None;
        }
        for (idx, ship) in self.capital_ships.iter().enumerate() {
            if ship.is_in_hangar(world_pos) {
                return Some(idx);
            }
        }
        None
    }

    #[inline(never)]
    pub fn spawn_explosion(
        &mut self,
        position: Vec3,
        max_radius: f32,
        color: [f32; 4],
        duration: f32,
    ) {
        push_explosion(
            &mut self.explosions,
            &position,
            max_radius,
            &color,
            duration,
        );
    }

    #[inline(never)]
    pub fn spawn_projectile(&mut self, proj: Projectile) {
        if self.projectiles.len() >= 220 {
            self.projectiles.remove(0);
        }
        self.projectiles.push(proj);
    }

    /// Finds the highest-priority boardable Hover Tank for a player on foot:
    /// 1. Any empty (`Parked`) Hover Tank within 14 m (friendly/neutral board or enemy hijack).
    /// 2. Any allied AI-piloted Hover Tank within 18 m.
    ///
    /// Strictly NEVER matches an occupied (`Ai`) enemy Hover Tank.
    #[inline(never)]
    pub fn find_tank_boarding_candidate(
        &self,
        pos: Vec3,
        faction: Faction,
    ) -> Option<TankBoardingCandidate> {
        let hijack_mul = if self
            .troopers
            .first()
            .is_some_and(|p| p.class == InfantryClass::Infiltrator)
        {
            1.5
        } else {
            1.0
        };
        let mut best_parked: Option<(usize, f32, BoardingKind)> = None;
        let mut best_allied: Option<(usize, f32)> = None;
        for (idx, tank) in self.hover_tanks.iter().enumerate() {
            if !tank.alive || tank.pilot == PilotKind::Player {
                continue;
            }
            let d = tank.position.distance(pos);
            match tank.pilot {
                PilotKind::Parked => {
                    let is_enemy = tank.faction != faction && tank.faction != Faction::Neutral;
                    let max_d = if is_enemy { 14.0 * hijack_mul } else { 14.0 };
                    if d <= max_d && best_parked.is_none_or(|(_, bd, _)| d < bd) {
                        let kind = if is_enemy {
                            BoardingKind::HijackEnemy
                        } else {
                            BoardingKind::BoardParked
                        };
                        best_parked = Some((idx, d, kind));
                    }
                }
                PilotKind::Ai
                    if tank.faction == faction
                        && d <= 18.0
                        && best_allied.is_none_or(|(_, bd)| d < bd) =>
                {
                    best_allied = Some((idx, d));
                }
                _ => {}
            }
        }
        if let Some((tank_idx, _, kind)) = best_parked {
            return Some(TankBoardingCandidate { tank_idx, kind });
        }
        best_allied.map(|(tank_idx, _)| TankBoardingCandidate {
            tank_idx,
            kind: BoardingKind::CommandAlliedAi,
        })
    }

    pub fn fighter_by_id(&self, id: u32) -> Option<&Starfighter> {
        self.starfighters.iter().find(|s| s.id == id)
    }

    pub fn fighter_by_id_mut(&mut self, id: u32) -> Option<&mut Starfighter> {
        self.starfighters.iter_mut().find(|s| s.id == id)
    }

    pub fn tank_by_id(&self, id: u32) -> Option<&HoverTank> {
        self.hover_tanks.iter().find(|t| t.id == id)
    }

    pub fn tank_by_id_mut(&mut self, id: u32) -> Option<&mut HoverTank> {
        self.hover_tanks.iter_mut().find(|t| t.id == id)
    }

    pub fn player(&self) -> &Trooper {
        &self.troopers[0]
    }

    pub fn player_mut(&mut self) -> &mut Trooper {
        &mut self.troopers[0]
    }

    /// Returns a bitmask describing every world obstacle/lane blocking placement of a disc
    /// of horizontal `radius` at `pos` (`CLEAR_OK == 0` means completely clear).
    /// Covers outpost compounds, buildings, exterior doorways & blast doors, static cover,
    /// CP capture rings, landing pads + takeoff corridors, hover-tank lanes, main corridors,
    /// spawn/nav waypoints, and liquids.
    #[inline]
    pub fn placement_clearance_flags(&self, pos: Vec3, radius: f32) -> u8 {
        world_placement_clearance_flags(&self.map, &self.arch, &self.structures, pos, radius)
    }

    /// Sibling clearance API (`ground-cover-eng` & `dressing-eng`): returns `true` iff placing
    /// an object of horizontal `radius` at `pos` is clear of all compounds, doorways, cover
    /// pieces, CP rings, landing pads + takeoff corridors, hover-tank lanes, spawns, and liquids.
    #[inline]
    pub fn is_placement_clear(&self, pos: Vec3, radius: f32) -> bool {
        self.placement_clearance_flags(pos, radius) == CLEAR_OK
    }
}

/// Clearance bitmask constants returned by `World::placement_clearance_flags` and
/// `world_placement_clearance_flags`.
pub const CLEAR_OK: u8 = 0;
pub const BLOCK_COMPOUND_OR_BUILDING: u8 = 1 << 0;
pub const BLOCK_DOORWAY: u8 = 1 << 1;
pub const BLOCK_COVER_OR_STRUCTURE: u8 = 1 << 2;
pub const BLOCK_CP_RING: u8 = 1 << 3;
pub const BLOCK_LANDING_PAD: u8 = 1 << 4;
pub const BLOCK_TANK_LANE: u8 = 1 << 5;
pub const BLOCK_SPAWN_OR_NAV: u8 = 1 << 6;
pub const BLOCK_LIQUID: u8 = 1 << 7;

/// Unified placement clearance bitmask callable both on `&World` and during `World::from_map`
/// construction (e.g. `dressing-eng`'s `src/world/dressing.rs` or `foliage.rs`).
#[inline(never)]
pub fn world_placement_clearance_flags(
    map: &MapSpec,
    arch: &ArchitectureWorld,
    structures: &[StructureProp],
    pos: Vec3,
    radius: f32,
) -> u8 {
    let mut flags = CLEAR_OK;
    let r = radius.max(0.0);
    let x = pos.x;
    let z = pos.z;
    let p = Vec2::new(x, z);

    // 1. Outpost compounds & all architectural building footprints
    if arch.is_indoor_base || arch.overlaps_footprint(x, z, r + 3.0) || arch.is_in_floorplan(pos) {
        flags |= BLOCK_COMPOUND_OR_BUILDING;
    }

    // 2. Compound exterior doorways & timed BlastDoor aprons
    let door_r = r + 5.5;
    for op in &arch.outposts {
        if op
            .exterior_doors
            .iter()
            .any(|dp| (x - dp.x).hypot(z - dp.z) < door_r)
        {
            flags |= BLOCK_DOORWAY;
            break;
        }
    }
    if (flags & BLOCK_DOORWAY) == 0
        && arch
            .blast_doors
            .iter()
            .any(|d| (x - d.center.x).hypot(z - d.center.z) < door_r)
    {
        flags |= BLOCK_DOORWAY;
    }

    // 3. Static cover pieces, fortifications, ramps & boulders
    let s_pad = r + 1.5;
    for prop in structures {
        if x >= prop.aabb.min.x - s_pad
            && x <= prop.aabb.max.x + s_pad
            && z >= prop.aabb.min.z - s_pad
            && z <= prop.aabb.max.z + s_pad
        {
            flags |= BLOCK_COVER_OR_STRUCTURE;
            break;
        }
    }

    // 4. Command Post capture/plinth rings (`>= 18m + r`)
    for cp in map.cps() {
        let min_d = 18.0 + r;
        let dx = x - cp.x;
        let dz = z - cp.z;
        if dx * dx + dz * dz < min_d * min_d {
            flags |= BLOCK_CP_RING;
            break;
        }
    }

    // 5. Starfighter Landing Pads + forward takeoff runway corridors
    for pad in &map.landing_pads {
        let dx = x - pad.x;
        let dz = z - pad.z;
        if dx.hypot(dz) < pad.radius + 8.0 + r {
            flags |= BLOCK_LANDING_PAD;
            break;
        }
        let (sy, cy) = pad.yaw.sin_cos();
        let fwd = Vec2::new(-sy, -cy);
        let right = Vec2::new(-fwd.y, fwd.x);
        let rel = Vec2::new(dx, dz);
        let along = rel.dot(fwd);
        let lat = rel.dot(right).abs();
        if (-10.0..=66.0).contains(&along) && lat <= 16.5 + r {
            flags |= BLOCK_LANDING_PAD;
            break;
        }
    }

    // 6. Hover-tank patrol lanes & primary assault corridor centerlines
    'tank_check: for lane in &map.tank_lanes {
        for k in 0..lane.len() {
            let a = lane[k];
            let b = lane[(k + 1) % lane.len()];
            let ab = b - a;
            let len_sq = ab.length_squared().max(1.0);
            let t = clamp((p - a).dot(ab) / len_sq, 0.0, 1.0);
            if (p - (a + ab * t)).length() < 9.0 + r {
                flags |= BLOCK_TANK_LANE;
                break 'tank_check;
            }
        }
    }
    if (flags & BLOCK_TANK_LANE) == 0 {
        for (ci, c) in map.corridors().iter().enumerate() {
            let ab = c.b - c.a;
            let len_sq = ab.length_squared().max(1.0);
            let t = clamp((p - c.a).dot(ab) / len_sq, 0.0, 1.0);
            let min_c = if ci < 2 { 9.5 + r } else { 5.0 + r };
            if (p - (c.a + ab * t)).length() < min_c {
                flags |= BLOCK_TANK_LANE;
                break;
            }
        }
    }

    // 7. NavGraph waypoints / spawn rings
    let nav_r2 = (4.0 + r).powi(2);
    for nd in &arch.nav.nodes {
        let dx = x - nd.pos.x;
        let dz = z - nd.pos.z;
        if dx * dx + dz * dz < nav_r2 {
            flags |= BLOCK_SPAWN_OR_NAV;
            break;
        }
    }

    // 8. Liquid beds
    let gy = map.terrain_height(x, z);
    if map.liquid_level.is_some_and(|ly| gy < ly + 0.6) {
        flags |= BLOCK_LIQUID;
    }

    flags
}

/// Convenience wrapper over `world_placement_clearance_flags(...) == CLEAR_OK`.
#[inline]
pub fn is_world_placement_clear(
    map: &MapSpec,
    arch: &ArchitectureWorld,
    structures: &[StructureProp],
    pos: Vec3,
    radius: f32,
) -> bool {
    world_placement_clearance_flags(map, arch, structures, pos, radius) == CLEAR_OK
}

/// Shared compact explosion pusher usable directly on `&mut world.explosions` for disjoint borrows.
#[inline(never)]
pub fn push_explosion(
    explosions: &mut Vec<Explosion>,
    pos: &Vec3,
    max_radius: f32,
    color: &[f32; 4],
    duration: f32,
) {
    if explosions.len() >= 48 {
        explosions.remove(0);
    }
    explosions.push(Explosion {
        position: *pos,
        age: 0.0,
        duration,
        max_radius,
        color: *color,
        light_intensity: clamp(max_radius * 0.45, 4.0, 26.0),
    });
}

// Structure kinds: 0 = Bunker, 1 = Tower, 2 = Barricade.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn push_struct(
    map: &MapSpec,
    arch: &ArchitectureWorld,
    out: &mut Vec<StructureProp>,
    kind: u8,
    x: f32,
    z: f32,
    yaw: f32,
    tint: &[f32; 4],
) {
    // Reject placements colliding with any landing pad apron, inner CP plinth, or walk-in building
    let pad_margin = if kind == 2 { 5.0 } else { 10.0 };
    let arch_margin = match kind {
        0 => 8.5,
        1 => 5.5,
        _ => 3.5,
    };
    if arch.overlaps_footprint(x, z, arch_margin) {
        return;
    }
    for pad in &map.landing_pads {
        let d = ((x - pad.x).powi(2) + (z - pad.z).powi(2)).sqrt();
        if d < pad.radius + pad_margin {
            return;
        }
    }
    for cp in map.cps() {
        let d = ((x - cp.x).powi(2) + (z - cp.z).powi(2)).sqrt();
        if d < 15.0 {
            return;
        }
    }
    if map.terrain_normal(x, z).y < 0.84 {
        return;
    }

    let y = map.terrain_height(x, z);
    if map.liquid_level.is_some_and(|ly| y < ly + 1.5) {
        return;
    }
    let (s, c) = yaw.sin_cos();
    let (ca, sa) = (c.abs(), s.abs());
    let (mesh, y_off, scale, half, aabb_y, material) = match kind {
        0 => (
            MeshId::Bunker,
            0.0,
            Vec3::ONE,
            Vec3::new(ca * 7.6 + sa * 5.6, 2.8, sa * 7.6 + ca * 5.6),
            2.7,
            [0.32, 0.58, 0.0, 2.0],
        ),
        1 => (
            MeshId::Tower,
            0.0,
            Vec3::ONE,
            Vec3::new(4.2, 13.0, 4.2),
            13.0,
            [0.46, 0.44, 0.0, 2.0],
        ),
        _ => (
            MeshId::Cube,
            0.65,
            Vec3::new(5.6, 1.35, 1.25),
            Vec3::new(ca * 2.8 + sa * 0.65, 0.7, sa * 2.8 + ca * 0.65),
            0.0,
            [0.35, 0.56, 0.0, 2.0],
        ),
    };
    let pos = Vec3::new(x, y + y_off, z);
    let aabb = Aabb::from_center_half_extents(pos + Vec3::new(0.0, aabb_y, 0.0), half);
    if out.iter().any(|p| p.aabb.intersects(aabb)) {
        return;
    }
    out.push(StructureProp {
        mesh,
        position: pos,
        rotation: Quat::from_rotation_y(yaw),
        scale,
        color: *tint,
        material,
        aabb,
        blocks_movement: true,
    });
}

#[inline(never)]
fn build_fortifications(
    map: &MapSpec,
    command_posts: &[CommandPostState],
    arch: &ArchitectureWorld,
    rng: &mut Rng,
) -> Vec<StructureProp> {
    type FortEntry = (u8, f32, f32, f32);
    // Skip old BASE bunker at `(0, -38)` (placed too close to plateau rim) and instead place
    // >= 2 solid `MeshId::Bunker`s on flat open halos (`±14 m` clear!) so AI tanks & troops flank cleanly
    const CITADEL: [FortEntry; 2] = [(1, -48.0, 0.0, 0.0), (1, 48.0, 0.0, PI)];
    const BASE: [FortEntry; 2] = [(1, -46.0, 6.0, 0.0), (1, 46.0, 6.0, 0.0)];
    const FLANK: [FortEntry; 1] = [(1, -32.0, 0.0, 0.0)];
    const PERIM_ANGLES: [f32; 4] = [0.65, -0.65, 2.25, -2.25];

    let mut props = Vec::with_capacity(160);
    let van_id = map.vanguard_home_cp();
    let dom_id = map.dominion_home_cp();
    let center_id = map.center_cp_idx();
    let cp2 = command_posts
        .get(center_id)
        .map_or(Vec3::ZERO, |c| c.position);
    let axis_yaw = map.axis_yaw;
    let rot_offset = |ox: f32, oz: f32, yaw: f32| -> (f32, f32) {
        let (s, c) = yaw.sin_cos();
        (ox * c + oz * s, -ox * s + oz * c)
    };

    let is_outdoor = map.building_density == crate::terrain_math::BuildingDensity::Outdoor;
    // Emit CP perimeter waist-high barricades FIRST (so low barricades anchor every CP edge cleanly)
    for cp in command_posts {
        let tint = match cp.owner {
            Faction::Vanguard => [0.76, 0.82, 0.90, 1.0],
            Faction::Dominion => [0.68, 0.62, 0.64, 1.0],
            Faction::Neutral => [0.80, 0.76, 0.70, 1.0],
        };
        let (cx, cz) = (cp.position.x, cp.position.z);
        let to_c = Vec2::new(cp2.x - cx, cp2.z - cz).normalize_or_zero();
        // Place crisp flank barricades around open CP plazas (kept off `-Z` axis so CP lanes stay open)
        if is_outdoor {
            if cp.spec.id == center_id {
                for k in 0..4 {
                    let a = (k as f32) * (TAU / 4.0) + 0.55 + axis_yaw;
                    let (sa, ca) = a.sin_cos();
                    push_struct(
                        map,
                        arch,
                        &mut props,
                        2,
                        cx + ca * 19.5,
                        cz + sa * 19.5,
                        -a + PI * 0.5,
                        &tint,
                    );
                }
            } else {
                let base_a = to_c.y.atan2(to_c.x);
                for &da in &PERIM_ANGLES {
                    let a = base_a + da;
                    let (sa, ca) = a.sin_cos();
                    push_struct(
                        map,
                        arch,
                        &mut props,
                        2,
                        cx + ca * 19.5,
                        cz + sa * 19.5,
                        -a + PI * 0.5,
                        &tint,
                    );
                }
            }
        } else {
            // Mixed: CP already has an enterable compound; add 2 clean lateral wing barricades
            // strictly off the north/south `|x - cx| < 5` line
            for &sx in &[-1.0f32, 1.0] {
                let bx = cx + sx * 17.5;
                let bz = cz + 5.5 * sx;
                push_struct(map, arch, &mut props, 2, bx, bz, 0.25 * sx, &tint);
            }
        }
        if !is_outdoor {
            let (layout, frame_yaw, yaw_base): (&[FortEntry], f32, f32) = if cp.spec.id == center_id
            {
                (&CITADEL, axis_yaw, axis_yaw)
            } else if cp.spec.id == van_id || cp.spec.id == dom_id {
                let fwd_yaw = (-to_c.x).atan2(-to_c.y);
                (&BASE, fwd_yaw + PI, fwd_yaw)
            } else {
                (&FLANK, (-to_c.y).atan2(to_c.x), (-to_c.x).atan2(-to_c.y))
            };
            for &(k, ox, oz, dyaw) in layout {
                let (rx, rz) = rot_offset(ox, oz, frame_yaw);
                push_struct(
                    map,
                    arch,
                    &mut props,
                    k,
                    cx + rx,
                    cz + rz,
                    yaw_base + dyaw,
                    &tint,
                );
            }
        }
    }

    // Emit walkable sloped exterior rooftop ramps + solid under-ramp masonry buttress
    // (eliminating any acute underside wedge trap so AI slides cleanly around the ramp sides!)
    for ramp in &arch.outpost_ramps {
        let slope_vec = Vec3::new(
            ramp.up_dir.x * ramp.run,
            ramp.rise,
            ramp.up_dir.y * ramp.run,
        );
        let slope_len = slope_vec.length().max(1.0);
        let rot = Quat::looking_to(slope_vec / slope_len, Vec3::Y);
        let thick = 0.48f32;
        let top_mid = ramp.foot_pos + slope_vec * 0.5;
        let center = top_mid - rot.up() * (thick * 0.5);
        let scale = Vec3::new(ramp.width, thick, slope_len);
        let obb = crate::physics::Obb::from_center_half(center, scale * 0.5, rot);
        props.push(StructureProp {
            mesh: MeshId::Cube,
            position: center,
            rotation: rot,
            scale,
            color: ramp.color,
            material: [0.54, 0.36, 0.0, 14.0],
            aabb: obb.world_aabb(),
            blocks_movement: true,
        });
        // Two-step solid masonry foundation tucked strictly BENEATH the sloped ramp slab
        // (lower step `t = 0.26..0.60`, upper step `t = 0.60..0.98`): closes every crawl-under
        // wedge trap so AI slides cleanly around ramp sides while keeping the walkable deck flush!
        let yaw = (-ramp.up_dir.x).atan2(-ramp.up_dir.y);
        let b_rot = Quat::from_rotation_y(yaw);
        let b_bot = ramp.foot_pos.y - 1.6;
        for &(t0, t1) in &[(0.26f32, 0.60f32), (0.60f32, 0.98f32)] {
            let b_top = ramp.foot_pos.y + (ramp.rise * t0 - 0.36).max(0.35);
            let b_h = (b_top - b_bot).max(0.9);
            let t_mid = (t0 + t1) * 0.5;
            let b_len = ramp.run * (t1 - t0);
            let b_mid = Vec3::new(
                ramp.foot_pos.x + ramp.up_dir.x * (ramp.run * t_mid),
                (b_top + b_bot) * 0.5,
                ramp.foot_pos.z + ramp.up_dir.y * (ramp.run * t_mid),
            );
            let b_scale = Vec3::new((ramp.width - 0.16).max(1.8), b_h, b_len);
            let b_obb = crate::physics::Obb::from_center_half(b_mid, b_scale * 0.5, b_rot);
            props.push(StructureProp {
                mesh: MeshId::Cube,
                position: b_mid,
                rotation: b_rot,
                scale: b_scale,
                color: ramp.color,
                material: [0.34, 0.56, 0.0, 2.0],
                aabb: b_obb.world_aabb(),
                blocks_movement: true,
            });
        }
    }

    // Guarantee >= 2 solid perimeter `MeshId::Bunker` + watchtowers on wide open flat meadows
    // (clear of compounds by >= 22 m so both infantry & hover tanks steer cleanly around them!)
    let mut bunker_count = props.iter().filter(|p| p.mesh == MeshId::Bunker).count();
    let mut tower_count = props.iter().filter(|p| p.mesh == MeshId::Tower).count();
    if bunker_count < 2 || tower_count < 2 {
        for &strict_bunker in &[true, false] {
            if bunker_count >= 2 && tower_count >= 2 {
                break;
            }
            for cp in command_posts {
                let tint = match cp.owner {
                    Faction::Vanguard => [0.76, 0.82, 0.90, 1.0],
                    Faction::Dominion => [0.68, 0.62, 0.64, 1.0],
                    Faction::Neutral => [0.80, 0.76, 0.70, 1.0],
                };
                let (cx, cz) = (cp.position.x, cp.position.z);
                let to_c = Vec2::new(cp2.x - cx, cp2.z - cz).normalize_or_zero();
                let base_ang = to_c.y.atan2(to_c.x);
                for k in 0..8usize {
                    if bunker_count >= 2 && tower_count >= 2 {
                        break;
                    }
                    let a = base_ang + (k as f32) * (TAU / 8.0) + 0.55;
                    let (sa, ca) = a.sin_cos();
                    for &dist in &[42.0f32, 52.0, 34.0] {
                        let bx = cx + ca * dist;
                        let bz = cz + sa * dist;
                        let kind = if bunker_count < 2 { 0u8 } else { 1u8 };
                        if kind == 0 {
                            let halo_r = if strict_bunker { 20.0f32 } else { 11.0 };
                            let arch_r = if strict_bunker { 24.0f32 } else { 16.0 };
                            let flat_halo = [
                                (-12.0f32, 0.0f32),
                                (12.0, 0.0),
                                (0.0, -12.0),
                                (0.0, 12.0),
                                (-halo_r, 0.0),
                                (halo_r, 0.0),
                                (0.0, -halo_r),
                                (0.0, halo_r),
                            ]
                            .iter()
                            .all(|&(dx, dz)| map.terrain_normal(bx + dx, bz + dz).y >= 0.86);
                            let clear_props = props.iter().all(|p| {
                                let c = (p.aabb.min + p.aabb.max) * 0.5;
                                (bx - c.x).hypot(bz - c.z) >= 22.0
                            });
                            if !flat_halo
                                || !clear_props
                                || map.terrain_normal(bx, bz).y < 0.90
                                || arch.overlaps_footprint(bx, bz, arch_r)
                            {
                                continue;
                            }
                        }
                        // Keep strictly outside hover tank lane segments & main corridor centerlines
                        let bp = Vec2::new(bx, bz);
                        let clear_tank = map.tank_lanes.iter().all(|lane| {
                            (0..lane.len()).all(|li| {
                                let la = lane[li];
                                let lb = lane[(li + 1) % lane.len()];
                                let ab = lb - la;
                                let t = clamp(
                                    (bp - la).dot(ab) / ab.length_squared().max(1.0),
                                    0.0,
                                    1.0,
                                );
                                (bp - (la + ab * t)).length() >= 16.0
                            })
                        }) && map.min_corridor_dist(bx, bz) >= 15.0;
                        if !clear_tank {
                            continue;
                        }
                        let before = props.len();
                        push_struct(map, arch, &mut props, kind, bx, bz, -a + PI * 0.5, &tint);
                        if props.len() > before {
                            if kind == 0 {
                                bunker_count += 1;
                            } else {
                                tower_count += 1;
                            }
                            break;
                        }
                    }
                }
            }
        }
    }
    if bunker_count < 2 {
        let tint = [0.76, 0.74, 0.70, 1.0];
        let ext = 180.0 * map.map_size.outdoor_scale();
        for ix in -6..=6i32 {
            for iz in -6..=6i32 {
                if bunker_count >= 2 {
                    break;
                }
                let bx = (ix as f32) * (ext / 6.0);
                let bz = (iz as f32) * (ext / 6.0);
                let flat_halo = [(-14.0f32, 0.0f32), (14.0, 0.0), (0.0, -14.0), (0.0, 14.0)]
                    .iter()
                    .all(|&(dx, dz)| map.terrain_normal(bx + dx, bz + dz).y >= 0.86);
                let bp = Vec2::new(bx, bz);
                let clear_tank = map.tank_lanes.iter().all(|lane| {
                    (0..lane.len()).all(|li| {
                        let la = lane[li];
                        let lb = lane[(li + 1) % lane.len()];
                        let ab = lb - la;
                        let t = clamp((bp - la).dot(ab) / ab.length_squared().max(1.0), 0.0, 1.0);
                        (bp - (la + ab * t)).length() >= 16.0
                    })
                }) && map.min_corridor_dist(bx, bz) >= 15.0;
                if flat_halo && clear_tank && !arch.overlaps_footprint(bx, bz, 20.0) {
                    let before = props.len();
                    push_struct(map, arch, &mut props, 0, bx, bz, 0.0, &tint);
                    if props.len() > before {
                        bunker_count += 1;
                    }
                }
            }
        }
    }

    // Guarantee 3 standalone open-meadow `MeshId::Asteroid` boulders BEFORE corridor cover is
    // placed so cover respects their wide steering halo and every biome has tactile rock landmarks!
    // On VolcanicAsh, place only 1 near corridor shoulders so rare flat volcanic groves stay open.
    {
        let bdef = map.biome.def();
        let rock_col = [bdef.boulder[0], bdef.boulder[1], bdef.boulder[2], 1.0];
        let target_boulders = if map.biome == crate::terrain_math::BiomeId::VolcanicAsh {
            1usize
        } else {
            3usize
        };
        let mut boulder_n = 0usize;
        let ext = 165.0 * map.map_size.outdoor_scale();
        for &strict_rock in &[true, false] {
            if boulder_n >= target_boulders {
                break;
            }
            for ix in -7..=7i32 {
                for iz in -7..=7i32 {
                    if boulder_n >= target_boulders {
                        break;
                    }
                    let bx = (ix as f32) * (ext / 7.0) + ((iz * 5) as f32).sin() * 6.0;
                    let bz = (iz as f32) * (ext / 7.0) + ((ix * 7) as f32).cos() * 6.0;
                    if bx.hypot(bz) > ext * 1.05 {
                        continue;
                    }
                    let cd = map.min_corridor_dist(bx, bz);
                    if cd < 14.0 || (strict_rock && cd > 46.0) {
                        continue;
                    }
                    let ny0 = map.terrain_normal(bx, bz).y;
                    if ny0 < if strict_rock { 0.90 } else { 0.85 } {
                        continue;
                    }
                    let hr1 = if strict_rock { 18.0f32 } else { 10.0 };
                    let hr2 = if strict_rock { 28.0f32 } else { 14.0 };
                    let flat_halo = [
                        (-10.0f32, 0.0f32),
                        (10.0, 0.0),
                        (0.0, -10.0),
                        (0.0, 10.0),
                        (-hr1, 0.0),
                        (hr1, 0.0),
                        (0.0, -hr1),
                        (0.0, hr1),
                        (-hr2, 0.0),
                        (hr2, 0.0),
                        (0.0, -hr2),
                        (0.0, hr2),
                    ]
                    .iter()
                    .all(|&(dx, dz)| map.terrain_normal(bx + dx, bz + dz).y >= 0.85);
                    if !flat_halo {
                        continue;
                    }
                    let by = map.terrain_height(bx, bz);
                    if map.liquid_level.is_some_and(|ly| by < ly + 1.5) {
                        continue;
                    }
                    if arch.overlaps_footprint(bx, bz, if strict_rock { 26.0 } else { 14.0 }) {
                        continue;
                    }
                    let clear_cps = map
                        .cps()
                        .iter()
                        .all(|cp| (bx - cp.x).hypot(bz - cp.z) >= 28.0);
                    let clear_pads = map
                        .landing_pads
                        .iter()
                        .all(|p| (bx - p.x).hypot(bz - p.z) >= p.radius + 14.0);
                    let bp = Vec2::new(bx, bz);
                    let clear_tanks = map.tank_lanes.iter().all(|lane| {
                        (0..lane.len()).all(|li| {
                            let la = lane[li];
                            let lb = lane[(li + 1) % lane.len()];
                            let ab = lb - la;
                            let t =
                                clamp((bp - la).dot(ab) / ab.length_squared().max(1.0), 0.0, 1.0);
                            (bp - (la + ab * t)).length() >= 16.0
                        })
                    });
                    let clear_props = props.iter().all(|p| {
                        let c = (p.aabb.min + p.aabb.max) * 0.5;
                        (bx - c.x).hypot(bz - c.z) >= 24.0
                    });
                    if !clear_cps || !clear_pads || !clear_tanks || !clear_props {
                        continue;
                    }
                    let scale = Vec3::new(4.4, 3.3, 4.0);
                    let pos = Vec3::new(bx, by + scale.y * 0.38, bz);
                    let rot = Quat::from_euler_yxz((boulder_n as f32) * 1.15, 0.10, -0.08);
                    let aabb = Aabb::from_center_half_extents(pos, scale * 0.68);
                    props.push(StructureProp {
                        mesh: MeshId::Asteroid,
                        position: pos,
                        rotation: rot,
                        scale,
                        color: rock_col,
                        material: [0.06, 0.88, 0.0, 13.0],
                        aabb,
                        blocks_movement: true,
                    });
                    boulder_n += 1;
                }
            }
        }
    }

    // PRD 043: Dense corridor-shoulder corners, trench revetments, berms, ruins, containers & rock clusters
    cover::populate_tactical_cover(map, arch, &mut props, rng);

    props
}

#[inline(never)]
fn build_cloud_deck(map: &MapSpec, rng: &mut Rng) -> Vec<CloudBank> {
    let min_y = map.orbital.cloud_min_y;
    let max_y = map.orbital.cloud_max_y;
    let span = (max_y - min_y).max(200.0);
    let rgb = map.biome.def().cloud_color;
    let mut clouds = Vec::with_capacity(78);

    for ring in 0..2 {
        let count = if ring == 0 { 18 } else { 58 };
        let (y_lo, y_hi) = if ring == 0 {
            (min_y + span * 0.22, min_y + span * 0.78)
        } else {
            (min_y + 45.0, max_y - 45.0)
        };
        for i in 0..count {
            let fi = i as f32;
            let (a, r, sx_hi, sy_hi) = if ring == 0 {
                (
                    fi * (TAU / 18.0) + rng.range_f32(-0.1, 0.1),
                    rng.range_f32(230.0, 620.0),
                    230.0,
                    78.0,
                )
            } else {
                (
                    fi * 2.399_963 + rng.range_f32(-0.15, 0.15),
                    640.0 + ((fi + 0.5) / 58.0).sqrt() * 2650.0,
                    320.0,
                    90.0,
                )
            };
            let y = rng.range_f32(y_lo, y_hi);
            let scale = Vec3::new(
                rng.range_f32(135.0, sx_hi),
                rng.range_f32(46.0, sy_hi),
                rng.range_f32(135.0, sx_hi),
            );
            let drift_vel = Vec3::new(rng.range_f32(2.0, 6.2), 0.0, rng.range_f32(-1.8, 2.2));
            let alpha = rng.range_f32(0.70, 0.86);
            clouds.push(CloudBank {
                position: Vec3::new(a.cos() * r, y, a.sin() * r),
                scale,
                rotation: Quat::from_rotation_y(rng.range_f32(0.0, TAU)),
                drift_vel,
                color: [rgb[0], rgb[1], rgb[2], alpha],
            });
        }
    }
    clouds
}

#[inline(never)]
fn build_asteroids(
    map: &MapSpec,
    rng: &mut Rng,
    capital_ships: &[CapitalShip],
) -> Vec<AsteroidProp> {
    let mut asteroids = Vec::with_capacity(32);
    let mut attempts = 0;
    let mid = (map.orbital.vanguard_pos + map.orbital.dominion_pos) * 0.5;
    let duel_dir = (map.orbital.dominion_pos - map.orbital.vanguard_pos).normalize_or_zero();
    let duel_perp = Vec3::new(-duel_dir.z, 0.0, duel_dir.x).normalize_or_zero();

    while asteroids.len() < 32 && attempts < 280 {
        attempts += 1;
        let pos = match map.orbital.asteroid_pattern {
            AsteroidPattern::DebrisBelt => {
                let angle = rng.range_f32(0.0, TAU);
                let dist = rng.range_f32(340.0, 1280.0);
                Vec3::new(
                    mid.x + angle.cos() * dist,
                    mid.y + rng.range_f32(-340.0, 620.0),
                    mid.z + angle.sin() * dist,
                )
            }
            AsteroidPattern::TwinClusters => {
                let side = if asteroids.len().is_multiple_of(2) {
                    1.0
                } else {
                    -1.0
                };
                let center = mid + duel_perp * (side * 580.0);
                center
                    + Vec3::new(
                        rng.range_f32(-280.0, 280.0),
                        rng.range_f32(-220.0, 280.0),
                        rng.range_f32(-280.0, 280.0),
                    )
            }
            AsteroidPattern::HighOrbitRing => {
                let angle = rng.range_f32(0.0, TAU);
                let dist = rng.range_f32(560.0, 1140.0);
                let tilt_y = angle.sin() * 210.0 + rng.range_f32(-90.0, 160.0);
                Vec3::new(
                    mid.x + angle.cos() * dist,
                    mid.y + 140.0 + tilt_y,
                    mid.z + angle.sin() * dist,
                )
            }
        };

        // Keep asteroids cleanly outside both Capital Cruiser hulls and central combat lane
        let too_close_to_ship = capital_ships
            .iter()
            .any(|s| s.position.distance(pos) < 310.0);
        let in_center_lane = (pos.x - mid.x).abs() < 160.0
            && (pos.z - mid.z).abs() < 160.0
            && (pos.y - mid.y).abs() < 220.0;
        if too_close_to_ship || in_center_lane {
            continue;
        }

        let r = rng.range_f32(15.0, 44.0);
        let scale = Vec3::new(
            r * rng.range_f32(0.82, 1.25),
            r * rng.range_f32(0.70, 1.15),
            r * rng.range_f32(0.82, 1.25),
        );
        let shade = rng.range_f32(0.36, 0.56);
        asteroids.push(AsteroidProp {
            position: pos,
            scale,
            rotation: Quat::from_euler_yxz(
                rng.range_f32(0.0, TAU),
                rng.range_f32(0.0, TAU),
                rng.range_f32(0.0, TAU),
            ),
            spin_axis: rng.unit_vec3(),
            spin_speed: rng.range_f32(0.04, 0.22),
            radius: r,
            color: [shade * 1.06, shade * 0.98, shade * 0.92, 1.0],
        });
    }

    asteroids
}

#[cfg(test)]
mod clearance_tests {
    use super::*;
    use crate::terrain_math::{BiomeId, BuildingDensity, MapSize};

    #[test]
    fn placement_clearance_api_covers_compounds_doorways_cover_pads_lanes_and_liquids() {
        let map = MapSpec::generate(
            42,
            MapOverrides {
                biome: Some(BiomeId::VerdantHigh),
                building_density: Some(BuildingDensity::Mixed),
                map_size: Some(MapSize::Medium),
                ..MapOverrides::default()
            },
        );
        let world = World::from_map(map);

        // 1. Outpost compound interiors & exterior doorways strictly blocked
        assert!(!world.arch.outposts.is_empty());
        let op = &world.arch.outposts[0];
        let op_mid = Vec3::new(
            (op.min_x + op.max_x) * 0.5,
            op.origin.y,
            (op.min_z + op.max_z) * 0.5,
        );
        assert!(!world.is_placement_clear(op_mid, 1.0));
        assert_ne!(
            world.placement_clearance_flags(op_mid, 1.0) & BLOCK_COMPOUND_OR_BUILDING,
            0
        );
        let door = op.exterior_doors[0];
        assert!(!world.is_placement_clear(door, 1.0));
        assert_ne!(
            world.placement_clearance_flags(door, 1.0) & BLOCK_DOORWAY,
            0
        );

        // 2. Static cover pieces blocked
        let prop = &world.structures[0];
        let pmid = (prop.aabb.min + prop.aabb.max) * 0.5;
        assert!(!world.is_placement_clear(pmid, 0.5));
        assert_ne!(
            world.placement_clearance_flags(pmid, 0.5) & BLOCK_COVER_OR_STRUCTURE,
            0
        );

        // 3. CP rings, landing pads + takeoff corridors, and hover-tank lanes blocked
        let cp0 = world.command_posts[0].position;
        assert!(!world.is_placement_clear(cp0, 1.0));
        assert_ne!(world.placement_clearance_flags(cp0, 1.0) & BLOCK_CP_RING, 0);

        let pad0 = &world.map.landing_pads[0];
        let pad_p = Vec3::new(pad0.x, pad0.target_height, pad0.z);
        assert!(!world.is_placement_clear(pad_p, 1.0));
        assert_ne!(
            world.placement_clearance_flags(pad_p, 1.0) & BLOCK_LANDING_PAD,
            0
        );
        let (sy, cy) = pad0.yaw.sin_cos();
        let runway_p = Vec3::new(pad0.x - sy * 32.0, pad0.target_height, pad0.z - cy * 32.0);
        assert!(!world.is_placement_clear(runway_p, 1.0));
        assert_ne!(
            world.placement_clearance_flags(runway_p, 1.0) & BLOCK_LANDING_PAD,
            0
        );

        let tank_wp = world.map.tank_lanes[0][1];
        let tank_p = Vec3::new(
            tank_wp.x,
            world.map.terrain_height(tank_wp.x, tank_wp.y),
            tank_wp.y,
        );
        assert!(!world.is_placement_clear(tank_p, 1.0));
        assert_ne!(
            world.placement_clearance_flags(tank_p, 1.0) & BLOCK_TANK_LANE,
            0
        );

        // 4. Open dry ground away from lanes & compounds returns CLEAR_OK (true)
        let mut found_clear = 0usize;
        for ix in -16..=16 {
            for iz in -16..=16 {
                let x = (ix as f32) * 18.0;
                let z = (iz as f32) * 18.0;
                let p = Vec3::new(x, world.map.terrain_height(x, z), z);
                if world.is_placement_clear(p, 1.2) {
                    found_clear += 1;
                    assert!(is_world_placement_clear(
                        &world.map,
                        &world.arch,
                        &world.structures,
                        p,
                        1.2
                    ));
                }
            }
        }
        assert!(
            found_clear >= 100,
            "expected plenty of clear dressing sites on compact map, got {found_clear}"
        );
    }
}
