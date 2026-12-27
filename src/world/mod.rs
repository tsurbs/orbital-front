pub mod entities;

use crate::math::{Aabb, PI, Quat, Rng, TAU, Vec3, clamp};
use crate::terrain_math::{
    CLOUD_DECK_MAX_Y, CLOUD_DECK_MIN_Y, command_post_coords, landing_pad_coords, terrain_height,
};
use crate::types::{Faction, InfantryClass, MeshId};

pub use entities::*;

/// Giant curved planet backdrop centered beneath the sculpted terrain apron.
pub const PLANET_CENTER: Vec3 = Vec3::new(0.0, -12_060.0, 0.0);
pub const PLANET_RADIUS: f32 = 12_000.0;

/// Orbital Capital Cruiser anchor coordinates (`y ~ 3550..3650m`).
pub const VANGUARD_CRUISER_POS: Vec3 = Vec3::new(-420.0, 3550.0, -480.0);
pub const DOMINION_CRUISER_POS: Vec3 = Vec3::new(420.0, 3650.0, 480.0);

/// Core unified continuous space-to-ground world state.
pub struct World {
    pub seed: u64,
    pub command_posts: Vec<CommandPostState>,
    pub landing_pads: Vec<LandingPadState>,
    pub structures: Vec<StructureProp>,
    pub clouds: Vec<CloudBank>,
    pub asteroids: Vec<AsteroidProp>,
    pub capital_ships: Vec<CapitalShip>,
    pub troopers: Vec<Trooper>,
    pub starfighters: Vec<Starfighter>,
    pub hover_tanks: Vec<HoverTank>,
    pub projectiles: Vec<Projectile>,
    pub explosions: Vec<Explosion>,
    pub next_entity_id: u32,
}

impl World {
    pub fn new(seed: u64) -> Self {
        let mut rng = Rng::from_seed(seed ^ 0x574F_524C_445F_3031);

        let mut command_posts = Vec::with_capacity(5);
        for spec in command_post_coords() {
            let y = terrain_height(spec.x, spec.z);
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

        let mut landing_pads = Vec::with_capacity(6);
        for spec in landing_pad_coords() {
            let y = terrain_height(spec.x, spec.z);
            landing_pads.push(LandingPadState {
                spec,
                position: Vec3::new(spec.x, y, spec.z),
                yaw: spec.yaw,
            });
        }

        let structures = build_fortifications(&command_posts);
        let clouds = build_cloud_deck(&mut rng);
        let capital_ships = vec![
            CapitalShip::new(
                0,
                "VCS RESOLUTE",
                Faction::Vanguard,
                VANGUARD_CRUISER_POS,
                DOMINION_CRUISER_POS,
            ),
            CapitalShip::new(
                1,
                "IDS SOVEREIGN",
                Faction::Dominion,
                DOMINION_CRUISER_POS,
                VANGUARD_CRUISER_POS,
            ),
        ];
        let asteroids = build_asteroids(&mut rng, &capital_ships);

        let mut world = Self {
            seed,
            command_posts,
            landing_pads,
            structures,
            clouds,
            asteroids,
            capital_ships,
            troopers: Vec::with_capacity(32),
            starfighters: Vec::with_capacity(24),
            hover_tanks: Vec::with_capacity(4),
            projectiles: Vec::with_capacity(192),
            explosions: Vec::with_capacity(48),
            next_entity_id: 1,
        };

        world.populate_initial_units(&mut rng);
        world
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_entity_id;
        self.next_entity_id += 1;
        id
    }

    fn populate_initial_units(&mut self, rng: &mut Rng) {
        // 1. Player Trooper (index 0): spawns at Vanguard Forward Base overlooking the canyon & pads
        let player_spawn = self.spawn_point_for_cp(0, Vec3::new(-18.0, 0.0, -34.0));
        let mut player = Trooper::new(
            self.alloc_id(),
            true,
            Faction::Vanguard,
            InfantryClass::Trooper,
            player_spawn,
        );
        // Face inward toward Central Citadel (+Z is PI in our -Z forward convention)
        player.yaw = PI;
        player.legs_yaw = PI;
        self.troopers.push(player);

        // 2. 28 Autonomous AI Infantry (14 Vanguard, 14 Dominion)
        let classes = [
            InfantryClass::Trooper,
            InfantryClass::Trooper,
            InfantryClass::Heavy,
            InfantryClass::Marksman,
            InfantryClass::Engineer,
        ];
        for f_idx in 0..2 {
            let (faction, sign, yaw) = if f_idx == 0 {
                (Faction::Vanguard, -1.0f32, PI)
            } else {
                (Faction::Dominion, 1.0f32, 0.0)
            };
            for i in 0..14 {
                let class = classes[i % classes.len()];
                let (base_x, base_z, target_cp) = match i {
                    0..=5 => (
                        rng.range_f32(-48.0, 48.0),
                        if f_idx == 0 {
                            rng.range_f32(-95.0, -28.0)
                        } else {
                            rng.range_f32(28.0, 95.0)
                        },
                        2,
                    ),
                    6..=9 => (
                        sign * 520.0
                            + if f_idx == 0 {
                                rng.range_f32(-42.0, 52.0)
                            } else {
                                rng.range_f32(-52.0, 42.0)
                            },
                        sign * 140.0 + rng.range_f32(-42.0, 42.0),
                        2,
                    ),
                    _ => (
                        rng.range_f32(-54.0, 54.0),
                        sign * 680.0
                            + if f_idx == 0 {
                                rng.range_f32(-36.0, 46.0)
                            } else {
                                rng.range_f32(-46.0, 36.0)
                            },
                        if f_idx == 0 { 1 } else { 3 },
                    ),
                };
                let pos = Vec3::new(base_x, terrain_height(base_x, base_z), base_z);
                let mut t = Trooper::new(self.alloc_id(), false, faction, class, pos);
                t.target_cp = target_cp;
                t.yaw = yaw;
                t.legs_yaw = yaw;
                t.patrol_offset =
                    Vec3::new(rng.range_f32(-22.0, 22.0), 0.0, rng.range_f32(-22.0, 22.0));
                self.troopers.push(t);
            }
        }

        // 3. Parked flyable starfighters on all 6 ground Landing Pads (facing inward toward (0,0))
        for pad_idx in 0..self.landing_pads.len() {
            let pad_pos = self.landing_pads[pad_idx].position;
            let owner_cp = self.landing_pads[pad_idx].spec.owner_cp;
            let faction = self.command_posts[owner_cp].owner;
            let to_center = Vec3::new(-pad_pos.x, 0.0, -pad_pos.z).normalize_or_zero();
            let rot = Quat::looking_to(to_center, Vec3::UP);
            let ship_pos = pad_pos + Vec3::new(0.0, 2.4, 0.0);
            let id = self.alloc_id();
            self.starfighters.push(Starfighter::new_parked(
                id,
                faction,
                ship_pos,
                rot,
                Some(pad_idx),
                None,
            ));
        }

        // Also place 1 parked flyable starfighter inside each Capital Cruiser's open hangar bay!
        for ship_idx in 0..self.capital_ships.len() {
            let faction = self.capital_ships[ship_idx].faction;
            let pos = self.capital_ships[ship_idx].hangar_center_world();
            // Point nose out toward open starboard/forward approach
            let rot = self.capital_ships[ship_idx].rotation;
            let id = self.alloc_id();
            self.starfighters.push(Starfighter::new_parked(
                id,
                faction,
                pos,
                rot,
                None,
                Some(ship_idx),
            ));
        }

        // 4. 12 Autonomous AI Starfighters (6 Vanguard, 6 Dominion):
        //    8 dogfighting/assaulting in low orbit + 4 flying low-atmo ground strafing runs!
        for f_idx in 0..2 {
            let faction = if f_idx == 0 {
                Faction::Vanguard
            } else {
                Faction::Dominion
            };
            for i in 0..6 {
                let role = match i {
                    0 | 1 => FighterAiRole::OrbitalDogfight,
                    2 | 3 => FighterAiRole::CruiserAssault,
                    _ => FighterAiRole::GroundStrafe,
                };
                let angle = (i as f32) * (TAU / 6.0) + (f_idx as f32) * 0.55;
                let pos = match role {
                    FighterAiRole::OrbitalDogfight | FighterAiRole::CruiserAssault => {
                        let r = 280.0 + (i as f32) * 55.0;
                        Vec3::new(
                            angle.cos() * r,
                            3560.0 + ((i as f32) - 1.5) * 75.0,
                            angle.sin() * r,
                        )
                    }
                    FighterAiRole::GroundStrafe => {
                        let r = 340.0 + ((i % 2) as f32) * 140.0;
                        Vec3::new(
                            angle.cos() * r,
                            310.0 + (f_idx as f32) * 45.0,
                            angle.sin() * r,
                        )
                    }
                };
                let strafe_cp = match (f_idx, i % 3) {
                    (0, 0) => 2,
                    (0, 1) => 3,
                    (0, _) => 4,
                    (1, 0) => 2,
                    (1, 1) => 1,
                    _ => 0,
                };
                let id = self.alloc_id();
                self.starfighters.push(Starfighter::new_ai(
                    id, faction, pos, role, angle, strafe_cp,
                ));
            }
        }

        // 5. 2 Patrol Hover Tanks (1 Vanguard, 1 Dominion) rumbling through the central valley
        for &(fac, x, z, phase) in &[
            (Faction::Vanguard, -38.0f32, -240.0f32, 0.0f32),
            (Faction::Dominion, 38.0, 240.0, PI),
        ] {
            let pos = Vec3::new(x, terrain_height(x, z) + 1.35, z);
            let id = self.alloc_id();
            self.hover_tanks.push(HoverTank::new(id, fac, pos, phase));
        }
    }

    pub fn spawn_point_for_cp(&self, cp_idx: usize, offset: Vec3) -> Vec3 {
        let cp = &self.command_posts[cp_idx.min(self.command_posts.len() - 1)];
        let x = cp.position.x + offset.x;
        let z = cp.position.z + offset.z;
        Vec3::new(x, self.ground_support_y(x, z), z)
    }

    /// Ground elevation including flat landing pad decks (`y + 0.8m`).
    pub fn ground_support_y(&self, x: f32, z: f32) -> f32 {
        let mut h = terrain_height(x, z);
        for pad in &self.landing_pads {
            let dx = x - pad.position.x;
            let dz = z - pad.position.z;
            if dx * dx + dz * dz <= (pad.spec.radius * 0.92).powi(2) {
                h = h.max(pad.position.y + 0.8);
            }
        }
        h
    }

    /// Returns `(support_y, Option<cruiser_index>)` supporting an infantry unit at `pos`.
    pub fn support_surface_y(&self, pos: Vec3) -> (f32, Option<usize>) {
        if pos.y > 2800.0 {
            for (idx, ship) in self.capital_ships.iter().enumerate() {
                if let Some(deck_y) = ship.hangar_deck_world_y(pos) {
                    return (deck_y, Some(idx));
                }
            }
        }
        (self.ground_support_y(pos.x, pos.z), None)
    }

    /// Resolves horizontal AABB overlap against tactical fortifications (bunkers, towers, barricades).
    pub fn resolve_structure_collision(&self, pos: Vec3, radius: f32, height: f32) -> Vec3 {
        let mut out = pos;
        for prop in &self.structures {
            if !prop.blocks_movement {
                continue;
            }
            if out.y > prop.aabb.max.y || out.y + height < prop.aabb.min.y {
                continue;
            }
            let closest_x = clamp(out.x, prop.aabb.min.x, prop.aabb.max.x);
            let closest_z = clamp(out.z, prop.aabb.min.z, prop.aabb.max.z);
            let dx = out.x - closest_x;
            let dz = out.z - closest_z;
            let dist_sq = dx * dx + dz * dz;
            if dist_sq < radius * radius {
                if dist_sq > 1e-6 {
                    let dist = dist_sq.sqrt();
                    let push = radius - dist;
                    out.x += (dx / dist) * push;
                    out.z += (dz / dist) * push;
                } else {
                    // Inside box: push out along nearest horizontal face
                    let left = (out.x - prop.aabb.min.x).abs();
                    let right = (prop.aabb.max.x - out.x).abs();
                    let back = (out.z - prop.aabb.min.z).abs();
                    let front = (prop.aabb.max.z - out.z).abs();
                    let min_pen = left.min(right).min(back).min(front);
                    if (min_pen - left).abs() < 1e-4 {
                        out.x = prop.aabb.min.x - radius;
                    } else if (min_pen - right).abs() < 1e-4 {
                        out.x = prop.aabb.max.x + radius;
                    } else if (min_pen - back).abs() < 1e-4 {
                        out.z = prop.aabb.min.z - radius;
                    } else {
                        out.z = prop.aabb.max.z + radius;
                    }
                }
            }
        }
        out
    }

    /// Finds the nearest boardable parked friendly/neutral starfighter within `max_dist`.
    pub fn find_nearest_boardable_ship(
        &self,
        pos: Vec3,
        faction: Faction,
        max_dist: f32,
    ) -> Option<usize> {
        let mut best: Option<(usize, f32)> = None;
        for (idx, ship) in self.starfighters.iter().enumerate() {
            if !ship.alive || ship.pilot != PilotKind::Parked {
                continue;
            }
            if ship.faction != faction && ship.faction != Faction::Neutral {
                continue;
            }
            let d = ship.position.distance(pos);
            if d <= max_dist && best.is_none_or(|(_, bd)| d < bd) {
                best = Some((idx, d));
            }
        }
        best.map(|(i, _)| i)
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

    pub fn fighter_by_id(&self, id: u32) -> Option<&Starfighter> {
        self.starfighters.iter().find(|s| s.id == id)
    }

    pub fn fighter_by_id_mut(&mut self, id: u32) -> Option<&mut Starfighter> {
        self.starfighters.iter_mut().find(|s| s.id == id)
    }

    pub fn player(&self) -> &Trooper {
        &self.troopers[0]
    }

    pub fn player_mut(&mut self) -> &mut Trooper {
        &mut self.troopers[0]
    }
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
#[inline(never)]
fn push_struct(out: &mut Vec<StructureProp>, kind: u8, x: f32, z: f32, yaw: f32, tint: &[f32; 4]) {
    let y = terrain_height(x, z);
    let (mesh, y_off, scale, half, aabb_y, material) = match kind {
        0 => (
            MeshId::Bunker,
            0.0,
            Vec3::ONE,
            Vec3::new(7.4, 2.8, 7.4),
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
            Vec3::new(2.2, 0.7, 2.2),
            0.0,
            [0.35, 0.56, 0.0, 2.0],
        ),
    };
    let pos = Vec3::new(x, y + y_off, z);
    out.push(StructureProp {
        mesh,
        position: pos,
        rotation: Quat::from_rotation_y(yaw),
        scale,
        color: *tint,
        material,
        aabb: Aabb::from_center_half_extents(pos + Vec3::new(0.0, aabb_y, 0.0), half),
        blocks_movement: true,
    });
}

fn build_fortifications(command_posts: &[CommandPostState]) -> Vec<StructureProp> {
    const CITADEL: [(u8, f32, f32, f32); 6] = [
        (0, -38.0, -34.0, -0.78),
        (0, 38.0, -34.0, 0.78),
        (0, -38.0, 34.0, -2.35),
        (0, 38.0, 34.0, 2.35),
        (1, -52.0, 0.0, 0.0),
        (1, 52.0, 0.0, PI),
    ];
    const BASE: [(u8, f32, f32, f32); 7] = [
        (0, -38.0, 36.0, -0.25),
        (0, 38.0, 36.0, 0.25),
        (0, 0.0, -48.0, 0.0),
        (1, -56.0, 8.0, 0.0),
        (1, 56.0, 8.0, 0.0),
        (2, -22.0, 24.0, 0.0),
        (2, 22.0, 24.0, 0.0),
    ];
    const FLANK: [(u8, f32, f32, f32); 6] = [
        (0, 32.0, -24.0, -0.35),
        (0, 32.0, 24.0, 0.35),
        (1, -34.0, 0.0, 0.0),
        (2, 18.0, 0.0, 0.0),
        (2, 0.0, -20.0, 1.2),
        (2, 0.0, 20.0, -1.2),
    ];
    const VALLEY: [(u8, f32, f32, f32); 6] = [
        (0, -68.0, -310.0, PI - 0.35),
        (0, 68.0, -310.0, PI + 0.35),
        (0, -68.0, 310.0, 0.35),
        (0, 68.0, 310.0, -0.35),
        (2, -22.0, -185.0, PI),
        (2, 22.0, 185.0, 0.0),
    ];

    let mut props = Vec::with_capacity(72);

    for cp in command_posts {
        let tint = match cp.owner {
            Faction::Vanguard => [0.76, 0.82, 0.90, 1.0],
            Faction::Dominion => [0.68, 0.62, 0.64, 1.0],
            Faction::Neutral => [0.80, 0.76, 0.70, 1.0],
        };
        let (cx, cz) = (cp.position.x, cp.position.z);

        match cp.spec.id {
            2 => {
                for &(k, ox, oz, yaw) in &CITADEL {
                    push_struct(&mut props, k, cx + ox, cz + oz, yaw, &tint);
                }
                for k in 0..6 {
                    let a = (k as f32) * (TAU / 6.0) + 0.3;
                    push_struct(
                        &mut props,
                        2,
                        cx + a.cos() * 23.0,
                        cz + a.sin() * 23.0,
                        -a + PI * 0.5,
                        &tint,
                    );
                }
            }
            0 | 4 => {
                let sign = if cp.spec.id == 0 { 1.0 } else { -1.0 };
                let face_yaw = if cp.spec.id == 0 { PI } else { 0.0 };
                for &(k, ox, oz, dyaw) in &BASE {
                    push_struct(
                        &mut props,
                        k,
                        cx + ox,
                        cz + sign * oz,
                        face_yaw + dyaw,
                        &tint,
                    );
                }
            }
            _ => {
                let to_center_yaw = (-cx).atan2(-cz) + PI;
                let sign_x = if cx < 0.0 { 1.0 } else { -1.0 };
                for &(k, ox, oz, dyaw) in &FLANK {
                    push_struct(
                        &mut props,
                        k,
                        cx + sign_x * ox,
                        cz + oz,
                        to_center_yaw + dyaw,
                        &tint,
                    );
                }
            }
        }
    }

    let valley_tint = [0.74, 0.70, 0.65, 1.0];
    for &(k, x, z, yaw) in &VALLEY {
        push_struct(&mut props, k, x, z, yaw, &valley_tint);
    }

    props
}

fn build_cloud_deck(rng: &mut Rng) -> Vec<CloudBank> {
    struct RingCfg {
        count: usize,
        ang_jit: f32,
        y_lo: f32,
        y_hi: f32,
        sx_lo: f32,
        sx_hi: f32,
        sy_lo: f32,
        sy_hi: f32,
        sz_lo: f32,
        sz_hi: f32,
        vx_lo: f32,
        vx_hi: f32,
        vz_lo: f32,
        vz_hi: f32,
        a_lo: f32,
        a_hi: f32,
        rgb: [f32; 3],
    }
    const RINGS: [RingCfg; 2] = [
        RingCfg {
            count: 18,
            ang_jit: 0.1,
            y_lo: 1080.0,
            y_hi: 1520.0,
            sx_lo: 130.0,
            sx_hi: 230.0,
            sy_lo: 46.0,
            sy_hi: 78.0,
            sz_lo: 130.0,
            sz_hi: 230.0,
            vx_lo: 2.0,
            vx_hi: 5.5,
            vz_lo: -1.5,
            vz_hi: 2.5,
            a_lo: 0.72,
            a_hi: 0.84,
            rgb: [0.99, 0.98, 0.96],
        },
        RingCfg {
            count: 58,
            ang_jit: 0.15,
            y_lo: CLOUD_DECK_MIN_Y + 50.0,
            y_hi: CLOUD_DECK_MAX_Y - 50.0,
            sx_lo: 150.0,
            sx_hi: 320.0,
            sy_lo: 48.0,
            sy_hi: 90.0,
            sz_lo: 145.0,
            sz_hi: 310.0,
            vx_lo: 2.5,
            vx_hi: 6.5,
            vz_lo: -2.0,
            vz_hi: 2.0,
            a_lo: 0.70,
            a_hi: 0.86,
            rgb: [0.98, 0.97, 0.95],
        },
    ];
    let mut clouds = Vec::with_capacity(78);
    for (ring, cfg) in RINGS.iter().enumerate() {
        for i in 0..cfg.count {
            let fi = i as f32;
            let (a, r) = if ring == 0 {
                (
                    fi * (TAU / 18.0) + rng.range_f32(-cfg.ang_jit, cfg.ang_jit),
                    rng.range_f32(230.0, 620.0),
                )
            } else {
                (
                    fi * 2.399_963 + rng.range_f32(-cfg.ang_jit, cfg.ang_jit),
                    640.0 + ((fi + 0.5) / 58.0).sqrt() * 2650.0,
                )
            };
            let y = rng.range_f32(cfg.y_lo, cfg.y_hi);
            let scale = Vec3::new(
                rng.range_f32(cfg.sx_lo, cfg.sx_hi),
                rng.range_f32(cfg.sy_lo, cfg.sy_hi),
                rng.range_f32(cfg.sz_lo, cfg.sz_hi),
            );
            let drift_vel = Vec3::new(
                rng.range_f32(cfg.vx_lo, cfg.vx_hi),
                0.0,
                rng.range_f32(cfg.vz_lo, cfg.vz_hi),
            );
            let alpha = rng.range_f32(cfg.a_lo, cfg.a_hi);
            clouds.push(CloudBank {
                position: Vec3::new(a.cos() * r, y, a.sin() * r),
                scale,
                rotation: Quat::from_rotation_y(rng.range_f32(0.0, TAU)),
                drift_vel,
                color: [cfg.rgb[0], cfg.rgb[1], cfg.rgb[2], alpha],
            });
        }
    }
    clouds
}

fn build_asteroids(rng: &mut Rng, capital_ships: &[CapitalShip]) -> Vec<AsteroidProp> {
    let mut asteroids = Vec::with_capacity(32);
    let mut attempts = 0;

    while asteroids.len() < 32 && attempts < 240 {
        attempts += 1;
        let angle = rng.range_f32(0.0, TAU);
        let dist = rng.range_f32(340.0, 1280.0);
        let y = rng.range_f32(3260.0, 4280.0);
        let pos = Vec3::new(angle.cos() * dist, y, angle.sin() * dist);

        // Keep asteroids cleanly outside both Capital Cruiser hulls and central combat lane
        let too_close_to_ship = capital_ships
            .iter()
            .any(|s| s.position.distance(pos) < 310.0);
        let in_center_lane =
            pos.x.abs() < 160.0 && pos.z.abs() < 160.0 && (pos.y - 3600.0).abs() < 220.0;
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
