//! Deterministic 2D Gradient Perlin / fBm Noise + Dense Biome Forests, Tree Lines, Hedgerows,
//! Multi-Variant Bushes, Fallen Logs, Stumps & Multi-Rock Formations (PRD 028 & PRD 045).
//! Zero external dependencies, zero per-frame allocations, sculpted procedural meshes + LOD culling.

use crate::math::{Mat4, Quat, QuatExt, Rng, TAU, Vec2, Vec3, clamp};
use crate::physics::Obb;
use crate::terrain_math::{BiomeId, MapSize, MapSpec};
pub use crate::terrain_math::{fbm2d, perlin2d, ridged_fbm2d};
use crate::types::{MeshId, RenderInstance};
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
    const D: f32 = 8.0;
    let avg = 0.25
        * (map.terrain_height(x + D, z)
            + map.terrain_height(x - D, z)
            + map.terrain_height(x, z + D)
            + map.terrain_height(x, z - D));
    h_center - avg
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
    let scale = match size {
        MapSize::Small => 0.72f32,
        MapSize::Medium => 1.00f32,
        MapSize::Large => 1.32f32,
    };
    let s = |v: usize| ((v as f32) * scale).round() as usize;
    match biome {
        BiomeId::VerdantHigh => BiomeFoliageCfg {
            tree_threshold: -0.22,
            max_trees: s(290),
            max_rocks: s(24),
            max_logs_stumps: s(28),
            max_bushes: s(280),
            tree_spacing: 9.2,
            dense_spacing: 6.8,
            rock_spacing: 19.0,
            valley_bias: false,
        },
        BiomeId::CryoTundra => BiomeFoliageCfg {
            tree_threshold: -0.15,
            max_trees: s(225),
            max_rocks: s(28),
            max_logs_stumps: s(20),
            max_bushes: s(210),
            tree_spacing: 10.0,
            dense_spacing: 7.4,
            rock_spacing: 19.5,
            valley_bias: true,
        },
        BiomeId::RedCanyon => BiomeFoliageCfg {
            tree_threshold: -0.11,
            max_trees: s(170),
            max_rocks: s(32),
            max_logs_stumps: s(18),
            max_bushes: s(185),
            tree_spacing: 10.8,
            dense_spacing: 8.0,
            rock_spacing: 18.5,
            valley_bias: false,
        },
        BiomeId::DuskSaltFlat => BiomeFoliageCfg {
            tree_threshold: -0.08,
            max_trees: s(155),
            max_rocks: s(32),
            max_logs_stumps: s(16),
            max_bushes: s(165),
            tree_spacing: 11.4,
            dense_spacing: 8.4,
            rock_spacing: 19.0,
            valley_bias: false,
        },
        BiomeId::VolcanicAsh => BiomeFoliageCfg {
            tree_threshold: -0.11,
            max_trees: s(170),
            max_rocks: s(32),
            max_logs_stumps: s(18),
            max_bushes: s(160),
            tree_spacing: 10.4,
            dense_spacing: 7.8,
            rock_spacing: 18.5,
            valley_bias: false,
        },
    }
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

#[inline]
pub(crate) fn dist_point_to_segment_2d(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_squared();
    if len_sq < 1e-4 {
        return (p - a).length();
    }
    let t = clamp((p - a).dot(ab) / len_sq, 0.0, 1.0);
    (p - (a + ab * t)).length()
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
    for cp in map.cps() {
        let min_d = CP_CLEARANCE_M + footprint_r;
        let dx = x - cp.x;
        let dz = z - cp.z;
        if dx * dx + dz * dz < min_d * min_d {
            return false;
        }
    }

    // 2. Starfighter Landing Pads (`>= 32 m + footprint_r`) + forward takeoff runway corridor
    for pad in &map.landing_pads {
        let min_d = PAD_CLEARANCE_M + footprint_r;
        let dx = x - pad.x;
        let dz = z - pad.z;
        if dx * dx + dz * dz < min_d * min_d {
            return false;
        }
        let (sy, cy) = pad.yaw.sin_cos();
        let fwd = Vec2::new(-sy, -cy);
        let right = Vec2::new(-fwd.y, fwd.x);
        let rel = Vec2::new(dx, dz);
        let along = rel.dot(fwd);
        let lat = rel.dot(right).abs();
        if (-10.0..=68.0).contains(&along) && lat <= 18.0 + footprint_r {
            return false;
        }
    }

    // 3. Primary assault corridors (keep central highway clear for Hover Tanks & infantry pushes)
    if corridor_margin > 0.0 && map.min_corridor_dist(x, z) < corridor_margin + footprint_r {
        return false;
    }

    // 4. Hover Tank patrol lanes & home-base parked tank shoulder pads
    for lane in &map.tank_lanes {
        for i in 0..lane.len() {
            let a = lane[i];
            let b = lane[(i + 1) % lane.len()];
            if dist_point_to_segment_2d(p, a, b) < 13.0 + footprint_r {
                return false;
            }
        }
    }
    let sh_r2 = (10.5 + footprint_r).powi(2);
    for &sh in home_tank_shoulders {
        if (p - sh).length_squared() < sh_r2 {
            return false;
        }
    }

    // 5. Extra building / structure clearance buffers for large trees & rocks
    if building_margin > 3.0 && arch.overlaps_footprint(x, z, building_margin + footprint_r) {
        return false;
    }
    let s_pad = STRUCTURE_CLEARANCE_M + footprint_r;
    for prop in structures {
        if x >= prop.aabb.min.x - s_pad
            && x <= prop.aabb.max.x + s_pad
            && z >= prop.aabb.min.z - s_pad
            && z <= prop.aabb.max.z + s_pad
        {
            return false;
        }
    }

    // 6. Outdoor NavGraph doorway edges (never obstruct narrow entrances!)
    if building_margin < BUILDING_CLEARANCE_M {
        let edge_r = 4.2 + footprint_r;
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
    }

    true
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

#[allow(clippy::too_many_arguments)]
#[inline]
fn push_vis_cull(
    visuals: &mut Vec<RenderInstance>,
    meta: &mut Vec<VisualCullMeta>,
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
    visuals.push(RenderInstance::new(
        mesh,
        Mat4::from_scale_rotation_translation(scale, rot, pos),
        color,
        material,
        shadow_m > 0.0,
    ));
    meta.push(VisualCullMeta::new(pos, cull_m, overview_m, shadow_m));
}

#[inline]
pub(crate) fn shade_rgb(base: [f32; 3], factor: f32) -> [f32; 4] {
    [
        clamp(base[0] * factor, 0.04, 0.98),
        clamp(base[1] * factor, 0.04, 0.98),
        clamp(base[2] * factor, 0.04, 0.98),
        1.0,
    ]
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

    let (trunk_r, trunk_h, canopy_c, canopy_r, footprint_r) = match biome {
        BiomeId::VerdantHigh => {
            let roll = rng.next_f32();
            if edge_tree && roll < 0.14 || roll < 0.06 {
                // Weathered Dead Snag at forest edges / clearings (1 instance!)
                let tr = rng.range_f32(0.55, 0.82);
                let th = rng.range_f32(6.8, 10.6);
                let lean_p = rng.range_f32(-0.10, 0.10);
                let lean_r = rng.range_f32(-0.10, 0.10);
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::DeadSnag,
                    base,
                    Quat::from_euler_yxz(yaw, lean_p, lean_r),
                    Vec3::new(tr * 2.1, th, tr * 2.1),
                    shade_rgb([0.46, 0.42, 0.37], shade),
                    mat_bark,
                    540.0,
                    860.0,
                    240.0,
                );
                (tr, th, Vec3::new(x, y + th * 0.76, z), 2.4, tr + 1.5)
            } else if roll < 0.54 {
                // Tall Multi-Tier Evergreen Conifer (TreeTrunk + sculpted 4-tier PineCanopy + optional LOD upper crown)
                let scale_h = rng.range_f32(0.76, 1.32);
                let scale_w = rng.range_f32(0.84, 1.22);
                let tr = clamp(0.68 * scale_h.sqrt(), 0.52, 1.05);
                let th = 10.8 * scale_h;
                let lean_p = rng.range_f32(-0.05, 0.05);
                let lean_r = rng.range_f32(-0.05, 0.05);
                let trot = Quat::from_euler_yxz(yaw, lean_p, lean_r);
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::TreeTrunk,
                    base,
                    trot,
                    Vec3::new(tr * 2.0, th * 0.72, tr * 2.0),
                    shade_rgb([0.33, 0.22, 0.14], shade),
                    mat_bark,
                    620.0,
                    980.0,
                    280.0,
                );
                let pine_rgb = [
                    0.14 * rng.range_f32(0.82, 1.26),
                    0.37 * rng.range_f32(0.84, 1.22),
                    0.15 * rng.range_f32(0.82, 1.20),
                ];
                let crown_base_y = y + th * 0.18;
                let crown_h = th * 1.02;
                let crown_w = 8.4 * scale_w * scale_h.sqrt();
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::PineCanopy,
                    Vec3::new(x, crown_base_y, z),
                    trot,
                    Vec3::new(crown_w, crown_h, crown_w),
                    shade_rgb(pine_rgb, shade),
                    mat_leaf,
                    640.0,
                    1020.0,
                    280.0,
                );
                // Cheap close-LOD secondary overlapping bough cluster (dropped beyond 210 m!)
                if rng.next_bool(0.45) {
                    push_vis_cull(
                        visuals,
                        meta,
                        MeshId::PineCanopy,
                        Vec3::new(x, crown_base_y + crown_h * 0.14, z),
                        Quat::from_euler_yxz(yaw + 0.52, lean_p, lean_r),
                        Vec3::new(crown_w * 0.88, crown_h * 0.78, crown_w * 0.88),
                        shade_rgb(pine_rgb, shade * 1.12),
                        mat_leaf,
                        210.0,
                        260.0,
                        150.0,
                    );
                }
                (
                    tr,
                    th,
                    Vec3::new(x, y + th * 0.68, z),
                    crown_w * 0.52,
                    tr + 1.9,
                )
            } else if roll < 0.84 {
                // Broadleaf Highland Oak / Woodland Tree (TreeTrunk + 6-lobe BroadleafCanopy + close-LOD side bough)
                let scale_h = rng.range_f32(0.78, 1.28);
                let tr = clamp(0.76 * scale_h.sqrt(), 0.58, 1.12);
                let th = 8.6 * scale_h;
                let lean_p = rng.range_f32(-0.09, 0.09);
                let lean_r = rng.range_f32(-0.09, 0.09);
                let trot = Quat::from_euler_yxz(yaw, lean_p, lean_r);
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::TreeTrunk,
                    base,
                    trot,
                    Vec3::new(tr * 2.05, th, tr * 2.05),
                    shade_rgb([0.36, 0.26, 0.17], shade),
                    mat_bark,
                    620.0,
                    980.0,
                    280.0,
                );
                let autumn_hint = rng.next_bool(0.16);
                let leaf_rgb = if autumn_hint {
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
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::BroadleafCanopy,
                    top,
                    Quat::from_euler_yxz(yaw, lean_p * 0.5, lean_r * 0.5),
                    Vec3::new(cr, cr * rng.range_f32(0.76, 0.96), cr),
                    shade_rgb(leaf_rgb, shade),
                    mat_leaf,
                    640.0,
                    1020.0,
                    280.0,
                );
                // Close-LOD asymmetric secondary canopy crown lobe (dropped beyond 215 m!)
                if rng.next_bool(0.55) {
                    let off = ry.mul_vec3(Vec3::new(cr * 0.34, -cr * 0.12, cr * 0.22));
                    push_vis_cull(
                        visuals,
                        meta,
                        MeshId::BroadleafCanopy,
                        top + off,
                        Quat::from_rotation_y(yaw + 2.1),
                        Vec3::new(cr * 0.68, cr * 0.56, cr * 0.66),
                        shade_rgb(leaf_rgb, shade * 0.90),
                        mat_leaf,
                        215.0,
                        260.0,
                        150.0,
                    );
                }
                (tr, th, top, cr * 0.72, tr + 2.0)
            } else {
                // Slender White-Barked Silver Birch (bright bark + airy golden-green crown!)
                let scale_h = rng.range_f32(0.82, 1.24);
                let tr = clamp(0.50 * scale_h.sqrt(), 0.45, 0.74);
                let th = 9.2 * scale_h;
                let lean_p = rng.range_f32(-0.11, 0.11);
                let lean_r = rng.range_f32(-0.11, 0.11);
                let trot = Quat::from_euler_yxz(yaw, lean_p, lean_r);
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::TreeTrunk,
                    base,
                    trot,
                    Vec3::new(tr * 1.9, th, tr * 1.9),
                    shade_rgb([0.84, 0.82, 0.78], shade),
                    mat_bark,
                    600.0,
                    940.0,
                    260.0,
                );
                let cr = rng.range_f32(4.4, 6.2) * scale_h.sqrt();
                let top = Vec3::new(x, y + th * 0.92 + cr * 0.15, z);
                let birch_leaf = if rng.next_bool(0.35) {
                    [0.64, 0.62, 0.20]
                } else {
                    [0.34, 0.58, 0.22]
                };
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::BroadleafCanopy,
                    top,
                    Quat::from_rotation_y(yaw),
                    Vec3::new(cr * 0.92, cr * 0.98, cr * 0.92),
                    shade_rgb(birch_leaf, shade),
                    mat_leaf,
                    620.0,
                    980.0,
                    260.0,
                );
                (tr, th, top, cr * 0.64, tr + 1.7)
            }
        }
        BiomeId::CryoTundra => {
            let roll = rng.next_f32();
            if roll < 0.15 || (curv > 1.4 && roll < 0.30) {
                // Wind-blasted Frost Dead Snag
                let tr = rng.range_f32(0.54, 0.80);
                let th = rng.range_f32(6.5, 10.2);
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::DeadSnag,
                    base,
                    Quat::from_euler_yxz(
                        yaw,
                        rng.range_f32(-0.12, 0.12),
                        rng.range_f32(-0.12, 0.12),
                    ),
                    Vec3::new(tr * 2.1, th, tr * 2.1),
                    shade_rgb([0.52, 0.56, 0.60], shade),
                    mat_bark,
                    540.0,
                    860.0,
                    230.0,
                );
                (tr, th, Vec3::new(x, y + th * 0.74, z), 2.3, tr + 1.5)
            } else if roll < 0.84 {
                // Snow-Laden Alpine Pine (TreeTrunk + frosted teal PineCanopy + close-LOD bright snow mantle!)
                let scale_h = rng.range_f32(0.74, 1.30);
                let scale_w = rng.range_f32(0.84, 1.18);
                let tr = clamp(0.66 * scale_h.sqrt(), 0.50, 0.98);
                let th = 10.4 * scale_h;
                let lean_p = rng.range_f32(-0.06, 0.06);
                let lean_r = rng.range_f32(-0.06, 0.06);
                let trot = Quat::from_euler_yxz(yaw, lean_p, lean_r);
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::TreeTrunk,
                    base,
                    trot,
                    Vec3::new(tr * 2.0, th * 0.70, tr * 2.0),
                    shade_rgb([0.24, 0.21, 0.20], shade),
                    mat_bark,
                    620.0,
                    980.0,
                    280.0,
                );
                let crown_base_y = y + th * 0.16;
                let crown_h = th * 1.04;
                let crown_w = 7.8 * scale_w * scale_h.sqrt();
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::PineCanopy,
                    Vec3::new(x, crown_base_y, z),
                    trot,
                    Vec3::new(crown_w, crown_h, crown_w),
                    shade_rgb([0.24, 0.42, 0.41], shade),
                    [0.02, 0.78, 0.0, 12.0],
                    640.0,
                    1020.0,
                    280.0,
                );
                // Close-LOD glistening snow-cap crown resting atop alpine boughs (dropped beyond 240 m!)
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::PineCanopy,
                    Vec3::new(x, crown_base_y + crown_h * 0.18, z),
                    Quat::from_euler_yxz(yaw + 0.30, lean_p, lean_r),
                    Vec3::new(crown_w * 0.86, crown_h * 0.86, crown_w * 0.86),
                    shade_rgb([0.88, 0.93, 0.98], shade),
                    [0.02, 0.52, 0.0, 12.0],
                    240.0,
                    320.0,
                    160.0,
                );
                (
                    tr,
                    th,
                    Vec3::new(x, y + th * 0.66, z),
                    crown_w * 0.50,
                    tr + 1.8,
                )
            } else {
                // Sheltered Tundra Birch
                let scale_h = rng.range_f32(0.76, 1.16);
                let tr = clamp(0.48 * scale_h.sqrt(), 0.44, 0.70);
                let th = 8.4 * scale_h;
                let trot = Quat::from_euler_yxz(
                    yaw,
                    rng.range_f32(-0.10, 0.10),
                    rng.range_f32(-0.10, 0.10),
                );
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::TreeTrunk,
                    base,
                    trot,
                    Vec3::new(tr * 1.9, th, tr * 1.9),
                    shade_rgb([0.86, 0.88, 0.90], shade),
                    mat_bark,
                    580.0,
                    920.0,
                    250.0,
                );
                let cr = rng.range_f32(4.2, 5.8) * scale_h.sqrt();
                let top = Vec3::new(x, y + th * 0.92 + cr * 0.14, z);
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::BroadleafCanopy,
                    top,
                    Quat::from_rotation_y(yaw),
                    Vec3::new(cr * 0.90, cr * 0.88, cr * 0.90),
                    shade_rgb([0.62, 0.72, 0.74], shade),
                    mat_leaf,
                    600.0,
                    950.0,
                    250.0,
                );
                (tr, th, top, cr * 0.62, tr + 1.7)
            }
        }
        BiomeId::RedCanyon | BiomeId::DuskSaltFlat => {
            let roll = rng.next_f32();
            if near_water || (curv < -0.4 && roll < 0.34) || roll < 0.20 {
                // Desert Oasis Palm (leaning TreeTrunk + radiating arched PalmCanopy!)
                let scale_h = rng.range_f32(0.82, 1.30);
                let tr = clamp(0.52 * scale_h.sqrt(), 0.46, 0.76);
                let th = 9.4 * scale_h;
                let lean = rng.range_f32(0.08, 0.19);
                let trot = Quat::from_euler_yxz(yaw, lean, 0.03);
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::TreeTrunk,
                    base,
                    trot,
                    Vec3::new(tr * 1.85, th, tr * 1.85),
                    shade_rgb([0.52, 0.39, 0.26], shade),
                    mat_bark,
                    600.0,
                    960.0,
                    260.0,
                );
                let crown_top = base + trot.mul_vec3(Vec3::new(0.0, th * 0.96, 0.0));
                let frond_r = rng.range_f32(4.0, 5.6) * scale_h.sqrt();
                let palm_rgb = if biome == BiomeId::RedCanyon {
                    [0.36, 0.56, 0.24]
                } else {
                    [0.44, 0.54, 0.32]
                };
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::PalmCanopy,
                    crown_top,
                    Quat::from_euler_yxz(yaw, lean * 0.35, 0.0),
                    Vec3::new(frond_r, frond_r * 0.85, frond_r),
                    shade_rgb(palm_rgb, shade),
                    mat_leaf,
                    620.0,
                    980.0,
                    260.0,
                );
                (tr, th, crown_top, frond_r * 0.85, tr + 1.8)
            } else if roll < 0.56 {
                // Gnarled Desert Ironwood / Scrub Tree
                let scale_h = rng.range_f32(0.75, 1.22);
                let tr = clamp(0.64 * scale_h.sqrt(), 0.52, 0.92);
                let th = 7.4 * scale_h;
                let lean = rng.range_f32(0.08, 0.17);
                let trot = Quat::from_euler_yxz(yaw, lean, rng.range_f32(-0.08, 0.08));
                let bark = if biome == BiomeId::RedCanyon {
                    [0.44, 0.30, 0.20]
                } else {
                    [0.48, 0.39, 0.34]
                };
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::TreeTrunk,
                    base,
                    trot,
                    Vec3::new(tr * 2.0, th, tr * 2.0),
                    shade_rgb(bark, shade),
                    mat_bark,
                    580.0,
                    920.0,
                    260.0,
                );
                let scrub_rgb = if biome == BiomeId::RedCanyon {
                    [0.42, 0.52, 0.25]
                } else {
                    [0.48, 0.52, 0.38]
                };
                let cr = rng.range_f32(4.6, 6.4) * scale_h.sqrt();
                let top = base + trot.mul_vec3(Vec3::new(0.0, th * 0.96, 0.0));
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::BroadleafCanopy,
                    top,
                    Quat::from_rotation_y(yaw),
                    Vec3::new(cr * 1.15, cr * 0.46, cr * 1.05),
                    shade_rgb(scrub_rgb, shade),
                    mat_leaf,
                    600.0,
                    950.0,
                    260.0,
                );
                (tr, th, top, cr * 0.72, tr + 1.9)
            } else if roll < 0.86 {
                // Tall Red-Sandstone Desert Spire / Hoodoo Monolith
                let tr = rng.range_f32(0.78, 1.12);
                let th = rng.range_f32(8.8, 14.2);
                let embed = 1.2f32;
                let spire_rgb = if biome == BiomeId::RedCanyon {
                    [0.72, 0.39, 0.26]
                } else {
                    [0.66, 0.32, 0.29]
                };
                let base_h = th * 0.56;
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::Cylinder,
                    Vec3::new(x, y + (base_h - embed) * 0.5, z),
                    ry,
                    Vec3::new(tr * 2.15, base_h + embed, tr * 2.05),
                    shade_rgb(spire_rgb, shade),
                    mat_rock,
                    660.0,
                    1050.0,
                    280.0,
                );
                let tip_h = th * 0.60;
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::Cone,
                    Vec3::new(x, y + base_h - 0.5 + tip_h * 0.5, z),
                    Quat::from_euler_yxz(yaw, 0.04, -0.03),
                    Vec3::new(tr * 2.10, tip_h, tr * 2.00),
                    shade_rgb(spire_rgb, shade * 1.08),
                    mat_rock,
                    660.0,
                    1050.0,
                    280.0,
                );
                // Close-LOD flanking sandstone buttress fin
                let fin_off = ry.mul_vec3(Vec3::new(tr * 1.05, th * 0.24, 0.2));
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::Cone,
                    base + fin_off,
                    Quat::from_euler_yxz(yaw + 0.6, 0.08, -0.14),
                    Vec3::new(tr * 1.45, th * 0.56, tr * 1.35),
                    shade_rgb(spire_rgb, shade * 0.88),
                    mat_rock,
                    240.0,
                    320.0,
                    160.0,
                );
                (tr, th, Vec3::new(x, y + th * 0.72, z), tr * 2.2, tr + 1.8)
            } else {
                // Sun-Bleached Desert Dead Snag
                let tr = rng.range_f32(0.55, 0.82);
                let th = rng.range_f32(6.5, 9.8);
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::DeadSnag,
                    base,
                    Quat::from_euler_yxz(
                        yaw,
                        rng.range_f32(-0.14, 0.14),
                        rng.range_f32(-0.10, 0.10),
                    ),
                    Vec3::new(tr * 2.1, th, tr * 2.1),
                    shade_rgb([0.62, 0.54, 0.44], shade),
                    mat_bark,
                    540.0,
                    860.0,
                    220.0,
                );
                (tr, th, Vec3::new(x, y + th * 0.74, z), 2.3, tr + 1.6)
            }
        }
        BiomeId::VolcanicAsh => {
            let roll = rng.next_f32();
            if roll < 0.48 {
                // Charred Twisted Dead Snag + optional close-LOD ember cleft
                let tr = rng.range_f32(0.58, 0.90);
                let th = rng.range_f32(7.2, 12.0);
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::DeadSnag,
                    base,
                    Quat::from_euler_yxz(
                        yaw,
                        rng.range_f32(-0.12, 0.12),
                        rng.range_f32(-0.10, 0.10),
                    ),
                    Vec3::new(tr * 2.1, th, tr * 2.1),
                    shade_rgb([0.16, 0.14, 0.14], shade),
                    mat_bark,
                    580.0,
                    920.0,
                    250.0,
                );
                if rng.next_bool(0.35) {
                    push_vis_cull(
                        visuals,
                        meta,
                        MeshId::Cube,
                        Vec3::new(x, y + th * 0.24, z)
                            + ry.mul_vec3(Vec3::new(tr * 0.42, 0.0, 0.0)),
                        ry,
                        Vec3::new(0.24, th * 0.42, 0.24),
                        [1.0, 0.38, 0.08, 1.0],
                        [0.0, 0.50, 2.20, 0.0],
                        200.0,
                        250.0,
                        0.0,
                    );
                }
                (tr, th, Vec3::new(x, y + th * 0.78, z), 2.6, tr + 1.7)
            } else if roll < 0.86 {
                // Glowing-Veined Obsidian Basalt Columns
                let tr = rng.range_f32(0.78, 1.12);
                let th = rng.range_f32(8.6, 13.8);
                let embed = 1.2f32;
                let obs_mat = [0.26, 0.32, 0.0, 13.0];
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::Cylinder,
                    Vec3::new(x, y + (th - embed) * 0.5, z),
                    ry,
                    Vec3::new(tr * 2.0, th + embed, tr * 2.0),
                    shade_rgb([0.14, 0.13, 0.16], shade),
                    obs_mat,
                    660.0,
                    1040.0,
                    280.0,
                );
                let h1 = th * 0.56;
                let p1 = ry.mul_vec3(Vec3::new(tr * 1.12, (h1 - embed) * 0.5, tr * 0.32));
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::Cylinder,
                    base + p1,
                    ry,
                    Vec3::new(tr * 1.35, h1 + embed, tr * 1.35),
                    shade_rgb([0.17, 0.15, 0.18], shade),
                    obs_mat,
                    600.0,
                    920.0,
                    240.0,
                );
                // Close-LOD glowing magma-vein fissure core
                let vein_h = th * 0.66;
                let vp = ry.mul_vec3(Vec3::new(tr * 0.62, vein_h * 0.52, -tr * 0.25));
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::Cube,
                    base + vp,
                    Quat::from_euler_yxz(yaw + 0.3, 0.03, 0.02),
                    Vec3::new(0.30, vein_h, 0.30),
                    [1.0, 0.40, 0.08, 1.0],
                    [0.0, 0.50, 2.40, 0.0],
                    240.0,
                    320.0,
                    0.0,
                );
                (tr, th, Vec3::new(x, y + th * 0.72, z), tr * 2.2, tr + 1.9)
            } else {
                // Scorched Ash-Pine surviving on rim slopes
                let scale_h = rng.range_f32(0.75, 1.15);
                let tr = clamp(0.62 * scale_h.sqrt(), 0.48, 0.88);
                let th = 9.0 * scale_h;
                let trot = Quat::from_euler_yxz(
                    yaw,
                    rng.range_f32(-0.08, 0.08),
                    rng.range_f32(-0.08, 0.08),
                );
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::TreeTrunk,
                    base,
                    trot,
                    Vec3::new(tr * 1.95, th * 0.74, tr * 1.95),
                    shade_rgb([0.19, 0.16, 0.15], shade),
                    mat_bark,
                    580.0,
                    920.0,
                    250.0,
                );
                let crown_w = 6.2 * scale_h.sqrt();
                push_vis_cull(
                    visuals,
                    meta,
                    MeshId::PineCanopy,
                    Vec3::new(x, y + th * 0.24, z),
                    trot,
                    Vec3::new(crown_w, th * 0.90, crown_w),
                    shade_rgb([0.28, 0.25, 0.19], shade),
                    mat_leaf,
                    600.0,
                    950.0,
                    250.0,
                );
                (
                    tr,
                    th,
                    Vec3::new(x, y + th * 0.68, z),
                    crown_w * 0.46,
                    tr + 1.8,
                )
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
    let yaw = rng.range_f32(0.0, TAU);
    let shade = rng.range_f32(0.84, 1.16);
    let tilt_p = rng.range_f32(-0.10, 0.10);
    let tilt_r = rng.range_f32(-0.10, 0.10);
    let rot = Quat::from_euler_yxz(yaw, tilt_p, tilt_r);

    // 4 distinct silhouettes & color palettes per biome:
    // 0: Tall dense hedge bush (blocks LOS, casts near shadow)
    // 1: Medium rounded bush (soft cover, casts very near shadow)
    // 2: Low wide fern / agave / scrub tuft (no shadow, close cull)
    // 3: Biome accent shrub (heather/snow-juniper/sage/ember-bramble)
    let (rgb, sx, sy, sz, blocks_los, cull_m, over_m, shad_m, mat) = match biome {
        BiomeId::VerdantHigh => match variant % 4 {
            0 => (
                [0.16, 0.42, 0.15],
                2.75,
                2.35,
                2.55,
                true,
                225.0,
                310.0,
                85.0,
                [0.02, 0.78, 0.0, 12.0],
            ),
            1 => (
                [0.22, 0.48, 0.17],
                2.15,
                1.65,
                2.05,
                false,
                180.0,
                240.0,
                55.0,
                [0.02, 0.78, 0.0, 12.0],
            ),
            2 => (
                [0.25, 0.54, 0.16],
                2.10,
                0.95,
                1.95,
                false,
                140.0,
                180.0,
                0.0,
                [0.02, 0.78, 0.0, 12.0],
            ),
            _ => (
                [0.44, 0.46, 0.18],
                1.95,
                1.35,
                1.85,
                false,
                165.0,
                215.0,
                0.0,
                [0.02, 0.78, 0.0, 12.0],
            ),
        },
        BiomeId::CryoTundra => match variant % 4 {
            0 => (
                [0.26, 0.44, 0.42],
                2.55,
                2.10,
                2.40,
                true,
                220.0,
                300.0,
                85.0,
                [0.02, 0.76, 0.0, 12.0],
            ),
            1 => (
                [0.62, 0.72, 0.76],
                2.10,
                1.50,
                2.00,
                false,
                175.0,
                230.0,
                50.0,
                [0.02, 0.64, 0.0, 12.0],
            ),
            2 => (
                [0.78, 0.85, 0.90],
                1.95,
                0.92,
                1.85,
                false,
                135.0,
                175.0,
                0.0,
                [0.02, 0.56, 0.0, 12.0],
            ),
            _ => (
                [0.34, 0.50, 0.48],
                2.00,
                1.25,
                1.90,
                false,
                160.0,
                210.0,
                0.0,
                [0.02, 0.74, 0.0, 12.0],
            ),
        },
        BiomeId::RedCanyon => match variant % 4 {
            0 => (
                [0.38, 0.48, 0.24],
                2.45,
                2.05,
                2.30,
                true,
                215.0,
                290.0,
                80.0,
                [0.02, 0.82, 0.0, 12.0],
            ),
            1 => (
                [0.52, 0.50, 0.28],
                2.05,
                1.45,
                1.95,
                false,
                170.0,
                225.0,
                45.0,
                [0.02, 0.84, 0.0, 12.0],
            ),
            2 => (
                [0.32, 0.46, 0.26],
                1.90,
                0.95,
                1.85,
                false,
                135.0,
                175.0,
                0.0,
                [0.02, 0.80, 0.0, 12.0],
            ),
            _ => (
                [0.62, 0.48, 0.26],
                1.85,
                1.20,
                1.80,
                false,
                160.0,
                205.0,
                0.0,
                [0.02, 0.86, 0.0, 12.0],
            ),
        },
        BiomeId::DuskSaltFlat => match variant % 4 {
            0 => (
                [0.44, 0.47, 0.36],
                2.40,
                2.00,
                2.25,
                true,
                215.0,
                290.0,
                80.0,
                [0.02, 0.82, 0.0, 12.0],
            ),
            1 => (
                [0.54, 0.48, 0.38],
                2.00,
                1.40,
                1.90,
                false,
                170.0,
                225.0,
                45.0,
                [0.02, 0.84, 0.0, 12.0],
            ),
            2 => (
                [0.58, 0.52, 0.44],
                1.85,
                0.90,
                1.80,
                false,
                135.0,
                175.0,
                0.0,
                [0.02, 0.86, 0.0, 12.0],
            ),
            _ => (
                [0.40, 0.44, 0.34],
                1.90,
                1.22,
                1.85,
                false,
                160.0,
                205.0,
                0.0,
                [0.02, 0.82, 0.0, 12.0],
            ),
        },
        BiomeId::VolcanicAsh => match variant % 4 {
            0 => (
                [0.20, 0.18, 0.17],
                2.45,
                2.05,
                2.35,
                true,
                215.0,
                290.0,
                75.0,
                [0.04, 0.88, 0.0, 13.0],
            ),
            1 => (
                [0.28, 0.22, 0.18],
                2.00,
                1.40,
                1.90,
                false,
                170.0,
                225.0,
                0.0,
                [0.04, 0.88, 0.0, 13.0],
            ),
            2 => (
                [0.24, 0.22, 0.16],
                1.85,
                0.88,
                1.80,
                false,
                135.0,
                175.0,
                0.0,
                [0.04, 0.86, 0.0, 12.0],
            ),
            _ => (
                [0.34, 0.20, 0.14],
                1.90,
                1.20,
                1.85,
                false,
                160.0,
                205.0,
                0.0,
                [0.06, 0.84, 0.12, 13.0],
            ),
        },
    };
    let s_mul = rng.range_f32(0.84, 1.18);
    let scale = Vec3::new(sx * s_mul, sy * s_mul, sz * s_mul);
    let pos = Vec3::new(x, y - 0.08, z);

    push_vis_cull(
        visuals,
        meta,
        MeshId::ShrubCluster,
        pos,
        rot,
        scale,
        shade_rgb(rgb, shade),
        mat,
        cull_m,
        over_m,
        shad_m,
    );

    bushes.push(FoliageBush {
        position: Vec3::new(x, y, z),
        radius: 0.62 * sx.max(sz) * s_mul,
        height: 0.88 * sy * s_mul,
        blocks_los,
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
mod tests {
    use super::*;
    use crate::ai::AiController;
    use crate::physics::{
        INFANTRY_MAX_SLOPE_COS, TANK_MAX_SLOPE_COS, move_and_slide_infantry,
        move_and_slide_starfighter, move_and_slide_tank, probe_ground_obstacle,
        raycast_camera_fraction,
    };
    use crate::sim::combat::{MatchState, step_projectiles_and_explosions};
    use crate::terrain_math::{
        BuildingDensity, IndoorLayoutKind, MapArchetype, MapOverrides, MapSize,
    };
    use crate::types::Faction;
    use crate::world::{PilotKind, Projectile, ProjectileKind, World};

    #[test]
    fn perlin2d_and_fbm2d_are_deterministic_bounded_and_spatially_correlated() {
        let mut near_diff_sum = 0.0f32;
        let mut far_diff_sum = 0.0f32;
        let samples = 64;
        for i in 0..samples {
            let x = (i as f32) * 0.73 - 20.0;
            let z = ((i * 7) as f32) * 0.41 - 15.0;
            let p1 = perlin2d(x, z, 42);
            let p2 = perlin2d(x, z, 42);
            assert_eq!(p1, p2);
            assert!((-1.0..=1.0).contains(&p1));

            let f1 = fbm2d(x, z, 42, 3);
            let f2 = fbm2d(x, z, 42, 3);
            assert_eq!(f1, f2);
            assert!((-1.0..=1.0).contains(&f1));

            let f_near = fbm2d(x + 0.06, z + 0.04, 42, 3);
            let f_far = fbm2d(x + 3.7, z - 4.3, 42, 3);
            near_diff_sum += (f1 - f_near).abs();
            far_diff_sum += (f1 - f_far).abs();
        }
        assert!(
            near_diff_sum * 4.0 < far_diff_sum,
            "fbm2d must exhibit strong spatial smoothness/clustering (near={near_diff_sum}, far={far_diff_sum})"
        );
        let mut diff_seed = 0.0f32;
        for i in 0..32 {
            let x = (i as f32) * 0.65;
            let z = (i as f32) * -0.45;
            diff_seed += (fbm2d(x, z, 42, 3) - fbm2d(x, z, 1337, 3)).abs();
        }
        assert!(diff_seed > 4.0, "distinct seeds must diverge: {diff_seed}");
    }

    #[test]
    fn seeded_determinism_perlin_clustering_topology_and_biome_variety() {
        let map_a = MapSpec::generate(
            42,
            MapOverrides {
                biome: Some(BiomeId::VerdantHigh),
                ..MapOverrides::default()
            },
        );
        let map_b = MapSpec::generate(
            42,
            MapOverrides {
                biome: Some(BiomeId::VerdantHigh),
                ..MapOverrides::default()
            },
        );
        let wa = World::from_map(map_a);
        let wb = World::from_map(map_b);
        assert_eq!(wa.natural_obstacles.len(), wb.natural_obstacles.len());
        assert_eq!(wa.natural_visuals.len(), wb.natural_visuals.len());
        assert_eq!(wa.foliage_bushes.len(), wb.foliage_bushes.len());
        for (oa, ob) in wa.natural_obstacles.iter().zip(wb.natural_obstacles.iter()) {
            assert_eq!(oa.kind, ob.kind);
            assert_eq!(oa.position, ob.position);
            assert_eq!(oa.trunk_radius, ob.trunk_radius);
            assert_eq!(oa.rock_obb_count, ob.rock_obb_count);
        }

        // Different seed produces different placement
        let wc = World::from_map(MapSpec::generate(
            999,
            MapOverrides {
                biome: Some(BiomeId::VerdantHigh),
                ..MapOverrides::default()
            },
        ));
        assert_ne!(
            wa.natural_obstacles[0].position,
            wc.natural_obstacles[0].position
        );

        // Verify all 5 biomes produce dense 3-5x forests, bushes (4 variants), fallen logs/stumps,
        // rock formations, topology slope compliance, and bounded GPU visual budget.
        let mut biome_tree_counts = [0usize; 5];
        for biome in BiomeId::ALL {
            let map = MapSpec::generate(
                100 + (biome as u64) * 37,
                MapOverrides {
                    biome: Some(biome),
                    archetype: Some(MapArchetype::CanyonCitadel),
                    ..MapOverrides::default()
                },
            );
            let world = World::from_map(map);
            assert!(
                world.natural_visuals.len() <= MAX_NATURAL_VISUALS,
                "{biome:?} exceeded GPU visual budget: {}",
                world.natural_visuals.len()
            );
            assert_eq!(world.natural_visuals.len(), world.natural_visual_meta.len());

            let mut trees = 0usize;
            let mut rocks = 0usize;
            let mut logs_stumps = 0usize;
            let mut tree_noise_sum = 0.0f32;
            let mut slope_rocks = 0usize;
            for obs in &world.natural_obstacles {
                let n = world.map.terrain_normal(obs.position.x, obs.position.z);
                match obs.kind {
                    NaturalObstacleKind::Tree => {
                        trees += 1;
                        assert!(
                            n.y >= 0.74,
                            "{biome:?} tree placed on too-steep slope n.y={}",
                            n.y
                        );
                        assert!(
                            (0.42..=1.25).contains(&obs.trunk_radius),
                            "trunk radius {} out of spec",
                            obs.trunk_radius
                        );
                        assert!(
                            (5.5..=16.5).contains(&obs.trunk_height),
                            "trunk height {} out of spec",
                            obs.trunk_height
                        );
                        assert!(obs.visual_len >= 1 && obs.visual_len <= 3);
                        tree_noise_sum +=
                            tree_grove_noise(obs.position.x, obs.position.z, world.seed);
                    }
                    NaturalObstacleKind::RockFormation => {
                        rocks += 1;
                        assert!(obs.rock_obb_count >= 2 && obs.rock_obb_count <= 4);
                        assert!(obs.visual_len >= 2);
                        if (0.62..=0.94).contains(&n.y) {
                            slope_rocks += 1;
                        }
                    }
                    NaturalObstacleKind::FallenLog | NaturalObstacleKind::TreeStump => {
                        logs_stumps += 1;
                    }
                }
            }
            biome_tree_counts[biome as usize] = trees;
            assert!(
                trees >= 75,
                "{biome:?} expected dense forest >= 75 trees (3-5x upgrade), got {trees}"
            );
            assert!(
                rocks >= 12,
                "{biome:?} expected >= 12 rock formations, got {rocks}"
            );
            assert!(
                logs_stumps >= 4,
                "{biome:?} expected >= 4 fallen logs/stumps, got {logs_stumps}"
            );
            assert!(
                world.foliage_bushes.len() >= 60,
                "{biome:?} expected >= 60 bushes, got {}",
                world.foliage_bushes.len()
            );
            // Verify all 4 bush variants appear in each biome
            let mut variant_mask = 0u8;
            for b in &world.foliage_bushes {
                variant_mask |= 1u8 << (b.variant & 3);
            }
            assert_eq!(variant_mask, 0b1111, "{biome:?} missing bush variants");
            assert!(
                slope_rocks * 2 >= rocks,
                "{biome:?} expected majority of rock formations on slope/ridge transitions, got {slope_rocks}/{rocks}"
            );
            let mean_tree_noise = tree_noise_sum / (trees as f32);
            assert!(
                mean_tree_noise > -0.02,
                "{biome:?} trees must correlate with Perlin groves, got mean={mean_tree_noise}"
            );
        }
        // Lush Verdant Highlands must have richer forest density than arid Dusk Salt Flats
        assert!(
            biome_tree_counts[BiomeId::VerdantHigh as usize]
                > biome_tree_counts[BiomeId::DuskSaltFlat as usize],
            "VerdantHigh should be more forested than DuskSaltFlat: {biome_tree_counts:?}"
        );
    }

    #[test]
    fn clearance_invariants_across_outdoor_seeds_densities_and_indoor_skip() {
        // 1. BuildingDensity::Indoor must strictly generate ZERO outdoor trees/rocks/bushes
        for (i, layout) in IndoorLayoutKind::ALL.iter().enumerate() {
            let map = MapSpec::generate(
                500 + (i as u64) * 19,
                MapOverrides {
                    building_density: Some(BuildingDensity::Indoor),
                    indoor_layout: Some(*layout),
                    ..MapOverrides::default()
                },
            );
            let world = World::from_map(map);
            assert!(
                world.natural_obstacles.is_empty()
                    && world.natural_visuals.is_empty()
                    && world.foliage_bushes.is_empty(),
                "Indoor {layout:?} must have zero outdoor trees/rocks/bushes"
            );
        }

        // 2. Outdoor & Mixed clearance invariants across all 5 archetypes, all 5 biomes, and all 3 MapSizes
        let densities = [BuildingDensity::Outdoor, BuildingDensity::Mixed];
        let sizes = [MapSize::Small, MapSize::Medium, MapSize::Large];
        for i in 0..15usize {
            let map = MapSpec::generate(
                42 + (i as u64) * 131,
                MapOverrides {
                    archetype: Some(MapArchetype::ALL[i % 5]),
                    biome: Some(BiomeId::ALL[i % 5]),
                    building_density: Some(densities[i % 2]),
                    map_size: Some(sizes[i % 3]),
                    ..MapOverrides::default()
                },
            );
            let world = World::from_map(map);
            assert!(!world.natural_obstacles.is_empty());
            assert!(!world.foliage_bushes.is_empty());

            // Verify every placed tree/log/stump & bush passes `World::is_placement_clear`!
            for (oi, obs) in world.natural_obstacles.iter().enumerate() {
                if obs.kind != NaturalObstacleKind::RockFormation {
                    assert!(
                        world.is_placement_clear(obs.position, 0.5),
                        "seed {} obs {oi} ({:?}) failed World::is_placement_clear (flags={:#b})",
                        world.seed,
                        obs.kind,
                        world.placement_clearance_flags(obs.position, 0.5)
                    );
                }
                for cp in world.map.cps() {
                    let d = (obs.position.x - cp.x).hypot(obs.position.z - cp.z);
                    assert!(
                        d >= CP_CLEARANCE_M,
                        "seed {} obs {oi} intrudes on CP {} ({d:.1}m < {CP_CLEARANCE_M}m)",
                        world.seed,
                        cp.id
                    );
                }

                for pad in &world.map.landing_pads {
                    let dx = obs.position.x - pad.x;
                    let dz = obs.position.z - pad.z;
                    let d = dx.hypot(dz);
                    assert!(
                        d >= PAD_CLEARANCE_M,
                        "seed {} obs {oi} intrudes on pad {} ({d:.1}m < {PAD_CLEARANCE_M}m)",
                        world.seed,
                        pad.id
                    );
                    let (sy, cy) = pad.yaw.sin_cos();
                    let fwd = Vec2::new(-sy, -cy);
                    let right = Vec2::new(-fwd.y, fwd.x);
                    let rel = Vec2::new(dx, dz);
                    let along = rel.dot(fwd);
                    let lat = rel.dot(right).abs();
                    assert!(
                        !((0.0..=64.0).contains(&along) && lat < 17.0),
                        "seed {} obs {oi} blocks pad {} takeoff lane (along={along:.1}, lat={lat:.1})",
                        world.seed,
                        pad.id
                    );
                }

                assert!(
                    !world.arch.overlaps_footprint(
                        obs.position.x,
                        obs.position.z,
                        BUILDING_CLEARANCE_M
                    ),
                    "seed {} obs {oi} overlaps building + 8m buffer",
                    world.seed
                );
                for obb in obs.rock_colliders() {
                    assert!(
                        !world.arch.overlaps_footprint(
                            obb.center.x,
                            obb.center.z,
                            BUILDING_CLEARANCE_M
                        ),
                        "seed {} obs {oi} sub-rock overlaps building + 8m buffer",
                        world.seed
                    );
                }

                for prop in &world.structures {
                    assert!(
                        !(obs.position.x >= prop.aabb.min.x - 2.0
                            && obs.position.x <= prop.aabb.max.x + 2.0
                            && obs.position.z >= prop.aabb.min.z - 2.0
                            && obs.position.z <= prop.aabb.max.z + 2.0),
                        "seed {} obs {oi} overlaps static structure {:?}",
                        world.seed,
                        prop.mesh
                    );
                }

                if obs.kind == NaturalObstacleKind::Tree {
                    for (oj, other) in world.natural_obstacles.iter().enumerate().skip(oi + 1) {
                        if other.kind == NaturalObstacleKind::Tree {
                            let d = (obs.position.x - other.position.x)
                                .hypot(obs.position.z - other.position.z);
                            assert!(
                                d >= obs.trunk_radius + other.trunk_radius + 3.0,
                                "trees {oi} & {oj} overlap ({d:.1}m)"
                            );
                        }
                    }
                }
            }

            // Bushes also respect `World::is_placement_clear` (compounds, doorways, CP rings, pads, liquids)
            for (bi, bush) in world.foliage_bushes.iter().enumerate() {
                assert!(
                    world.is_placement_clear(bush.position, 0.5),
                    "seed {} bush {bi} failed World::is_placement_clear (flags={:#b})",
                    world.seed,
                    world.placement_clearance_flags(bush.position, 0.5)
                );
                if let Some(ly) = world.map.liquid_level {
                    assert!(
                        bush.position.y >= ly + 1.0,
                        "seed {} bush {bi} submerged in liquid",
                        world.seed
                    );
                }
                for cp in world.map.cps() {
                    let d = (bush.position.x - cp.x).hypot(bush.position.z - cp.z);
                    assert!(
                        d >= CP_CLEARANCE_M,
                        "seed {} bush {bi} intrudes on CP {} ({d:.1}m)",
                        world.seed,
                        cp.id
                    );
                }
                for pad in &world.map.landing_pads {
                    let d = (bush.position.x - pad.x).hypot(bush.position.z - pad.z);
                    assert!(
                        d >= PAD_CLEARANCE_M,
                        "seed {} bush {bi} intrudes on pad {} ({d:.1}m)",
                        world.seed,
                        pad.id
                    );
                }
                assert!(
                    !world.arch.overlaps_solid(bush.position, 0.5, 1.5),
                    "seed {} bush {bi} clips inside building wall",
                    world.seed
                );
            }

            for t in &world.troopers {
                if t.cruiser_home.is_none() {
                    assert!(
                        !world.overlaps_any_structure(t.position, 0.35, 1.85),
                        "initial trooper overlaps obstacle on seed {}",
                        world.seed
                    );
                }
            }
        }
    }

    #[test]
    fn solid_physics_cover_grenade_banking_camera_bushes_and_logs() {
        let map = MapSpec::generate(
            42,
            MapOverrides {
                biome: Some(BiomeId::VerdantHigh),
                archetype: Some(MapArchetype::CanyonCitadel),
                ..MapOverrides::default()
            },
        );
        let mut world = World::from_map(map);
        let flat = world.command_posts[0].position + Vec3::new(0.0, 0.0, 20.0);
        let fy = world.terrain.height(&world.map, flat.x, flat.z);
        let mut rng = Rng::from_seed(777);
        let mut vis = Vec::new();
        let mut meta = Vec::new();
        let tree_pos = Vec3::new(flat.x - 10.0, fy, flat.z);
        let rock_pos = Vec3::new(flat.x + 12.0, fy, flat.z);
        let log_pos = Vec3::new(flat.x, fy, flat.z + 14.0);
        let bush_pos = Vec3::new(flat.x, fy, flat.z - 14.0);

        let tree = build_tree_obstacle(
            BiomeId::VerdantHigh,
            tree_pos.x,
            world.terrain.height(&world.map, tree_pos.x, tree_pos.z),
            tree_pos.z,
            false,
            0.0,
            false,
            &mut rng,
            &mut vis,
            &mut meta,
        );
        let rock = build_rock_formation(
            &world.map,
            &world.arch,
            &world.structures,
            &[],
            rock_pos.x,
            world.terrain.height(&world.map, rock_pos.x, rock_pos.z),
            rock_pos.z,
            &mut rng,
            &mut vis,
            &mut meta,
        );
        let log = build_log_or_stump(
            &world.map,
            log_pos.x,
            world.terrain.height(&world.map, log_pos.x, log_pos.z),
            log_pos.z,
            true,
            &mut rng,
            &mut vis,
            &mut meta,
        );
        world.natural_obstacles.clear();
        world.foliage_bushes.clear();
        world.natural_obstacles.push(tree);
        world.natural_obstacles.push(rock);
        world.natural_obstacles.push(log);
        push_bush(
            BiomeId::VerdantHigh,
            bush_pos.x,
            world.terrain.height(&world.map, bush_pos.x, bush_pos.z),
            bush_pos.z,
            0, // Tall dense bush with blocks_los = true
            &mut rng,
            &mut world.foliage_bushes,
            &mut vis,
            &mut meta,
        );

        // 1. Infantry cannot walk through tree trunk
        let start_t = Vec3::new(
            tree.position.x - 3.5,
            world
                .terrain
                .height(&world.map, tree.position.x - 3.5, tree.position.z),
            tree.position.z,
        );
        let mut p = start_t;
        let mut v = Vec3::new(11.0, 0.0, 0.0);
        let mut hit_trunk = false;
        for _ in 0..45 {
            let mv = move_and_slide_infantry(&world, p, v, 1.0 / 60.0, 0.52, 1.85, true, 1150.0);
            p = mv.position;
            v = Vec3::new(11.0, mv.velocity.y, 0.0);
            hit_trunk |= mv.hit_wall;
            let dist_trunk = (p.x - tree.position.x).hypot(p.z - tree.position.z);
            assert!(
                dist_trunk >= tree.trunk_radius + 0.45,
                "trooper penetrated tree trunk: dist={dist_trunk:.2} < {}",
                tree.trunk_radius + 0.45
            );
        }
        assert!(hit_trunk, "trooper should collide solidly with tree trunk");

        // 2. Soft bush does NOT block infantry movement, while tall bush blocks LOS!
        let bush = world.foliage_bushes[0];
        let b_start = Vec3::new(
            bush.position.x - 4.0,
            world
                .terrain
                .height(&world.map, bush.position.x - 4.0, bush.position.z),
            bush.position.z,
        );
        let mut bp = b_start;
        for _ in 0..50 {
            let mv = move_and_slide_infantry(
                &world,
                bp,
                Vec3::new(10.0, 0.0, 0.0),
                1.0 / 60.0,
                0.52,
                1.85,
                true,
                1150.0,
            );
            bp = mv.position;
            assert!(!mv.hit_wall, "soft bush must never block infantry movement");
        }
        assert!(
            bp.x > bush.position.x + 2.5,
            "infantry must walk freely straight through bushes"
        );
        let los_a = Vec3::new(
            bush.position.x - 8.0,
            bush.position.y + 1.2,
            bush.position.z,
        );
        let los_b = Vec3::new(
            bush.position.x + 8.0,
            bush.position.y + 1.2,
            bush.position.z,
        );
        assert!(
            !world.has_line_of_sight(los_a, los_b),
            "large dense bush must block line of sight"
        );

        // 3. Fallen log is solid cover (blocks low blaster bolts & infantry movement!)
        let log_a = Vec3::new(log.position.x - 6.0, log.position.y + 0.55, log.position.z);
        let log_b = Vec3::new(log.position.x + 6.0, log.position.y + 0.55, log.position.z);
        assert!(
            world.raycast_solid_hit(log_a, log_b).is_some(),
            "fallen log must block low blaster bolts"
        );

        // 4. Overhead tree canopy is SOFT for troopers walking beneath, SOLID for Starfighters!
        let under_canopy = Vec3::new(
            tree.position.x + tree.trunk_radius + 2.2,
            tree.position.y,
            tree.position.z,
        );
        let mv_under = move_and_slide_infantry(
            &world,
            under_canopy,
            Vec3::new(0.0, 0.0, 6.0),
            1.0 / 60.0,
            0.52,
            1.85,
            true,
            1150.0,
        );
        assert!(
            !mv_under.hit_wall && !mv_under.hit_ceiling,
            "overhead tree canopy must remain soft/passable for infantry"
        );
        let sf_start = tree.canopy_center + Vec3::new(-18.0, 0.0, 0.0);
        let sf_mv = move_and_slide_starfighter(
            &mut world,
            999,
            sf_start,
            Vec3::new(140.0, 0.0, 0.0),
            Quat::IDENTITY,
            0.25,
            1600.0,
            4800.0,
        );
        assert!(
            sf_mv.hit_wall && sf_mv.max_impact_speed > 20.0,
            "low-flying Starfighter must collide with tall tree canopy!"
        );

        // 5. Infantry & Hover Tank cannot walk/drive through RockFormation
        let r_start = Vec3::new(
            rock.position.x - 10.0,
            world
                .terrain
                .height(&world.map, rock.position.x - 10.0, rock.position.z),
            rock.position.z,
        );
        let mut rp = r_start;
        let mut rock_hit_inf = false;
        for _ in 0..80 {
            let mv = move_and_slide_infantry(
                &world,
                rp,
                Vec3::new(11.0, 0.0, 0.0),
                1.0 / 60.0,
                0.52,
                1.85,
                true,
                1150.0,
            );
            rp = mv.position;
            rock_hit_inf |= mv.hit_wall;
        }
        assert!(
            rock_hit_inf && rp.x < rock.position.x + 1.0,
            "infantry must be blocked by rock formation (hit={rock_hit_inf}, final_x={})",
            rp.x
        );

        let tank_start = Vec3::new(
            rock.position.x - 14.0,
            rock.position.y + 1.45,
            rock.position.z,
        );
        let mut tp = tank_start;
        let mut tank_hit = false;
        for _ in 0..60 {
            let mv = move_and_slide_tank(
                &mut world,
                999,
                tp,
                Vec3::new(26.0, 0.0, 0.0),
                -core::f32::consts::FRAC_PI_2,
                1.0 / 60.0,
                1150.0,
            );
            tp = mv.position;
            tank_hit |= mv.hit_wall;
            for obb in rock.rock_colliders() {
                assert!(
                    obb.sphere_contact(tp + Vec3::new(0.0, 1.35, 0.0), 2.2)
                        .is_none(),
                    "Hover Tank penetrated rock formation OBB at {tp:?}"
                );
            }
        }
        assert!(
            tank_hit,
            "Hover Tank must collide cleanly with rock formation"
        );

        // 6. LOS, Blaster Cover, Grenade Banking, and 3P Camera Pullback
        let eye_y = rock.position.y + 1.5;
        let a_rock = Vec3::new(rock.position.x - 12.0, eye_y, rock.position.z);
        let b_rock = Vec3::new(rock.position.x + 12.0, eye_y, rock.position.z);
        assert!(!world.has_line_of_sight(a_rock, b_rock));
        let cam_frac = raycast_camera_fraction(&world, a_rock, b_rock);
        assert!(cam_frac < 0.75);

        let eye_t = tree.position.y + 2.0;
        let a_tree = Vec3::new(tree.position.x - 8.0, eye_t, tree.position.z);
        let b_tree = Vec3::new(tree.position.x + 8.0, eye_t, tree.position.z);
        assert!(!world.has_line_of_sight(a_tree, b_tree));

        world.projectiles.clear();
        world.projectiles.push(Projectile {
            position: a_rock,
            origin: a_rock,
            velocity: Vec3::new(220.0, 0.0, 0.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::InfantryBlaster,
            owner_is_player: false,
            source: crate::world::ProjectileSource::Inferred,
            damage: 35.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [0.3, 0.7, 1.0, 1.0],
            homing_target: None,
        });
        let g_start = Vec3::new(
            rock.position.x - 7.0,
            rock.position.y + 1.6,
            rock.position.z,
        );
        world.projectiles.push(Projectile {
            position: g_start,
            origin: g_start,
            velocity: Vec3::new(28.0, 2.0, 0.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::Grenade,
            owner_is_player: false,
            source: crate::world::ProjectileSource::Inferred,
            damage: 80.0,
            splash_radius: 7.0,
            ttl: 2.0,
            max_ttl: 2.0,
            scale: Vec3::splat(0.4),
            color: [1.0, 0.6, 0.2, 1.0],
            homing_target: None,
        });

        let (mut vt, mut dt_t) = (150, 150);
        let (mut pk, mut pc, mut ps, mut psc) = (0, 0, 0, 0);
        let (mut hm, mut km, mut df) = (0.0, 0.0, 0.0);
        let (mut kf, mut ds, mut sp, mut snd) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut pending_haptic = crate::platform::PendingHaptics::default();
        let mut death_info = crate::types::DeathAttribution::default();
        let mut mstate = MatchState {
            vanguard_tickets: &mut vt,
            dominion_tickets: &mut dt_t,
            player_kills: &mut pk,
            player_captures: &mut pc,
            player_subsystems_destroyed: &mut ps,
            player_score: &mut psc,
            hit_marker: &mut hm,
            kill_marker: &mut km,
            damage_flash: &mut df,
            kill_feed: &mut kf,
            damage_sources: &mut ds,
            score_popups: &mut sp,
            listener_pos: a_rock,
            listener_right: Vec3::X,
            sounds: &mut snd,
            pending_haptic: &mut pending_haptic,
            death_info: &mut death_info,
        };
        let mut grenade_banked = false;
        let mut bolt_blocked = false;
        for _ in 0..30 {
            step_projectiles_and_explosions(1.0 / 60.0, &mut world, &mut mstate);
            if !world
                .projectiles
                .iter()
                .any(|pr| pr.kind == ProjectileKind::InfantryBlaster)
            {
                bolt_blocked = true;
            }
            if let Some(g) = world
                .projectiles
                .iter()
                .find(|pr| pr.kind == ProjectileKind::Grenade)
                && g.velocity.x < 0.0
            {
                grenade_banked = true;
            }
        }
        assert!(bolt_blocked, "blaster bolt must be stopped by rock cover");
        assert!(
            grenade_banked,
            "thermal grenade must bank cleanly off rock formation"
        );
    }

    #[test]
    fn ai_trooper_and_hover_tank_steer_cleanly_around_trees_and_rocks() {
        let map = MapSpec::generate(
            42,
            MapOverrides {
                biome: Some(BiomeId::VerdantHigh),
                archetype: Some(MapArchetype::CanyonCitadel),
                ..MapOverrides::default()
            },
        );
        let mut world = World::from_map(map);
        let cp0 = world.command_posts[0].position;
        let cp_mid = world.command_posts[world.map.center_cp_idx()].position;
        let dir = Vec3::new(cp_mid.x - cp0.x, 0.0, cp_mid.z - cp0.z).normalize_or_zero();
        let right = Vec3::new(-dir.z, 0.0, dir.x);

        let mid_pt = cp0 + dir * 28.0;
        let my = world.terrain.height(&world.map, mid_pt.x, mid_pt.z);
        let mut rng = Rng::from_seed(888);
        let mut vis = Vec::new();
        let mut meta = Vec::new();
        let obs_rock = build_rock_formation(
            &world.map,
            &world.arch,
            &world.structures,
            &[],
            mid_pt.x,
            my,
            mid_pt.z,
            &mut rng,
            &mut vis,
            &mut meta,
        );
        let tree_pt = cp0 + dir * 22.0 + right * 7.0;
        let ty = world.terrain.height(&world.map, tree_pt.x, tree_pt.z);
        let obs_tree = build_tree_obstacle(
            BiomeId::VerdantHigh,
            tree_pt.x,
            ty,
            tree_pt.z,
            false,
            0.0,
            false,
            &mut rng,
            &mut vis,
            &mut meta,
        );
        world.natural_obstacles.clear();
        world.dressing = crate::world::DressingWorld::default();
        world.natural_obstacles.push(obs_rock);
        world.natural_obstacles.push(obs_tree);

        let inf_origin = cp0 + dir * 12.0 + Vec3::new(0.0, 1.0, 0.0);
        let inf_probe = probe_ground_obstacle(
            &world,
            inf_origin,
            dir,
            24.0,
            0.75,
            INFANTRY_MAX_SLOPE_COS,
            None,
        );
        assert!(inf_probe.is_some());
        let tank_probe = probe_ground_obstacle(
            &world,
            inf_origin + Vec3::new(0.0, 0.6, 0.0),
            dir,
            24.0,
            3.2,
            TANK_MAX_SLOPE_COS,
            None,
        );
        assert!(tank_probe.is_some());

        let t_idx = world
            .troopers
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, t)| t.alive && t.faction == Faction::Vanguard && t.cruiser_home.is_none())
            .map(|(i, _)| i)
            .expect("vanguard AI trooper");
        let t_start = cp0 + dir * 14.0;
        let t_start_y = world.ground_support_y(t_start.x, t_start.z);
        world.troopers[t_idx].position = Vec3::new(t_start.x, t_start_y, t_start.z);
        world.troopers[t_idx].target_cp = world.map.center_cp_idx();

        let tank_idx = world
            .hover_tanks
            .iter()
            .enumerate()
            .find(|(_, tk)| {
                tk.alive && tk.pilot == PilotKind::Ai && tk.faction == Faction::Vanguard
            })
            .map(|(i, _)| i)
            .expect("AI hover tank");
        let lane0 = world.map.tank_lanes[0][0];
        let lane1 = world.map.tank_lanes[0][1];
        let lane_mid = lane0.lerp(lane1, 0.45);
        let lm_y = world.terrain.height(&world.map, lane_mid.x, lane_mid.y);
        let lane_rock = build_rock_formation(
            &world.map,
            &world.arch,
            &world.structures,
            &[],
            lane_mid.x,
            lm_y,
            lane_mid.y,
            &mut rng,
            &mut vis,
            &mut meta,
        );
        world.natural_obstacles.push(lane_rock);
        let tk_start = Vec3::new(
            lane0.x,
            world.ground_support_y(lane0.x, lane0.y) + 1.45,
            lane0.y,
        );
        world.hover_tanks[tank_idx].position = tk_start;
        world.hover_tanks[tank_idx].velocity = Vec3::ZERO;
        world.hover_tanks[tank_idx].patrol_phase = 0.0;

        let mut ai = AiController::new(42);
        let mut tk_max_dist = 0.0f32;
        for _ in 0..360 {
            ai.tick(1.0 / 60.0, &mut world, 150, 150, false);
            tk_max_dist = tk_max_dist.max(world.hover_tanks[tank_idx].position.distance(tk_start));
        }
        let t_end = world.troopers[t_idx].position;
        let tk_end = world.hover_tanks[tank_idx].position;
        assert!(t_end.x.is_finite() && tk_end.x.is_finite());
        assert!(
            t_end.distance(Vec3::new(t_start.x, t_start_y, t_start.z)) > 14.0,
            "AI trooper pinned on natural obstacle cluster (moved {:.1}m)",
            t_end.distance(Vec3::new(t_start.x, t_start_y, t_start.z))
        );
        assert!(
            tk_max_dist > 18.0,
            "AI Hover Tank pinned on natural obstacle cluster (max_dist={tk_max_dist:.1}m, end_dist={:.1}m, alive={}, lane_len={:.1}m)",
            tk_end.distance(tk_start),
            world.hover_tanks[tank_idx].alive,
            lane0.distance(lane1)
        );
    }

    #[test]
    fn perlin_terrain_diversity_water_island_lava_and_gameplay_interactions() {
        use crate::sim::Simulation;
        use crate::terrain_math::LiquidKind;
        use crate::types::{AlertSeverity, GamePhase, InputState, TelemetrySnapshot};

        let cases = [
            (
                77u64,
                BiomeId::VerdantHigh,
                MapArchetype::Archipelago,
                LiquidKind::Water,
            ),
            (
                42u64,
                BiomeId::VerdantHigh,
                MapArchetype::CanyonCitadel,
                LiquidKind::Water,
            ),
            (
                88u64,
                BiomeId::CryoTundra,
                MapArchetype::CalderaBasin,
                LiquidKind::IceWater,
            ),
            (
                99u64,
                BiomeId::VolcanicAsh,
                MapArchetype::CalderaBasin,
                LiquidKind::Lava,
            ),
        ];
        for (seed, biome, arch, expected_liq) in cases {
            let map = MapSpec::generate(
                seed,
                MapOverrides {
                    biome: Some(biome),
                    archetype: Some(arch),
                    ..MapOverrides::default()
                },
            );
            assert_eq!(map.liquid_kind, expected_liq);
            let liq_y = map.liquid_level.expect("expected active liquid level");
            let world = World::from_map(map);

            let mut dry = 0usize;
            let mut wet = 0usize;
            for xi in -12..=12 {
                for zi in -12..=12 {
                    let h = world
                        .map
                        .terrain_height((xi as f32) * 35.0, (zi as f32) * 35.0);
                    if h < liq_y {
                        wet += 1;
                    } else {
                        dry += 1;
                    }
                }
            }
            assert!(wet >= 15 && dry >= 40);

            for cp in world.map.cps() {
                assert!(cp.target_height >= liq_y + 3.0);
            }
            for pad in &world.map.landing_pads {
                assert!(pad.target_height >= liq_y + 3.0);
            }
            for obs in &world.natural_obstacles {
                if obs.kind == NaturalObstacleKind::Tree {
                    assert!(obs.position.y >= liq_y + 1.45);
                }
            }
        }

        let indoor_map = MapSpec::generate(
            42,
            MapOverrides {
                building_density: Some(BuildingDensity::Indoor),
                ..MapOverrides::default()
            },
        );
        assert_eq!(indoor_map.liquid_kind, LiquidKind::None);
        assert!(indoor_map.liquid_level.is_none());

        let mut island_world = World::from_map(MapSpec::generate(
            77,
            MapOverrides {
                biome: Some(BiomeId::VerdantHigh),
                archetype: Some(MapArchetype::Archipelago),
                ..MapOverrides::default()
            },
        ));
        let liq_y = island_world.map.liquid_level.expect("island water");
        let mut wet_pt = None;
        'search: for xi in -14..=14 {
            for zi in -14..=14 {
                let x = (xi as f32) * 32.0;
                let z = (zi as f32) * 32.0;
                if island_world.map.terrain_height(x, z) < liq_y - 2.0 {
                    wet_pt = Some((x, z));
                    break 'search;
                }
            }
        }
        let (wx, wz) = wet_pt.expect("submerged ocean point on Archipelago");
        let tk_mv = move_and_slide_tank(
            &mut island_world,
            999,
            Vec3::new(wx, liq_y + 1.5, wz),
            Vec3::new(12.0, 0.0, 0.0),
            0.0,
            1.0 / 60.0,
            1150.0,
        );
        assert!(tk_mv.position.y >= liq_y + 1.25);
        let inf_mv = move_and_slide_infantry(
            &island_world,
            Vec3::new(wx, liq_y - 0.5, wz),
            Vec3::new(0.0, -10.0, 0.0),
            0.2,
            0.65,
            1.85,
            false,
            1150.0,
        );
        assert!(inf_mv.position.y >= liq_y - 1.20 && inf_mv.grounded);

        let mut sim = Simulation::new_with_overrides(
            99,
            MapOverrides {
                biome: Some(BiomeId::VolcanicAsh),
                archetype: Some(MapArchetype::CalderaBasin),
                ..MapOverrides::default()
            },
        );
        sim.game_phase = GamePhase::Playing;
        let lava_y = sim.world.map.liquid_level.expect("volcanic lava level");
        let mut lava_pt = None;
        'find_lava: for xi in -14..=14 {
            for zi in -14..=14 {
                let x = (xi as f32) * 32.0;
                let z = (zi as f32) * 32.0;
                if sim.world.map.terrain_height(x, z) < lava_y - 1.0 {
                    lava_pt = Some((x, z));
                    break 'find_lava;
                }
            }
        }
        let (lx, lz) = lava_pt.expect("lava pool point on Volcanic Caldera");
        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(lx, lava_y - 0.8, lz);
            p.velocity = Vec3::ZERO;
            p.spawn_invuln_timer = 0.0;
            p.health = p.max_health;
            p.shield = 0.0;
        }
        let hp_before = sim.world.player().health;
        let input = InputState::default();
        for _ in 0..30 {
            sim.step(1.0 / 60.0, &input);
        }
        let hp_after = sim.world.player().health;
        assert!(hp_after < hp_before - 8.0);
        let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(
            snap.hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "LAVA HAZARD" && a.severity == AlertSeverity::Critical)
        );
    }
}
