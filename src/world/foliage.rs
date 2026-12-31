//! Deterministic 2D Gradient Perlin / fBm Noise + Topology-Driven Biome Trees & Rock Formations
//! (PRD 028). Zero external dependencies, zero per-frame allocations, existing procedural meshes.

use crate::math::{Mat4, Quat, QuatExt, Rng, TAU, Vec2, Vec3, clamp};
use crate::physics::Obb;
use crate::terrain_math::{BiomeId, MapSpec};
pub use crate::terrain_math::{fbm2d, perlin2d, ridged_fbm2d};
use crate::types::{MeshId, RenderInstance};
use crate::world::{ArchitectureWorld, StructureProp};

/// Hard GPU instance budget for all outdoor natural obstacles (`~160..=336` visuals).
pub const MAX_NATURAL_VISUALS: usize = 336;
/// Minimum clearance from every Command Post center (`>= 26 m` + obstacle footprint).
pub const CP_CLEARANCE_M: f32 = 26.0;
/// Minimum clearance from every Starfighter Landing Pad center (`>= 32 m` + obstacle footprint).
pub const PAD_CLEARANCE_M: f32 = 32.0;
/// Minimum buffer outside every `ArchitectureWorld` building OBB footprint (`>= 6 m` doorway buffer).
pub const BUILDING_CLEARANCE_M: f32 = 8.0;
/// Minimum clearance from static `StructureProp` AABBs.
pub const STRUCTURE_CLEARANCE_M: f32 = 4.5;

const SALT_TREE_NOISE: u64 = 0x5452_4545_4642_4D31;
const SALT_ROCK_NOISE: u64 = 0x524F_434B_4642_4D32;
const SALT_FOLIAGE_RNG: u64 = 0x464F_4C49_4147_4533;

/// Coarse obstacle category for solid physics, ballistics, camera, and AI avoidance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum NaturalObstacleKind {
    Tree = 0,
    RockFormation = 1,
}

/// Solid outdoor natural obstacle: either a biome tree/flora stand (solid vertical trunk cylinder
/// and Starfighter-only overhead canopy sphere) or a multi-rock composite geological outcrop
/// with `1..=4` exact oriented OBB colliders.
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
    /// Tree vertical trunk cylinder radius (`0.65..=1.10 m`; `0.0` for `RockFormation`).
    pub trunk_radius: f32,
    /// Tree vertical trunk height (`7.0..=13.0 m`; `0.0` for `RockFormation`).
    pub trunk_height: f32,
    /// Tree overhead canopy center (blocks low-flying Starfighters; soft/visual for troopers).
    pub canopy_center: Vec3,
    /// Tree overhead canopy radius (`0.0` for `RockFormation`).
    pub canopy_radius: f32,
    /// Solid sub-rock OBBs (`1..=4` active for `RockFormation`; `0` for `Tree`).
    pub rock_obbs: [Obb; 4],
    pub rock_obb_count: u8,
    /// Range of instances in `World::natural_visuals` belonging to this obstacle.
    pub visual_start: u16,
    pub visual_len: u8,
}

impl NaturalObstacle {
    /// Active slice of solid rock OBB colliders (`empty` for `Tree`).
    #[inline]
    pub fn rock_colliders(&self) -> &[Obb] {
        &self.rock_obbs[..(self.rock_obb_count as usize).min(4)]
    }
}

/// Evaluates the seeded tree-grove Perlin fBm field at world `(x, z)` in `[-1.0, 1.0]`.
#[inline]
pub fn tree_grove_noise(x: f32, z: f32, seed: u64) -> f32 {
    fbm2d(x * 0.0054, z * 0.0054, seed ^ SALT_TREE_NOISE, 3)
}

/// Evaluates the ridge-sharpened geological rock-outcrop fBm field at world `(x, z)` in `[0.0, 1.0]`.
#[inline]
pub fn rock_ridge_noise(x: f32, z: f32, seed: u64) -> f32 {
    ridged_fbm2d(x * 0.0066, z * 0.0066, seed ^ SALT_ROCK_NOISE, 3)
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
}

#[derive(Clone, Copy)]
struct BiomeFoliageCfg {
    tree_threshold: f32,
    max_trees: usize,
    max_rocks: usize,
    tree_spacing: f32,
    rock_spacing: f32,
    valley_bias: bool,
}

fn biome_config(biome: BiomeId) -> BiomeFoliageCfg {
    match biome {
        BiomeId::VerdantHigh => BiomeFoliageCfg {
            tree_threshold: -0.02,
            max_trees: 60,
            max_rocks: 24,
            tree_spacing: 11.0,
            rock_spacing: 19.0,
            valley_bias: false,
        },
        BiomeId::CryoTundra => BiomeFoliageCfg {
            tree_threshold: 0.08,
            max_trees: 46,
            max_rocks: 32,
            tree_spacing: 12.5,
            rock_spacing: 19.5,
            valley_bias: true,
        },
        BiomeId::RedCanyon => BiomeFoliageCfg {
            tree_threshold: 0.09,
            max_trees: 36,
            max_rocks: 38,
            tree_spacing: 14.0,
            rock_spacing: 18.5,
            valley_bias: false,
        },
        BiomeId::DuskSaltFlat => BiomeFoliageCfg {
            tree_threshold: 0.11,
            max_trees: 34,
            max_rocks: 38,
            tree_spacing: 14.5,
            rock_spacing: 19.0,
            valley_bias: false,
        },
        BiomeId::VolcanicAsh => BiomeFoliageCfg {
            tree_threshold: 0.10,
            max_trees: 36,
            max_rocks: 38,
            tree_spacing: 13.5,
            rock_spacing: 18.5,
            valley_bias: false,
        },
    }
}

/// Computes dynamic world XZ placement bounds from active CPs & Landing Pads (+ `160 m` margin),
/// automatically scaling across Small, Medium, and Large theaters.
fn dynamic_placement_bounds(map: &MapSpec) -> (f32, f32, f32, f32, f32, f32, f32) {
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
    let margin = 160.0f32;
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
fn dist_point_to_segment_2d(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_squared();
    if len_sq < 1e-4 {
        return (p - a).length();
    }
    let t = clamp((p - a).dot(ab) / len_sq, 0.0, 1.0);
    (p - (a + ab * t)).length()
}

/// Checks ALL strict clearance invariants for a candidate at `(x, z)` with horizontal `footprint_r`.
#[inline(never)]
fn is_clear_of_world(
    map: &MapSpec,
    arch: &ArchitectureWorld,
    structures: &[StructureProp],
    home_tank_shoulders: &[Vec2],
    x: f32,
    z: f32,
    footprint_r: f32,
) -> bool {
    let p = Vec2::new(x, z);

    // 1. Command Post capture rings (`>= 26 m + footprint_r`)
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
    if map.min_corridor_dist(x, z) < 15.0 + footprint_r {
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

    // 5. ArchitectureWorld buildings (OBB footprint + 6 m doorway buffer)
    if arch.overlaps_footprint(x, z, BUILDING_CLEARANCE_M + footprint_r) {
        return false;
    }

    // 6. Static fortifications / structures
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

    // 7. Outdoor NavGraph waypoints (never place trees/rocks directly onto AI routing nodes!)
    let nav_r2 = (4.5 + footprint_r).powi(2);
    for nd in &arch.nav.nodes {
        let dx = x - nd.pos.x;
        let dz = z - nd.pos.z;
        if dx * dx + dz * dz < nav_r2 {
            return false;
        }
    }

    true
}

/// Computes parked Hover Tank shoulder anchor points around Vanguard & Dominion Home CPs.
fn collect_home_tank_shoulders(map: &MapSpec) -> [Vec2; 8] {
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

#[inline]
fn push_vis(
    visuals: &mut Vec<RenderInstance>,
    mesh: MeshId,
    pos: Vec3,
    rot: Quat,
    scale: Vec3,
    color: [f32; 4],
    material: [f32; 4],
) {
    visuals.push(RenderInstance::new(
        mesh,
        Mat4::from_scale_rotation_translation(scale, rot, pos),
        color,
        material,
        true,
    ));
}

#[inline]
fn shade_rgb(base: [f32; 3], factor: f32) -> [f32; 4] {
    [
        clamp(base[0] * factor, 0.04, 0.98),
        clamp(base[1] * factor, 0.04, 0.98),
        clamp(base[2] * factor, 0.04, 0.98),
        1.0,
    ]
}

/// Emits biome-authentic tree / flora visuals (3–4 instances) and returns its `NaturalObstacle`.
#[inline(never)]
fn build_tree_obstacle(
    biome: BiomeId,
    x: f32,
    y: f32,
    z: f32,
    rng: &mut Rng,
    visuals: &mut Vec<RenderInstance>,
) -> NaturalObstacle {
    let visual_start = visuals.len() as u16;
    let yaw = rng.range_f32(0.0, TAU);
    let shade = rng.range_f32(0.84, 1.16);
    let mat_bark = [0.03, 0.92, 0.0, 11.0];
    let mat_leaf = [0.02, 0.78, 0.0, 12.0];
    let mat_rock = [0.06, 0.86, 0.0, 13.0];

    let (trunk_r, trunk_h, canopy_c, canopy_r, footprint_r) = match biome {
        BiomeId::VerdantHigh => {
            if rng.next_bool(0.65) {
                // Multi-tiered Evergreen Pine: Cylinder trunk + 3 stacked tapered Cone foliage tiers
                let tr = rng.range_f32(0.68, 0.96);
                let th = rng.range_f32(9.2, 13.0);
                let embed = 1.2f32;
                let bark_col = shade_rgb([0.33, 0.22, 0.14], shade);
                push_vis(
                    visuals,
                    MeshId::Cylinder,
                    Vec3::new(x, y + (th - embed) * 0.5, z),
                    Quat::from_rotation_y(yaw),
                    Vec3::new(tr * 2.0, th + embed, tr * 2.0),
                    bark_col,
                    mat_bark,
                );
                let g_base = [
                    0.15 * rng.range_f32(0.85, 1.25),
                    0.38 * rng.range_f32(0.86, 1.18),
                    0.15 * rng.range_f32(0.85, 1.20),
                ];
                let tiers: [(f32, f32, f32, f32); 3] = [
                    (0.24, 5.2, 5.4, 0.88),
                    (0.50, 4.1, 4.6, 1.02),
                    (0.76, 2.7, 3.8, 1.16),
                ];
                let scale_w = rng.range_f32(0.88, 1.16);
                for &(h_frac, rad, cone_h, lum) in &tiers {
                    let cy = y + th * h_frac + cone_h * 0.5;
                    push_vis(
                        visuals,
                        MeshId::Cone,
                        Vec3::new(x, cy, z),
                        Quat::from_rotation_y(yaw + h_frac * 2.1),
                        Vec3::new(rad * 2.0 * scale_w, cone_h, rad * 2.0 * scale_w),
                        shade_rgb(g_base, lum),
                        mat_leaf,
                    );
                }
                (
                    tr,
                    th,
                    Vec3::new(x, y + th * 0.72, z),
                    4.4 * scale_w,
                    tr + 2.0,
                )
            } else {
                // Broad-canopy Highland Tree: Cylinder trunk + 3-lobe clustered dappled Asteroid crown
                let tr = rng.range_f32(0.75, 1.06);
                let th = rng.range_f32(7.4, 10.6);
                let embed = 1.2f32;
                let tilt_p = rng.range_f32(-0.07, 0.07);
                let tilt_r = rng.range_f32(-0.07, 0.07);
                let bark_col = shade_rgb([0.36, 0.25, 0.16], shade);
                push_vis(
                    visuals,
                    MeshId::Cylinder,
                    Vec3::new(x, y + (th - embed) * 0.5, z),
                    Quat::from_euler_yxz(yaw, tilt_p, tilt_r),
                    Vec3::new(tr * 2.0, th + embed, tr * 2.0),
                    bark_col,
                    mat_bark,
                );
                // Asteroid vertex albedo averages ~0.43, so bright inst_color produces rich canopy green
                let crown_tint = [
                    clamp(0.42 * rng.range_f32(0.85, 1.25), 0.22, 0.72),
                    clamp(0.94 * rng.range_f32(0.88, 1.08), 0.65, 1.0),
                    clamp(0.36 * rng.range_f32(0.85, 1.20), 0.20, 0.62),
                    1.0,
                ];
                let cr = rng.range_f32(3.4, 4.6);
                let top = Vec3::new(x, y + th + cr * 0.35, z);
                let lobes: [(Vec3, Vec3, f32); 3] = [
                    (
                        Vec3::new(0.0, 0.55, 0.0),
                        Vec3::new(cr * 1.05, cr * 0.82, cr * 1.02),
                        1.08,
                    ),
                    (
                        Vec3::new(cr * 0.52, -0.35, cr * 0.28),
                        Vec3::new(cr * 0.82, cr * 0.68, cr * 0.78),
                        0.92,
                    ),
                    (
                        Vec3::new(-cr * 0.48, -0.25, -cr * 0.34),
                        Vec3::new(cr * 0.80, cr * 0.66, cr * 0.82),
                        0.96,
                    ),
                ];
                let ry = Quat::from_rotation_y(yaw);
                for (i, &(off, sc, lum)) in lobes.iter().enumerate() {
                    let wpos = top + ry.mul_vec3(off);
                    let col = [
                        clamp(crown_tint[0] * lum, 0.15, 1.0),
                        clamp(crown_tint[1] * lum, 0.25, 1.0),
                        clamp(crown_tint[2] * lum, 0.12, 1.0),
                        1.0,
                    ];
                    push_vis(
                        visuals,
                        MeshId::Asteroid,
                        wpos,
                        Quat::from_euler_yxz(yaw + (i as f32) * 1.9, 0.18, -0.14),
                        sc,
                        col,
                        mat_leaf,
                    );
                }
                (tr, th, top, cr * 1.15, tr + 2.1)
            }
        }
        BiomeId::CryoTundra => {
            // Frost-dusted Alpine Snow-Pine: dark bark + pale icy-pine & snow-capped Cone tiers
            let tr = rng.range_f32(0.66, 0.92);
            let th = rng.range_f32(8.4, 12.6);
            let embed = 1.2f32;
            push_vis(
                visuals,
                MeshId::Cylinder,
                Vec3::new(x, y + (th - embed) * 0.5, z),
                Quat::from_rotation_y(yaw),
                Vec3::new(tr * 2.0, th + embed, tr * 2.0),
                shade_rgb([0.23, 0.20, 0.19], shade),
                mat_bark,
            );
            let scale_w = rng.range_f32(0.86, 1.14);
            let tiers: [(f32, f32, f32, [f32; 3], f32); 3] = [
                (0.24, 4.8, 5.2, [0.22, 0.38, 0.37], 0.82),
                (0.50, 3.8, 4.4, [0.40, 0.54, 0.58], 0.74),
                (0.75, 2.5, 3.6, [0.86, 0.92, 0.97], 0.56),
            ];
            for &(h_frac, rad, cone_h, rgb, rgh) in &tiers {
                let cy = y + th * h_frac + cone_h * 0.5;
                push_vis(
                    visuals,
                    MeshId::Cone,
                    Vec3::new(x, cy, z),
                    Quat::from_rotation_y(yaw + h_frac * 2.5),
                    Vec3::new(rad * 2.0 * scale_w, cone_h, rad * 2.0 * scale_w),
                    shade_rgb(rgb, shade),
                    [0.02, rgh, 0.0, 12.0],
                );
            }
            (
                tr,
                th,
                Vec3::new(x, y + th * 0.70, z),
                4.1 * scale_w,
                tr + 1.9,
            )
        }
        BiomeId::RedCanyon | BiomeId::DuskSaltFlat => {
            if rng.next_bool(0.55) {
                // Gnarled Desert Ironwood / Scrub Tree
                let tr = rng.range_f32(0.65, 0.88);
                let th = rng.range_f32(7.0, 9.6);
                let embed = 1.2f32;
                let lean = rng.range_f32(0.08, 0.17);
                let ry = Quat::from_rotation_y(yaw);
                let bark = if biome == BiomeId::RedCanyon {
                    [0.42, 0.30, 0.21]
                } else {
                    [0.46, 0.38, 0.34]
                };
                push_vis(
                    visuals,
                    MeshId::Cylinder,
                    Vec3::new(x, y + (th - embed) * 0.5, z),
                    Quat::from_euler_yxz(yaw, lean, 0.04),
                    Vec3::new(tr * 2.0, th + embed, tr * 2.0),
                    shade_rgb(bark, shade),
                    mat_bark,
                );
                // Forked upper desert limb
                let limb_off = ry.mul_vec3(Vec3::new(1.3, th * 0.64, 0.4));
                push_vis(
                    visuals,
                    MeshId::Cylinder,
                    Vec3::new(x, y, z) + limb_off,
                    Quat::from_euler_yxz(yaw + 0.5, 0.42, -0.58),
                    Vec3::new(tr * 1.15, th * 0.52, tr * 1.15),
                    shade_rgb(bark, shade * 0.94),
                    mat_bark,
                );
                // Wide flat scrub foliage pads
                let scrub_rgb = if biome == BiomeId::RedCanyon {
                    [0.64, 0.76, 0.40]
                } else {
                    [0.68, 0.72, 0.58]
                };
                let cr = rng.range_f32(3.1, 4.3);
                let top = Vec3::new(x, y + th + 0.8, z);
                push_vis(
                    visuals,
                    MeshId::Asteroid,
                    top + ry.mul_vec3(Vec3::new(-0.3, 0.4, 0.2)),
                    Quat::from_rotation_y(yaw),
                    Vec3::new(cr * 1.15, cr * 0.48, cr * 0.96),
                    shade_rgb(scrub_rgb, shade),
                    mat_leaf,
                );
                push_vis(
                    visuals,
                    MeshId::Asteroid,
                    top + ry.mul_vec3(Vec3::new(2.1, -0.2, 0.7)),
                    Quat::from_rotation_y(yaw + 1.4),
                    Vec3::new(cr * 0.86, cr * 0.42, cr * 0.78),
                    shade_rgb(scrub_rgb, shade * 0.92),
                    mat_leaf,
                );
                (tr, th, top, cr * 1.05, tr + 1.9)
            } else {
                // Tall Red-Sandstone Desert Spire / Succulent Monolith
                let tr = rng.range_f32(0.80, 1.10);
                let th = rng.range_f32(8.8, 13.0);
                let embed = 1.2f32;
                let spire_rgb = if biome == BiomeId::RedCanyon {
                    [0.72, 0.39, 0.26]
                } else {
                    [0.66, 0.32, 0.29]
                };
                let ry = Quat::from_rotation_y(yaw);
                let base_h = th * 0.58;
                push_vis(
                    visuals,
                    MeshId::Cylinder,
                    Vec3::new(x, y + (base_h - embed) * 0.5, z),
                    ry,
                    Vec3::new(tr * 2.15, base_h + embed, tr * 2.05),
                    shade_rgb(spire_rgb, shade),
                    mat_rock,
                );
                let tip_h = th * 0.58;
                push_vis(
                    visuals,
                    MeshId::Cone,
                    Vec3::new(x, y + base_h - 0.5 + tip_h * 0.5, z),
                    Quat::from_euler_yxz(yaw, 0.04, -0.03),
                    Vec3::new(tr * 2.10, tip_h, tr * 2.00),
                    shade_rgb(spire_rgb, shade * 1.08),
                    mat_rock,
                );
                // Flanking sandstone buttress fin
                let fin_off = ry.mul_vec3(Vec3::new(tr * 1.05, th * 0.24, 0.2));
                push_vis(
                    visuals,
                    MeshId::Cone,
                    Vec3::new(x, y, z) + fin_off,
                    Quat::from_euler_yxz(yaw + 0.6, 0.08, -0.14),
                    Vec3::new(tr * 1.45, th * 0.56, tr * 1.35),
                    shade_rgb(spire_rgb, shade * 0.88),
                    mat_rock,
                );
                (tr, th, Vec3::new(x, y + th * 0.72, z), tr * 2.2, tr + 1.8)
            }
        }
        BiomeId::VolcanicAsh => {
            if rng.next_bool(0.48) {
                // Twisted Charred Deadwood Trunk + jagged limbs
                let tr = rng.range_f32(0.66, 0.92);
                let th = rng.range_f32(7.6, 11.4);
                let embed = 1.2f32;
                let ry = Quat::from_rotation_y(yaw);
                let char_col = shade_rgb([0.16, 0.14, 0.14], shade);
                push_vis(
                    visuals,
                    MeshId::Cylinder,
                    Vec3::new(x, y + (th - embed) * 0.5, z),
                    Quat::from_euler_yxz(yaw, 0.11, -0.06),
                    Vec3::new(tr * 2.0, th + embed, tr * 2.0),
                    char_col,
                    mat_bark,
                );
                // Two jagged charred dead branches
                let b1 = ry.mul_vec3(Vec3::new(1.35, th * 0.68, 0.35));
                push_vis(
                    visuals,
                    MeshId::Cylinder,
                    Vec3::new(x, y, z) + b1,
                    Quat::from_euler_yxz(yaw + 0.4, 0.45, -0.68),
                    Vec3::new(tr * 0.95, th * 0.48, tr * 0.95),
                    char_col,
                    mat_bark,
                );
                let b2 = ry.mul_vec3(Vec3::new(-1.15, th * 0.80, -0.45));
                push_vis(
                    visuals,
                    MeshId::Cylinder,
                    Vec3::new(x, y, z) + b2,
                    Quat::from_euler_yxz(yaw - 0.7, -0.38, 0.62),
                    Vec3::new(tr * 0.78, th * 0.42, tr * 0.78),
                    shade_rgb([0.20, 0.15, 0.14], shade),
                    mat_bark,
                );
                (tr, th, Vec3::new(x, y + th * 0.78, z), 2.8, tr + 1.8)
            } else {
                // Glowing-Veined Obsidian Basalt Columns
                let tr = rng.range_f32(0.80, 1.10);
                let th = rng.range_f32(8.4, 12.8);
                let embed = 1.2f32;
                let ry = Quat::from_rotation_y(yaw);
                let obs_mat = [0.26, 0.32, 0.0, 13.0];
                let obs_col = shade_rgb([0.14, 0.13, 0.16], shade);
                push_vis(
                    visuals,
                    MeshId::Cylinder,
                    Vec3::new(x, y + (th - embed) * 0.5, z),
                    ry,
                    Vec3::new(tr * 2.0, th + embed, tr * 2.0),
                    obs_col,
                    obs_mat,
                );
                // Two stepped flanking basalt columns
                let h1 = th * 0.58;
                let p1 = ry.mul_vec3(Vec3::new(tr * 1.15, (h1 - embed) * 0.5, tr * 0.35));
                push_vis(
                    visuals,
                    MeshId::Cylinder,
                    Vec3::new(x, y, z) + p1,
                    ry,
                    Vec3::new(tr * 1.35, h1 + embed, tr * 1.35),
                    shade_rgb([0.17, 0.15, 0.18], shade),
                    obs_mat,
                );
                let h2 = th * 0.40;
                let p2 = ry.mul_vec3(Vec3::new(-tr * 1.05, (h2 - embed) * 0.5, -tr * 0.45));
                push_vis(
                    visuals,
                    MeshId::Cylinder,
                    Vec3::new(x, y, z) + p2,
                    ry,
                    Vec3::new(tr * 1.25, h2 + embed, tr * 1.25),
                    shade_rgb([0.15, 0.14, 0.17], shade),
                    obs_mat,
                );
                // Glowing magma-vein fissure core peeking along the main obsidian shaft
                let vein_h = th * 0.68;
                let vp = ry.mul_vec3(Vec3::new(tr * 0.62, vein_h * 0.52, -tr * 0.25));
                push_vis(
                    visuals,
                    MeshId::Cube,
                    Vec3::new(x, y, z) + vp,
                    Quat::from_euler_yxz(yaw + 0.3, 0.03, 0.02),
                    Vec3::new(0.32, vein_h, 0.32),
                    [1.0, 0.40, 0.08, 1.0],
                    [0.0, 0.50, 2.40, 0.0],
                );
                (tr, th, Vec3::new(x, y + th * 0.72, z), tr * 2.2, tr + 2.0)
            }
        }
    };

    let base_pos = Vec3::new(x, y, z);
    let top_y = (y + trunk_h).max(canopy_c.y + canopy_r);
    let mid_y = 0.5 * (y + top_y);
    let bound_center = Vec3::new(x, mid_y, z);
    let horiz_r = canopy_r.max(trunk_r + 1.0);
    let half_h = (top_y - y) * 0.5 + 1.0;
    let bound_radius = (horiz_r * horiz_r + half_h * half_h).sqrt();
    let visual_len = (visuals.len() as u16 - visual_start) as u8;

    NaturalObstacle {
        kind: NaturalObstacleKind::Tree,
        position: base_pos,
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
) -> NaturalObstacle {
    let visual_start = visuals.len() as u16;
    let bdef = map.biome.def();
    let rock_mat = match map.biome {
        BiomeId::CryoTundra => [0.08, 0.60, 0.0, 13.0],
        BiomeId::VolcanicAsh => [0.16, 0.56, 0.0, 13.0],
        _ => [0.06, 0.86, 0.0, 13.0],
    };
    // Compensate for MeshId::Asteroid's ~0.43 average vertex albedo so sunlit rock crags match
    // each biome's sandstone / limestone / glacier / volcanic palette cleanly.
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
            push_vis(
                visuals,
                MeshId::Asteroid,
                center,
                rot,
                scale,
                shade_rgb(base_rgb, shade * albedo_boost),
                rock_mat,
            );
            // Tight rock collider (`0.74 * scale`) matches faceted icosphere mass with zero invisible air.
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
        if !is_clear_of_world(map, arch, structures, home_shoulders, fx, fz, fr + 0.5) {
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

/// Generates all outdoor natural obstacles (Perlin/fBm clustered trees & multi-rock outcrops)
/// and their pre-baked `RenderInstance` visuals. Strictly returns empty vectors in Indoor Base.
#[inline(never)]
pub fn generate_natural_obstacles(
    map: &MapSpec,
    arch: &ArchitectureWorld,
    structures: &[StructureProp],
) -> (Vec<NaturalObstacle>, Vec<RenderInstance>) {
    if map.is_indoor() || arch.is_indoor_base {
        return (Vec::new(), Vec::new());
    }

    let cfg = biome_config(map.biome);
    let mut rng = Rng::from_seed(map.seed ^ SALT_FOLIAGE_RNG);
    let (min_x, max_x, min_z, max_z, min_cp_h, max_cp_h, mean_cp_h) = dynamic_placement_bounds(map);
    let home_shoulders = collect_home_tank_shoulders(map);

    let mut tree_cands: Vec<Candidate> = Vec::with_capacity(512);
    let mut rock_cands: Vec<Candidate> = Vec::with_capacity(512);

    // Sample deterministic jittered grid scaled dynamically to active theater bounds
    let span_x = (max_x - min_x).max(200.0);
    let span_z = (max_z - min_z).max(200.0);
    let step = clamp((span_x.max(span_z) / 50.0).max(16.0), 16.0, 26.0);
    let nx = ((span_x / step).ceil() as usize).clamp(12, 64);
    let nz = ((span_z / step).ceil() as usize).clamp(12, 64);

    let tree_max_h = if cfg.valley_bias {
        mean_cp_h + 24.0
    } else {
        max_cp_h + 34.0
    };
    let tree_min_h = min_cp_h - 18.0;
    let rock_max_h = max_cp_h + 62.0;

    for iz in 0..nz {
        for ix in 0..nx {
            let jx = rng.range_f32(0.15, 0.85);
            let jz = rng.range_f32(0.15, 0.85);
            let x = min_x + ((ix as f32) + jx) * (span_x / (nx as f32));
            let z = min_z + ((iz as f32) + jz) * (span_z / (nz as f32));
            if x.abs() > 1040.0 || z.abs() > 1040.0 {
                continue;
            }

            let h = map.terrain_height(x, z);
            let n = map.terrain_normal(x, z);
            let curv = terrain_curvature(map, x, z, h);

            // 1. Tree / Biome Flora candidate (strictly dry land + Perlin grove + walkable slope)
            let dry_tree = map.liquid_level.is_none_or(|ly| h >= ly + 1.5);
            if dry_tree && n.y >= 0.84 && h >= tree_min_h && h <= tree_max_h {
                let tn = tree_grove_noise(x, z, map.seed);
                let shelter_ok = !cfg.valley_bias || curv <= 2.2;
                if tn > cfg.tree_threshold && shelter_ok {
                    // Reward strong Perlin grove cores + gentle sheltered slopes
                    let shelter_bonus = if cfg.valley_bias {
                        clamp(-curv * 0.04, -0.08, 0.14)
                    } else {
                        clamp(-curv * 0.015, -0.04, 0.06)
                    };
                    let score =
                        tn + (n.y - 0.84) * 0.35 + shelter_bonus + rng.range_f32(-0.03, 0.03);
                    tree_cands.push(Candidate { x, z, h, score });
                }
            }

            // 2. Rock Formation candidate (slope/curvature transitions + riverbanks & lava rims!)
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
                    rock_cands.push(Candidate { x, z, h, score });
                }
            } else if rock_elev_ok
                && n.y > 0.94
                && n.y <= 0.985
                && h <= max_cp_h + 36.0
                && h >= min_cp_h - 16.0
            {
                // Tactical valley cover rock clusters on strong ridge-noise peaks
                let rn = rock_ridge_noise(x, z, map.seed);
                if rn >= 0.68 {
                    let score = rn * 0.60 + rng.range_f32(-0.03, 0.03);
                    rock_cands.push(Candidate { x, z, h, score });
                }
            }
        }
    }

    // Sort descending so Perlin grove cores & geological ridges get first pick!
    tree_cands.sort_by(|a, b| b.score.total_cmp(&a.score));
    rock_cands.sort_by(|a, b| b.score.total_cmp(&a.score));

    let mut obstacles: Vec<NaturalObstacle> = Vec::with_capacity(cfg.max_trees + cfg.max_rocks);
    let mut visuals: Vec<RenderInstance> = Vec::with_capacity(MAX_NATURAL_VISUALS);

    // Reserve enough visual budget for rock formations so every biome has dramatic outcrops too
    let rock_reserve = (cfg.max_rocks.min(28)) * 4;
    let tree_vis_cap = MAX_NATURAL_VISUALS.saturating_sub(rock_reserve);

    // Pass 1: Place clustered Biome Trees / Flora
    let mut placed_trees = 0usize;
    let tree_sep_sq = cfg.tree_spacing * cfg.tree_spacing;
    for c in &tree_cands {
        if placed_trees >= cfg.max_trees || visuals.len() + 4 > tree_vis_cap {
            break;
        }
        if !is_clear_of_world(map, arch, structures, &home_shoulders, c.x, c.z, 3.2) {
            continue;
        }
        let too_close = obstacles.iter().any(|o| {
            let dx = o.position.x - c.x;
            let dz = o.position.z - c.z;
            dx * dx + dz * dz < tree_sep_sq
        });
        if too_close {
            continue;
        }
        let obs = build_tree_obstacle(map.biome, c.x, c.h, c.z, &mut rng, &mut visuals);
        obstacles.push(obs);
        placed_trees += 1;
    }

    // Pass 2: Place multi-rock geological outcrops
    let mut placed_rocks = 0usize;
    let rock_sep_sq = cfg.rock_spacing * cfg.rock_spacing;
    for c in &rock_cands {
        if placed_rocks >= cfg.max_rocks || visuals.len() + 4 > MAX_NATURAL_VISUALS {
            break;
        }
        if !is_clear_of_world(map, arch, structures, &home_shoulders, c.x, c.z, 6.4) {
            continue;
        }
        let too_close = obstacles.iter().any(|o| {
            let dx = o.position.x - c.x;
            let dz = o.position.z - c.z;
            let min_d2 = match o.kind {
                NaturalObstacleKind::RockFormation => rock_sep_sq,
                NaturalObstacleKind::Tree => (o.footprint_radius + 7.5).powi(2),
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
        );
        obstacles.push(obs);
        placed_rocks += 1;
    }

    (obstacles, visuals)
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
        // Different seeds produce distinct fields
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

        // Verify all 5 biomes produce biome-authentic trees, multi-rock formations, Perlin clustering,
        // topology slope/elevation compliance, and bounded GPU visual budget <= MAX_NATURAL_VISUALS.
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
            assert!(
                world.natural_visuals.len() >= 120,
                "{biome:?} too sparse: {} visuals",
                world.natural_visuals.len()
            );

            let mut trees = 0usize;
            let mut rocks = 0usize;
            let mut tree_noise_sum = 0.0f32;
            let mut slope_rocks = 0usize;
            for obs in &world.natural_obstacles {
                let n = world.map.terrain_normal(obs.position.x, obs.position.z);
                match obs.kind {
                    NaturalObstacleKind::Tree => {
                        trees += 1;
                        assert!(
                            n.y >= 0.84,
                            "{biome:?} tree placed on too-steep slope n.y={}",
                            n.y
                        );
                        assert!(
                            (0.65..=1.10).contains(&obs.trunk_radius),
                            "trunk radius {} out of spec",
                            obs.trunk_radius
                        );
                        assert!(
                            (7.0..=13.0).contains(&obs.trunk_height),
                            "trunk height {} out of spec",
                            obs.trunk_height
                        );
                        assert!(obs.visual_len >= 3 && obs.visual_len <= 4);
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
                }
            }
            biome_tree_counts[biome as usize] = trees;
            assert!(trees >= 12, "{biome:?} expected >= 12 trees, got {trees}");
            assert!(
                rocks >= 12,
                "{biome:?} expected >= 12 rock formations, got {rocks}"
            );
            assert!(
                slope_rocks * 2 >= rocks,
                "{biome:?} expected majority of rock formations on slope/ridge transitions (0.62..=0.94), got {slope_rocks}/{rocks}"
            );
            let mean_tree_noise = tree_noise_sum / (trees as f32);
            assert!(
                mean_tree_noise > 0.14,
                "{biome:?} trees must correlate strongly with positive Perlin groves, got mean={mean_tree_noise}"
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
        // 1. BuildingDensity::Indoor must strictly generate ZERO outdoor trees/rocks across all 6 indoor layouts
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
                world.natural_obstacles.is_empty() && world.natural_visuals.is_empty(),
                "Indoor {layout:?} must have zero outdoor trees/rocks"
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

            for (oi, obs) in world.natural_obstacles.iter().enumerate() {
                // CP capture ring clearance (>= 26 m from every CP!)
                for cp in world.map.cps() {
                    let d = (obs.position.x - cp.x).hypot(obs.position.z - cp.z);
                    assert!(
                        d >= CP_CLEARANCE_M,
                        "seed {} obs {oi} intrudes on CP {} ({d:.1}m < {CP_CLEARANCE_M}m)",
                        world.seed,
                        cp.id
                    );
                }

                // Landing pad clearance (>= 32 m from pad center + takeoff corridor!)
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

                // ArchitectureWorld building + 6m doorway buffer clearance (center + every sub-rock!)
                assert!(
                    !world.arch.overlaps_footprint(
                        obs.position.x,
                        obs.position.z,
                        BUILDING_CLEARANCE_M
                    ),
                    "seed {} obs {oi} overlaps building + 6m buffer",
                    world.seed
                );
                for obb in obs.rock_colliders() {
                    assert!(
                        !world.arch.overlaps_footprint(
                            obb.center.x,
                            obb.center.z,
                            BUILDING_CLEARANCE_M
                        ),
                        "seed {} obs {oi} sub-rock overlaps building + 6m buffer",
                        world.seed
                    );
                }

                // Static StructureProp clearance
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

                // Zero overlapping tree trunks
                if obs.kind == NaturalObstacleKind::Tree {
                    for (oj, other) in world.natural_obstacles.iter().enumerate().skip(oi + 1) {
                        if other.kind == NaturalObstacleKind::Tree {
                            let d = (obs.position.x - other.position.x)
                                .hypot(obs.position.z - other.position.z);
                            assert!(
                                d >= obs.trunk_radius + other.trunk_radius + 4.0,
                                "trees {oi} & {oj} overlap ({d:.1}m)"
                            );
                        }
                    }
                }
            }

            // No initial unit overlaps any natural obstacle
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
    fn solid_physics_cover_grenade_banking_camera_and_starfighter_canopy() {
        let map = MapSpec::generate(
            42,
            MapOverrides {
                biome: Some(BiomeId::VerdantHigh),
                archetype: Some(MapArchetype::CanyonCitadel),
                ..MapOverrides::default()
            },
        );
        let mut world = World::from_map(map);
        // Place deterministic test Tree & RockFormation right on flat ground near CP0 + (0, 20)
        let flat = world.command_posts[0].position + Vec3::new(0.0, 0.0, 20.0);
        let fy = world.terrain.height(&world.map, flat.x, flat.z);
        let mut rng = Rng::from_seed(777);
        let mut vis = Vec::new();
        let tree_pos = Vec3::new(flat.x - 10.0, fy, flat.z);
        let rock_pos = Vec3::new(flat.x + 12.0, fy, flat.z);
        let tree = build_tree_obstacle(
            BiomeId::VerdantHigh,
            tree_pos.x,
            world.terrain.height(&world.map, tree_pos.x, tree_pos.z),
            tree_pos.z,
            &mut rng,
            &mut vis,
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
        );
        world.natural_obstacles.clear();
        world.natural_obstacles.push(tree);
        world.natural_obstacles.push(rock);

        // 1. Infantry cannot walk through tree trunk (slides smoothly around trunk cylinder!)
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

        // 2. Overhead tree canopy is SOFT for troopers walking beneath (away from trunk),
        //    while SOLID for low-flying Starfighters!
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
        // Starfighter flying directly into overhead canopy must deflect cleanly!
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

        // 3. Infantry & Hover Tank cannot walk/drive through RockFormation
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
            "Hover Tank must collide cleanly with rock formation (x={})",
            tp.x
        );

        // 4. LOS, Blaster Cover, Grenade Banking, and 3P Camera Pullback
        let eye_y = rock.position.y + 1.5;
        let a_rock = Vec3::new(rock.position.x - 12.0, eye_y, rock.position.z);
        let b_rock = Vec3::new(rock.position.x + 12.0, eye_y, rock.position.z);
        assert!(
            !world.has_line_of_sight(a_rock, b_rock),
            "rock formation must block LOS"
        );
        let cam_frac = raycast_camera_fraction(&world, a_rock, b_rock);
        assert!(
            cam_frac < 0.75,
            "3P spring-arm camera must pull smoothly around rock formation (frac={cam_frac})"
        );

        let eye_t = tree.position.y + 2.0;
        let a_tree = Vec3::new(tree.position.x - 8.0, eye_t, tree.position.z);
        let b_tree = Vec3::new(tree.position.x + 8.0, eye_t, tree.position.z);
        assert!(
            !world.has_line_of_sight(a_tree, b_tree),
            "tree trunk must block LOS"
        );

        // Fire a Vanguard blaster bolt straight into the rock formation -> must impact rock!
        world.projectiles.clear();
        world.projectiles.push(Projectile {
            position: a_rock,
            origin: a_rock,
            velocity: Vec3::new(220.0, 0.0, 0.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::InfantryBlaster,
            owner_is_player: false,
            damage: 35.0,
            splash_radius: 0.0,
            ttl: 1.0,
            max_ttl: 1.0,
            scale: Vec3::ONE,
            color: [0.3, 0.7, 1.0, 1.0],
            homing_target: None,
        });
        // Throw a thermal grenade against the rock face -> must bank/deflect cleanly!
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

        // Place a tree & rock formation directly between a test trooper/tank and their target CP
        let mid_pt = cp0 + dir * 28.0;
        let my = world.terrain.height(&world.map, mid_pt.x, mid_pt.z);
        let mut rng = Rng::from_seed(888);
        let mut vis = Vec::new();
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
        );
        let tree_pt = cp0 + dir * 22.0 + right * 7.0;
        let ty = world.terrain.height(&world.map, tree_pt.x, tree_pt.z);
        let obs_tree = build_tree_obstacle(
            BiomeId::VerdantHigh,
            tree_pt.x,
            ty,
            tree_pt.z,
            &mut rng,
            &mut vis,
        );
        world.natural_obstacles.clear();
        world.natural_obstacles.push(obs_rock);
        world.natural_obstacles.push(obs_tree);

        // 1. Direct probe_ground_obstacle verification for both infantry & tank feelers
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
        assert!(
            inf_probe.is_some(),
            "infantry feeler must detect rock formation ahead"
        );
        let tank_probe = probe_ground_obstacle(
            &world,
            inf_origin + Vec3::new(0.0, 0.6, 0.0),
            dir,
            24.0,
            3.2,
            TANK_MAX_SLOPE_COS,
            None,
        );
        assert!(
            tank_probe.is_some(),
            "Hover Tank feeler must detect rock formation ahead"
        );

        // 2. Live AI trooper & AI Hover Tank steer around the obstacle cluster without pinning!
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
        for _ in 0..360 {
            ai.tick(1.0 / 60.0, &mut world, 150, 150, false);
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
            tk_end.distance(tk_start) > 18.0,
            "AI Hover Tank pinned on natural obstacle cluster (moved {:.1}m)",
            tk_end.distance(tk_start)
        );
    }

    #[test]
    fn perlin_terrain_diversity_water_island_lava_and_gameplay_interactions() {
        use crate::sim::Simulation;
        use crate::terrain_math::LiquidKind;
        use crate::types::{AlertSeverity, GamePhase, InputState, TelemetrySnapshot};

        // 1. Verify Perlin terrain diversity + dry vs submerged fractions across Island, River & Lava maps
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

            // Sample grid to verify genuine dry + submerged surface mix (rivers/islands/lava pools)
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
            assert!(
                wet >= 15 && dry >= 40,
                "{biome:?}/{arch:?} expected mixed wet & dry landforms (wet={wet}, dry={dry})"
            );

            // Zero CPs, Landing Pads, or Trees submerged below liquid_level + 1.5m!
            for cp in world.map.cps() {
                assert!(
                    cp.target_height >= liq_y + 3.0,
                    "CP {} submerged ({:.1} vs liq {:.1})",
                    cp.id,
                    cp.target_height,
                    liq_y
                );
            }
            for pad in &world.map.landing_pads {
                assert!(pad.target_height >= liq_y + 3.0);
            }
            for obs in &world.natural_obstacles {
                if obs.kind == NaturalObstacleKind::Tree {
                    assert!(
                        obs.position.y >= liq_y + 1.45,
                        "{biome:?} tree submerged at y={:.2} < liq+1.5={:.2}",
                        obs.position.y,
                        liq_y + 1.5
                    );
                }
            }
        }

        // BuildingDensity::Indoor strictly has LiquidKind::None and liquid_level == None
        let indoor_map = MapSpec::generate(
            42,
            MapOverrides {
                building_density: Some(BuildingDensity::Indoor),
                ..MapOverrides::default()
            },
        );
        assert_eq!(indoor_map.liquid_kind, LiquidKind::None);
        assert!(indoor_map.liquid_level.is_none());

        // 2. Hover Tank glides amphibiously ABOVE liquid_level on Island/Water map AND Lava map!
        let mut island_world = World::from_map(MapSpec::generate(
            77,
            MapOverrides {
                biome: Some(BiomeId::VerdantHigh),
                archetype: Some(MapArchetype::Archipelago),
                ..MapOverrides::default()
            },
        ));
        let liq_y = island_world.map.liquid_level.expect("island water");
        // Find a deep submerged ocean point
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
        assert!(
            tk_mv.position.y >= liq_y + 1.25,
            "Hover Tank must hover cleanly above water level ({:.2} vs {:.2})",
            tk_mv.position.y,
            liq_y + 1.25
        );
        // Infantry in deep water stays buoyantly afloat (`>= liq_y - 1.20`) and grounded!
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
        assert!(
            inf_mv.position.y >= liq_y - 1.20 && inf_mv.grounded,
            "Infantry must float buoyantly without drowning/trapping (y={:.2}, liq={:.2})",
            inf_mv.position.y,
            liq_y
        );

        // 3. Infantry stepping into Volcanic Lava takes sizzling hazard damage & triggers LAVA HAZARD!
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
        assert!(
            hp_after < hp_before - 8.0,
            "stepping into lava must deal sizzling damage (before={hp_before}, after={hp_after})"
        );
        let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(
            snap.hud
                .combat_alerts
                .iter()
                .any(|a| a.text == "LAVA HAZARD" && a.severity == AlertSeverity::Critical),
            "HUD must emit LAVA HAZARD critical alert while standing in molten lava"
        );
    }
}
