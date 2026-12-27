//! Deterministic 2D Gradient Perlin / fBm Noise + Topology-Driven Biome Trees & Rock Formations
//! (PRD 028). Zero external dependencies, zero per-frame allocations, existing procedural meshes.

use crate::math::{Mat4, Quat, Rng, TAU, Vec2, Vec3, clamp, lerp};
use crate::physics::Obb;
use crate::terrain_math::{BiomeId, MapArchetype, MapSpec};
use crate::types::{MeshId, RenderInstance};
use crate::world::{ArchitectureWorld, StructureProp};

/// Hard GPU instance budget for all outdoor natural obstacles (`~160..=336` visuals).
pub const MAX_NATURAL_VISUALS: usize = 336;
/// Minimum clearance from every Command Post center (`>= 26 m` + obstacle footprint).
pub const CP_CLEARANCE_M: f32 = 26.0;
/// Minimum clearance from every Starfighter Landing Pad center (`>= 32 m` + obstacle footprint).
pub const PAD_CLEARANCE_M: f32 = 32.0;
/// Minimum buffer outside every `ArchitectureWorld` building OBB footprint (`>= 6 m` doorway buffer).
pub const BUILDING_CLEARANCE_M: f32 = 6.0;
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

/// 16 unit gradient directions around the circle for artifact-free 2D Perlin noise.
const GRAD2_TABLE: [(f32, f32); 16] = [
    (1.0, 0.0),
    (0.923_879_5, 0.382_683_43),
    (0.707_106_77, 0.707_106_77),
    (0.382_683_43, 0.923_879_5),
    (0.0, 1.0),
    (-0.382_683_43, 0.923_879_5),
    (-0.707_106_77, 0.707_106_77),
    (-0.923_879_5, 0.382_683_43),
    (-1.0, 0.0),
    (-0.923_879_5, -0.382_683_43),
    (-0.707_106_77, -0.707_106_77),
    (-0.382_683_43, -0.923_879_5),
    (0.0, -1.0),
    (0.382_683_43, -0.923_879_5),
    (0.707_106_77, -0.707_106_77),
    (0.923_879_5, -0.382_683_43),
];

#[inline]
fn hash_lattice_2d(ix: i32, iz: i32, seed: u64) -> usize {
    let mut h = seed
        ^ (ix as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (iz as i64 as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 31;
    (h as usize) & 15
}

#[inline]
fn fade_quintic(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Deterministic zero-dependency 2D gradient Perlin noise in `[-1.0, 1.0]`.
#[inline(never)]
pub fn perlin2d(x: f32, z: f32, seed: u64) -> f32 {
    let xi = x.floor() as i32;
    let zi = z.floor() as i32;
    let fx = x - (xi as f32);
    let fz = z - (zi as f32);
    let u = fade_quintic(fx);
    let v = fade_quintic(fz);

    let g00 = GRAD2_TABLE[hash_lattice_2d(xi, zi, seed)];
    let g10 = GRAD2_TABLE[hash_lattice_2d(xi + 1, zi, seed)];
    let g01 = GRAD2_TABLE[hash_lattice_2d(xi, zi + 1, seed)];
    let g11 = GRAD2_TABLE[hash_lattice_2d(xi + 1, zi + 1, seed)];

    let n00 = g00.0 * fx + g00.1 * fz;
    let n10 = g10.0 * (fx - 1.0) + g10.1 * fz;
    let n01 = g01.0 * fx + g01.1 * (fz - 1.0);
    let n11 = g11.0 * (fx - 1.0) + g11.1 * (fz - 1.0);

    let nx0 = lerp(n00, n10, u);
    let nx1 = lerp(n01, n11, u);
    // Theoretical 2D gradient Perlin peak is sqrt(0.5) ≈ 0.7071; scale cleanly into [-1, 1].
    clamp(lerp(nx0, nx1, v) * core::f32::consts::SQRT_2, -1.0, 1.0)
}

/// 3-octave domain-rotated 2D fractal Brownian motion (`fbm2d`) in `[-1.0, 1.0]`.
#[inline(never)]
pub fn fbm2d(x: f32, z: f32, seed: u64, octaves: u8) -> f32 {
    let octs = octaves.clamp(1, 6);
    let mut sum = 0.0f32;
    let mut amp = 0.5f32;
    let mut norm = 0.0f32;
    let mut px = x;
    let mut pz = z;

    for i in 0..octs {
        let oct_seed = seed.wrapping_add((i as u64).wrapping_mul(0x517C_C1B7_2722_0A95));
        sum += perlin2d(px, pz, oct_seed) * amp;
        norm += amp;
        // Domain rotation + lacunarity 2.04 eliminates lattice-axis striping.
        let nx = (0.8 * px - 0.6 * pz) * 2.04 + 19.3;
        let nz = (0.6 * px + 0.8 * pz) * 2.04 - 11.7;
        px = nx;
        pz = nz;
        amp *= 0.5;
    }
    if norm > 1e-6 {
        clamp(sum / norm, -1.0, 1.0)
    } else {
        0.0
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
    let s = seed ^ SALT_ROCK_NOISE;
    let r0 = 1.0 - perlin2d(x * 0.0066, z * 0.0066, s).abs();
    let rx = (0.8 * x - 0.6 * z) * 0.0135 + 13.7;
    let rz = (0.6 * x + 0.8 * z) * 0.0135 - 7.9;
    let r1 = 1.0 - perlin2d(rx, rz, s.wrapping_add(0x9E37_79B9)).abs();
    let r2 = 1.0
        - perlin2d(
            rx * 2.02 - 5.1,
            rz * 2.02 + 9.4,
            s.wrapping_add(0xBF58_476D),
        )
        .abs();
    clamp(r0 * r0 * 0.56 + r1 * r1 * 0.30 + r2 * r2 * 0.14, 0.0, 1.0)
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
            tree_threshold: 0.02,
            max_trees: 54,
            max_rocks: 28,
            tree_spacing: 12.0,
            rock_spacing: 19.0,
            valley_bias: false,
        },
        BiomeId::CryoTundra => BiomeFoliageCfg {
            tree_threshold: 0.10,
            max_trees: 42,
            max_rocks: 34,
            tree_spacing: 13.0,
            rock_spacing: 19.5,
            valley_bias: true,
        },
        BiomeId::RedCanyon => BiomeFoliageCfg {
            tree_threshold: 0.15,
            max_trees: 32,
            max_rocks: 40,
            tree_spacing: 14.5,
            rock_spacing: 18.5,
            valley_bias: false,
        },
        BiomeId::DuskSaltFlat => BiomeFoliageCfg {
            tree_threshold: 0.17,
            max_trees: 30,
            max_rocks: 40,
            tree_spacing: 15.0,
            rock_spacing: 19.0,
            valley_bias: false,
        },
        BiomeId::VolcanicAsh => BiomeFoliageCfg {
            tree_threshold: 0.14,
            max_trees: 34,
            max_rocks: 40,
            tree_spacing: 14.0,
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
    let len_sq = ab.length_sq();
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
        if (p - sh).length_sq() < sh_r2 {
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
    let mat_bark = [0.04, 0.90, 0.0, 0.0];
    let mat_leaf = [0.02, 0.84, 0.0, 0.0];
    let mat_rock = [0.06, 0.86, 0.0, 0.0];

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
                    (0.34, 4.9, 5.2, 0.88),
                    (0.58, 3.9, 4.4, 1.00),
                    (0.80, 2.6, 3.6, 1.14),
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
                (0.33, 4.5, 4.9, [0.22, 0.37, 0.36], 0.82),
                (0.56, 3.6, 4.3, [0.38, 0.52, 0.56], 0.74),
                (0.79, 2.4, 3.5, [0.84, 0.90, 0.96], 0.58),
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
                    [0.02, rgh, 0.0, 0.0],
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
                let obs_mat = [0.22, 0.34, 0.0, 0.0];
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
                let vein_h = th * 0.62;
                let vp = ry.mul_vec3(Vec3::new(tr * 0.58, vein_h * 0.52, -tr * 0.25));
                push_vis(
                    visuals,
                    MeshId::Cube,
                    Vec3::new(x, y, z) + vp,
                    Quat::from_euler_yxz(yaw + 0.3, 0.03, 0.02),
                    Vec3::new(0.26, vein_h, 0.26),
                    [1.0, 0.36, 0.06, 1.0],
                    [0.0, 0.55, 1.65, 0.0],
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
#[inline(never)]
fn build_rock_formation(
    map: &MapSpec,
    x: f32,
    y: f32,
    z: f32,
    rng: &mut Rng,
    visuals: &mut Vec<RenderInstance>,
) -> NaturalObstacle {
    let visual_start = visuals.len() as u16;
    let bdef = map.biome.def();
    let rock_mat = match map.biome {
        BiomeId::CryoTundra => [0.08, 0.62, 0.0, 0.0],
        BiomeId::VolcanicAsh => [0.16, 0.58, 0.0, 0.0],
        _ => [0.06, 0.88, 0.0, 0.0],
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
                shade_rgb(base_rgb, shade),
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

    // 2. 2–3 nested flanking boulders & tactical cover ledges
    let flank_n = if rng.next_bool(0.55) { 3usize } else { 2usize };
    let base_a = rng.range_f32(0.0, TAU);
    for k in 0..flank_n {
        let ang = base_a + (k as f32) * (TAU / (flank_n as f32)) + rng.range_f32(-0.35, 0.35);
        let dist = primary_r * rng.range_f32(0.68, 1.02);
        let off = ry.mul_vec3(Vec3::new(ang.cos() * dist, 0.0, ang.sin() * dist));
        let fx = x + off.x;
        let fz = z + off.z;
        let fy = map.terrain_height(fx, fz);
        let fr = primary_r * rng.range_f32(0.48, 0.74);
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
        add_rock_lobe(f_center, f_scale, f_rot, rgb, rng.range_f32(0.84, 1.15));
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
    if map.archetype == MapArchetype::IndoorBase || arch.is_indoor_base {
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

            // 1. Tree / Biome Flora candidate (Perlin grove + gentle walkable slope + sheltered elev)
            if n.y >= 0.84 && h >= tree_min_h && h <= tree_max_h {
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

            // 2. Rock Formation candidate (geological slope/curvature transition + ridge noise)
            if (0.62..=0.94).contains(&n.y) && h <= rock_max_h && h >= min_cp_h - 26.0 {
                let rn = rock_ridge_noise(x, z, map.seed);
                if rn >= 0.32 {
                    let slope_t = 1.0 - n.y;
                    let ridge_curv = clamp(curv.abs() * 0.08, 0.0, 0.32);
                    let score =
                        rn * 0.72 + slope_t * 0.65 + ridge_curv + rng.range_f32(-0.04, 0.04);
                    rock_cands.push(Candidate { x, z, h, score });
                }
            } else if n.y > 0.94 && n.y <= 0.985 && h <= max_cp_h + 36.0 && h >= min_cp_h - 16.0 {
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
        let obs = build_rock_formation(map, c.x, c.h, c.z, &mut rng, &mut visuals);
        obstacles.push(obs);
        placed_rocks += 1;
    }

    (obstacles, visuals)
}
