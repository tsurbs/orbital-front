//! Deterministic 2D Gradient Perlin / fBm Noise + Dense Biome Forests, Tree Lines, Hedgerows,
//! Multi-Variant Bushes, Fallen Logs, Stumps & Multi-Rock Formations (PRD 028 & PRD 045).
//! Zero external dependencies, zero per-frame allocations, sculpted procedural meshes + LOD culling.

use crate::math::{Quat, QuatExt, Rng, TAU, Vec2, Vec3, clamp};
use crate::physics::Obb;
use crate::terrain_math::{BiomeId, MapSize, MapSpec};
pub use crate::terrain_math::{fbm2d, perlin2d, ridged_fbm2d};
use crate::types::{MeshId, RenderInstance};
use crate::world::geom::{
    aabb_xz_contains, nav_edges_blocked, pad_runway_blocked, point_near_tank_lanes, push_vis_cull,
    shade_rgb, terrain_laplacian,
};
use crate::world::{
    ArchitectureWorld, BLOCK_LIQUID, CLEAR_OK, StructureProp, world_placement_clearance_flags,
};

/// Hard GPU visual storage budget for all outdoor natural foliage & rock visuals.
pub const MAX_NATURAL_VISUALS: usize = 3600;
/// Minimum clearance from every Command Post center (`>= 26 m` + obstacle footprint).
pub const CP_CLEARANCE_M: f32 = 26.0;
/// Minimum clearance from every Starfighter Landing Pad center (`>= 32 m` + obstacle footprint).
pub const PAD_CLEARANCE_M: f32 = 32.0;
/// Minimum buffer outside every `ArchitectureWorld` building OBB footprint (`>= 8 m` doorway buffer).
pub const BUILDING_CLEARANCE_M: f32 = 8.0;
/// Minimum clearance from static `StructureProp` AABBs.
pub const STRUCTURE_CLEARANCE_M: f32 = 4.5;

const SALT_TREE_NOISE: u64 = 0x5452_4545_4642_4D31;
const SALT_ROCK_NOISE: u64 = 0x524F_434B_4642_4D32;
const SALT_FOLIAGE_RNG: u64 = 0x464F_4C49_4147_4533;
const SALT_CLEARING_NOISE: u64 = 0x434C_4541_5249_4E47;
const SALT_HEDGE_NOISE: u64 = 0x4845_4447_4552_4F57;

/// Lightweight per-visual distance culling & shadow-cutoff metadata (24 bytes, Copy).
/// Evaluated in `build_snapshot_with_override` with zero heap allocations.
#[derive(Debug, Clone, Copy)]
pub struct VisualCullMeta {
    pub center: Vec3,
    /// Squared max visibility distance for ground cameras (`eye.y <= 90 m`).
    pub cull_dist_sq: f32,
    /// Squared max visibility distance for elevated overview / flight cameras (`eye.y > 90 m`).
    pub overview_cull_sq: f32,
    /// Squared max distance to cast directional shadows (`0.0` disables shadow casting).
    pub shadow_dist_sq: f32,
}

impl VisualCullMeta {
    #[inline]
    pub const fn new(center: Vec3, cull_m: f32, overview_m: f32, shadow_m: f32) -> Self {
        Self {
            center,
            cull_dist_sq: cull_m * cull_m,
            overview_cull_sq: overview_m * overview_m,
            shadow_dist_sq: shadow_m * shadow_m,
        }
    }
}

/// Coarse obstacle category for solid physics, ballistics, camera, and AI avoidance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum NaturalObstacleKind {
    Tree = 0,
    RockFormation = 1,
    FallenLog = 2,
    TreeStump = 3,
}

/// Solid outdoor natural obstacle:
/// - `Tree`: solid vertical trunk cylinder + Starfighter-only overhead canopy sphere
/// - `RockFormation`: multi-rock geological outcrop with `1..=4` oriented OBB colliders
/// - `FallenLog`: solid waist-high horizontal log OBB (`rock_obbs[0]`)
/// - `TreeStump`: solid short trunk cylinder (`trunk_radius`, `trunk_height`, no canopy)
#[derive(Debug, Clone, Copy)]
pub struct NaturalObstacle {
    pub kind: NaturalObstacleKind,
    /// Terrain-anchored ground base position `(x, terrain_height(x, z), z)`.
    pub position: Vec3,
    /// Coarse bounding sphere center for O(1) broadphase rejection.
    pub bound_center: Vec3,
    /// Coarse bounding sphere radius covering all colliders (including canopy for Starfighters).
    pub bound_radius: f32,
    /// Horizontal footprint radius used for clearance & Poisson spacing checks.
    pub footprint_radius: f32,
    /// Solid vertical trunk/stump cylinder radius (`0.0` for `RockFormation` / `FallenLog`).
    pub trunk_radius: f32,
    /// Solid vertical trunk/stump cylinder height (`0.0` for `RockFormation` / `FallenLog`).
    pub trunk_height: f32,
    /// Tree overhead canopy center (blocks low-flying Starfighters; soft/visual for troopers).
    pub canopy_center: Vec3,
    /// Tree overhead canopy radius (`0.0` except `Tree`).
    pub canopy_radius: f32,
    /// Solid oriented OBBs (`1..=4` for `RockFormation`, `1` for `FallenLog`, `0` for `Tree`/`TreeStump`).
    pub rock_obbs: [Obb; 4],
    pub rock_obb_count: u8,
    /// Range of instances in `World::natural_visuals` belonging to this obstacle.
    pub visual_start: u16,
    pub visual_len: u8,
}

impl NaturalObstacle {
    /// Active slice of solid OBB colliders (`empty` for `Tree` / `TreeStump`).
    #[inline]
    pub fn rock_colliders(&self) -> &[Obb] {
        &self.rock_obbs[..(self.rock_obb_count as usize).min(4)]
    }
}

/// Soft biome undergrowth bush/shrub: never blocks infantry or vehicle movement;
/// large dense bushes (`blocks_los = true`) conceal troopers by breaking line of sight.
#[derive(Debug, Clone, Copy)]
pub struct FoliageBush {
    pub position: Vec3,
    pub radius: f32,
    pub height: f32,
    pub blocks_los: bool,
    /// Biome-specific variant index (`0..4`: tall hedge, mid shrub, low fern/tuft, biome accent).
    pub variant: u8,
}

/// Bundled output of procedural outdoor natural foliage & rock generation.
pub struct NaturalGeneration {
    pub obstacles: Vec<NaturalObstacle>,
    pub bushes: Vec<FoliageBush>,
    pub visuals: Vec<RenderInstance>,
    pub visual_meta: Vec<VisualCullMeta>,
}

/// Evaluates the seeded tree-grove Perlin fBm field at world `(x, z)` in `[-1.0, 1.0]`.
#[inline]
pub fn tree_grove_noise(x: f32, z: f32, seed: u64) -> f32 {
    fbm2d(x * 0.0068, z * 0.0068, seed ^ SALT_TREE_NOISE, 3)
}

/// Evaluates the ridge-sharpened geological rock-outcrop fBm field at world `(x, z)` in `[0.0, 1.0]`.
#[inline]
pub fn rock_ridge_noise(x: f32, z: f32, seed: u64) -> f32 {
    ridged_fbm2d(x * 0.0066, z * 0.0066, seed ^ SALT_ROCK_NOISE, 3)
}

/// Secondary clearing/glade carver field in `[-1.0, 1.0]`. High values carve natural meadows inside forests.
#[inline]
fn clearing_noise(x: f32, z: f32, seed: u64) -> f32 {
    perlin2d(x * 0.0155, z * 0.0155, seed ^ SALT_CLEARING_NOISE)
}

/// Hedgerow / tree-line wave field in `[-1.0, 1.0]` creating organic corridor-flanking tree lines.
#[inline]
fn hedgerow_noise(x: f32, z: f32, seed: u64) -> f32 {
    perlin2d(x * 0.0095, z * 0.0095, seed ^ SALT_HEDGE_NOISE)
}

/// Local terrain convexity (`> 0` ridge/shoulder, `< 0` sheltered hollow/valley).
#[inline]
fn terrain_curvature(map: &MapSpec, x: f32, z: f32, h_center: f32) -> f32 {
    terrain_laplacian(map, x, z, h_center, 8.0)
}

#[derive(Clone, Copy)]
struct Candidate {
    x: f32,
    z: f32,
    h: f32,
    score: f32,
    core_density: f32,
    curv: f32,
    in_clearing: bool,
}

#[derive(Clone, Copy)]
struct BiomeFoliageCfg {
    tree_threshold: f32,
    max_trees: usize,
    max_rocks: usize,
    max_logs_stumps: usize,
    max_bushes: usize,
    tree_spacing: f32,
    dense_spacing: f32,
    rock_spacing: f32,
    valley_bias: bool,
}

fn biome_config(biome: BiomeId, size: MapSize) -> BiomeFoliageCfg {
    // Indexed by BiomeId as usize: [RedCanyon, CryoTundra, VolcanicAsh, VerdantHigh, DuskSaltFlat]
    const BASE: [BiomeFoliageCfg; 5] = [
        BiomeFoliageCfg {
            tree_threshold: -0.11,
            max_trees: 170,
            max_rocks: 32,
            max_logs_stumps: 18,
            max_bushes: 185,
            tree_spacing: 10.8,
            dense_spacing: 8.0,
            rock_spacing: 18.5,
            valley_bias: false,
        },
        BiomeFoliageCfg {
            tree_threshold: -0.15,
            max_trees: 225,
            max_rocks: 28,
            max_logs_stumps: 20,
            max_bushes: 210,
            tree_spacing: 10.0,
            dense_spacing: 7.4,
            rock_spacing: 19.5,
            valley_bias: true,
        },
        BiomeFoliageCfg {
            tree_threshold: -0.11,
            max_trees: 170,
            max_rocks: 32,
            max_logs_stumps: 18,
            max_bushes: 160,
            tree_spacing: 10.4,
            dense_spacing: 7.8,
            rock_spacing: 18.5,
            valley_bias: false,
        },
        BiomeFoliageCfg {
            tree_threshold: -0.22,
            max_trees: 290,
            max_rocks: 24,
            max_logs_stumps: 28,
            max_bushes: 280,
            tree_spacing: 9.2,
            dense_spacing: 6.8,
            rock_spacing: 19.0,
            valley_bias: false,
        },
        BiomeFoliageCfg {
            tree_threshold: -0.08,
            max_trees: 155,
            max_rocks: 32,
            max_logs_stumps: 16,
            max_bushes: 165,
            tree_spacing: 11.4,
            dense_spacing: 8.4,
            rock_spacing: 19.0,
            valley_bias: false,
        },
    ];
    let scale = match size {
        MapSize::Small => 0.72f32,
        MapSize::Medium => 1.00f32,
        MapSize::Large => 1.32f32,
    };
    let s = |v: usize| ((v as f32) * scale).round() as usize;
    let mut c = BASE[biome as usize];
    c.max_trees = s(c.max_trees);
    c.max_rocks = s(c.max_rocks);
    c.max_logs_stumps = s(c.max_logs_stumps);
    c.max_bushes = s(c.max_bushes);
    c
}

/// Computes dynamic world XZ placement bounds from active CPs & Landing Pads (+ `180 m` margin),
/// automatically scaling across Small, Medium, and Large theaters.
pub(crate) fn dynamic_placement_bounds(map: &MapSpec) -> (f32, f32, f32, f32, f32, f32, f32) {
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_z = f32::INFINITY;
    let mut max_z = f32::NEG_INFINITY;
    let mut min_h = f32::INFINITY;
    let mut max_h = f32::NEG_INFINITY;
    let mut sum_h = 0.0f32;
    let cps = map.cps();

    for cp in cps {
        min_x = min_x.min(cp.x);
        max_x = max_x.max(cp.x);
        min_z = min_z.min(cp.z);
        max_z = max_z.max(cp.z);
        min_h = min_h.min(cp.target_height);
        max_h = max_h.max(cp.target_height);
        sum_h += cp.target_height;
    }
    for pad in &map.landing_pads {
        min_x = min_x.min(pad.x);
        max_x = max_x.max(pad.x);
        min_z = min_z.min(pad.z);
        max_z = max_z.max(pad.z);
    }

    if !min_x.is_finite() {
        return (-520.0, 520.0, -520.0, 520.0, 18.0, 60.0, 32.0);
    }
    let margin = 155.0f32;
    let mean_h = sum_h / (cps.len().max(1) as f32);
    (
        clamp(min_x - margin, -1040.0, 1040.0),
        clamp(max_x + margin, -1040.0, 1040.0),
        clamp(min_z - margin, -1040.0, 1040.0),
        clamp(max_z + margin, -1040.0, 1040.0),
        min_h,
        max_h,
        mean_h,
    )
}

/// Computes parked Hover Tank shoulder anchor points around Vanguard & Dominion Home CPs.
pub(crate) fn collect_home_tank_shoulders(map: &MapSpec) -> [Vec2; 8] {
    const OFFSETS: [(f32, f32); 4] = [(34.0, 16.0), (46.0, 16.0), (34.0, -16.0), (46.0, -16.0)];
    let mut out = [Vec2::ZERO; 8];
    let cps = map.cps();
    if cps.is_empty() {
        return out;
    }
    let center = cps[map.center_cp_idx()];
    let homes = [map.vanguard_home_cp(), map.dominion_home_cp()];
    for (hi, &cp_idx) in homes.iter().enumerate() {
        let cp = cps[cp_idx.min(cps.len() - 1)];
        let fwd = Vec2::new(center.x - cp.x, center.z - cp.z).normalize_or_zero();
        let right = Vec2::new(-fwd.y, fwd.x);
        for (oi, &(df, dr)) in OFFSETS.iter().enumerate() {
            out[hi * 4 + oi] = Vec2::new(cp.x, cp.z) + fwd * df + right * dr;
        }
    }
    out
}

/// Centralized outdoor placement clearance check shared by foliage, bushes, logs, and battlefield artifacts.
/// Delegates to `crate::world::world_placement_clearance_flags` (compounds, enterable outposts,
/// doorways/blast doors, corridor cover walls, CP rings, landing pads + takeoff corridors,
/// tank lanes, spawns/nav waypoints, and liquid beds) and layers additional obstacle-specific buffers.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(crate) fn is_placement_clear_world(
    map: &MapSpec,
    arch: &ArchitectureWorld,
    structures: &[StructureProp],
    home_tank_shoulders: &[Vec2],
    x: f32,
    z: f32,
    footprint_r: f32,
    building_margin: f32,
    corridor_margin: f32,
    min_above_liquid: f32,
) -> bool {
    if x.abs() > 1035.0 || z.abs() > 1035.0 {
        return false;
    }
    let h = map.terrain_height(x, z);
    let p = Vec2::new(x, z);

    // 0. Unified compact-maps clearance API (`world_placement_clearance_flags`)!
    //    Guarantees zero intrusion into enterable outpost compounds, exterior doorways,
    //    corridor cover walls, CP rings, landing pads + runways, tank lanes, spawns, and liquids.
    let api_r = if building_margin < 3.0 {
        footprint_r.min(0.6)
    } else {
        footprint_r
    };
    let flags = world_placement_clearance_flags(map, arch, structures, Vec3::new(x, h, z), api_r);
    let req_mask = if min_above_liquid < 0.0 {
        !BLOCK_LIQUID
    } else {
        !0u8
    };
    if (flags & req_mask) != CLEAR_OK {
        return false;
    }

    // 0b. Strict dry-land / shoreline elevation check
    if let Some(ly) = map.liquid_level
        && h < ly + min_above_liquid
    {
        return false;
    }

    // 1. Command Post capture rings (`>= 26 m + footprint_r` for tall/solid world dressing)
    let cp_r2 = (CP_CLEARANCE_M + footprint_r).powi(2);
    if map
        .cps()
        .iter()
        .any(|cp| (x - cp.x).powi(2) + (z - cp.z).powi(2) < cp_r2)
    {
        return false;
    }

    // 2. Starfighter Landing Pads (`>= 32 m + footprint_r`) + forward takeoff runway corridor
    if map.landing_pads.iter().any(|pad| {
        let min_d = PAD_CLEARANCE_M + footprint_r;
        (x - pad.x).powi(2) + (z - pad.z).powi(2) < min_d * min_d
            || pad_runway_blocked(pad, x, z, -pad.radius, -10.0, 68.0, 18.0 + footprint_r)
    }) {
        return false;
    }

    // 3. Primary assault corridors (keep central highway clear for Hover Tanks & infantry pushes)
    if corridor_margin > 0.0 && map.min_corridor_dist(x, z) < corridor_margin + footprint_r {
        return false;
    }

    // 4. Hover Tank patrol lanes & home-base parked tank shoulder pads
    let sh_r2 = (10.5 + footprint_r).powi(2);
    if point_near_tank_lanes(map, p, 13.0 + footprint_r)
        || home_tank_shoulders
            .iter()
            .any(|&sh| (p - sh).length_squared() < sh_r2)
    {
        return false;
    }

    // 5. Extra building / structure clearance buffers for large trees & rocks
    if (building_margin > 3.0 && arch.overlaps_footprint(x, z, building_margin + footprint_r))
        || structures
            .iter()
            .any(|prop| aabb_xz_contains(&prop.aabb, x, z, STRUCTURE_CLEARANCE_M + footprint_r))
    {
        return false;
    }

    // 6. Outdoor NavGraph doorway edges (never obstruct narrow entrances!)
    !(building_margin < BUILDING_CLEARANCE_M && nav_edges_blocked(&arch.nav, p, 4.2 + footprint_r))
}

/// Standard strict clearance check for solid natural obstacles (trees, rocks, logs, stumps).
#[inline]
fn is_clear_of_world(
    map: &MapSpec,
    arch: &ArchitectureWorld,
    structures: &[StructureProp],
    home_tank_shoulders: &[Vec2],
    x: f32,
    z: f32,
    footprint_r: f32,
) -> bool {
    is_placement_clear_world(
        map,
        arch,
        structures,
        home_tank_shoulders,
        x,
        z,
        footprint_r,
        BUILDING_CLEARANCE_M,
        15.0,
        1.5,
    )
}

/// Emits biome-authentic sculpted tree / flora visuals (1–3 instances with close-LOD detail drop)
/// and returns its solid `NaturalObstacle`.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn build_tree_obstacle(
    biome: BiomeId,
    x: f32,
    y: f32,
    z: f32,
    near_water: bool,
    curv: f32,
    edge_tree: bool,
    rng: &mut Rng,
    visuals: &mut Vec<RenderInstance>,
    meta: &mut Vec<VisualCullMeta>,
) -> NaturalObstacle {
    let visual_start = visuals.len() as u16;
    let yaw = rng.range_f32(0.0, TAU);
    let shade = rng.range_f32(0.84, 1.16);
    let mat_bark = [0.03, 0.92, 0.0, 11.0];
    let mat_leaf = [0.02, 0.78, 0.0, 12.0];
    let mat_rock = [0.06, 0.86, 0.0, 13.0];

    let base = Vec3::new(x, y, z);
    let ry = Quat::from_rotation_y(yaw);
    let mut emit = |mesh, pos, rot, scale, rgb, sh, mat, cull: [f32; 3]| {
        push_vis_cull(
            visuals,
            meta,
            mesh,
            pos,
            rot,
            scale,
            shade_rgb(rgb, sh),
            mat,
            cull[0],
            cull[1],
            cull[2],
        );
    };

    let (trunk_r, trunk_h, canopy_c, canopy_r, footprint_r) = match biome {
        BiomeId::VerdantHigh => {
            let roll = rng.next_f32();
            if edge_tree && roll < 0.14 || roll < 0.06 {
                emit_snag_variant(
                    visuals,
                    meta,
                    base,
                    yaw,
                    shade,
                    (0.55, 0.82),
                    (6.8, 10.6),
                    0.10,
                    0.10,
                    [0.46, 0.42, 0.37],
                    [540.0, 860.0, 240.0],
                    0.76,
                    2.4,
                    1.5,
                    rng,
                )
            } else if roll < 0.54 {
                let scale_h = rng.range_f32(0.76, 1.32);
                let scale_w = rng.range_f32(0.84, 1.22);
                let tr = clamp(0.68 * scale_h.sqrt(), 0.52, 1.05);
                let th = 10.8 * scale_h;
                let (lp, lr) = (rng.range_f32(-0.05, 0.05), rng.range_f32(-0.05, 0.05));
                let trot = Quat::from_euler_yxz(yaw, lp, lr);
                emit(
                    MeshId::TreeTrunk,
                    base,
                    trot,
                    Vec3::new(tr * 2.0, th * 0.72, tr * 2.0),
                    [0.33, 0.22, 0.14],
                    shade,
                    mat_bark,
                    [620.0, 980.0, 280.0],
                );
                let pine_rgb = [
                    0.14 * rng.range_f32(0.82, 1.26),
                    0.37 * rng.range_f32(0.84, 1.22),
                    0.15 * rng.range_f32(0.82, 1.20),
                ];
                let (cy, ch, cw) = (y + th * 0.18, th * 1.02, 8.4 * scale_w * scale_h.sqrt());
                emit(
                    MeshId::PineCanopy,
                    Vec3::new(x, cy, z),
                    trot,
                    Vec3::new(cw, ch, cw),
                    pine_rgb,
                    shade,
                    mat_leaf,
                    [640.0, 1020.0, 280.0],
                );
                if rng.next_bool(0.45) {
                    emit(
                        MeshId::PineCanopy,
                        Vec3::new(x, cy + ch * 0.14, z),
                        Quat::from_euler_yxz(yaw + 0.52, lp, lr),
                        Vec3::new(cw * 0.88, ch * 0.78, cw * 0.88),
                        pine_rgb,
                        shade * 1.12,
                        mat_leaf,
                        [210.0, 260.0, 150.0],
                    );
                }
                (tr, th, Vec3::new(x, y + th * 0.68, z), cw * 0.52, tr + 1.9)
            } else if roll < 0.84 {
                let scale_h = rng.range_f32(0.78, 1.28);
                let tr = clamp(0.76 * scale_h.sqrt(), 0.58, 1.12);
                let th = 8.6 * scale_h;
                let (lp, lr) = (rng.range_f32(-0.09, 0.09), rng.range_f32(-0.09, 0.09));
                let trot = Quat::from_euler_yxz(yaw, lp, lr);
                emit(
                    MeshId::TreeTrunk,
                    base,
                    trot,
                    Vec3::new(tr * 2.05, th, tr * 2.05),
                    [0.36, 0.26, 0.17],
                    shade,
                    mat_bark,
                    [620.0, 980.0, 280.0],
                );
                let leaf_rgb = if rng.next_bool(0.16) {
                    [0.58, 0.52, 0.18]
                } else {
                    [
                        0.22 * rng.range_f32(0.84, 1.24),
                        0.50 * rng.range_f32(0.84, 1.18),
                        0.18 * rng.range_f32(0.84, 1.22),
                    ]
                };
                let cr = rng.range_f32(5.2, 7.6) * scale_h.sqrt();
                let top = Vec3::new(x, y + th * 0.94 + cr * 0.18, z)
                    + trot.mul_vec3(Vec3::new(0.0, 0.2, 0.0));
                emit(
                    MeshId::BroadleafCanopy,
                    top,
                    Quat::from_euler_yxz(yaw, lp * 0.5, lr * 0.5),
                    Vec3::new(cr, cr * rng.range_f32(0.76, 0.96), cr),
                    leaf_rgb,
                    shade,
                    mat_leaf,
                    [640.0, 1020.0, 280.0],
                );
                if rng.next_bool(0.55) {
                    let off = ry.mul_vec3(Vec3::new(cr * 0.34, -cr * 0.12, cr * 0.22));
                    emit(
                        MeshId::BroadleafCanopy,
                        top + off,
                        Quat::from_rotation_y(yaw + 2.1),
                        Vec3::new(cr * 0.68, cr * 0.56, cr * 0.66),
                        leaf_rgb,
                        shade * 0.90,
                        mat_leaf,
                        [215.0, 260.0, 150.0],
                    );
                }
                (tr, th, top, cr * 0.72, tr + 2.0)
            } else {
                let scale_h = rng.range_f32(0.82, 1.24);
                let tr = clamp(0.50 * scale_h.sqrt(), 0.45, 0.74);
                let th = 9.2 * scale_h;
                let trot = Quat::from_euler_yxz(
                    yaw,
                    rng.range_f32(-0.11, 0.11),
                    rng.range_f32(-0.11, 0.11),
                );
                emit(
                    MeshId::TreeTrunk,
                    base,
                    trot,
                    Vec3::new(tr * 1.9, th, tr * 1.9),
                    [0.84, 0.82, 0.78],
                    shade,
                    mat_bark,
                    [600.0, 940.0, 260.0],
                );
                let cr = rng.range_f32(4.4, 6.2) * scale_h.sqrt();
                let top = Vec3::new(x, y + th * 0.92 + cr * 0.15, z);
                let birch_leaf = if rng.next_bool(0.35) {
                    [0.64, 0.62, 0.20]
                } else {
                    [0.34, 0.58, 0.22]
                };
                emit(
                    MeshId::BroadleafCanopy,
                    top,
                    ry,
                    Vec3::new(cr * 0.92, cr * 0.98, cr * 0.92),
                    birch_leaf,
                    shade,
                    mat_leaf,
                    [620.0, 980.0, 260.0],
                );
                (tr, th, top, cr * 0.64, tr + 1.7)
            }
        }
        BiomeId::CryoTundra => {
            let roll = rng.next_f32();
            if roll < 0.15 || (curv > 1.4 && roll < 0.30) {
                emit_snag_variant(
                    visuals,
                    meta,
                    base,
                    yaw,
                    shade,
                    (0.54, 0.80),
                    (6.5, 10.2),
                    0.12,
                    0.12,
                    [0.52, 0.56, 0.60],
                    [540.0, 860.0, 230.0],
                    0.74,
                    2.3,
                    1.5,
                    rng,
                )
            } else if roll < 0.84 {
                let scale_h = rng.range_f32(0.74, 1.30);
                let scale_w = rng.range_f32(0.84, 1.18);
                let tr = clamp(0.66 * scale_h.sqrt(), 0.50, 0.98);
                let th = 10.4 * scale_h;
                let (lp, lr) = (rng.range_f32(-0.06, 0.06), rng.range_f32(-0.06, 0.06));
                let trot = Quat::from_euler_yxz(yaw, lp, lr);
                emit(
                    MeshId::TreeTrunk,
                    base,
                    trot,
                    Vec3::new(tr * 2.0, th * 0.70, tr * 2.0),
                    [0.24, 0.21, 0.20],
                    shade,
                    mat_bark,
                    [620.0, 980.0, 280.0],
                );
                let (cy, ch, cw) = (y + th * 0.16, th * 1.04, 7.8 * scale_w * scale_h.sqrt());
                emit(
                    MeshId::PineCanopy,
                    Vec3::new(x, cy, z),
                    trot,
                    Vec3::new(cw, ch, cw),
                    [0.24, 0.42, 0.41],
                    shade,
                    mat_leaf,
                    [640.0, 1020.0, 280.0],
                );
                emit(
                    MeshId::PineCanopy,
                    Vec3::new(x, cy + ch * 0.18, z),
                    Quat::from_euler_yxz(yaw + 0.30, lp, lr),
                    Vec3::new(cw * 0.86, ch * 0.86, cw * 0.86),
                    [0.88, 0.93, 0.98],
                    shade,
                    [0.02, 0.52, 0.0, 12.0],
                    [240.0, 320.0, 160.0],
                );
                (tr, th, Vec3::new(x, y + th * 0.66, z), cw * 0.50, tr + 1.8)
            } else {
                let scale_h = rng.range_f32(0.76, 1.16);
                let tr = clamp(0.48 * scale_h.sqrt(), 0.44, 0.70);
                let th = 8.4 * scale_h;
                let trot = Quat::from_euler_yxz(
                    yaw,
                    rng.range_f32(-0.10, 0.10),
                    rng.range_f32(-0.10, 0.10),
                );
                emit(
                    MeshId::TreeTrunk,
                    base,
                    trot,
                    Vec3::new(tr * 1.9, th, tr * 1.9),
                    [0.86, 0.88, 0.90],
                    shade,
                    mat_bark,
                    [580.0, 920.0, 250.0],
                );
                let cr = rng.range_f32(4.2, 5.8) * scale_h.sqrt();
                let top = Vec3::new(x, y + th * 0.92 + cr * 0.14, z);
                emit(
                    MeshId::BroadleafCanopy,
                    top,
                    ry,
                    Vec3::new(cr * 0.90, cr * 0.88, cr * 0.90),
                    [0.62, 0.72, 0.74],
                    shade,
                    mat_leaf,
                    [600.0, 950.0, 250.0],
                );
                (tr, th, top, cr * 0.62, tr + 1.7)
            }
        }
        BiomeId::RedCanyon | BiomeId::DuskSaltFlat => {
            let roll = rng.next_f32();
            let is_red = biome == BiomeId::RedCanyon;
            if near_water || (curv < -0.4 && roll < 0.34) || roll < 0.20 {
                let scale_h = rng.range_f32(0.82, 1.30);
                let tr = clamp(0.52 * scale_h.sqrt(), 0.46, 0.76);
                let th = 9.4 * scale_h;
                let lean = rng.range_f32(0.08, 0.19);
                let trot = Quat::from_euler_yxz(yaw, lean, 0.03);
                emit(
                    MeshId::TreeTrunk,
                    base,
                    trot,
                    Vec3::new(tr * 1.85, th, tr * 1.85),
                    [0.52, 0.39, 0.26],
                    shade,
                    mat_bark,
                    [600.0, 960.0, 260.0],
                );
                let top = base + trot.mul_vec3(Vec3::new(0.0, th * 0.96, 0.0));
                let fr = rng.range_f32(4.0, 5.6) * scale_h.sqrt();
                let palm_rgb = if is_red {
                    [0.36, 0.56, 0.24]
                } else {
                    [0.44, 0.54, 0.32]
                };
                emit(
                    MeshId::PalmCanopy,
                    top,
                    Quat::from_euler_yxz(yaw, lean * 0.35, 0.0),
                    Vec3::new(fr, fr * 0.85, fr),
                    palm_rgb,
                    shade,
                    mat_leaf,
                    [620.0, 980.0, 260.0],
                );
                (tr, th, top, fr * 0.85, tr + 1.8)
            } else if roll < 0.56 {
                let scale_h = rng.range_f32(0.75, 1.22);
                let tr = clamp(0.64 * scale_h.sqrt(), 0.52, 0.92);
                let th = 7.4 * scale_h;
                let lean = rng.range_f32(0.08, 0.17);
                let trot = Quat::from_euler_yxz(yaw, lean, rng.range_f32(-0.08, 0.08));
                let bark = if is_red {
                    [0.44, 0.30, 0.20]
                } else {
                    [0.48, 0.39, 0.34]
                };
                let scrub = if is_red {
                    [0.42, 0.52, 0.25]
                } else {
                    [0.48, 0.52, 0.38]
                };
                emit(
                    MeshId::TreeTrunk,
                    base,
                    trot,
                    Vec3::new(tr * 2.0, th, tr * 2.0),
                    bark,
                    shade,
                    mat_bark,
                    [580.0, 920.0, 260.0],
                );
                let cr = rng.range_f32(4.6, 6.4) * scale_h.sqrt();
                let top = base + trot.mul_vec3(Vec3::new(0.0, th * 0.96, 0.0));
                emit(
                    MeshId::BroadleafCanopy,
                    top,
                    ry,
                    Vec3::new(cr * 1.15, cr * 0.46, cr * 1.05),
                    scrub,
                    shade,
                    mat_leaf,
                    [600.0, 950.0, 260.0],
                );
                (tr, th, top, cr * 0.72, tr + 1.9)
            } else if roll < 0.86 {
                let tr = rng.range_f32(0.78, 1.12);
                let th = rng.range_f32(8.8, 14.2);
                let spire = if is_red {
                    [0.72, 0.39, 0.26]
                } else {
                    [0.66, 0.32, 0.29]
                };
                let (base_h, tip_h) = (th * 0.56, th * 0.60);
                emit(
                    MeshId::Cylinder,
                    Vec3::new(x, y + (base_h - 1.2) * 0.5, z),
                    ry,
                    Vec3::new(tr * 2.15, base_h + 1.2, tr * 2.05),
                    spire,
                    shade,
                    mat_rock,
                    [660.0, 1050.0, 280.0],
                );
                emit(
                    MeshId::Cone,
                    Vec3::new(x, y + base_h - 0.5 + tip_h * 0.5, z),
                    Quat::from_euler_yxz(yaw, 0.04, -0.03),
                    Vec3::new(tr * 2.10, tip_h, tr * 2.00),
                    spire,
                    shade * 1.08,
                    mat_rock,
                    [660.0, 1050.0, 280.0],
                );
                let fin_off = ry.mul_vec3(Vec3::new(tr * 1.05, th * 0.24, 0.2));
                emit(
                    MeshId::Cone,
                    base + fin_off,
                    Quat::from_euler_yxz(yaw + 0.6, 0.08, -0.14),
                    Vec3::new(tr * 1.45, th * 0.56, tr * 1.35),
                    spire,
                    shade * 0.88,
                    mat_rock,
                    [240.0, 320.0, 160.0],
                );
                (tr, th, Vec3::new(x, y + th * 0.72, z), tr * 2.2, tr + 1.8)
            } else {
                emit_snag_variant(
                    visuals,
                    meta,
                    base,
                    yaw,
                    shade,
                    (0.55, 0.82),
                    (6.5, 9.8),
                    0.14,
                    0.10,
                    [0.62, 0.54, 0.44],
                    [540.0, 860.0, 220.0],
                    0.74,
                    2.3,
                    1.6,
                    rng,
                )
            }
        }
        BiomeId::VolcanicAsh => {
            let roll = rng.next_f32();
            if roll < 0.48 {
                let res = emit_snag_variant(
                    visuals,
                    meta,
                    base,
                    yaw,
                    shade,
                    (0.58, 0.90),
                    (7.2, 12.0),
                    0.12,
                    0.10,
                    [0.16, 0.14, 0.14],
                    [580.0, 920.0, 250.0],
                    0.78,
                    2.6,
                    1.7,
                    rng,
                );
                if rng.next_bool(0.35) {
                    push_vis_cull(
                        visuals,
                        meta,
                        MeshId::Cube,
                        Vec3::new(x, y + res.1 * 0.24, z)
                            + ry.mul_vec3(Vec3::new(res.0 * 0.42, 0.0, 0.0)),
                        ry,
                        Vec3::new(0.24, res.1 * 0.42, 0.24),
                        [1.0, 0.38, 0.08, 1.0],
                        [0.0, 0.50, 2.20, 0.0],
                        200.0,
                        250.0,
                        0.0,
                    );
                }
                res
            } else if roll < 0.86 {
                let tr = rng.range_f32(0.78, 1.12);
                let th = rng.range_f32(8.6, 13.8);
                let obs_mat = [0.26, 0.32, 0.0, 13.0];
                emit(
                    MeshId::Cylinder,
                    Vec3::new(x, y + (th - 1.2) * 0.5, z),
                    ry,
                    Vec3::new(tr * 2.0, th + 1.2, tr * 2.0),
                    [0.14, 0.13, 0.16],
                    shade,
                    obs_mat,
                    [660.0, 1040.0, 280.0],
                );
                let h1 = th * 0.56;
                emit(
                    MeshId::Cylinder,
                    base + ry.mul_vec3(Vec3::new(tr * 1.12, (h1 - 1.2) * 0.5, tr * 0.32)),
                    ry,
                    Vec3::new(tr * 1.35, h1 + 1.2, tr * 1.35),
                    [0.17, 0.15, 0.18],
                    shade,
                    obs_mat,
                    [600.0, 920.0, 240.0],
                );
                let vh = th * 0.66;
                emit(
                    MeshId::Cube,
                    base + ry.mul_vec3(Vec3::new(tr * 0.62, vh * 0.52, -tr * 0.25)),
                    Quat::from_euler_yxz(yaw + 0.3, 0.03, 0.02),
                    Vec3::new(0.30, vh, 0.30),
                    [1.0, 0.40, 0.08],
                    1.0,
                    [0.0, 0.50, 2.40, 0.0],
                    [240.0, 320.0, 0.0],
                );
                (tr, th, Vec3::new(x, y + th * 0.72, z), tr * 2.2, tr + 1.9)
            } else {
                let scale_h = rng.range_f32(0.75, 1.15);
                let tr = clamp(0.62 * scale_h.sqrt(), 0.48, 0.88);
                let th = 9.0 * scale_h;
                let trot = Quat::from_euler_yxz(
                    yaw,
                    rng.range_f32(-0.08, 0.08),
                    rng.range_f32(-0.08, 0.08),
                );
                emit(
                    MeshId::TreeTrunk,
                    base,
                    trot,
                    Vec3::new(tr * 1.95, th * 0.74, tr * 1.95),
                    [0.19, 0.16, 0.15],
                    shade,
                    mat_bark,
                    [580.0, 920.0, 250.0],
                );
                let cw = 6.2 * scale_h.sqrt();
                emit(
                    MeshId::PineCanopy,
                    Vec3::new(x, y + th * 0.24, z),
                    trot,
                    Vec3::new(cw, th * 0.90, cw),
                    [0.28, 0.25, 0.19],
                    shade,
                    mat_leaf,
                    [600.0, 950.0, 250.0],
                );
                (tr, th, Vec3::new(x, y + th * 0.68, z), cw * 0.46, tr + 1.8)
            }
        }
    };

    let top_y = (y + trunk_h).max(canopy_c.y + canopy_r);
    let mid_y = 0.5 * (y + top_y);
    let bound_center = Vec3::new(x, mid_y, z);
    let horiz_r = canopy_r.max(trunk_r + 1.0);
    let half_h = (top_y - y) * 0.5 + 1.0;
    let bound_radius = (horiz_r * horiz_r + half_h * half_h).sqrt();
    let visual_len = (visuals.len() as u16 - visual_start) as u8;

    NaturalObstacle {
        kind: NaturalObstacleKind::Tree,
        position: base,
        bound_center,
        bound_radius,
        footprint_radius: footprint_r,
        trunk_radius: trunk_r,
        trunk_height: trunk_h,
        canopy_center: canopy_c,
        canopy_radius: canopy_r,
        rock_obbs: [Obb::from_center_half(Vec3::ZERO, Vec3::ZERO, Quat::IDENTITY); 4],
        rock_obb_count: 0,
        visual_start,
        visual_len,
    }
}

/// Emits a solid horizontal Fallen Log or buttressed Tree Stump as tactical natural cover.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn build_log_or_stump(
    map: &MapSpec,
    x: f32,
    y: f32,
    z: f32,
    is_log: bool,
    rng: &mut Rng,
    visuals: &mut Vec<RenderInstance>,
    meta: &mut Vec<VisualCullMeta>,
) -> NaturalObstacle {
    let visual_start = visuals.len() as u16;
    let yaw = rng.range_f32(0.0, TAU);
    let shade = rng.range_f32(0.84, 1.15);
    let mat_bark = [0.03, 0.92, 0.0, 11.0];
    let bark_rgb = match map.biome {
        BiomeId::VerdantHigh => [0.35, 0.25, 0.16],
        BiomeId::CryoTundra => [0.30, 0.29, 0.28],
        BiomeId::RedCanyon => [0.46, 0.33, 0.23],
        BiomeId::DuskSaltFlat => [0.49, 0.42, 0.36],
        BiomeId::VolcanicAsh => [0.16, 0.14, 0.14],
    };
    let base = Vec3::new(x, y, z);

    if is_log {
        let len = rng.range_f32(3.8, 5.4);
        let diam = rng.range_f32(0.95, 1.18);
        let n = map.terrain_normal(x, z);
        let align = Quat::from_rotation_arc(Vec3::Y, n);
        let rot = align * Quat::from_rotation_y(yaw);
        push_vis_cull(
            visuals,
            meta,
            MeshId::FallenLog,
            Vec3::new(x, y - 0.06, z),
            rot,
            Vec3::new(len, diam * 2.55, diam * 2.55),
            shade_rgb(bark_rgb, shade),
            mat_bark,
            280.0,
            400.0,
            155.0,
        );
        let obb_center = Vec3::new(x, y + diam * 0.46, z);
        let obb_half = Vec3::new(len * 0.48, diam * 0.50, diam * 0.50);
        let obb = Obb::from_center_half(obb_center, obb_half, rot);
        let mut obbs = [Obb::from_center_half(Vec3::ZERO, Vec3::ZERO, Quat::IDENTITY); 4];
        obbs[0] = obb;
        let bound_radius = obb_half.length() + 0.25;
        NaturalObstacle {
            kind: NaturalObstacleKind::FallenLog,
            position: base,
            bound_center: obb_center,
            bound_radius,
            footprint_radius: len * 0.52,
            trunk_radius: 0.0,
            trunk_height: 0.0,
            canopy_center: Vec3::ZERO,
            canopy_radius: 0.0,
            rock_obbs: obbs,
            rock_obb_count: 1,
            visual_start,
            visual_len: 1,
        }
    } else {
        let tr = rng.range_f32(0.65, 0.92);
        let th = rng.range_f32(0.95, 1.32);
        let rot = Quat::from_rotation_y(yaw);
        push_vis_cull(
            visuals,
            meta,
            MeshId::TreeStump,
            base,
            rot,
            Vec3::new(tr * 1.95, th, tr * 1.95),
            shade_rgb(bark_rgb, shade),
            mat_bark,
            260.0,
            360.0,
            140.0,
        );
        let bound_center = Vec3::new(x, y + th * 0.5, z);
        let bound_radius = (tr * tr + (th * 0.5).powi(2)).sqrt() + 0.25;
        NaturalObstacle {
            kind: NaturalObstacleKind::TreeStump,
            position: base,
            bound_center,
            bound_radius,
            footprint_radius: tr + 0.55,
            trunk_radius: tr,
            trunk_height: th,
            canopy_center: Vec3::ZERO,
            canopy_radius: 0.0,
            rock_obbs: [Obb::from_center_half(Vec3::ZERO, Vec3::ZERO, Quat::IDENTITY); 4],
            rock_obb_count: 0,
            visual_start,
            visual_len: 1,
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn emit_snag_variant(
    visuals: &mut Vec<RenderInstance>,
    meta: &mut Vec<VisualCullMeta>,
    base: Vec3,
    yaw: f32,
    shade: f32,
    tr_rng: (f32, f32),
    th_rng: (f32, f32),
    lean_p: f32,
    lean_r: f32,
    rgb: [f32; 3],
    cull: [f32; 3],
    canopy_y_frac: f32,
    canopy_r: f32,
    fp_extra: f32,
    rng: &mut Rng,
) -> (f32, f32, Vec3, f32, f32) {
    let tr = rng.range_f32(tr_rng.0, tr_rng.1);
    let th = rng.range_f32(th_rng.0, th_rng.1);
    let rot = Quat::from_euler_yxz(
        yaw,
        rng.range_f32(-lean_p, lean_p),
        rng.range_f32(-lean_r, lean_r),
    );
    push_vis_cull(
        visuals,
        meta,
        MeshId::DeadSnag,
        base,
        rot,
        Vec3::new(tr * 2.1, th, tr * 2.1),
        shade_rgb(rgb, shade),
        [0.03, 0.92, 0.0, 11.0],
        cull[0],
        cull[1],
        cull[2],
    );
    (
        tr,
        th,
        Vec3::new(base.x, base.y + th * canopy_y_frac, base.z),
        canopy_r,
        tr + fp_extra,
    )
}

/// Emits a soft biome undergrowth bush (`4` variants per biome) into `bushes` & `visuals`.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn push_bush(
    biome: BiomeId,
    x: f32,
    y: f32,
    z: f32,
    variant: u8,
    rng: &mut Rng,
    bushes: &mut Vec<FoliageBush>,
    visuals: &mut Vec<RenderInstance>,
    meta: &mut Vec<VisualCullMeta>,
) {
    // Compact bush table: (rgb, scale, [cull, overview, shadow], mat_idx)
    // Variant 0 is always dense tall hedge (`blocks_los = true`); 1..3 are soft undergrowth.
    type BushSpec = ([f32; 3], [f32; 3], [u16; 3], u8);
    const MATS: [[f32; 4]; 10] = [
        [0.02, 0.78, 0.0, 12.0],  // 0: verdant / standard leaf
        [0.02, 0.76, 0.0, 12.0],  // 1: cryo hedge
        [0.02, 0.64, 0.0, 12.0],  // 2: cryo frosted mid
        [0.02, 0.56, 0.0, 12.0],  // 3: cryo snow tuft
        [0.02, 0.74, 0.0, 12.0],  // 4: cryo accent
        [0.02, 0.82, 0.0, 12.0],  // 5: arid scrub
        [0.02, 0.84, 0.0, 12.0],  // 6: arid mid
        [0.02, 0.86, 0.0, 12.0],  // 7: arid dry
        [0.04, 0.88, 0.0, 13.0],  // 8: volcanic char
        [0.06, 0.84, 0.12, 13.0], // 9: volcanic ember
    ];
    // Indexed by [BiomeId as usize][variant % 4]: RedCanyon, CryoTundra, VolcanicAsh, VerdantHigh, DuskSaltFlat
    const SPECS: [[BushSpec; 4]; 5] = [
        [
            ([0.38, 0.48, 0.24], [2.45, 2.05, 2.30], [215, 290, 80], 5),
            ([0.52, 0.50, 0.28], [2.05, 1.45, 1.95], [170, 225, 45], 6),
            ([0.32, 0.46, 0.26], [1.90, 0.95, 1.85], [135, 175, 0], 5),
            ([0.62, 0.48, 0.26], [1.85, 1.20, 1.80], [160, 205, 0], 7),
        ],
        [
            ([0.26, 0.44, 0.42], [2.55, 2.10, 2.40], [220, 300, 85], 1),
            ([0.62, 0.72, 0.76], [2.10, 1.50, 2.00], [175, 230, 50], 2),
            ([0.78, 0.85, 0.90], [1.95, 0.92, 1.85], [135, 175, 0], 3),
            ([0.34, 0.50, 0.48], [2.00, 1.25, 1.90], [160, 210, 0], 4),
        ],
        [
            ([0.20, 0.18, 0.17], [2.45, 2.05, 2.35], [215, 290, 75], 8),
            ([0.28, 0.22, 0.18], [2.00, 1.40, 1.90], [170, 225, 0], 8),
            ([0.24, 0.22, 0.16], [1.85, 0.88, 1.80], [135, 175, 0], 7),
            ([0.34, 0.20, 0.14], [1.90, 1.20, 1.85], [160, 205, 0], 9),
        ],
        [
            ([0.16, 0.42, 0.15], [2.75, 2.35, 2.55], [225, 310, 85], 0),
            ([0.22, 0.48, 0.17], [2.15, 1.65, 2.05], [180, 240, 55], 0),
            ([0.25, 0.54, 0.16], [2.10, 0.95, 1.95], [140, 180, 0], 0),
            ([0.44, 0.46, 0.18], [1.95, 1.35, 1.85], [165, 215, 0], 0),
        ],
        [
            ([0.44, 0.47, 0.36], [2.40, 2.00, 2.25], [215, 290, 80], 5),
            ([0.54, 0.48, 0.38], [2.00, 1.40, 1.90], [170, 225, 45], 6),
            ([0.58, 0.52, 0.44], [1.85, 0.90, 1.80], [135, 175, 0], 7),
            ([0.40, 0.44, 0.34], [1.90, 1.22, 1.85], [160, 205, 0], 5),
        ],
    ];
    let yaw = rng.range_f32(0.0, TAU);
    let shade = rng.range_f32(0.84, 1.16);
    let rot = Quat::from_euler_yxz(yaw, rng.range_f32(-0.10, 0.10), rng.range_f32(-0.10, 0.10));
    let v_idx = (variant % 4) as usize;
    let (rgb, [sx, sy, sz], [cull_m, over_m, shad_m], mat_i) = SPECS[biome as usize][v_idx];
    let s_mul = rng.range_f32(0.84, 1.18);
    push_vis_cull(
        visuals,
        meta,
        MeshId::ShrubCluster,
        Vec3::new(x, y - 0.08, z),
        rot,
        Vec3::new(sx * s_mul, sy * s_mul, sz * s_mul),
        shade_rgb(rgb, shade),
        MATS[mat_i as usize],
        cull_m as f32,
        over_m as f32,
        shad_m as f32,
    );
    bushes.push(FoliageBush {
        position: Vec3::new(x, y, z),
        radius: 0.62 * sx.max(sz) * s_mul,
        height: 0.88 * sy * s_mul,
        blocks_los: v_idx == 0,
        variant: variant % 4,
    });
}

/// Emits a multi-rock composite geological formation (1 primary angled crag + 2–3 nested flanking
/// boulders/ledges) with exact matching OBB colliders.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn build_rock_formation(
    map: &MapSpec,
    arch: &ArchitectureWorld,
    structures: &[StructureProp],
    home_shoulders: &[Vec2],
    x: f32,
    y: f32,
    z: f32,
    rng: &mut Rng,
    visuals: &mut Vec<RenderInstance>,
    meta: &mut Vec<VisualCullMeta>,
) -> NaturalObstacle {
    let visual_start = visuals.len() as u16;
    let bdef = map.biome.def();
    let rock_mat = match map.biome {
        BiomeId::CryoTundra => [0.08, 0.60, 0.0, 13.0],
        BiomeId::VolcanicAsh => [0.16, 0.56, 0.0, 13.0],
        _ => [0.06, 0.86, 0.0, 13.0],
    };
    let albedo_boost = match map.biome {
        BiomeId::VolcanicAsh => 1.18,
        BiomeId::CryoTundra => 1.48,
        _ => 1.56,
    };

    let yaw = rng.range_f32(0.0, TAU);
    let ry = Quat::from_rotation_y(yaw);
    let primary_r = rng.range_f32(2.7, 4.4);
    let primary_h = primary_r * rng.range_f32(0.88, 1.32);

    let mut obbs = [Obb::from_center_half(Vec3::ZERO, Vec3::ZERO, Quat::IDENTITY); 4];
    let mut obb_count = 0usize;
    let mut min_pt = Vec3::splat(f32::INFINITY);
    let mut max_pt = Vec3::splat(f32::NEG_INFINITY);
    let mut max_footprint = primary_r;

    let mut add_rock_lobe =
        |center: Vec3, scale: Vec3, rot: Quat, base_rgb: [f32; 3], shade: f32| {
            if obb_count >= 4 {
                return;
            }
            push_vis_cull(
                visuals,
                meta,
                MeshId::Asteroid,
                center,
                rot,
                scale,
                shade_rgb(base_rgb, shade * albedo_boost),
                rock_mat,
                720.0,
                1120.0,
                320.0,
            );
            let half = Vec3::new(
                (scale.x * 0.74).max(1.1),
                (scale.y * 0.72).max(1.0),
                (scale.z * 0.74).max(1.1),
            );
            let obb = Obb::from_center_half(center, half, rot);
            let ab = obb.world_aabb();
            min_pt = min_pt.min(ab.min);
            max_pt = max_pt.max(ab.max);
            let horiz = ((center.x - x).hypot(center.z - z)) + half.x.max(half.z);
            max_footprint = max_footprint.max(horiz);
            obbs[obb_count] = obb;
            obb_count += 1;
        };

    // 1. Primary angled crag embedded cleanly into terrain
    let p_rot = Quat::from_euler_yxz(yaw, rng.range_f32(-0.26, 0.26), rng.range_f32(-0.26, 0.26));
    let p_scale = Vec3::new(
        primary_r * rng.range_f32(0.95, 1.24),
        primary_h,
        primary_r * rng.range_f32(0.90, 1.18),
    );
    let p_center = Vec3::new(x, y + primary_h * 0.42 - 0.65, z);
    add_rock_lobe(
        p_center,
        p_scale,
        p_rot,
        bdef.rock,
        rng.range_f32(0.92, 1.14),
    );

    // 2. 2–3 nested flanking boulders & tactical cover ledges (individually clearance-checked!)
    let flank_n = if rng.next_bool(0.55) { 3usize } else { 2usize };
    let base_a = rng.range_f32(0.0, TAU);
    for k in 0..flank_n {
        let ang = base_a + (k as f32) * (TAU / (flank_n as f32)) + rng.range_f32(-0.35, 0.35);
        let dist = primary_r * rng.range_f32(0.68, 0.96);
        let off = ry.mul_vec3(Vec3::new(ang.cos() * dist, 0.0, ang.sin() * dist));
        let fx = x + off.x;
        let fz = z + off.z;
        let fr = primary_r * rng.range_f32(0.48, 0.74);
        if !is_placement_clear_world(
            map,
            arch,
            structures,
            home_shoulders,
            fx,
            fz,
            fr + 0.5,
            BUILDING_CLEARANCE_M,
            15.0,
            -0.8,
        ) {
            continue;
        }
        let fy = map.terrain_height(fx, fz);
        let fh = fr * rng.range_f32(0.58, 0.96);
        let f_rot = Quat::from_euler_yxz(
            yaw + ang,
            rng.range_f32(-0.32, 0.32),
            rng.range_f32(-0.32, 0.32),
        );
        let f_scale = Vec3::new(
            fr * rng.range_f32(0.95, 1.28),
            fh,
            fr * rng.range_f32(0.92, 1.22),
        );
        let f_center = Vec3::new(fx, fy + fh * 0.38 - 0.55, fz);
        let rgb = if k == 0 {
            bdef.boulder
        } else if k == 1 {
            bdef.highland
        } else {
            bdef.rock
        };
        add_rock_lobe(f_center, f_scale, f_rot, rgb, rng.range_f32(0.86, 1.14));
    }

    let bound_center = (min_pt + max_pt) * 0.5;
    let bound_radius = ((max_pt - min_pt) * 0.5).length() + 0.35;
    let visual_len = (visuals.len() as u16 - visual_start) as u8;

    NaturalObstacle {
        kind: NaturalObstacleKind::RockFormation,
        position: Vec3::new(x, y, z),
        bound_center,
        bound_radius,
        footprint_radius: max_footprint,
        trunk_radius: 0.0,
        trunk_height: 0.0,
        canopy_center: Vec3::ZERO,
        canopy_radius: 0.0,
        rock_obbs: obbs,
        rock_obb_count: obb_count as u8,
        visual_start,
        visual_len,
    }
}

/// Generates all outdoor natural obstacles (dense Perlin/fBm forests, tree lines, hedgerows,
/// multi-rock outcrops, fallen logs, stumps) and soft undergrowth bushes with LOD culling metadata.
/// Strictly returns empty collections in Indoor Base mode.
#[inline(never)]
pub fn generate_natural_obstacles(
    map: &MapSpec,
    arch: &ArchitectureWorld,
    structures: &[StructureProp],
) -> NaturalGeneration {
    if map.is_indoor() || arch.is_indoor_base {
        return NaturalGeneration {
            obstacles: Vec::new(),
            bushes: Vec::new(),
            visuals: Vec::new(),
            visual_meta: Vec::new(),
        };
    }

    let cfg = biome_config(map.biome, map.map_size);
    let mut rng = Rng::from_seed(map.seed ^ SALT_FOLIAGE_RNG);
    let (min_x, max_x, min_z, max_z, min_cp_h, max_cp_h, _mean_cp_h) =
        dynamic_placement_bounds(map);
    let home_shoulders = collect_home_tank_shoulders(map);

    let mut tree_cands: Vec<Candidate> = Vec::with_capacity(4200);
    let mut rock_cands: Vec<Candidate> = Vec::with_capacity(900);
    let mut log_cands: Vec<Candidate> = Vec::with_capacity(500);

    // Finer deterministic jittered grid to populate interlocking hillside forests, glades & hedgerows
    let span_x = (max_x - min_x).max(200.0);
    let span_z = (max_z - min_z).max(200.0);
    let step = clamp((span_x.max(span_z) / 106.0).max(7.5), 7.5, 12.5);
    let nx = ((span_x / step).ceil() as usize).clamp(36, 118);
    let nz = ((span_z / step).ceil() as usize).clamp(36, 118);

    let tree_max_h = if cfg.valley_bias {
        max_cp_h + 46.0
    } else {
        max_cp_h + 62.0
    };
    let tree_min_h = min_cp_h - 18.0;
    let rock_max_h = max_cp_h + 68.0;
    let cps = map.cps();
    let center_cp = cps.get(map.center_cp_idx()).copied();

    for iz in 0..nz {
        for ix in 0..nx {
            let jx = rng.range_f32(0.12, 0.88);
            let jz = rng.range_f32(0.12, 0.88);
            let x = min_x + ((ix as f32) + jx) * (span_x / (nx as f32));
            let z = min_z + ((iz as f32) + jz) * (span_z / (nz as f32));
            if x.abs() > 1035.0 || z.abs() > 1035.0 {
                continue;
            }

            let h = map.terrain_height(x, z);
            let n = map.terrain_normal(x, z);
            let curv = terrain_curvature(map, x, z, h);

            // 1. Tree / Biome Flora candidate (Perlin forest cores + hillside forests + corridor hedgerows)
            let dry_tree = map.liquid_level.is_none_or(|ly| h >= ly + 1.5);
            if dry_tree && n.y >= 0.74 && h >= tree_min_h && h <= tree_max_h {
                let tn = tree_grove_noise(x, z, map.seed);
                let cn = clearing_noise(x, z, map.seed);
                let hn = hedgerow_noise(x, z, map.seed);
                let corr_d = map.min_corridor_dist(x, z);
                // Tree line / hedgerow boost flanking roads (`18..38 m` off corridor centerline)
                let is_hedgerow = (18.0..=38.0).contains(&corr_d) && hn > -0.08;
                let in_clearing = cn > 0.48 && !is_hedgerow;

                let shelter_ok = !cfg.valley_bias || curv <= 3.6;
                if (tn > cfg.tree_threshold || (is_hedgerow && tn > cfg.tree_threshold - 0.14))
                    && shelter_ok
                {
                    if in_clearing {
                        if tn > -0.02 && n.y >= 0.88 {
                            log_cands.push(Candidate {
                                x,
                                z,
                                h,
                                score: tn + cn * 0.4 + rng.range_f32(-0.04, 0.04),
                                core_density: tn,
                                curv,
                                in_clearing: true,
                            });
                        }
                    } else {
                        // Prioritize lush visible forests around the active theater & hills (`40..300 m` of CPs)
                        // instead of dumping the entire tree budget into distant map corners!
                        let min_cp_d = cps
                            .iter()
                            .map(|cp| (x - cp.x).hypot(z - cp.z))
                            .fold(f32::INFINITY, f32::min);
                        let theater_bonus = if min_cp_d < 160.0 {
                            0.24
                        } else if min_cp_d < 290.0 {
                            0.14
                        } else {
                            -0.06
                        };
                        let center_bonus = center_cp.map_or(0.0, |c| {
                            let d = (x - c.x).hypot(z - c.z);
                            if (35.0..=340.0).contains(&d) {
                                0.16
                            } else {
                                0.0
                            }
                        });
                        let shelter_bonus = if cfg.valley_bias {
                            clamp(-curv * 0.03, -0.06, 0.12)
                        } else {
                            clamp(-curv * 0.012, -0.03, 0.05)
                        };
                        let hedge_bonus = if is_hedgerow { 0.18 } else { 0.0 };
                        let score = tn
                            + theater_bonus
                            + center_bonus
                            + hedge_bonus
                            + (n.y - 0.74) * 0.18
                            + shelter_bonus
                            + rng.range_f32(-0.03, 0.03);
                        tree_cands.push(Candidate {
                            x,
                            z,
                            h,
                            score,
                            core_density: tn,
                            curv,
                            in_clearing: false,
                        });
                    }
                } else if tn > cfg.tree_threshold - 0.14 && n.y >= 0.88 && rng.next_bool(0.20) {
                    log_cands.push(Candidate {
                        x,
                        z,
                        h,
                        score: tn + 0.14 + rng.range_f32(-0.04, 0.04),
                        core_density: tn,
                        curv,
                        in_clearing: false,
                    });
                }
            }

            // 2. Rock Formation candidate (slope/curvature transitions + riverbanks & lava rims)
            if (ix + iz) % 2 == 0 {
                let rock_elev_ok = map.liquid_level.is_none_or(|ly| h >= ly - 0.8);
                if rock_elev_ok
                    && (0.62..=0.94).contains(&n.y)
                    && h <= rock_max_h
                    && h >= min_cp_h - 26.0
                {
                    let rn = rock_ridge_noise(x, z, map.seed);
                    if rn >= 0.32 {
                        let slope_t = 1.0 - n.y;
                        let ridge_curv = clamp(curv.abs() * 0.08, 0.0, 0.32);
                        let score =
                            rn * 0.72 + slope_t * 0.65 + ridge_curv + rng.range_f32(-0.04, 0.04);
                        rock_cands.push(Candidate {
                            x,
                            z,
                            h,
                            score,
                            core_density: rn,
                            curv,
                            in_clearing: false,
                        });
                    }
                } else if rock_elev_ok
                    && n.y > 0.94
                    && n.y <= 0.985
                    && h <= max_cp_h + 36.0
                    && h >= min_cp_h - 16.0
                {
                    let rn = rock_ridge_noise(x, z, map.seed);
                    if rn >= 0.66 {
                        rock_cands.push(Candidate {
                            x,
                            z,
                            h,
                            score: rn * 0.60 + rng.range_f32(-0.03, 0.03),
                            core_density: rn,
                            curv,
                            in_clearing: false,
                        });
                    }
                }
            }
        }
    }

    tree_cands.sort_by(|a, b| b.score.total_cmp(&a.score));
    rock_cands.sort_by(|a, b| b.score.total_cmp(&a.score));
    log_cands.sort_by(|a, b| b.score.total_cmp(&a.score));

    let mut obstacles: Vec<NaturalObstacle> =
        Vec::with_capacity(cfg.max_trees + cfg.max_rocks + cfg.max_logs_stumps);
    let mut bushes: Vec<FoliageBush> = Vec::with_capacity(cfg.max_bushes);
    let mut visuals: Vec<RenderInstance> = Vec::with_capacity(MAX_NATURAL_VISUALS);
    let mut visual_meta: Vec<VisualCullMeta> = Vec::with_capacity(MAX_NATURAL_VISUALS);

    // Reserve visual budgets cleanly for rocks, logs/stumps, and bushes so every layer shines
    let rock_reserve = cfg.max_rocks * 4;
    let log_reserve = cfg.max_logs_stumps;
    let bush_reserve = cfg.max_bushes;
    let tree_vis_cap = MAX_NATURAL_VISUALS
        .saturating_sub(rock_reserve + log_reserve + bush_reserve)
        .max(640);

    // Pass 1: Dense Clustered Biome Forests, Tree Lines & Hedgerows
    let mut placed_trees = 0usize;
    for c in &tree_cands {
        if placed_trees >= cfg.max_trees || visuals.len() + 3 > tree_vis_cap {
            break;
        }
        if !is_clear_of_world(map, arch, structures, &home_shoulders, c.x, c.z, 2.8) {
            continue;
        }
        // Tighter spacing inside rich Perlin forest cores -> real interlocking canopy stands!
        let sep = if c.core_density > 0.20 {
            cfg.dense_spacing
        } else {
            cfg.tree_spacing
        };
        let sep_sq = sep * sep;
        let too_close = obstacles.iter().any(|o| {
            let dx = o.position.x - c.x;
            let dz = o.position.z - c.z;
            dx * dx + dz * dz < sep_sq
        });
        if too_close {
            continue;
        }
        let near_water = map
            .liquid_level
            .is_some_and(|ly| c.h <= ly + 6.5 && map.biome != BiomeId::VolcanicAsh);
        let edge_tree = c.core_density < cfg.tree_threshold + 0.14;
        let obs = build_tree_obstacle(
            map.biome,
            c.x,
            c.h,
            c.z,
            near_water,
            c.curv,
            edge_tree,
            &mut rng,
            &mut visuals,
            &mut visual_meta,
        );
        obstacles.push(obs);
        placed_trees += 1;
    }

    // Pass 2: Multi-Rock Geological Outcrops
    let mut placed_rocks = 0usize;
    let rock_sep_sq = cfg.rock_spacing * cfg.rock_spacing;
    let rock_vis_cap = MAX_NATURAL_VISUALS.saturating_sub(log_reserve + bush_reserve);
    for c in &rock_cands {
        if placed_rocks >= cfg.max_rocks || visuals.len() + 4 > rock_vis_cap {
            break;
        }
        if !is_placement_clear_world(
            map,
            arch,
            structures,
            &home_shoulders,
            c.x,
            c.z,
            6.4,
            BUILDING_CLEARANCE_M,
            15.0,
            -0.8,
        ) {
            continue;
        }
        let too_close = obstacles.iter().any(|o| {
            let dx = o.position.x - c.x;
            let dz = o.position.z - c.z;
            let min_d2 = match o.kind {
                NaturalObstacleKind::RockFormation => rock_sep_sq,
                _ => (o.footprint_radius + 6.5).powi(2),
            };
            dx * dx + dz * dz < min_d2
        });
        if too_close {
            continue;
        }
        let obs = build_rock_formation(
            map,
            arch,
            structures,
            &home_shoulders,
            c.x,
            c.h,
            c.z,
            &mut rng,
            &mut visuals,
            &mut visual_meta,
        );
        obstacles.push(obs);
        placed_rocks += 1;
    }

    // Pass 3: Fallen Logs & Tree Stumps (small solid tactical cover in clearings & forest edges)
    let mut placed_logs = 0usize;
    let log_vis_cap = MAX_NATURAL_VISUALS.saturating_sub(bush_reserve);
    for c in &log_cands {
        if placed_logs >= cfg.max_logs_stumps || visuals.len() + 1 > log_vis_cap {
            break;
        }
        let is_log = if c.in_clearing {
            rng.next_bool(0.62)
        } else {
            rng.next_bool(0.55)
        };
        let fp = if is_log { 3.0 } else { 1.8 };
        if !is_clear_of_world(map, arch, structures, &home_shoulders, c.x, c.z, fp) {
            continue;
        }
        let too_close = obstacles.iter().any(|o| {
            let dx = o.position.x - c.x;
            let dz = o.position.z - c.z;
            let min_d = o.footprint_radius + fp + 2.5;
            dx * dx + dz * dz < min_d * min_d
        });
        if too_close {
            continue;
        }
        let obs = build_log_or_stump(
            map,
            c.x,
            c.h,
            c.z,
            is_log,
            &mut rng,
            &mut visuals,
            &mut visual_meta,
        );
        obstacles.push(obs);
        placed_logs += 1;
    }

    // Pass 4: Multi-Variant Soft Bush / Shrub Layer
    // Niche A: Building exterior corners (strictly outside walls + doorway nav nodes/edges!)
    // Niche B: Rock formation bases
    // Niche C: Forest edges, under-canopy fringes & road hedgerows
    let bush_sep_sq = 3.2f32 * 3.2;
    let mut placed_bushes = 0usize;
    let mut try_place_bush = |x: f32, z: f32, variant: u8, b_margin: f32, rng: &mut Rng| -> bool {
        if bushes.len() >= cfg.max_bushes || visuals.len() >= MAX_NATURAL_VISUALS {
            return false;
        }
        if !is_placement_clear_world(
            map,
            arch,
            structures,
            &home_shoulders,
            x,
            z,
            1.6,
            b_margin,
            14.5,
            1.2,
        ) {
            return false;
        }
        let h = map.terrain_height(x, z);
        let n = map.terrain_normal(x, z);
        if n.y < 0.78 {
            return false;
        }
        // Keep clear of solid tree trunks & rock cores so bushes sit beside, not buried inside
        let inside_solid = obstacles.iter().any(|o| {
            let dx = o.position.x - x;
            let dz = o.position.z - z;
            let min_d = match o.kind {
                NaturalObstacleKind::Tree | NaturalObstacleKind::TreeStump => o.trunk_radius + 1.4,
                NaturalObstacleKind::RockFormation => o.footprint_radius * 0.78 + 0.8,
                NaturalObstacleKind::FallenLog => o.footprint_radius * 0.65 + 1.0,
            };
            dx * dx + dz * dz < min_d * min_d
        });
        if inside_solid {
            return false;
        }
        if bushes.iter().any(|b| {
            let dx = b.position.x - x;
            let dz = b.position.z - z;
            dx * dx + dz * dz < bush_sep_sq
        }) {
            return false;
        }
        push_bush(
            map.biome,
            x,
            h,
            z,
            variant,
            rng,
            &mut bushes,
            &mut visuals,
            &mut visual_meta,
        );
        true
    };

    // Niche A: Building & enterable outpost exterior corners (up to ~24% of bush budget;
    // strictly cleared via `world_placement_clearance_flags` outside compounds & exterior doors!)
    let corner_cap = cfg.max_bushes / 4;
    for b in &arch.buildings {
        if placed_bushes >= corner_cap {
            break;
        }
        let mn = b.world_aabb.min;
        let mx = b.world_aabb.max;
        let corners = [
            Vec2::new(mn.x - 4.0, mn.z - 4.0),
            Vec2::new(mx.x + 4.0, mn.z - 4.0),
            Vec2::new(mn.x - 4.0, mx.z + 4.0),
            Vec2::new(mx.x + 4.0, mx.z + 4.0),
        ];
        for (ci, &cpos) in corners.iter().enumerate() {
            if placed_bushes >= corner_cap {
                break;
            }
            let jx = cpos.x + rng.range_f32(-1.1, 1.1);
            let jz = cpos.y + rng.range_f32(-1.1, 1.1);
            let var = (ci as u8).wrapping_add(rng.next_u32() as u8) % 4;
            if try_place_bush(jx, jz, var, 1.8, &mut rng) {
                placed_bushes += 1;
            }
        }
    }

    // Niche B: Rock formation bases (2–3 shrubs hugging each rocky outcrop!)
    for obs in &obstacles {
        if placed_bushes >= cfg.max_bushes {
            break;
        }
        if obs.kind != NaturalObstacleKind::RockFormation {
            continue;
        }
        let opos = obs.position;
        let fr = obs.footprint_radius;
        let count = if rng.next_bool(0.5) { 3 } else { 2 };
        let a0 = rng.range_f32(0.0, TAU);
        for k in 0..count {
            let a = a0 + (k as f32) * (TAU / (count as f32)) + rng.range_f32(-0.35, 0.35);
            let dist = fr + rng.range_f32(0.9, 2.8);
            let (s, c) = a.sin_cos();
            let var = (k as u8).wrapping_add(rng.next_u32() as u8) % 4;
            if try_place_bush(opos.x + c * dist, opos.z + s * dist, var, 6.0, &mut rng) {
                placed_bushes += 1;
            }
        }
    }

    // Niche C: Forest edges, under-canopy rings & fallen log bases
    for (oi, obs) in obstacles.iter().enumerate() {
        if placed_bushes >= cfg.max_bushes {
            break;
        }
        let kind = obs.kind;
        if kind != NaturalObstacleKind::Tree && kind != NaturalObstacleKind::FallenLog {
            continue;
        }
        let opos = obs.position;
        let tries = if kind == NaturalObstacleKind::FallenLog || rng.next_bool(0.65) {
            2
        } else {
            1
        };
        for k in 0..tries {
            let a = rng.range_f32(0.0, TAU);
            let dist = rng.range_f32(2.6, 6.8);
            let (s, c) = a.sin_cos();
            let var = ((oi as u8).wrapping_add(k as u8)) % 4;
            if try_place_bush(opos.x + c * dist, opos.z + s * dist, var, 6.0, &mut rng) {
                placed_bushes += 1;
            }
        }
    }

    NaturalGeneration {
        obstacles,
        bushes,
        visuals,
        visual_meta,
    }
}

#[cfg(test)]
#[path = "foliage_tests.rs"]
mod tests;
