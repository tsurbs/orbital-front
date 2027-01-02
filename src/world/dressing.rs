//! Seeded, Biome- and Faction-Appropriate Battlefield & Indoor Artifacts (PRD 045).
//! Places clustered supply depots, containers, barrels, ammo cases, sandbags, jersey barriers,
//! perimeter metal fences, antenna masts, comm dishes, illuminated lamp posts, cable runs,
//! burned-out hover tank hulls, crashed starfighters with smoking scorch craters, shell craters,
//! scattered debris, and indoor room/console clutter with exact OBB colliders and LOD culling.

use crate::math::{Quat, QuatExt, Rng, TAU, Vec2, Vec3};
use crate::physics::Obb;
use crate::terrain_math::{BiomeId, BuildingDensity, MapSize, MapSpec};
use crate::types::{Faction, MeshId, PointLight, RenderInstance};
use crate::world::foliage::{NaturalObstacle, VisualCullMeta, collect_home_tank_shoulders};
use crate::world::geom::{
    arch_palette, nav_edges_blocked, push_vis_cull, shade_rgb, terrain_laplacian,
};
use crate::world::{ArchitectureWorld, CommandPostState, StructureProp, is_world_placement_clear};

const SALT_DRESSING_RNG: u64 = 0x4452_4553_5349_4E47;
const SALT_CITY_DRESSING_RNG: u64 = 0x4349_5459_5552_424E;

/// Hard budget for pre-baked dressing opaque visuals (ground & indoor).
pub const MAX_DRESSING_VISUALS: usize = 960;
/// Hard budget for point lights on `city_skyline == true` maps (safely inside `MAX_POINT_LIGHTS = 32`).
pub const MAX_CITY_LIGHTS: usize = 24;
/// Reserve 8 city point-light slots for urban CP canopy gates & boulevard lamp rhythms.
const CITY_BASE_LIGHT_CAP: usize = 16;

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
        push_vis_cull(
            &mut self.visuals,
            &mut self.visual_meta,
            mesh,
            pos,
            rot,
            scale,
            color,
            material,
            cull_m,
            overview_m,
            shadow_m,
        );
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
        push_vis_cull(
            &mut self.additive_visuals,
            &mut self.additive_meta,
            mesh,
            pos,
            rot,
            scale,
            color,
            material,
            cull_m,
            overview_m,
            0.0,
        );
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
        self.colliders.push(DressingCollider {
            kind,
            obb: Obb::from_center_half(center, half, rot),
            bound_center: center,
            bound_radius: half.length() + 0.15,
            blocks_los,
        });
    }

    #[inline]
    fn push_artifact(
        &mut self,
        kind: ArtifactKind,
        position: Vec3,
        footprint_radius: f32,
        solid: bool,
    ) {
        self.artifacts.push(DressingArtifact {
            kind,
            position,
            footprint_radius,
            solid,
        });
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn push_solid_prop(
        &mut self,
        kind: ArtifactKind,
        mesh: MeshId,
        base: Vec3,
        y_off: f32,
        rot: Quat,
        scale: Vec3,
        color: [f32; 4],
        mat: [f32; 4],
        cull: [f32; 3],
        col_y: f32,
        col_half: Vec3,
        blocks_los: bool,
        footprint_r: f32,
    ) {
        self.push_vis(
            mesh,
            base + Vec3::new(0.0, y_off, 0.0),
            rot,
            scale,
            color,
            mat,
            cull[0],
            cull[1],
            cull[2],
        );
        self.push_collider(
            kind,
            base + Vec3::new(0.0, col_y, 0.0),
            col_half,
            rot,
            blocks_los,
        );
        self.push_artifact(kind, base, footprint_r, true);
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

// Indexed by BiomeId as usize: [RedCanyon, CryoTundra, VolcanicAsh, VerdantHigh, DuskSaltFlat]
const NEUTRAL_PROP_RGB: [[f32; 3]; 5] = [
    [0.68, 0.54, 0.42],
    [0.70, 0.76, 0.82],
    [0.40, 0.36, 0.34],
    [0.50, 0.56, 0.44],
    [0.62, 0.56, 0.54],
];
const SANDBAG_RGB: [[f32; 3]; 5] = [
    [0.76, 0.56, 0.40],
    [0.74, 0.76, 0.78],
    [0.44, 0.40, 0.38],
    [0.66, 0.60, 0.46],
    [0.70, 0.62, 0.56],
];
const CRATER_RGB: [[f32; 3]; 5] = [
    [0.54, 0.38, 0.28],
    [0.64, 0.68, 0.74],
    [0.22, 0.19, 0.18],
    [0.34, 0.36, 0.25],
    [0.50, 0.44, 0.42],
];
const CONCRETE_RGB: [[f32; 3]; 5] = [
    [0.76, 0.66, 0.58],
    [0.78, 0.82, 0.86],
    [0.48, 0.45, 0.44],
    [0.72, 0.74, 0.76],
    [0.72, 0.74, 0.76],
];

/// Faction-aware tactical paint tint harmonized with the active biome.
fn faction_prop_tint(faction: Faction, biome: BiomeId, shade: f32) -> [f32; 4] {
    let base = match faction {
        Faction::Vanguard => [0.66, 0.78, 0.92],
        Faction::Dominion => [0.76, 0.36, 0.34],
        Faction::Neutral => NEUTRAL_PROP_RGB[biome as usize],
    };
    shade_rgb(base, shade)
}

fn nearest_cp_faction(cps: &[CommandPostState], x: f32, z: f32) -> Faction {
    let mut best_d2 = f32::INFINITY;
    let mut owner = Faction::Neutral;
    for cp in cps {
        let d2 = (cp.position.x - x).powi(2) + (cp.position.z - z).powi(2);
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

#[inline]
fn sandbag_tint(biome: BiomeId, shade: f32) -> [f32; 4] {
    shade_rgb(SANDBAG_RGB[biome as usize], shade)
}

#[inline]
fn crater_tint(biome: BiomeId, shade: f32) -> [f32; 4] {
    shade_rgb(CRATER_RGB[biome as usize], shade)
}

#[inline]
fn terrain_curvature_local(map: &MapSpec, x: f32, z: f32, h: f32) -> f32 {
    terrain_laplacian(map, x, z, h, 4.5).abs()
}

#[inline]
fn concrete_tint(biome: BiomeId, shade: f32) -> [f32; 4] {
    shade_rgb(CONCRETE_RGB[biome as usize], shade)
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
        || nav_edges_blocked(&arch.nav, p, 3.2 + footprint_r)
    {
        return None;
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
    let base = Vec3::new(x, y, z);
    if is_container {
        let sc = Vec3::new(3.8, 2.35, 2.2);
        out.push_solid_prop(
            ArtifactKind::CargoContainer,
            MeshId::SupplyCrate,
            base,
            -0.12,
            ry,
            sc,
            tint,
            mat_armor,
            [340.0, 520.0, 190.0],
            sc.y * 0.48,
            sc * 0.49,
            true,
            2.3,
        );
        // Optional stacked crate atop container for distinct silhouette
        if rng.next_bool(0.55) {
            let top_off = ry.mul_vec3(Vec3::new(rng.range_f32(-0.6, 0.6), sc.y - 0.14, 0.0));
            out.push_vis(
                MeshId::SupplyCrate,
                Vec3::new(x, y - 0.12, z) + top_off,
                Quat::from_rotation_y(yaw + rng.range_f32(-0.22, 0.22)),
                Vec3::new(1.55, 1.15, 1.35),
                faction_prop_tint(faction, map.biome, 1.06),
                mat_armor,
                220.0,
                300.0,
                140.0,
            );
        }
    } else {
        let sc = Vec3::new(1.85, 1.35, 1.55);
        out.push_solid_prop(
            ArtifactKind::SupplyCrate,
            MeshId::SupplyCrate,
            base,
            -0.08,
            ry,
            sc,
            tint,
            mat_armor,
            [280.0, 400.0, 165.0],
            sc.y * 0.48,
            sc * 0.49,
            true,
            1.35,
        );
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
    let base = Vec3::new(x, y, z);
    if is_jersey {
        out.push_solid_prop(
            ArtifactKind::JerseyBarrier,
            MeshId::JerseyBarrier,
            base,
            -0.04,
            rot,
            Vec3::splat(1.05),
            concrete_tint(map.biome, shade),
            [0.08, 0.86, 0.0, 13.0],
            [300.0, 460.0, 165.0],
            0.56,
            Vec3::new(1.88, 0.58, 0.46),
            false,
            2.0,
        );
    } else {
        out.push_solid_prop(
            ArtifactKind::SandbagPile,
            MeshId::SandbagPile,
            base,
            -0.04,
            rot,
            Vec3::splat(1.06),
            sandbag_tint(map.biome, shade),
            [0.04, 0.92, 0.0, 13.0],
            [280.0, 420.0, 155.0],
            0.54,
            Vec3::new(1.94, 0.55, 0.54),
            false,
            2.1,
        );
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
    let base = Vec3::new(x, y, z);
    match kind {
        ArtifactKind::AntennaMast => out.push_solid_prop(
            kind,
            MeshId::AntennaMast,
            base,
            -0.08,
            ry,
            Vec3::splat(rng.range_f32(1.12, 1.38)),
            tint,
            [0.48, 0.40, 0.0, 2.0],
            [620.0, 960.0, 260.0],
            1.8,
            Vec3::new(0.95, 1.9, 0.95),
            true,
            1.5,
        ),
        ArtifactKind::CommDish => out.push_solid_prop(
            kind,
            MeshId::CommDish,
            base,
            -0.08,
            ry,
            Vec3::splat(rng.range_f32(0.92, 1.14)),
            tint,
            [0.54, 0.34, 0.0, 15.0],
            [440.0, 680.0, 220.0],
            1.65,
            Vec3::new(1.25, 1.75, 1.25),
            true,
            1.7,
        ),
        ArtifactKind::LampPost => {
            out.push_vis(
                MeshId::LampPost,
                base + Vec3::new(0.0, -0.06, 0.0),
                ry,
                Vec3::ONE,
                concrete_tint(map.biome, 0.94),
                [0.46, 0.42, 0.0, 2.0],
                360.0,
                520.0,
                160.0,
            );
            let lpos = base + ry.mul_vec3(Vec3::new(0.0, 6.25, -1.52));
            let is_city_mixed = map.city_skyline && map.building_density == BuildingDensity::Mixed;
            if !is_city_mixed || out.lights.len() < CITY_BASE_LIGHT_CAP {
                out.lights.push(PointLight::new(
                    lpos,
                    26.0,
                    lamp_light_color(faction, map.biome),
                    2.2,
                ));
            }
            out.push_artifact(kind, base, 0.75, false);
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

    let base = Vec3::new(x, y, z);
    if is_fighter {
        out.push_solid_prop(
            ArtifactKind::FighterWreck,
            MeshId::FighterWreck,
            base,
            -0.34,
            rot,
            Vec3::splat(1.05),
            hull_tint,
            [0.48, 0.52, 0.0, 15.0],
            [520.0, 880.0, 260.0],
            1.15,
            Vec3::new(2.7, 1.25, 3.6),
            true,
            4.5,
        );
    } else {
        out.push_solid_prop(
            ArtifactKind::TankWreck,
            MeshId::TankWreck,
            base,
            -0.24,
            rot,
            Vec3::splat(1.02),
            hull_tint,
            [0.44, 0.56, 0.0, 2.0],
            [520.0, 880.0, 260.0],
            1.00,
            Vec3::new(2.35, 1.05, 3.45),
            true,
            4.2,
        );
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
    let is_city_mixed = map.city_skyline && map.building_density == BuildingDensity::Mixed;
    if !is_city_mixed || out.lights.len() < CITY_BASE_LIGHT_CAP {
        out.lights.push(PointLight::new(
            Vec3::new(x, y + 2.1, z),
            22.0,
            [1.0, 0.44, 0.14],
            1.7,
        ));
    }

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

    // -------------------------------------------------------------------------
    // 6. Ground-Level Urban Cues (`city_skyline == true` Mixed maps only)
    //    Stepped CP rim street facades/pilasters + emissive Cube neon signage bars,
    //    paved boulevard JerseyBarrier medians & LampPost rhythms (lights <= 24).
    // -------------------------------------------------------------------------
    if map.city_skyline && map.building_density == BuildingDensity::Mixed {
        place_city_urban_cues(
            &mut out,
            map,
            cps,
            arch,
            structures,
            &home_shoulders,
            natural_obstacles,
        );
    }

    out
}

/// Emits ground-level urban cues on `city_skyline == true` maps:
/// 1. Stepped street facades / vertical pilasters + emissive `Cube` neon signage bars
///    (`[0.0, 0.9, 2.5, 3.0]`) + `LampPost` pairs around city CP rims (`r = 28..42 m`).
/// 2. `JerseyBarrier` boulevard edge medians and rhythmic `LampPost`s along paved corridors.
///
/// Strictly respects `MAX_DRESSING_VISUALS = 960`, `MAX_CITY_LIGHTS = 24`, and full clearance.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn place_city_urban_cues(
    out: &mut DressingWorld,
    map: &MapSpec,
    cps: &[CommandPostState],
    arch: &ArchitectureWorld,
    structures: &[StructureProp],
    home_shoulders: &[Vec2],
    natural_obstacles: &[NaturalObstacle],
) {
    let mut rng = Rng::from_seed(map.seed ^ SALT_CITY_DRESSING_RNG);
    let mat_wall = [0.32, 0.56, 0.0, 2.0];
    let mat_trim = [0.56, 0.38, 0.0, 2.0];
    let mat_neon = [0.0, 0.9, 2.5, 3.0];

    let facades_per_cp = match map.map_size {
        MapSize::Small => 2usize,
        MapSize::Medium | MapSize::Large => 3usize,
    };

    // 6a. Stepped street facades / vertical pilasters + emissive neon canopy gates around CP rims
    for cp in cps {
        let faction = cp.spec.initial_faction;
        let pal = arch_palette(map.biome, faction, false, false);
        let mut placed_facades = 0usize;
        let base_ang = rng.range_f32(0.0, TAU);

        for attempt in 0..36usize {
            if placed_facades >= facades_per_cp || out.visuals.len() + 8 > MAX_DRESSING_VISUALS {
                break;
            }
            let ang = base_ang + (attempt as f32) * (TAU / 36.0) + rng.range_f32(-0.06, 0.06);
            let dist = rng.range_f32(28.0, 42.0);
            let cx = cp.position.x + ang.cos() * dist;
            let cz = cp.position.z + ang.sin() * dist;

            let Some((cy, _)) = outdoor_slot_clear(
                map,
                arch,
                structures,
                home_shoulders,
                natural_obstacles,
                out,
                cx,
                cz,
                2.6,
                3.0,
                0.0,
                0.78,
                true,
            ) else {
                continue;
            };

            let face_yaw = (cp.position.x - cx).atan2(cp.position.z - cz);
            let rot = Quat::from_rotation_y(face_yaw);
            let right = rot.mul_vec3(Vec3::X);
            let half_span = 2.4f32;

            // Validate both left & right pilaster footprints individually so neither touches
            // a building doorway, tank lane, liquid bed, or steep dropoff.
            let lx = cx - right.x * half_span;
            let lz = cz - right.z * half_span;
            let rx = cx + right.x * half_span;
            let rz = cz + right.z * half_span;
            let ly = map.terrain_height(lx, lz);
            let ry = map.terrain_height(rx, rz);
            if map
                .liquid_level
                .is_some_and(|liq| ly < liq + 1.0 || ry < liq + 1.0)
                || map.terrain_normal(lx, lz).y < 0.76
                || map.terrain_normal(rx, rz).y < 0.76
                || (ly - ry).abs() > 2.4
                || !is_world_placement_clear(map, arch, structures, Vec3::new(lx, ly, lz), 1.0)
                || !is_world_placement_clear(map, arch, structures, Vec3::new(rx, ry, rz), 1.0)
            {
                continue;
            }

            let base_y = cy.min(ly).min(ry) - 0.85;
            let pilaster_h = rng.range_f32(6.6, 8.2);
            let lintel_y = base_y + pilaster_h - 0.55;

            // Left & right stepped architectural pilasters + solid colliders
            for &(px, pz) in &[(lx, lz), (rx, rz)] {
                let p_center = Vec3::new(px, base_y + pilaster_h * 0.5, pz);
                out.push_vis(
                    MeshId::Cube,
                    p_center,
                    rot,
                    Vec3::new(1.15, pilaster_h, 1.35),
                    pal.wall,
                    mat_wall,
                    480.0,
                    760.0,
                    220.0,
                );
                // Stepped architectural setback fin on outer pilaster crown
                out.push_vis(
                    MeshId::Cube,
                    Vec3::new(px, lintel_y + 1.25, pz),
                    rot,
                    Vec3::new(0.78, 1.95, 1.75),
                    pal.trim,
                    mat_trim,
                    440.0,
                    680.0,
                    0.0,
                );
                out.push_collider(
                    ArtifactKind::SupplyCrate,
                    p_center,
                    Vec3::new(0.58, pilaster_h * 0.5, 0.68),
                    rot,
                    true,
                );
            }

            // Overhead stepped street canopy lintel beam (`>= 5.2 m` clear overhead)
            out.push_vis(
                MeshId::Cube,
                Vec3::new(cx, lintel_y, cz),
                rot,
                Vec3::new(half_span * 2.0 + 1.7, 0.92, 1.75),
                pal.trim,
                mat_trim,
                520.0,
                820.0,
                220.0,
            );

            // Emissive Cube neon signage bar facing into the plaza (`material = [0.0, 0.9, 2.5, 3.0]`)
            let fwd = rot.mul_vec3(Vec3::Z);
            let neon_pos = Vec3::new(cx, lintel_y, cz) + fwd * 0.94;
            out.push_vis(
                MeshId::Cube,
                neon_pos,
                rot,
                Vec3::new(half_span * 1.88, 0.44, 0.22),
                pal.glow,
                mat_neon,
                540.0,
                860.0,
                0.0,
            );

            if out.lights.len() < MAX_CITY_LIGHTS {
                out.lights.push(PointLight::new(
                    neon_pos + fwd * 0.8 + Vec3::new(0.0, -0.5, 0.0),
                    24.0,
                    pal.light_rgb,
                    2.0,
                ));
            }

            out.push_artifact(ArtifactKind::SupplyCrate, Vec3::new(cx, cy, cz), 2.6, true);
            placed_facades += 1;
        }

        // Compact stepped neon street pylon fallback on steep/narrow Small CP rims (`r = 24..42 m`)
        if placed_facades == 0 && out.visuals.len() + 4 <= MAX_DRESSING_VISUALS {
            for attempt in 0..36usize {
                let ang = base_ang + (attempt as f32) * (TAU / 36.0);
                let dist = 24.0 + ((attempt % 4) as f32) * 5.0;
                let cx = cp.position.x + ang.cos() * dist;
                let cz = cp.position.z + ang.sin() * dist;
                let Some((cy, _)) = outdoor_slot_clear(
                    map,
                    arch,
                    structures,
                    home_shoulders,
                    natural_obstacles,
                    out,
                    cx,
                    cz,
                    1.3,
                    2.2,
                    0.0,
                    0.74,
                    true,
                ) else {
                    continue;
                };
                let face_yaw = (cp.position.x - cx).atan2(cp.position.z - cz);
                let rot = Quat::from_rotation_y(face_yaw);
                let fwd = rot.mul_vec3(Vec3::Z);
                let h = 6.2f32;
                let base_y = cy - 0.65;
                let center = Vec3::new(cx, base_y + h * 0.5, cz);
                out.push_vis(
                    MeshId::Cube,
                    center,
                    rot,
                    Vec3::new(1.4, h, 1.4),
                    pal.wall,
                    mat_wall,
                    480.0,
                    760.0,
                    200.0,
                );
                out.push_vis(
                    MeshId::Cube,
                    Vec3::new(cx, base_y + h + 0.45, cz),
                    rot,
                    Vec3::new(1.8, 0.9, 1.6),
                    pal.trim,
                    mat_trim,
                    460.0,
                    720.0,
                    0.0,
                );
                let neon_pos = Vec3::new(cx, base_y + h - 0.4, cz) + fwd * 0.82;
                out.push_vis(
                    MeshId::Cube,
                    neon_pos,
                    rot,
                    Vec3::new(2.2, 0.46, 0.22),
                    pal.glow,
                    mat_neon,
                    540.0,
                    860.0,
                    0.0,
                );
                out.push_collider(
                    ArtifactKind::SupplyCrate,
                    center,
                    Vec3::new(0.7, h * 0.5, 0.7),
                    rot,
                    true,
                );
                if out.lights.len() < MAX_CITY_LIGHTS {
                    out.lights.push(PointLight::new(
                        neon_pos + fwd * 0.6,
                        22.0,
                        pal.light_rgb,
                        1.9,
                    ));
                }
                out.push_artifact(ArtifactKind::SupplyCrate, Vec3::new(cx, cy, cz), 1.3, true);
                break;
            }
        }
    }

    // 6b. Paved Boulevard Medians (`JerseyBarrier`) & Rhythmic `LampPost`s along Corridors
    let max_blvd_props = match map.map_size {
        MapSize::Small => 14usize,
        MapSize::Medium => 20usize,
        MapSize::Large => 26usize,
    };
    let mut blvd_props = 0usize;
    for (ci, corr) in map.corridors().iter().take(6).enumerate() {
        if blvd_props >= max_blvd_props || out.visuals.len() + 2 > MAX_DRESSING_VISUALS {
            break;
        }
        let seg = corr.b - corr.a;
        let len = seg.length();
        if len < 75.0 {
            continue;
        }
        let dir = seg / len;
        let right = Vec2::new(-dir.y, dir.x);
        let road_yaw = dir.x.atan2(dir.y);

        for (si, &t) in [0.24f32, 0.42, 0.58, 0.76].iter().enumerate() {
            if blvd_props >= max_blvd_props || out.visuals.len() + 2 > MAX_DRESSING_VISUALS {
                break;
            }
            let side = if (ci + si) % 2 == 0 { 1.0f32 } else { -1.0 };
            let curb = corr.half_width * 0.82;
            let p = corr.a + seg * t + right * (side * curb);
            let place_lamp = si % 2 == 1;
            let fp = if place_lamp { 0.9 } else { 2.0 };
            if let Some((y, _)) = outdoor_slot_clear(
                map,
                arch,
                structures,
                home_shoulders,
                natural_obstacles,
                out,
                p.x,
                p.y,
                fp,
                2.5,
                0.0,
                0.84,
                true,
            ) {
                let faction = nearest_cp_faction(cps, p.x, p.y);
                if place_lamp {
                    let inward = -right * side;
                    let lamp_yaw = (-inward.x).atan2(-inward.y);
                    out.push_vis(
                        MeshId::LampPost,
                        Vec3::new(p.x, y - 0.06, p.y),
                        Quat::from_rotation_y(lamp_yaw),
                        Vec3::ONE,
                        concrete_tint(map.biome, 0.94),
                        [0.46, 0.42, 0.0, 2.0],
                        380.0,
                        540.0,
                        160.0,
                    );
                    if out.lights.len() < MAX_CITY_LIGHTS {
                        let ry = Quat::from_rotation_y(lamp_yaw);
                        let lpos =
                            Vec3::new(p.x, y, p.y) + ry.mul_vec3(Vec3::new(0.0, 6.25, -1.52));
                        out.lights.push(PointLight::new(
                            lpos,
                            26.0,
                            lamp_light_color(faction, map.biome),
                            2.2,
                        ));
                    }
                    out.push_artifact(ArtifactKind::LampPost, Vec3::new(p.x, y, p.y), 0.75, false);
                } else {
                    place_barricade(out, map, p.x, y, p.y, road_yaw, true, &mut rng);
                }
                blvd_props += 1;
            }
        }
    }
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
        if arch
            .nav
            .nodes
            .iter()
            .any(|nd| (x - nd.pos.x).powi(2) + (z - nd.pos.z).powi(2) < node_r2)
            || nav_edges_blocked(&arch.nav, p, 2.2 + r)
        {
            return false;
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
        let xs = [
            rect.min_x + c_off,
            rect.min_x + w * 0.28,
            rect.min_x + w * 0.72,
            rect.max_x - c_off,
        ];
        let zs = [
            rect.min_z + c_off,
            rect.min_z + d * 0.28,
            rect.min_z + d * 0.72,
            rect.max_z - c_off,
        ];
        let mut slots = [(0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32); 16];
        for i in 0..4 {
            slots[i] = (
                xs[i],
                rect.min_z + inset,
                xs[i],
                rect.min_z,
                core::f32::consts::PI,
            );
            slots[4 + i] = (xs[i], rect.max_z - inset, xs[i], rect.max_z, 0.0);
            slots[8 + i] = (
                rect.min_x + inset,
                zs[i],
                rect.min_x,
                zs[i],
                -core::f32::consts::FRAC_PI_2,
            );
            slots[12 + i] = (
                rect.max_x - inset,
                zs[i],
                rect.max_x,
                zs[i],
                core::f32::consts::FRAC_PI_2,
            );
        }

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
            let slot_pos = Vec3::new(sx, floor_y, sz);
            let roll = rng.next_f32();
            if roll < 0.38 {
                // Glowing Tactical TechConsole facing into the room
                let screen_tint = match faction {
                    Faction::Vanguard => [0.68, 0.88, 1.0, 1.0],
                    Faction::Dominion => [1.0, 0.56, 0.48, 1.0],
                    Faction::Neutral => [0.76, 0.94, 0.86, 1.0],
                };
                out.push_solid_prop(
                    ArtifactKind::TechConsole,
                    MeshId::TechConsole,
                    slot_pos,
                    0.0,
                    ry,
                    Vec3::ONE,
                    screen_tint,
                    mat_tech,
                    [160.0, 220.0, 0.0],
                    0.68,
                    Vec3::new(0.82, 0.70, 0.48),
                    false,
                    1.0,
                );
                if out.lights.len() < 18 {
                    let fwd = ry.mul_vec3(Vec3::new(0.0, 1.35, -0.55));
                    out.lights.push(PointLight::new(
                        slot_pos + fwd,
                        11.0,
                        [screen_tint[0], screen_tint[1], screen_tint[2]],
                        0.95,
                    ));
                }
            } else if roll < 0.74 {
                // Armored SupplyCrate + optional small stacked AmmoCase
                let sc = Vec3::new(1.55, 1.12, 1.15);
                let tint = faction_prop_tint(faction, map.biome, rng.range_f32(0.90, 1.12));
                out.push_solid_prop(
                    ArtifactKind::SupplyCrate,
                    MeshId::SupplyCrate,
                    slot_pos,
                    0.0,
                    ry,
                    sc,
                    tint,
                    mat_armor,
                    [160.0, 220.0, 0.0],
                    sc.y * 0.5,
                    sc * 0.49,
                    false,
                    1.05,
                );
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
                        slot_pos + off,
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
                out.push_artifact(ArtifactKind::FuelBarrel, slot_pos, 0.95, true);
            }

            // Add a flat visual-only floor CableRun ribbon extending parallel along the wall!
            let cab_off = ry.mul_vec3(Vec3::new(0.0, 0.04, -0.78));
            out.push_vis(
                MeshId::Cube,
                slot_pos + cab_off,
                ry,
                Vec3::new(3.8, 0.07, 0.22),
                [0.14, 0.16, 0.20, 1.0],
                [0.35, 0.55, 0.0, 2.0],
                120.0,
                160.0,
                0.0,
            );
            out.push_artifact(
                ArtifactKind::CableRun,
                Vec3::new(sx + cab_off.x, floor_y, sz + cab_off.z),
                0.3,
                false,
            );
            placed_in_room += 1;
        }
    }

    out
}

#[cfg(test)]
#[path = "dressing_tests.rs"]
mod tests;
