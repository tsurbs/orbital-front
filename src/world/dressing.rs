//! Seeded, Biome- and Faction-Appropriate Battlefield & Indoor Artifacts (PRD 045).
//! Places clustered supply depots, containers, barrels, ammo cases, sandbags, jersey barriers,
//! perimeter metal fences, antenna masts, comm dishes, illuminated lamp posts, cable runs,
//! burned-out hover tank hulls, crashed starfighters with smoking scorch craters, shell craters,
//! scattered debris, and indoor room/console clutter with exact OBB colliders and LOD culling.

use crate::math::{Mat4, Quat, QuatExt, Rng, TAU, Vec2, Vec3};
use crate::physics::Obb;
use crate::terrain_math::{BiomeId, MapSize, MapSpec};
use crate::types::{Faction, MeshId, PointLight, RenderInstance};
use crate::world::foliage::{
    NaturalObstacle, VisualCullMeta, collect_home_tank_shoulders, dist_point_to_segment_2d,
    shade_rgb,
};
use crate::world::{ArchitectureWorld, CommandPostState, StructureProp, is_world_placement_clear};

const SALT_DRESSING_RNG: u64 = 0x4452_4553_5349_4E47;

/// Hard budget for pre-baked dressing opaque visuals (ground & indoor).
pub const MAX_DRESSING_VISUALS: usize = 960;

/// Logical artifact archetype for deterministic metrics, clearance audits, and physics rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ArtifactKind {
    SupplyCrate = 0,
    CargoContainer = 1,
    FuelBarrel = 2,
    AmmoCase = 3,
    SandbagPile = 4,
    JerseyBarrier = 5,
    MetalFence = 6,
    AntennaMast = 7,
    CommDish = 8,
    LampPost = 9,
    CableRun = 10,
    TankWreck = 11,
    FighterWreck = 12,
    ShellCrater = 13,
    ScatteredDebris = 14,
    TechConsole = 15,
}

/// Solid oriented-box collider for large battlefield & indoor artifacts.
#[derive(Debug, Clone, Copy)]
pub struct DressingCollider {
    pub kind: ArtifactKind,
    pub obb: Obb,
    pub bound_center: Vec3,
    pub bound_radius: f32,
    /// True for full-height cover (`>= 1.25 m`) that breaks standing eye-level line of sight;
    /// waist-high cover (`sandbags`, `jersey barriers`, low crates) blocks movement & shots while
    /// allowing standing troopers to fire over.
    pub blocks_los: bool,
}

/// Placement metadata record for every generated artifact (used by clearance & count tests).
#[derive(Debug, Clone, Copy)]
pub struct DressingArtifact {
    pub kind: ArtifactKind,
    pub position: Vec3,
    pub footprint_radius: f32,
    pub solid: bool,
}

/// Complete seeded dressing state attached to `World`.
#[derive(Debug, Default)]
pub struct DressingWorld {
    pub artifacts: Vec<DressingArtifact>,
    pub colliders: Vec<DressingCollider>,
    pub visuals: Vec<RenderInstance>,
    pub visual_meta: Vec<VisualCullMeta>,
    pub additive_visuals: Vec<RenderInstance>,
    pub additive_meta: Vec<VisualCullMeta>,
    pub lights: Vec<PointLight>,
}

impl DressingWorld {
    /// Generates outdoor battlefield artifacts OR indoor room clutter depending on map density mode.
    #[inline(never)]
    pub fn generate(
        map: &MapSpec,
        command_posts: &[CommandPostState],
        arch: &ArchitectureWorld,
        structures: &[StructureProp],
        natural_obstacles: &[NaturalObstacle],
    ) -> Self {
        if map.is_indoor() || arch.is_indoor_base {
            generate_indoor_dressing(map, command_posts, arch)
        } else {
            generate_outdoor_dressing(map, command_posts, arch, structures, natural_obstacles)
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn push_vis(
        &mut self,
        mesh: MeshId,
        pos: Vec3,
        rot: Quat,
        scale: Vec3,
        color: [f32; 4],
        material: [f32; 4],
        cull_m: f32,
        overview_m: f32,
        shadow_m: f32,
    ) {
        if self.visuals.len() >= MAX_DRESSING_VISUALS {
            return;
        }
        self.visuals.push(RenderInstance::new(
            mesh,
            Mat4::from_scale_rotation_translation(scale, rot, pos),
            color,
            material,
            shadow_m > 0.0,
        ));
        self.visual_meta
            .push(VisualCullMeta::new(pos, cull_m, overview_m, shadow_m));
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn push_add(
        &mut self,
        mesh: MeshId,
        pos: Vec3,
        rot: Quat,
        scale: Vec3,
        color: [f32; 4],
        material: [f32; 4],
        cull_m: f32,
        overview_m: f32,
    ) {
        self.additive_visuals.push(RenderInstance::new(
            mesh,
            Mat4::from_scale_rotation_translation(scale, rot, pos),
            color,
            material,
            false,
        ));
        self.additive_meta
            .push(VisualCullMeta::new(pos, cull_m, overview_m, 0.0));
    }

    #[inline]
    fn push_collider(
        &mut self,
        kind: ArtifactKind,
        center: Vec3,
        half: Vec3,
        rot: Quat,
        blocks_los: bool,
    ) {
        let obb = Obb::from_center_half(center, half, rot);
        let bound_radius = half.length() + 0.15;
        self.colliders.push(DressingCollider {
            kind,
            obb,
            bound_center: center,
            bound_radius,
            blocks_los,
        });
    }

    #[inline]
    fn overlaps_existing_solid(&self, x: f32, z: f32, r: f32) -> bool {
        self.artifacts.iter().any(|a| {
            if !a.solid {
                return false;
            }
            let d = a.footprint_radius + r + 1.0;
            let dx = a.position.x - x;
            let dz = a.position.z - z;
            dx * dx + dz * dz < d * d
        })
    }
}

/// Faction-aware tactical paint tint harmonized with the active biome.
fn faction_prop_tint(faction: Faction, biome: BiomeId, shade: f32) -> [f32; 4] {
    let base = match faction {
        Faction::Vanguard => [0.66, 0.78, 0.92],
        Faction::Dominion => [0.76, 0.36, 0.34],
        Faction::Neutral => match biome {
            BiomeId::VerdantHigh => [0.50, 0.56, 0.44],
            BiomeId::CryoTundra => [0.70, 0.76, 0.82],
            BiomeId::RedCanyon => [0.68, 0.54, 0.42],
            BiomeId::DuskSaltFlat => [0.62, 0.56, 0.54],
            BiomeId::VolcanicAsh => [0.40, 0.36, 0.34],
        },
    };
    shade_rgb(base, shade)
}

fn nearest_cp_faction(cps: &[CommandPostState], x: f32, z: f32) -> Faction {
    let mut best_d2 = f32::INFINITY;
    let mut owner = Faction::Neutral;
    for cp in cps {
        let dx = cp.position.x - x;
        let dz = cp.position.z - z;
        let d2 = dx * dx + dz * dz;
        if d2 < best_d2 {
            best_d2 = d2;
            owner = cp.spec.initial_faction;
        }
    }
    if best_d2 > 140.0 * 140.0 {
        Faction::Neutral
    } else {
        owner
    }
}

fn sandbag_tint(biome: BiomeId, shade: f32) -> [f32; 4] {
    let base = match biome {
        BiomeId::VerdantHigh => [0.66, 0.60, 0.46],
        BiomeId::CryoTundra => [0.74, 0.76, 0.78],
        BiomeId::RedCanyon => [0.76, 0.56, 0.40],
        BiomeId::DuskSaltFlat => [0.70, 0.62, 0.56],
        BiomeId::VolcanicAsh => [0.44, 0.40, 0.38],
    };
    shade_rgb(base, shade)
}

fn crater_tint(biome: BiomeId, shade: f32) -> [f32; 4] {
    let base = match biome {
        BiomeId::VerdantHigh => [0.34, 0.36, 0.25],
        BiomeId::CryoTundra => [0.64, 0.68, 0.74],
        BiomeId::RedCanyon => [0.54, 0.38, 0.28],
        BiomeId::DuskSaltFlat => [0.50, 0.44, 0.42],
        BiomeId::VolcanicAsh => [0.22, 0.19, 0.18],
    };
    shade_rgb(base, shade)
}

#[inline]
fn terrain_curvature_local(map: &MapSpec, x: f32, z: f32, h: f32) -> f32 {
    const D: f32 = 4.5;
    let avg = 0.25
        * (map.terrain_height(x + D, z)
            + map.terrain_height(x - D, z)
            + map.terrain_height(x, z + D)
            + map.terrain_height(x, z - D));
    (h - avg).abs()
}

fn concrete_tint(biome: BiomeId, shade: f32) -> [f32; 4] {
    let base = match biome {
        BiomeId::CryoTundra => [0.78, 0.82, 0.86],
        BiomeId::RedCanyon => [0.76, 0.66, 0.58],
        BiomeId::VolcanicAsh => [0.48, 0.45, 0.44],
        _ => [0.72, 0.74, 0.76],
    };
    shade_rgb(base, shade)
}

fn barrel_tint(faction: Faction, rng: &mut Rng) -> [f32; 4] {
    let shade = rng.range_f32(0.88, 1.12);
    match faction {
        Faction::Vanguard if rng.next_bool(0.55) => shade_rgb([0.36, 0.62, 0.86], shade),
        Faction::Dominion if rng.next_bool(0.55) => shade_rgb([0.80, 0.24, 0.22], shade),
        _ if rng.next_bool(0.45) => shade_rgb([0.82, 0.54, 0.18], shade),
        _ => shade_rgb([0.46, 0.54, 0.42], shade),
    }
}

fn lamp_light_color(faction: Faction, biome: BiomeId) -> [f32; 3] {
    match faction {
        Faction::Vanguard => [0.72, 0.88, 1.0],
        Faction::Dominion => [1.0, 0.58, 0.44],
        Faction::Neutral => match biome {
            BiomeId::CryoTundra => [0.78, 0.90, 1.0],
            BiomeId::VolcanicAsh => [1.0, 0.76, 0.46],
            _ => [1.0, 0.88, 0.68],
        },
    }
}

/// Checks if a world `(x, z)` candidate is strictly clear via `crate::world::world_placement_clearance_flags`
/// (enterable outpost compounds, exterior doorways, blast doors, cover walls, CP rings, landing pads +
/// takeoff corridors, tank lanes, corridors, nav/spawn nodes, liquid beds) plus home tank shoulders and
/// existing natural/dressing obstacles.
#[allow(clippy::too_many_arguments)]
fn outdoor_slot_clear(
    map: &MapSpec,
    arch: &ArchitectureWorld,
    structures: &[StructureProp],
    home_shoulders: &[Vec2],
    natural_obstacles: &[NaturalObstacle],
    out: &DressingWorld,
    x: f32,
    z: f32,
    footprint_r: f32,
    extra_building_margin: f32,
    _corridor_margin: f32,
    min_slope_y: f32,
    check_solid_overlap: bool,
) -> Option<(f32, Vec3)> {
    if x.abs() > 1035.0 || z.abs() > 1035.0 {
        return None;
    }
    let h = map.terrain_height(x, z);
    if map.liquid_level.is_some_and(|ly| h < ly + 1.2) {
        return None;
    }
    let n = map.terrain_normal(x, z);
    if n.y < min_slope_y {
        return None;
    }
    // 1. Unified sibling clearance API (`world_placement_clearance_flags == CLEAR_OK`)
    if !is_world_placement_clear(map, arch, structures, Vec3::new(x, h, z), footprint_r) {
        return None;
    }
    // 2. Optional extra building margin for large depots/wrecks + doorway nav-edge clearance
    if extra_building_margin > 3.0
        && arch.overlaps_footprint(x, z, extra_building_margin + footprint_r)
    {
        return None;
    }
    let p = Vec2::new(x, z);
    let sh_r2 = (10.0 + footprint_r).powi(2);
    if home_shoulders
        .iter()
        .any(|&sh| (p - sh).length_squared() < sh_r2)
    {
        return None;
    }
    let edge_r = 3.2 + footprint_r;
    for &(u, v, _) in &arch.nav.edges {
        if let (Some(na), Some(nb)) = (
            arch.nav.nodes.get(u as usize),
            arch.nav.nodes.get(v as usize),
        ) {
            let a = Vec2::new(na.pos.x, na.pos.z);
            let b = Vec2::new(nb.pos.x, nb.pos.z);
            if dist_point_to_segment_2d(p, a, b) < edge_r {
                return None;
            }
        }
    }
    if check_solid_overlap {
        let hit_nat = natural_obstacles.iter().any(|o| {
            let min_d = o.footprint_radius + footprint_r + 1.2;
            let dx = o.position.x - x;
            let dz = o.position.z - z;
            dx * dx + dz * dz < min_d * min_d
        });
        if hit_nat || out.overlaps_existing_solid(x, z, footprint_r) {
            return None;
        }
    }
    Some((h, n))
}

#[allow(clippy::too_many_arguments)]
fn place_supply_depot(
    out: &mut DressingWorld,
    map: &MapSpec,
    arch: &ArchitectureWorld,
    structures: &[StructureProp],
    x: f32,
    y: f32,
    z: f32,
    yaw: f32,
    faction: Faction,
    rng: &mut Rng,
) {
    let ry = Quat::from_rotation_y(yaw);
    let mat_armor = [0.44, 0.44, 0.0, 2.0];
    let mat_barrel = [0.54, 0.34, 0.0, 15.0];
    let tint = faction_prop_tint(faction, map.biome, rng.range_f32(0.88, 1.12));

    // Primary armored CargoContainer (or tall double-stacked SupplyCrate)
    let is_container = rng.next_bool(0.58);
    if is_container {
        let sc = Vec3::new(3.8, 2.35, 2.2);
        let pos = Vec3::new(x, y - 0.12, z);
        out.push_vis(
            MeshId::SupplyCrate,
            pos,
            ry,
            sc,
            tint,
            mat_armor,
            340.0,
            520.0,
            190.0,
        );
        out.push_collider(
            ArtifactKind::CargoContainer,
            Vec3::new(x, y + sc.y * 0.48, z),
            Vec3::new(sc.x * 0.49, sc.y * 0.49, sc.z * 0.49),
            ry,
            true,
        );
        out.artifacts.push(DressingArtifact {
            kind: ArtifactKind::CargoContainer,
            position: Vec3::new(x, y, z),
            footprint_radius: 2.3,
            solid: true,
        });
        // Optional stacked crate atop container for distinct silhouette
        if rng.next_bool(0.55) {
            let top_off = ry.mul_vec3(Vec3::new(rng.range_f32(-0.6, 0.6), sc.y - 0.14, 0.0));
            let top_sc = Vec3::new(1.55, 1.15, 1.35);
            out.push_vis(
                MeshId::SupplyCrate,
                pos + top_off,
                Quat::from_rotation_y(yaw + rng.range_f32(-0.22, 0.22)),
                top_sc,
                faction_prop_tint(faction, map.biome, 1.06),
                mat_armor,
                220.0,
                300.0,
                140.0,
            );
        }
    } else {
        let sc = Vec3::new(1.85, 1.35, 1.55);
        let pos = Vec3::new(x, y - 0.08, z);
        out.push_vis(
            MeshId::SupplyCrate,
            pos,
            ry,
            sc,
            tint,
            mat_armor,
            280.0,
            400.0,
            165.0,
        );
        out.push_collider(
            ArtifactKind::SupplyCrate,
            Vec3::new(x, y + sc.y * 0.48, z),
            Vec3::new(sc.x * 0.49, sc.y * 0.49, sc.z * 0.49),
            ry,
            true,
        );
        out.artifacts.push(DressingArtifact {
            kind: ArtifactKind::SupplyCrate,
            position: Vec3::new(x, y, z),
            footprint_radius: 1.35,
            solid: true,
        });
    }

    // Flanking FuelBarrel pair/trio + visual low AmmoCase + CableRun (individually clearance-checked via `is_world_placement_clear`!)
    let sub_ok = |px: f32, pz: f32| -> Option<f32> {
        let py = map.terrain_height(px, pz);
        if map.liquid_level.is_some_and(|ly| py < ly + 1.1) {
            return None;
        }
        if !is_world_placement_clear(map, arch, structures, Vec3::new(px, py, pz), 0.6) {
            return None;
        }
        Some(py)
    };
    let side = ry.mul_vec3(Vec3::new(if is_container { 2.65 } else { 1.65 }, 0.0, 0.55));
    let bx = x + side.x;
    let bz = z + side.z;
    if let Some(by) = sub_ok(bx, bz) {
        let bcol = barrel_tint(faction, rng);
        for (bi, &(ox, oz)) in [(0.0f32, 0.0f32), (0.78, 0.22), (0.36, -0.68)]
            .iter()
            .take(if rng.next_bool(0.5) { 3 } else { 2 })
            .enumerate()
        {
            let off = ry.mul_vec3(Vec3::new(ox, 0.0, oz));
            let px = bx + off.x;
            let pz = bz + off.z;
            let Some(py) = sub_ok(px, pz) else {
                continue;
            };
            let tipped = bi == 2 && rng.next_bool(0.35);
            let rot = if tipped {
                Quat::from_euler_yxz(yaw + 0.7, 0.0, core::f32::consts::FRAC_PI_2)
            } else {
                Quat::from_rotation_y(yaw + (bi as f32) * 1.1)
            };
            let ypos = if tipped { py + 0.34 } else { py - 0.05 };
            out.push_vis(
                MeshId::FuelBarrel,
                Vec3::new(px, ypos, pz),
                rot,
                Vec3::new(1.18, 1.24, 1.18),
                bcol,
                mat_barrel,
                220.0,
                300.0,
                110.0,
            );
        }
        out.push_collider(
            ArtifactKind::FuelBarrel,
            Vec3::new(bx + side.x * 0.1, by + 0.60, bz + side.z * 0.1),
            Vec3::new(0.95, 0.62, 0.90),
            ry,
            false,
        );
        out.artifacts.push(DressingArtifact {
            kind: ArtifactKind::FuelBarrel,
            position: Vec3::new(bx, by, bz),
            footprint_radius: 1.0,
            solid: true,
        });
    }

    // Low visual-only AmmoCase tucked in front
    let am_off = ry.mul_vec3(Vec3::new(-1.1, 0.0, 1.65));
    let ax = x + am_off.x;
    let az = z + am_off.z;
    if let Some(ay) = sub_ok(ax, az) {
        out.push_vis(
            MeshId::SupplyCrate,
            Vec3::new(ax, ay - 0.04, az),
            Quat::from_rotation_y(yaw + 0.35),
            Vec3::new(1.05, 0.52, 0.68),
            shade_rgb([0.36, 0.44, 0.30], rng.range_f32(0.88, 1.12)),
            mat_armor,
            180.0,
            240.0,
            0.0,
        );
        out.artifacts.push(DressingArtifact {
            kind: ArtifactKind::AmmoCase,
            position: Vec3::new(ax, ay, az),
            footprint_radius: 0.6,
            solid: false,
        });
    }

    // Low CableRun conduit snaking cleanly across ground beside the depot (visual-only)
    let cb_off = ry.mul_vec3(Vec3::new(0.0, 0.0, -1.85));
    let cx = x + cb_off.x;
    let cz = z + cb_off.z;
    if let Some(cy) = sub_ok(cx, cz) {
        let cn = map.terrain_normal(cx, cz);
        let cb_rot = Quat::from_rotation_arc(Vec3::Y, cn) * Quat::from_rotation_y(yaw + 0.15);
        out.push_vis(
            MeshId::Cube,
            Vec3::new(cx, cy + 0.05, cz),
            cb_rot,
            Vec3::new(5.6, 0.11, 0.24),
            [0.16, 0.18, 0.20, 1.0],
            [0.15, 0.78, 0.0, 0.0],
            150.0,
            190.0,
            0.0,
        );
        out.artifacts.push(DressingArtifact {
            kind: ArtifactKind::CableRun,
            position: Vec3::new(cx, cy, cz),
            footprint_radius: 0.4,
            solid: false,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn place_barricade(
    out: &mut DressingWorld,
    map: &MapSpec,
    x: f32,
    y: f32,
    z: f32,
    yaw: f32,
    is_jersey: bool,
    rng: &mut Rng,
) {
    let n = map.terrain_normal(x, z);
    let rot = Quat::from_rotation_arc(Vec3::Y, n) * Quat::from_rotation_y(yaw);
    let shade = rng.range_f32(0.88, 1.12);
    if is_jersey {
        out.push_vis(
            MeshId::JerseyBarrier,
            Vec3::new(x, y - 0.04, z),
            rot,
            Vec3::splat(1.05),
            concrete_tint(map.biome, shade),
            [0.08, 0.86, 0.0, 13.0],
            300.0,
            460.0,
            165.0,
        );
        out.push_collider(
            ArtifactKind::JerseyBarrier,
            Vec3::new(x, y + 0.56, z),
            Vec3::new(1.88, 0.58, 0.46),
            rot,
            false,
        );
        out.artifacts.push(DressingArtifact {
            kind: ArtifactKind::JerseyBarrier,
            position: Vec3::new(x, y, z),
            footprint_radius: 2.0,
            solid: true,
        });
    } else {
        out.push_vis(
            MeshId::SandbagPile,
            Vec3::new(x, y - 0.04, z),
            rot,
            Vec3::splat(1.06),
            sandbag_tint(map.biome, shade),
            [0.04, 0.92, 0.0, 13.0],
            280.0,
            420.0,
            155.0,
        );
        out.push_collider(
            ArtifactKind::SandbagPile,
            Vec3::new(x, y + 0.54, z),
            Vec3::new(1.94, 0.55, 0.54),
            rot,
            false,
        );
        out.artifacts.push(DressingArtifact {
            kind: ArtifactKind::SandbagPile,
            position: Vec3::new(x, y, z),
            footprint_radius: 2.1,
            solid: true,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn place_comms_or_lamp(
    out: &mut DressingWorld,
    map: &MapSpec,
    x: f32,
    y: f32,
    z: f32,
    yaw: f32,
    kind: ArtifactKind,
    faction: Faction,
    rng: &mut Rng,
) {
    let ry = Quat::from_rotation_y(yaw);
    let tint = faction_prop_tint(faction, map.biome, rng.range_f32(0.90, 1.10));
    match kind {
        ArtifactKind::AntennaMast => {
            out.push_vis(
                MeshId::AntennaMast,
                Vec3::new(x, y - 0.08, z),
                ry,
                Vec3::splat(rng.range_f32(1.12, 1.38)),
                tint,
                [0.48, 0.40, 0.0, 2.0],
                620.0,
                960.0,
                260.0,
            );
            out.push_collider(
                ArtifactKind::AntennaMast,
                Vec3::new(x, y + 1.8, z),
                Vec3::new(0.95, 1.9, 0.95),
                ry,
                true,
            );
            out.artifacts.push(DressingArtifact {
                kind: ArtifactKind::AntennaMast,
                position: Vec3::new(x, y, z),
                footprint_radius: 1.5,
                solid: true,
            });
        }
        ArtifactKind::CommDish => {
            out.push_vis(
                MeshId::CommDish,
                Vec3::new(x, y - 0.08, z),
                ry,
                Vec3::splat(rng.range_f32(0.92, 1.14)),
                tint,
                [0.54, 0.34, 0.0, 15.0],
                440.0,
                680.0,
                220.0,
            );
            out.push_collider(
                ArtifactKind::CommDish,
                Vec3::new(x, y + 1.65, z),
                Vec3::new(1.25, 1.75, 1.25),
                ry,
                true,
            );
            out.artifacts.push(DressingArtifact {
                kind: ArtifactKind::CommDish,
                position: Vec3::new(x, y, z),
                footprint_radius: 1.7,
                solid: true,
            });
        }
        ArtifactKind::LampPost => {
            out.push_vis(
                MeshId::LampPost,
                Vec3::new(x, y - 0.06, z),
                ry,
                Vec3::ONE,
                concrete_tint(map.biome, 0.94),
                [0.46, 0.42, 0.0, 2.0],
                360.0,
                520.0,
                160.0,
            );
            let head_off = ry.mul_vec3(Vec3::new(0.0, 6.25, -1.52));
            let lpos = Vec3::new(x, y, z) + head_off;
            let lcol = lamp_light_color(faction, map.biome);
            out.lights.push(PointLight::new(lpos, 26.0, lcol, 2.2));
            out.artifacts.push(DressingArtifact {
                kind: ArtifactKind::LampPost,
                position: Vec3::new(x, y, z),
                footprint_radius: 0.75,
                solid: false,
            });
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn place_wreck_and_scorch(
    out: &mut DressingWorld,
    map: &MapSpec,
    arch: &ArchitectureWorld,
    structures: &[StructureProp],
    x: f32,
    y: f32,
    z: f32,
    yaw: f32,
    is_fighter: bool,
    faction: Faction,
    rng: &mut Rng,
) {
    let n = map.terrain_normal(x, z);
    let align = Quat::from_rotation_arc(Vec3::Y, n);
    let rot = align * Quat::from_rotation_y(yaw);
    let crater_scale = if is_fighter {
        rng.range_f32(4.6, 5.6)
    } else {
        rng.range_f32(4.2, 5.0)
    };
    // Biome-harmonized scorch crater grounded beneath the wreckage
    out.push_vis(
        MeshId::ShellCrater,
        Vec3::new(x, y + 0.03, z),
        rot,
        Vec3::new(crater_scale, 1.25, crater_scale),
        crater_tint(map.biome, 0.72),
        [0.05, 0.94, 0.0, 13.0],
        480.0,
        780.0,
        0.0,
    );
    out.artifacts.push(DressingArtifact {
        kind: ArtifactKind::ShellCrater,
        position: Vec3::new(x, y, z),
        footprint_radius: crater_scale,
        solid: false,
    });

    let hull_tint = match faction {
        Faction::Vanguard => [0.58, 0.66, 0.74, 1.0],
        Faction::Dominion => [0.64, 0.44, 0.44, 1.0],
        Faction::Neutral => [0.56, 0.54, 0.52, 1.0],
    };

    if is_fighter {
        out.push_vis(
            MeshId::FighterWreck,
            Vec3::new(x, y - 0.34, z),
            rot,
            Vec3::splat(1.05),
            hull_tint,
            [0.48, 0.52, 0.0, 15.0],
            520.0,
            880.0,
            260.0,
        );
        out.push_collider(
            ArtifactKind::FighterWreck,
            Vec3::new(x, y + 1.15, z),
            Vec3::new(2.7, 1.25, 3.6),
            rot,
            true,
        );
        out.artifacts.push(DressingArtifact {
            kind: ArtifactKind::FighterWreck,
            position: Vec3::new(x, y, z),
            footprint_radius: 4.5,
            solid: true,
        });
    } else {
        out.push_vis(
            MeshId::TankWreck,
            Vec3::new(x, y - 0.24, z),
            rot,
            Vec3::splat(1.02),
            hull_tint,
            [0.44, 0.56, 0.0, 2.0],
            520.0,
            880.0,
            260.0,
        );
        out.push_collider(
            ArtifactKind::TankWreck,
            Vec3::new(x, y + 1.00, z),
            Vec3::new(2.35, 1.05, 3.45),
            rot,
            true,
        );
        out.artifacts.push(DressingArtifact {
            kind: ArtifactKind::TankWreck,
            position: Vec3::new(x, y, z),
            footprint_radius: 4.2,
            solid: true,
        });
    }

    // Warm smoldering fire ember glow at crash core + dark rising smoke plume visible from mid/overview!
    out.push_add(
        MeshId::ExplosionSphere,
        Vec3::new(x, y + 1.05, z),
        Quat::from_rotation_y(yaw),
        Vec3::new(1.15, 0.85, 1.15),
        [1.0, 0.36, 0.08, 0.36],
        [0.0, 1.0, 1.45, 0.0],
        340.0,
        520.0,
    );
    out.push_add(
        MeshId::CloudPuff,
        Vec3::new(x, y + 5.6, z),
        Quat::from_rotation_y(yaw + 0.5),
        Vec3::new(3.2, 4.8, 3.2),
        [0.12, 0.11, 0.11, 0.62],
        [0.0, 0.96, 0.04, 5.0],
        580.0,
        960.0,
    );
    out.lights.push(PointLight::new(
        Vec3::new(x, y + 2.1, z),
        22.0,
        [1.0, 0.44, 0.14],
        1.7,
    ));

    // 2–3 non-colliding charred armor debris fragments scattered around the scorch rim (dry & clear!)
    let ry = Quat::from_rotation_y(yaw);
    for di in 0..3 {
        let a = (di as f32) * 2.15 + rng.range_f32(-0.4, 0.4);
        let dist = rng.range_f32(3.8, 6.0);
        let off = ry.mul_vec3(Vec3::new(a.cos() * dist, 0.0, a.sin() * dist));
        let dx = x + off.x;
        let dz = z + off.z;
        let dy = map.terrain_height(dx, dz);
        if map.liquid_level.is_some_and(|ly| dy < ly + 1.0) {
            continue;
        }
        if !is_world_placement_clear(map, arch, structures, Vec3::new(dx, dy, dz), 0.5) {
            continue;
        }
        let dn = map.terrain_normal(dx, dz);
        let drot = Quat::from_rotation_arc(Vec3::Y, dn)
            * Quat::from_euler_yxz(a, rng.range_f32(-0.2, 0.2), rng.range_f32(-0.2, 0.2));
        out.push_vis(
            MeshId::Cube,
            Vec3::new(dx, dy + 0.10, dz),
            drot,
            Vec3::new(rng.range_f32(0.7, 1.4), 0.16, rng.range_f32(0.5, 1.1)),
            [0.20, 0.19, 0.20, 1.0],
            [0.42, 0.62, 0.0, 2.0],
            170.0,
            230.0,
            0.0,
        );
        out.artifacts.push(DressingArtifact {
            kind: ArtifactKind::ScatteredDebris,
            position: Vec3::new(dx, dy, dz),
            footprint_radius: 0.7,
            solid: false,
        });
    }
}

#[inline(never)]
fn generate_outdoor_dressing(
    map: &MapSpec,
    command_posts: &[CommandPostState],
    arch: &ArchitectureWorld,
    structures: &[StructureProp],
    natural_obstacles: &[NaturalObstacle],
) -> DressingWorld {
    let mut out = DressingWorld {
        artifacts: Vec::with_capacity(280),
        colliders: Vec::with_capacity(140),
        visuals: Vec::with_capacity(560),
        visual_meta: Vec::with_capacity(560),
        additive_visuals: Vec::with_capacity(32),
        additive_meta: Vec::with_capacity(32),
        lights: Vec::with_capacity(48),
    };
    let mut rng = Rng::from_seed(map.seed ^ SALT_DRESSING_RNG);
    let home_shoulders = collect_home_tank_shoulders(map);
    let size_mul = match map.map_size {
        MapSize::Small => 0.78f32,
        MapSize::Medium => 1.00f32,
        MapSize::Large => 1.25f32,
    };

    let cps = command_posts;
    let center_pos = cps
        .get(map.center_cp_idx())
        .map_or(Vec3::ZERO, |c| c.position);

    // -------------------------------------------------------------------------
    // 1. Command Post Perimeter Clusters (28..45 m strictly outside 26 m CP ring)
    //    Supply depots, sandbag/jersey checkpoints, antenna masts, comm dishes, lamp posts
    // -------------------------------------------------------------------------
    for (ci, cp) in cps.iter().enumerate() {
        let faction = cp.spec.initial_faction;
        let to_center = Vec2::new(center_pos.x - cp.position.x, center_pos.z - cp.position.z);
        let base_ang = if to_center.length_squared() > 1.0 {
            to_center.y.atan2(to_center.x)
        } else {
            map.axis_yaw
        };

        // 1a. Supply depot clusters (up to 2 around each CP/outpost perimeter: 22..46 m!)
        let mut depots = 0usize;
        for attempt in 0..18 {
            if depots >= 2 {
                break;
            }
            let ang = base_ang + 0.8 + (attempt as f32) * 0.36 + rng.range_f32(-0.14, 0.14);
            let dist = rng.range_f32(23.5, 46.0);
            let x = cp.position.x + ang.cos() * dist;
            let z = cp.position.z + ang.sin() * dist;
            if let Some((y, _)) = outdoor_slot_clear(
                map,
                arch,
                structures,
                &home_shoulders,
                natural_obstacles,
                &out,
                x,
                z,
                2.6,
                3.5,
                0.0,
                0.82,
                true,
            ) {
                place_supply_depot(
                    &mut out,
                    map,
                    arch,
                    structures,
                    x,
                    y,
                    z,
                    -ang + 1.57,
                    faction,
                    &mut rng,
                );
                depots += 1;
            }
        }

        // 1b. Defensive sandbag / jersey barriers facing the front line (up to 3 per CP)
        let mut barricades = 0usize;
        for attempt in 0..18 {
            if barricades >= 3 {
                break;
            }
            let ang = base_ang + ((attempt as f32) - 8.5) * 0.34 + rng.range_f32(-0.12, 0.12);
            let dist = rng.range_f32(22.0, 42.0);
            let x = cp.position.x + ang.cos() * dist;
            let z = cp.position.z + ang.sin() * dist;
            if let Some((y, _)) = outdoor_slot_clear(
                map,
                arch,
                structures,
                &home_shoulders,
                natural_obstacles,
                &out,
                x,
                z,
                2.0,
                3.0,
                0.0,
                0.81,
                true,
            ) {
                let face_yaw = (cp.position.x - x).atan2(cp.position.z - z);
                let is_jersey = (ci + attempt) % 2 == 0;
                place_barricade(&mut out, map, x, y, z, face_yaw, is_jersey, &mut rng);
                barricades += 1;
            }
        }

        // 1c. Antenna mast OR Comm dish near each CP/outpost perimeter
        let comms_kind = if ci % 2 == 0 {
            ArtifactKind::AntennaMast
        } else {
            ArtifactKind::CommDish
        };
        for attempt in 0..16 {
            let ang = base_ang - 1.35 + (attempt as f32) * 0.42;
            let dist = rng.range_f32(23.0, 46.0);
            let x = cp.position.x + ang.cos() * dist;
            let z = cp.position.z + ang.sin() * dist;
            if let Some((y, _)) = outdoor_slot_clear(
                map,
                arch,
                structures,
                &home_shoulders,
                natural_obstacles,
                &out,
                x,
                z,
                1.8,
                3.0,
                0.0,
                0.80,
                true,
            ) {
                place_comms_or_lamp(&mut out, map, x, y, z, -ang, comms_kind, faction, &mut rng);
                break;
            }
        }

        // 1d. 2 Illuminated LampPosts around each CP/outpost perimeter (with working PointLights!)
        let mut lamps = 0usize;
        for attempt in 0..18 {
            if lamps >= 2 {
                break;
            }
            let ang = base_ang + 0.55 + (attempt as f32) * 0.36;
            let dist = rng.range_f32(21.5, 42.0);
            let x = cp.position.x + ang.cos() * dist;
            let z = cp.position.z + ang.sin() * dist;
            if let Some((y, _)) = outdoor_slot_clear(
                map,
                arch,
                structures,
                &home_shoulders,
                natural_obstacles,
                &out,
                x,
                z,
                0.9,
                2.0,
                0.0,
                0.78,
                true,
            ) {
                let face_cp_yaw =
                    (cp.position.x - x).atan2(cp.position.z - z) + core::f32::consts::PI;
                place_comms_or_lamp(
                    &mut out,
                    map,
                    x,
                    y,
                    z,
                    face_cp_yaw,
                    ArtifactKind::LampPost,
                    faction,
                    &mut rng,
                );
                lamps += 1;
            }
        }
    }

    // -------------------------------------------------------------------------
    // 2. Compound & Building Perimeter Dressing (Lamp posts, Metal fences, Crates/Barrels)
    //    Strictly outside building solid walls AND >= 6 m clear of every doorway nav node/edge!
    // -------------------------------------------------------------------------
    let max_compound_lamps = (10.0 * size_mul).round() as usize;
    let max_fences = (14.0 * size_mul).round() as usize;
    let mut placed_comp_lamps = 0usize;
    let mut placed_fences = 0usize;

    for (bi, b) in arch.buildings.iter().enumerate() {
        let mn = b.world_aabb.min;
        let mx = b.world_aabb.max;
        let cx = (mn.x + mx.x) * 0.5;
        let cz = (mn.z + mx.z) * 0.5;
        let faction = nearest_cp_faction(cps, cx, cz);

        // Compound corner LampPost facing the courtyard/building perimeter (strictly outside compounds & doors!)
        if placed_comp_lamps < max_compound_lamps {
            let corners = [
                (mn.x - 4.2, mn.z - 4.2),
                (mx.x + 4.2, mn.z - 4.2),
                (mn.x - 4.2, mx.z + 4.2),
                (mx.x + 4.2, mx.z + 4.2),
            ];
            for k in 0..4 {
                let (lx, lz) = corners[(bi + k) % 4];
                if let Some((ly, _)) = outdoor_slot_clear(
                    map,
                    arch,
                    structures,
                    &home_shoulders,
                    natural_obstacles,
                    &out,
                    lx,
                    lz,
                    1.0,
                    2.0,
                    13.5,
                    0.78,
                    true,
                ) {
                    let yaw = (cx - lx).atan2(cz - lz) + core::f32::consts::PI;
                    place_comms_or_lamp(
                        &mut out,
                        map,
                        lx,
                        ly,
                        lz,
                        yaw,
                        ArtifactKind::LampPost,
                        faction,
                        &mut rng,
                    );
                    placed_comp_lamps += 1;
                    break;
                }
            }
        }

        // Linked perimeter MetalFence panels OR tactical SupplyCrate/Sandbag cover flanking compounds
        if placed_fences < max_fences && bi % 2 == 0 {
            let fx_mid = mx.x + 5.6;
            let fz_mid = cz;
            for seg in 0..2 {
                if placed_fences >= max_fences {
                    break;
                }
                let fz = fz_mid + ((seg as f32) - 0.5) * 4.55;
                if let Some((fy, n)) = outdoor_slot_clear(
                    map,
                    arch,
                    structures,
                    &home_shoulders,
                    natural_obstacles,
                    &out,
                    fx_mid,
                    fz,
                    2.4,
                    3.2,
                    15.0,
                    0.84,
                    true,
                ) {
                    let rot = Quat::from_rotation_arc(Vec3::Y, n)
                        * Quat::from_rotation_y(core::f32::consts::FRAC_PI_2);
                    out.push_vis(
                        MeshId::MetalFence,
                        Vec3::new(fx_mid, fy - 0.06, fz),
                        rot,
                        Vec3::ONE,
                        [0.64, 0.68, 0.72, 1.0],
                        [0.52, 0.42, 0.0, 2.0],
                        300.0,
                        460.0,
                        150.0,
                    );
                    out.push_collider(
                        ArtifactKind::MetalFence,
                        Vec3::new(fx_mid, fy + 1.15, fz),
                        Vec3::new(2.20, 1.18, 0.24),
                        rot,
                        false,
                    );
                    out.artifacts.push(DressingArtifact {
                        kind: ArtifactKind::MetalFence,
                        position: Vec3::new(fx_mid, fy, fz),
                        footprint_radius: 2.25,
                        solid: true,
                    });
                    placed_fences += 1;
                }
            }
        } else {
            // Compound-flank crate/sandbag tactical cover outside non-doorway sides
            for &(ox, oz) in &[
                (mn.x - 4.4, cz),
                (mx.x + 4.4, cz),
                (cx, mn.z - 4.4),
                (cx, mx.z + 4.4),
            ] {
                if let Some((py, _)) = outdoor_slot_clear(
                    map,
                    arch,
                    structures,
                    &home_shoulders,
                    natural_obstacles,
                    &out,
                    ox,
                    oz,
                    2.2,
                    2.6,
                    14.0,
                    0.82,
                    true,
                ) {
                    let yaw = (cx - ox).atan2(cz - oz);
                    if rng.next_bool(0.55) {
                        place_barricade(
                            &mut out,
                            map,
                            ox,
                            py,
                            oz,
                            yaw,
                            rng.next_bool(0.5),
                            &mut rng,
                        );
                    } else {
                        place_supply_depot(
                            &mut out, map, arch, structures, ox, py, oz, yaw, faction, &mut rng,
                        );
                    }
                    break;
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 3. Assault Corridor Shoulders & Checkpoints (Jersey barriers, Sandbags, Comm dishes)
    // -------------------------------------------------------------------------
    let max_road_props = (22.0 * size_mul).round() as usize;
    let mut road_props = 0usize;
    for i in 0..cps.len() {
        for j in (i + 1)..cps.len() {
            if road_props >= max_road_props {
                break;
            }
            let a = Vec2::new(cps[i].position.x, cps[i].position.z);
            let b = Vec2::new(cps[j].position.x, cps[j].position.z);
            let seg = b - a;
            let len = seg.length();
            if !(90.0..=520.0).contains(&len) {
                continue;
            }
            let dir = seg / len;
            let right = Vec2::new(-dir.y, dir.x);
            let road_yaw = dir.x.atan2(dir.y);

            for &t in &[0.32f32, 0.50, 0.68] {
                if road_props >= max_road_props {
                    break;
                }
                let side = if rng.next_bool(0.5) { 1.0f32 } else { -1.0 };
                let lat = rng.range_f32(12.5, 22.0);
                let p = a + seg * t + right * (side * lat);
                if let Some((y, _)) = outdoor_slot_clear(
                    map,
                    arch,
                    structures,
                    &home_shoulders,
                    natural_obstacles,
                    &out,
                    p.x,
                    p.y,
                    2.2,
                    3.0,
                    0.0,
                    0.84,
                    true,
                ) {
                    let faction = nearest_cp_faction(cps, p.x, p.y);
                    let roll = rng.next_f32();
                    if roll < 0.44 {
                        place_barricade(
                            &mut out,
                            map,
                            p.x,
                            y,
                            p.y,
                            road_yaw + rng.range_f32(-0.35, 0.35),
                            true,
                            &mut rng,
                        );
                    } else if roll < 0.80 {
                        place_barricade(
                            &mut out,
                            map,
                            p.x,
                            y,
                            p.y,
                            road_yaw + rng.range_f32(-0.4, 0.4),
                            false,
                            &mut rng,
                        );
                    } else {
                        place_supply_depot(
                            &mut out,
                            map,
                            arch,
                            structures,
                            p.x,
                            y,
                            p.y,
                            road_yaw + 1.57,
                            faction,
                            &mut rng,
                        );
                    }
                    road_props += 1;
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 4. Frontline Wreckage (Burned-out Hover Tank Hulls & Crashed Starfighters + Smoking Craters)
    //    Clustered along the mid-map contested front line & flanking battle zones!
    // -------------------------------------------------------------------------
    let target_tanks = (3.0 * size_mul).round() as usize;
    let target_fighters = (2.5 * size_mul).round() as usize;
    let mut placed_tanks = 0usize;
    let mut placed_fighters = 0usize;

    let max_prop_y = cps
        .iter()
        .map(|c| c.position.y)
        .fold(f32::NEG_INFINITY, f32::max)
        + 18.0;

    for attempt in 0..180 {
        if placed_tanks >= target_tanks && placed_fighters >= target_fighters {
            break;
        }
        let is_fighter =
            placed_tanks >= target_tanks || (placed_fighters < target_fighters && attempt % 2 == 1);
        // Concentrate on walkable valley floor & approaches (`24..165 m` around center CP)
        let ang = rng.range_f32(0.0, TAU);
        let dist = rng.range_f32(24.0, if is_fighter { 165.0 } else { 145.0 });
        let x = center_pos.x + ang.cos() * dist;
        let z = center_pos.z + ang.sin() * dist;
        let fp = if is_fighter { 3.8 } else { 3.6 };
        if let Some((y, _)) = outdoor_slot_clear(
            map,
            arch,
            structures,
            &home_shoulders,
            natural_obstacles,
            &out,
            x,
            z,
            fp,
            3.5,
            0.0,
            0.87,
            true,
        ) {
            if y > max_prop_y || terrain_curvature_local(map, x, z, y) > 0.95 {
                continue;
            }
            let faction = if rng.next_bool(0.5) {
                Faction::Vanguard
            } else {
                Faction::Dominion
            };
            place_wreck_and_scorch(
                &mut out,
                map,
                arch,
                structures,
                x,
                y,
                z,
                rng.range_f32(0.0, TAU),
                is_fighter,
                faction,
                &mut rng,
            );
            if is_fighter {
                placed_fighters += 1;
            } else {
                placed_tanks += 1;
            }
        }
    }

    // -------------------------------------------------------------------------
    // 4b. Frontline Tactical Field Cover (Sandbags, Jersey Barriers & Supply Caches)
    //     Scattered organically around the contested front line so even rugged Small maps have cover!
    // -------------------------------------------------------------------------
    let target_field_cover = (11.0 * size_mul).round() as usize;
    let mut placed_field = 0usize;
    for _ in 0..110 {
        if placed_field >= target_field_cover || out.visuals.len() + 6 > MAX_DRESSING_VISUALS {
            break;
        }
        let anchor = if rng.next_bool(0.55) {
            center_pos
        } else {
            cps[(rng.next_u32() as usize) % cps.len().max(1)].position
        };
        let ang = rng.range_f32(0.0, TAU);
        let dist = rng.range_f32(32.0, 145.0);
        let x = anchor.x + ang.cos() * dist;
        let z = anchor.z + ang.sin() * dist;
        if let Some((y, _)) = outdoor_slot_clear(
            map,
            arch,
            structures,
            &home_shoulders,
            natural_obstacles,
            &out,
            x,
            z,
            2.4,
            4.5,
            14.0,
            0.80,
            true,
        ) {
            if y > max_prop_y || terrain_curvature_local(map, x, z, y) > 1.05 {
                continue;
            }
            let faction = nearest_cp_faction(cps, x, z);
            let face = (center_pos.x - x).atan2(center_pos.z - z);
            if rng.next_bool(0.35) {
                place_supply_depot(
                    &mut out, map, arch, structures, x, y, z, face, faction, &mut rng,
                );
            } else {
                place_barricade(&mut out, map, x, y, z, face, rng.next_bool(0.45), &mut rng);
            }
            placed_field += 1;
        }
    }

    // -------------------------------------------------------------------------
    // 5. Artillery Shell Craters & Scattered Frontline Debris (Flat-Ground, Biome-Blended!)
    // -------------------------------------------------------------------------
    let target_craters = (16.0 * size_mul).round() as usize;
    let mut placed_craters = 0usize;
    for _ in 0..180 {
        if placed_craters >= target_craters || out.visuals.len() + 2 > MAX_DRESSING_VISUALS {
            break;
        }
        let anchor = if rng.next_bool(0.65) {
            center_pos
        } else {
            cps[(rng.next_u32() as usize) % cps.len().max(1)].position
        };
        let ang = rng.range_f32(0.0, TAU);
        let dist = rng.range_f32(30.0, 165.0);
        let x = anchor.x + ang.cos() * dist;
        let z = anchor.z + ang.sin() * dist;
        let rad = rng.range_f32(2.2, 3.6);
        if let Some((y, n)) = outdoor_slot_clear(
            map,
            arch,
            structures,
            &home_shoulders,
            natural_obstacles,
            &out,
            x,
            z,
            rad * 0.65,
            5.0,
            12.0,
            0.93,
            false,
        ) {
            if y > max_prop_y || terrain_curvature_local(map, x, z, y) > 0.48 {
                continue;
            }
            let dup = out.artifacts.iter().any(|a| {
                a.kind == ArtifactKind::ShellCrater
                    && (a.position.x - x).hypot(a.position.z - z) < rad + a.footprint_radius + 6.0
            });
            if dup {
                continue;
            }
            let rot = Quat::from_rotation_arc(Vec3::Y, n)
                * Quat::from_rotation_y(rng.range_f32(0.0, TAU));
            let shade = rng.range_f32(0.84, 1.08);
            out.push_vis(
                MeshId::ShellCrater,
                Vec3::new(x, y + 0.02, z),
                rot,
                Vec3::new(rad, 0.95, rad),
                crater_tint(map.biome, shade),
                [0.05, 0.94, 0.0, 13.0],
                320.0,
                540.0,
                0.0,
            );
            out.artifacts.push(DressingArtifact {
                kind: ArtifactKind::ShellCrater,
                position: Vec3::new(x, y, z),
                footprint_radius: rad,
                solid: false,
            });
            placed_craters += 1;
        }
    }

    out
}

/// Indoor Base dressing: places supply crates, fuel barrels, glowing `TechConsole` terminals,
/// and low floor cable runs neatly along solid room walls strictly clear of doorways, blast doors,
/// Command Posts, hangar launch bays, and AI navigation lanes.
#[inline(never)]
fn generate_indoor_dressing(
    map: &MapSpec,
    command_posts: &[CommandPostState],
    arch: &ArchitectureWorld,
) -> DressingWorld {
    let mut out = DressingWorld {
        artifacts: Vec::with_capacity(140),
        colliders: Vec::with_capacity(80),
        visuals: Vec::with_capacity(200),
        visual_meta: Vec::with_capacity(200),
        additive_visuals: Vec::new(),
        additive_meta: Vec::new(),
        lights: Vec::with_capacity(24),
    };
    let mut rng = Rng::from_seed(map.seed ^ SALT_DRESSING_RNG ^ 0x494E_444F_4F52);
    let mat_armor = [0.46, 0.38, 0.0, 2.0];
    let mat_tech = [0.58, 0.28, 0.0, 15.0];

    let indoor_slot_clear = |out: &DressingWorld, x: f32, y: f32, z: f32, r: f32| -> bool {
        let p = Vec2::new(x, z);
        // 1. Must be on a valid floor and not clipping any existing wall/pillar
        if arch.overlaps_solid(Vec3::new(x, y, z), 0.72, 1.85) {
            return false;
        }
        // 2. Keep generous clearance from all Command Post pedestals (`>= 11.0 m + r`,
        //    ensuring zero room crates/barrels/consoles touch a CP plinth rim!)
        for cp in command_posts {
            let min_d = 11.0 + r;
            let dx = x - cp.position.x;
            let dz = z - cp.position.z;
            if dx * dx + dz * dz < min_d * min_d {
                return false;
            }
        }
        // 3. Keep wide clearance from all timed Blast Doors
        for door in &arch.blast_doors {
            let min_d = 5.6 + r;
            let dx = x - door.center.x;
            let dz = z - door.center.z;
            if dx * dx + dz * dz < min_d * min_d {
                return false;
            }
        }
        // 4. Keep clear of Hangar Bay Starfighter spawns & central launch lane
        for bay in arch.hangar_bays.iter().flatten() {
            let sdx = x - bay.ship_spawn.x;
            let sdz = z - bay.ship_spawn.z;
            if sdx * sdx + sdz * sdz < (10.5 + r).powi(2) {
                return false;
            }
            let mdx = x - bay.mouth_center.x;
            let mdz = z - bay.mouth_center.z;
            if mdx * mdx + mdz * mdz < (10.5 + r).powi(2) {
                return false;
            }
        }
        // 5. Keep clear of every NavGraph waypoint and walk-lane edge (doorways + corridors!)
        let node_r2 = (2.8 + r).powi(2);
        for nd in &arch.nav.nodes {
            let dx = x - nd.pos.x;
            let dz = z - nd.pos.z;
            if dx * dx + dz * dz < node_r2 {
                return false;
            }
        }
        let edge_r = 2.2 + r;
        for &(u, v, _) in &arch.nav.edges {
            if let (Some(na), Some(nb)) = (
                arch.nav.nodes.get(u as usize),
                arch.nav.nodes.get(v as usize),
            ) {
                let a = Vec2::new(na.pos.x, na.pos.z);
                let b = Vec2::new(nb.pos.x, nb.pos.z);
                if dist_point_to_segment_2d(p, a, b) < edge_r {
                    return false;
                }
            }
        }
        // 6. Keep clear of other placed indoor solid artifacts
        !out.overlaps_existing_solid(x, z, r)
    };

    // Place room-edge dressing in all non-corridor rooms (`kind` 1=Atrium, 2=Hangar, 3=Wing, 4=Aux)
    for rect in &arch.floorplan_rects {
        if rect.kind == 0 || rect.kind == 5 {
            continue;
        }
        let w = rect.max_x - rect.min_x;
        let d = rect.max_z - rect.min_z;
        if w < 10.0 || d < 10.0 {
            continue;
        }
        let cx = (rect.min_x + rect.max_x) * 0.5;
        let cz = (rect.min_z + rect.max_z) * 0.5;
        let Some(floor_y) = arch.ground_floor_y(cx, cz) else {
            continue;
        };
        let faction = nearest_cp_faction(command_posts, cx, cz);

        // Candidate wall-backing slots along all 4 walls `(pos_x, pos_z, wall_probe_x, wall_probe_z, face_yaw)`
        let inset = 1.28f32;
        let c_off = 2.4f32;
        let qx1 = rect.min_x + w * 0.28;
        let qx2 = rect.min_x + w * 0.72;
        let qz1 = rect.min_z + d * 0.28;
        let qz2 = rect.min_z + d * 0.72;
        let mut slots = [
            // North wall (-Z), facing +Z (yaw = PI)
            (
                rect.min_x + c_off,
                rect.min_z + inset,
                rect.min_x + c_off,
                rect.min_z,
                core::f32::consts::PI,
            ),
            (
                qx1,
                rect.min_z + inset,
                qx1,
                rect.min_z,
                core::f32::consts::PI,
            ),
            (
                qx2,
                rect.min_z + inset,
                qx2,
                rect.min_z,
                core::f32::consts::PI,
            ),
            (
                rect.max_x - c_off,
                rect.min_z + inset,
                rect.max_x - c_off,
                rect.min_z,
                core::f32::consts::PI,
            ),
            // South wall (+Z), facing -Z (yaw = 0)
            (
                rect.min_x + c_off,
                rect.max_z - inset,
                rect.min_x + c_off,
                rect.max_z,
                0.0,
            ),
            (qx1, rect.max_z - inset, qx1, rect.max_z, 0.0),
            (qx2, rect.max_z - inset, qx2, rect.max_z, 0.0),
            (
                rect.max_x - c_off,
                rect.max_z - inset,
                rect.max_x - c_off,
                rect.max_z,
                0.0,
            ),
            // West wall (-X), facing +X (yaw = -FRAC_PI_2)
            (
                rect.min_x + inset,
                rect.min_z + c_off,
                rect.min_x,
                rect.min_z + c_off,
                -core::f32::consts::FRAC_PI_2,
            ),
            (
                rect.min_x + inset,
                qz1,
                rect.min_x,
                qz1,
                -core::f32::consts::FRAC_PI_2,
            ),
            (
                rect.min_x + inset,
                qz2,
                rect.min_x,
                qz2,
                -core::f32::consts::FRAC_PI_2,
            ),
            (
                rect.min_x + inset,
                rect.max_z - c_off,
                rect.min_x,
                rect.max_z - c_off,
                -core::f32::consts::FRAC_PI_2,
            ),
            // East wall (+X), facing -X (yaw = +FRAC_PI_2)
            (
                rect.max_x - inset,
                rect.min_z + c_off,
                rect.max_x,
                rect.min_z + c_off,
                core::f32::consts::FRAC_PI_2,
            ),
            (
                rect.max_x - inset,
                qz1,
                rect.max_x,
                qz1,
                core::f32::consts::FRAC_PI_2,
            ),
            (
                rect.max_x - inset,
                qz2,
                rect.max_x,
                qz2,
                core::f32::consts::FRAC_PI_2,
            ),
            (
                rect.max_x - inset,
                rect.max_z - c_off,
                rect.max_x,
                rect.max_z - c_off,
                core::f32::consts::FRAC_PI_2,
            ),
        ];

        // Deterministic shuffle via Fisher-Yates so rooms have varied prop arrangements
        for i in (1..slots.len()).rev() {
            let j = (rng.next_u32() as usize) % (i + 1);
            slots.swap(i, j);
        }

        let room_cap = match rect.kind {
            1 | 2 => 8usize, // Atrium & Hangar Bay (dress all solid corners & side walls!)
            3 => 5usize,     // Wing Command
            _ => 3usize,     // Aux Room
        };
        let mut placed_in_room = 0usize;

        for &(sx, sz, wx, wz, yaw) in &slots {
            if placed_in_room >= room_cap || out.visuals.len() + 4 > MAX_DRESSING_VISUALS {
                break;
            }
            // Confirm a real solid room wall backs this slot (never float in front of an archway!)
            if !arch.overlaps_solid(Vec3::new(wx, floor_y + 0.5, wz), 0.48, 1.5) {
                continue;
            }
            if !indoor_slot_clear(&out, sx, floor_y, sz, 0.95) {
                continue;
            }

            let ry = Quat::from_rotation_y(yaw);
            let roll = rng.next_f32();
            if roll < 0.38 {
                // Glowing Tactical TechConsole facing into the room
                let screen_tint = match faction {
                    Faction::Vanguard => [0.68, 0.88, 1.0, 1.0],
                    Faction::Dominion => [1.0, 0.56, 0.48, 1.0],
                    Faction::Neutral => [0.76, 0.94, 0.86, 1.0],
                };
                out.push_vis(
                    MeshId::TechConsole,
                    Vec3::new(sx, floor_y, sz),
                    ry,
                    Vec3::ONE,
                    screen_tint,
                    mat_tech,
                    160.0,
                    220.0,
                    0.0,
                );
                out.push_collider(
                    ArtifactKind::TechConsole,
                    Vec3::new(sx, floor_y + 0.68, sz),
                    Vec3::new(0.82, 0.70, 0.48),
                    ry,
                    false,
                );
                out.artifacts.push(DressingArtifact {
                    kind: ArtifactKind::TechConsole,
                    position: Vec3::new(sx, floor_y, sz),
                    footprint_radius: 1.0,
                    solid: true,
                });
                if out.lights.len() < 18 {
                    let fwd = ry.mul_vec3(Vec3::new(0.0, 1.35, -0.55));
                    out.lights.push(PointLight::new(
                        Vec3::new(sx, floor_y, sz) + fwd,
                        11.0,
                        [screen_tint[0], screen_tint[1], screen_tint[2]],
                        0.95,
                    ));
                }
            } else if roll < 0.74 {
                // Armored SupplyCrate + optional small stacked AmmoCase
                let sc = Vec3::new(1.55, 1.12, 1.15);
                let tint = faction_prop_tint(faction, map.biome, rng.range_f32(0.90, 1.12));
                out.push_vis(
                    MeshId::SupplyCrate,
                    Vec3::new(sx, floor_y, sz),
                    ry,
                    sc,
                    tint,
                    mat_armor,
                    160.0,
                    220.0,
                    0.0,
                );
                out.push_collider(
                    ArtifactKind::SupplyCrate,
                    Vec3::new(sx, floor_y + sc.y * 0.5, sz),
                    sc * 0.49,
                    ry,
                    false,
                );
                out.artifacts.push(DressingArtifact {
                    kind: ArtifactKind::SupplyCrate,
                    position: Vec3::new(sx, floor_y, sz),
                    footprint_radius: 1.05,
                    solid: true,
                });
                if rng.next_bool(0.50) {
                    out.push_vis(
                        MeshId::SupplyCrate,
                        Vec3::new(sx, floor_y + sc.y - 0.02, sz),
                        Quat::from_rotation_y(yaw + 0.18),
                        Vec3::new(0.95, 0.58, 0.75),
                        shade_rgb([0.46, 0.50, 0.54], 1.0),
                        mat_armor,
                        130.0,
                        180.0,
                        0.0,
                    );
                }
            } else {
                // Pair of Industrial FuelBarrels tucked cleanly against the wall
                let bcol = barrel_tint(faction, &mut rng);
                for &ox in &[-0.42f32, 0.42] {
                    let off = ry.mul_vec3(Vec3::new(ox, 0.0, 0.0));
                    out.push_vis(
                        MeshId::FuelBarrel,
                        Vec3::new(sx + off.x, floor_y, sz + off.z),
                        ry,
                        Vec3::new(1.08, 1.16, 1.08),
                        bcol,
                        mat_tech,
                        150.0,
                        200.0,
                        0.0,
                    );
                }
                out.push_collider(
                    ArtifactKind::FuelBarrel,
                    Vec3::new(sx, floor_y + 0.58, sz),
                    Vec3::new(0.84, 0.58, 0.46),
                    ry,
                    false,
                );
                out.artifacts.push(DressingArtifact {
                    kind: ArtifactKind::FuelBarrel,
                    position: Vec3::new(sx, floor_y, sz),
                    footprint_radius: 0.95,
                    solid: true,
                });
            }

            // Add a flat visual-only floor CableRun ribbon extending parallel along the wall!
            let cab_off = ry.mul_vec3(Vec3::new(0.0, 0.04, -0.78));
            out.push_vis(
                MeshId::Cube,
                Vec3::new(sx + cab_off.x, floor_y + cab_off.y, sz + cab_off.z),
                ry,
                Vec3::new(3.8, 0.07, 0.22),
                [0.14, 0.16, 0.20, 1.0],
                [0.35, 0.55, 0.0, 2.0],
                120.0,
                160.0,
                0.0,
            );
            out.artifacts.push(DressingArtifact {
                kind: ArtifactKind::CableRun,
                position: Vec3::new(sx + cab_off.x, floor_y, sz + cab_off.z),
                footprint_radius: 0.3,
                solid: false,
            });
            placed_in_room += 1;
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics::{
        INFANTRY_MAX_SLOPE_COS, TANK_MAX_SLOPE_COS, move_and_slide_infantry, probe_ground_obstacle,
    };
    use crate::sim::Simulation;
    use crate::terrain_math::{
        BuildingDensity, IndoorLayoutKind, MapArchetype, MapOverrides, MapSize,
    };
    use crate::types::{GamePhase, InputState};
    use crate::world::World;

    #[test]
    fn dressing_determinism_biome_size_counts_and_indoor_rooms() {
        // 1. Seed determinism
        let wa = World::from_map(MapSpec::generate(42, MapOverrides::default()));
        let wb = World::from_map(MapSpec::generate(42, MapOverrides::default()));
        assert_eq!(wa.dressing.artifacts.len(), wb.dressing.artifacts.len());
        assert_eq!(wa.dressing.colliders.len(), wb.dressing.colliders.len());
        assert_eq!(wa.dressing.visuals.len(), wb.dressing.visuals.len());
        assert_eq!(wa.dressing.lights.len(), wb.dressing.lights.len());

        let wc = World::from_map(MapSpec::generate(999, MapOverrides::default()));
        assert_ne!(
            wa.dressing.artifacts[0].position,
            wc.dressing.artifacts[0].position
        );

        // 2. All 5 biomes & all 3 MapSizes produce rich clustered artifacts, wrecks, craters, and lamp lights
        for biome in BiomeId::ALL {
            for size in [MapSize::Small, MapSize::Medium, MapSize::Large] {
                let map = MapSpec::generate(
                    137 + (biome as u64) * 29 + (size as u64) * 7,
                    MapOverrides {
                        biome: Some(biome),
                        map_size: Some(size),
                        building_density: Some(BuildingDensity::Mixed),
                        ..MapOverrides::default()
                    },
                );
                let world = World::from_map(map);
                if size == MapSize::Medium {
                    let trees = world
                        .natural_obstacles
                        .iter()
                        .filter(|o| o.kind == crate::world::NaturalObstacleKind::Tree)
                        .count();
                    let rocks = world
                        .natural_obstacles
                        .iter()
                        .filter(|o| o.kind == crate::world::NaturalObstacleKind::RockFormation)
                        .count();
                    let logs = world
                        .natural_obstacles
                        .iter()
                        .filter(|o| {
                            matches!(
                                o.kind,
                                crate::world::NaturalObstacleKind::FallenLog
                                    | crate::world::NaturalObstacleKind::TreeStump
                            )
                        })
                        .count();
                    println!(
                        "{biome:?}/Medium: trees={trees}, bushes={}, logs_stumps={logs}, rocks={rocks}, artifacts={}, solid_colliders={}, lights={}",
                        world.foliage_bushes.len(),
                        world.dressing.artifacts.len(),
                        world.dressing.colliders.len(),
                        world.dressing.lights.len(),
                    );
                }
                let min_artifacts = match size {
                    MapSize::Small => 28,
                    MapSize::Medium => 45,
                    MapSize::Large => 48,
                };
                assert!(
                    world.dressing.artifacts.len() >= min_artifacts,
                    "{biome:?}/{size:?} expected >= {min_artifacts} artifacts, got {}",
                    world.dressing.artifacts.len()
                );
                let min_solids = match size {
                    MapSize::Small => 12,
                    MapSize::Medium => 20,
                    MapSize::Large => 20,
                };
                assert!(
                    world.dressing.colliders.len() >= min_solids,
                    "{biome:?}/{size:?} expected >= {min_solids} solid colliders, got {}",
                    world.dressing.colliders.len()
                );
                assert!(
                    !world.dressing.lights.is_empty(),
                    "{biome:?}/{size:?} expected working lamp/wreck point lights"
                );
                assert!(
                    world.dressing.visuals.len() <= MAX_DRESSING_VISUALS,
                    "{biome:?}/{size:?} exceeded dressing visual cap"
                );
                let has_wreck = world.dressing.artifacts.iter().any(|a| {
                    matches!(a.kind, ArtifactKind::TankWreck | ArtifactKind::FighterWreck)
                });
                let has_crater = world
                    .dressing
                    .artifacts
                    .iter()
                    .any(|a| a.kind == ArtifactKind::ShellCrater);
                let has_lamp = world
                    .dressing
                    .artifacts
                    .iter()
                    .any(|a| a.kind == ArtifactKind::LampPost);
                assert!(has_wreck, "{biome:?}/{size:?} missing battlefield wreckage");
                assert!(has_crater, "{biome:?}/{size:?} missing shell craters");
                assert!(has_lamp, "{biome:?}/{size:?} missing compound lamp posts");
            }
        }

        // 3. Indoor Base layouts place crates, barrels, consoles & cables cleanly inside rooms
        for (i, layout) in IndoorLayoutKind::ALL.iter().enumerate() {
            let map = MapSpec::generate(
                300 + (i as u64) * 17,
                MapOverrides {
                    building_density: Some(BuildingDensity::Indoor),
                    indoor_layout: Some(*layout),
                    ..MapOverrides::default()
                },
            );
            let world = World::from_map(map);
            assert!(
                world.dressing.artifacts.len() >= 16,
                "Indoor {layout:?} expected >= 16 room props, got {}",
                world.dressing.artifacts.len()
            );
            assert!(
                world
                    .dressing
                    .artifacts
                    .iter()
                    .any(|a| a.kind == ArtifactKind::TechConsole
                        || a.kind == ArtifactKind::SupplyCrate),
                "Indoor {layout:?} missing consoles/crates"
            );
            // Verify zero indoor props intrude on blast doors or CPs or initial trooper spawns
            for a in &world.dressing.artifacts {
                for door in &world.arch.blast_doors {
                    let d = (a.position.x - door.center.x).hypot(a.position.z - door.center.z);
                    assert!(
                        d >= 5.0,
                        "Indoor {layout:?} prop {:?} blocks blast door ({d:.1}m)",
                        a.kind
                    );
                }
                for cp in &world.command_posts {
                    let d = (a.position.x - cp.position.x).hypot(a.position.z - cp.position.z);
                    assert!(
                        d >= 10.5,
                        "Indoor {layout:?} prop {:?} too close to CP pedestal rim ({d:.1}m < 10.5m)",
                        a.kind
                    );
                }
            }
            for t in &world.troopers {
                if t.cruiser_home.is_none() {
                    assert!(
                        !world.overlaps_any_structure(t.position, 0.35, 1.85),
                        "Indoor {layout:?} trooper overlaps indoor dressing prop"
                    );
                }
            }
        }
    }

    #[test]
    fn outdoor_dressing_clearance_invariants_across_biomes_and_archetypes() {
        for i in 0..10usize {
            let map = MapSpec::generate(
                55 + (i as u64) * 89,
                MapOverrides {
                    biome: Some(BiomeId::ALL[i % 5]),
                    archetype: Some(MapArchetype::ALL[i % 5]),
                    building_density: Some(if i % 2 == 0 {
                        BuildingDensity::Mixed
                    } else {
                        BuildingDensity::Outdoor
                    }),
                    map_size: Some([MapSize::Small, MapSize::Medium, MapSize::Large][i % 3]),
                    ..MapOverrides::default()
                },
            );
            let world = World::from_map(map);
            for a in &world.dressing.artifacts {
                assert!(
                    world.is_placement_clear(a.position, 0.3),
                    "artifact {:?} failed World::is_placement_clear on seed {} (flags={:#b})",
                    a.kind,
                    world.seed,
                    world.placement_clearance_flags(a.position, 0.3)
                );
                if let Some(ly) = world.map.liquid_level {
                    assert!(
                        a.position.y >= ly + 0.8,
                        "artifact {:?} submerged in liquid on seed {}",
                        a.kind,
                        world.seed
                    );
                }
                for cp in world.map.cps() {
                    let d = (a.position.x - cp.x).hypot(a.position.z - cp.z);
                    assert!(
                        d >= 18.0,
                        "artifact {:?} intrudes on CP {} ({d:.1}m)",
                        a.kind,
                        cp.id
                    );
                }
                for pad in &world.map.landing_pads {
                    let d = (a.position.x - pad.x).hypot(a.position.z - pad.z);
                    assert!(
                        d >= pad.radius + 7.5,
                        "artifact {:?} intrudes on pad {} ({d:.1}m)",
                        a.kind,
                        pad.id
                    );
                }
                if a.solid {
                    assert!(
                        !world.arch.overlaps_solid(a.position, 0.4, 1.8),
                        "solid artifact {:?} clips inside building wall",
                        a.kind
                    );
                }
            }
            for t in &world.troopers {
                if t.cruiser_home.is_none() {
                    assert!(
                        !world.overlaps_any_structure(t.position, 0.35, 1.85),
                        "initial trooper overlaps dressing on seed {}",
                        world.seed
                    );
                }
            }
        }
    }

    #[test]
    fn solid_artifacts_block_movement_bolts_los_and_trigger_ai_probe() {
        let map = MapSpec::generate(
            42,
            MapOverrides {
                biome: Some(BiomeId::VerdantHigh),
                archetype: Some(MapArchetype::CanyonCitadel),
                ..MapOverrides::default()
            },
        );
        let mut world = World::from_map(map);
        let base = world.command_posts[0].position + Vec3::new(0.0, 0.0, 18.0);
        let y = world.terrain.height(&world.map, base.x, base.z);
        world.natural_obstacles.clear();
        world.foliage_bushes.clear();
        world.dressing = DressingWorld::default();
        world.dressing.push_collider(
            ArtifactKind::CargoContainer,
            Vec3::new(base.x, y + 1.2, base.z),
            Vec3::new(2.0, 1.25, 1.3),
            Quat::IDENTITY,
            true,
        );

        // 1. Infantry movement blocked by solid cargo container
        let mut p = Vec3::new(base.x - 5.5, y, base.z);
        let mut hit = false;
        for _ in 0..60 {
            let mv = move_and_slide_infantry(
                &world,
                p,
                Vec3::new(10.0, 0.0, 0.0),
                1.0 / 60.0,
                0.52,
                1.85,
                true,
                1150.0,
            );
            p = mv.position;
            hit |= mv.hit_wall;
        }
        assert!(
            hit && p.x < base.x - 1.5,
            "container must block infantry (hit={hit}, x={})",
            p.x
        );

        // 2. Blaster raycast & LOS blocked
        let a = Vec3::new(base.x - 7.0, y + 1.4, base.z);
        let b = Vec3::new(base.x + 7.0, y + 1.4, base.z);
        assert!(
            world.raycast_solid_hit(a, b).is_some(),
            "container must stop bolts"
        );
        assert!(
            !world.has_line_of_sight(a, b),
            "tall container must block LOS"
        );

        // 3. AI obstacle probe detects solid dressing for both infantry & tanks
        let inf_probe = probe_ground_obstacle(
            &world,
            Vec3::new(base.x - 8.0, y + 1.0, base.z),
            Vec3::X,
            16.0,
            0.75,
            INFANTRY_MAX_SLOPE_COS,
            None,
        );
        assert!(inf_probe.is_some(), "AI infantry feeler must see container");
        let tank_probe = probe_ground_obstacle(
            &world,
            Vec3::new(base.x - 10.0, y + 1.4, base.z),
            Vec3::X,
            18.0,
            3.2,
            TANK_MAX_SLOPE_COS,
            None,
        );
        assert!(tank_probe.is_some(), "AI tank feeler must see container");
    }

    #[test]
    fn ai_navigation_reaches_all_cps_over_25s_without_prolonged_pinning() {
        // 1. Small Mixed battlefield: full 25 s live match verifies AI squads physically reach ALL CPs
        //    with zero prolonged pinning around dense trees, bushes, logs, and solid dressing artifacts!
        let mut sim = Simulation::new_with_overrides(
            42,
            MapOverrides {
                biome: Some(BiomeId::VerdantHigh),
                map_size: Some(MapSize::Small),
                building_density: Some(BuildingDensity::Mixed),
                ..MapOverrides::default()
            },
        );
        sim.game_phase = GamePhase::Playing;
        let cp_count = sim.world.command_posts.len();
        let mut cp_visited = vec![false; cp_count];
        let mut last_pos: Vec<Vec3> = sim.world.troopers.iter().map(|t| t.position).collect();
        let mut pinned_seconds = vec![0usize; sim.world.troopers.len()];
        let input = InputState::default();

        for sec in 0..25 {
            for _ in 0..60 {
                sim.step(1.0 / 60.0, &input);
            }
            for (ci, cp) in sim.world.command_posts.iter().enumerate() {
                if sim.world.troopers.iter().skip(1).any(|t| {
                    t.alive
                        && t.cruiser_home.is_none()
                        && t.position.distance_squared(cp.position) < 36.0 * 36.0
                }) {
                    cp_visited[ci] = true;
                }
            }
            if sec >= 3 {
                for (ti, t) in sim.world.troopers.iter().enumerate().skip(1) {
                    if !t.alive
                        || t.cruiser_home.is_some()
                        || t.in_ship_id.is_some()
                        || t.in_tank_id.is_some()
                    {
                        pinned_seconds[ti] = 0;
                        continue;
                    }
                    let moved = (t.position - last_pos[ti]).length();
                    let near_cp = sim
                        .world
                        .command_posts
                        .iter()
                        .any(|cp| t.position.distance_squared(cp.position) < 28.0 * 28.0);
                    let near_dressing_or_foliage = sim.world.dressing.colliders.iter().any(|c| {
                        t.position.distance_squared(c.bound_center) < (c.bound_radius + 6.0).powi(2)
                    }) || sim.world.natural_obstacles.iter().any(
                        |o| {
                            t.position.distance_squared(o.position)
                                < (o.footprint_radius + 6.0).powi(2)
                        },
                    );
                    if moved < 0.8 && !near_cp && near_dressing_or_foliage {
                        pinned_seconds[ti] += 1;
                    } else {
                        pinned_seconds[ti] = 0;
                    }
                }
            }
            for (ti, t) in sim.world.troopers.iter().enumerate() {
                last_pos[ti] = t.position;
            }
        }

        let visited_n = cp_visited.iter().filter(|&&v| v).count();
        assert_eq!(
            visited_n, cp_count,
            "AI must reach all {cp_count} CPs within 25s with dense foliage + dressing (visited={cp_visited:?})"
        );
        let max_pin = pinned_seconds.iter().copied().max().unwrap_or(0);
        assert!(
            max_pin < 5,
            "AI trooper suffered prolonged pinning against foliage/dressing ({max_pin}s consecutive)"
        );

        // 2. Medium Mixed battlefield: spawn an opposing attacker 75 m outside EVERY Command Post
        //    so AI actively assaults every CP (including both home CPs!) and reaches all of them within 25s!
        let mut med = Simulation::new_with_overrides(
            42,
            MapOverrides {
                biome: Some(BiomeId::VerdantHigh),
                map_size: Some(MapSize::Medium),
                building_density: Some(BuildingDensity::Mixed),
                ..MapOverrides::default()
            },
        );
        med.game_phase = GamePhase::Playing;
        let med_cps = med.world.command_posts.len();
        let mut runners: Vec<(usize, usize)> = Vec::new();
        for ci in 0..med_cps {
            let cp_owner = med.world.command_posts[ci].owner;
            let attacker_faction = if cp_owner == Faction::Vanguard {
                Faction::Dominion
            } else {
                Faction::Vanguard
            };
            let Some(ti) = med
                .world
                .troopers
                .iter()
                .enumerate()
                .skip(1)
                .find_map(|(i, t)| {
                    (t.alive
                        && t.cruiser_home.is_none()
                        && t.faction == attacker_faction
                        && !runners.iter().any(|&(used, _)| used == i))
                    .then_some(i)
                })
            else {
                continue;
            };
            let cp = med.world.command_posts[ci].position;
            let mut start = cp + Vec3::new(72.0, 0.0, 0.0);
            for k in 0..16 {
                let a = (k as f32) * (TAU / 16.0);
                let cand = Vec3::new(cp.x + a.cos() * 72.0, 0.0, cp.z + a.sin() * 72.0);
                let y = med.world.ground_support_y(cand.x, cand.z);
                let n = med.world.map.terrain_normal(cand.x, cand.z);
                let p = Vec3::new(cand.x, y, cand.z);
                if n.y >= 0.85
                    && med.world.map.liquid_level.is_none_or(|ly| y >= ly + 1.5)
                    && !med.world.overlaps_any_structure(p, 0.8, 1.85)
                {
                    start = p;
                    break;
                }
            }
            med.world.troopers[ti].position = start;
            med.world.troopers[ti].target_cp = ci;
            runners.push((ti, ci));
        }
        let mut med_visited = vec![false; med_cps];
        for _ in 0..1500 {
            for &(ti, ci) in &runners {
                med.world.troopers[ti].target_cp = ci;
            }
            med.step(1.0 / 60.0, &input);
            for (ci, cp) in med.world.command_posts.iter().enumerate() {
                if med.world.troopers.iter().skip(1).any(|t| {
                    t.alive
                        && t.cruiser_home.is_none()
                        && t.position.distance_squared(cp.position) < 34.0 * 34.0
                }) {
                    med_visited[ci] = true;
                }
            }
        }
        assert!(
            med_visited.iter().all(|&v| v),
            "Medium Mixed AI must reach all {med_cps} CPs within 25s (visited={med_visited:?})"
        );
    }
}
