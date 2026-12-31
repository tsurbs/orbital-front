//! Compact-map cover corners & sightline-break pass (PRD 043).
//!
//! Populates CP-to-CP routes, flank lanes, and midfield pockets with a staggered 2-row
//! theater-wing cover system: wide L-corner walls, sandbag lines, twin-parapet trench
//! revetments, earthen berms, stepped ruined wall stubs, rock outcrops, and cargo containers.
//! Keeps total `StructureProp` counts lean (`~85..135` on Medium) for `< 0.7 ms` sim time
//! while cutting eye-height sightlines nearly in half!

use crate::math::{Aabb, PI, Quat, QuatExt, Rng, TAU, Vec2, Vec3, clamp};
use crate::terrain_math::{BiomeId, BuildingDensity, MapSize, MapSpec};
use crate::types::MeshId;

use super::World;
use super::architecture::ArchitectureWorld;
use super::entities::StructureProp;

/// Standing eye height (`1.6 m`) used by the CP-to-CP route sightline metric.
pub const SIGHTLINE_EYE_H: f32 = 1.6;
/// Maximum horizontal ray distance (`200 m`) sampled by the sightline metric.
pub const SIGHTLINE_MAX_M: f32 = 200.0;
const SIGHTLINE_AZIMUTHS: usize = 16;

/// Eye-height sightline statistics sampled along every CP-to-CP corridor route.
#[derive(Debug, Clone, Copy, Default)]
pub struct SightlineStats {
    pub median_m: f32,
    pub mean_m: f32,
    pub long_frac: f32,
    pub samples: usize,
}

impl World {
    /// Distance (m) along `dir` from `eye` until LOS is broken by architecture, tall colliding
    /// structures (`height >= 1.1 m`), natural obstacles, or terrain (capped at `max_t`).
    #[inline(never)]
    pub fn sightline_distance(&self, eye: Vec3, dir: Vec3, max_t: f32) -> f32 {
        let mut best = max_t;
        if let Some((t, _)) = self.arch.raycast(eye, dir, best, false) {
            best = best.min(t);
        }
        let end = eye + dir * best;
        let seg_min = eye.min(end);
        let seg_max = eye.max(end);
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
            if let Some((t, _)) = crate::physics::structure_obb(prop).ray_intersect(eye, dir, best)
                && t < best
            {
                best = t;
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
                crate::physics::raycast_natural_obstacle(obs, eye, dir, best, 0.0, false)
                && t < best
            {
                best = t;
            }
        }
        if let Some((t, _)) = self.terrain.raycast(&self.map, eye, dir, best, -0.35) {
            best = best.min(t);
        }
        best.max(0.0)
    }
}

/// Samples eye-height (`1.6 m`) sightlines at stations along every CP-to-CP corridor route
/// (`t = 0.2..0.8`, centerline and `+-7 m` shoulders) in 16 azimuths.
#[inline(never)]
pub fn route_sightline_stats(world: &World) -> SightlineStats {
    let mut dists: Vec<f32> =
        Vec::with_capacity(world.map.corridor_count * 21 * SIGHTLINE_AZIMUTHS);
    for c in world.map.corridors() {
        let dir = (c.b - c.a).normalize_or_zero();
        let perp = Vec2::new(-dir.y, dir.x);
        for k in 0..7 {
            let t = 0.2 + 0.1 * (k as f32);
            for &lat in &[-7.0f32, 0.0, 7.0] {
                let p = c.a.lerp(c.b, t) + perp * lat;
                let ground = world.ground_support_y(p.x, p.y);
                let foot = Vec3::new(p.x, ground, p.y);
                if world.overlaps_any_structure(foot, 0.4, 1.8) {
                    continue;
                }
                let eye = foot + Vec3::new(0.0, SIGHTLINE_EYE_H, 0.0);
                for a in 0..SIGHTLINE_AZIMUTHS {
                    let ang = (a as f32) * (TAU / SIGHTLINE_AZIMUTHS as f32) + 0.11;
                    let d = Vec3::new(ang.cos(), 0.0, ang.sin());
                    dists.push(world.sightline_distance(eye, d, SIGHTLINE_MAX_M));
                }
            }
        }
    }
    if dists.is_empty() {
        return SightlineStats::default();
    }
    let n = dists.len();
    let mean = dists.iter().sum::<f32>() / (n as f32);
    let long = dists.iter().filter(|&&d| d >= 100.0).count() as f32 / (n as f32);
    dists.sort_by(|a, b| a.total_cmp(b));
    SightlineStats {
        median_m: dists[n / 2],
        mean_m: mean,
        long_frac: long,
        samples: n,
    }
}

struct CoverColors {
    wall: [f32; 4],
    sandbag: [f32; 4],
    berm: [f32; 4],
    rock: [f32; 4],
    crate_a: [f32; 4],
    crate_b: [f32; 4],
}

fn cover_colors(biome: BiomeId) -> CoverColors {
    let b = biome.def();
    let rock = [b.boulder[0], b.boulder[1], b.boulder[2], 1.0];
    match biome {
        BiomeId::VerdantHigh => CoverColors {
            wall: [0.64, 0.63, 0.58, 1.0],
            sandbag: [0.62, 0.56, 0.44, 1.0],
            berm: [0.36, 0.40, 0.28, 1.0],
            rock,
            crate_a: [0.30, 0.42, 0.36, 1.0],
            crate_b: [0.58, 0.46, 0.28, 1.0],
        },
        BiomeId::RedCanyon => CoverColors {
            wall: [0.68, 0.58, 0.48, 1.0],
            sandbag: [0.68, 0.56, 0.42, 1.0],
            berm: [0.58, 0.38, 0.28, 1.0],
            rock,
            crate_a: [0.40, 0.44, 0.48, 1.0],
            crate_b: [0.66, 0.42, 0.26, 1.0],
        },
        BiomeId::CryoTundra => CoverColors {
            wall: [0.66, 0.72, 0.78, 1.0],
            sandbag: [0.68, 0.70, 0.74, 1.0],
            berm: [0.72, 0.78, 0.84, 1.0],
            rock,
            crate_a: [0.32, 0.48, 0.62, 1.0],
            crate_b: [0.68, 0.46, 0.28, 1.0],
        },
        BiomeId::VolcanicAsh => CoverColors {
            wall: [0.32, 0.30, 0.32, 1.0],
            sandbag: [0.38, 0.34, 0.32, 1.0],
            berm: [0.24, 0.22, 0.23, 1.0],
            rock,
            crate_a: [0.44, 0.32, 0.24, 1.0],
            crate_b: [0.28, 0.34, 0.40, 1.0],
        },
        BiomeId::DuskSaltFlat => CoverColors {
            wall: [0.66, 0.60, 0.58, 1.0],
            sandbag: [0.64, 0.56, 0.50, 1.0],
            berm: [0.56, 0.48, 0.46, 1.0],
            rock,
            crate_a: [0.38, 0.42, 0.48, 1.0],
            crate_b: [0.62, 0.38, 0.34, 1.0],
        },
    }
}

/// Checks whether a candidate cover cluster centered at `(x, z)` with half-radius `r`
/// keeps all lanes, doorways, CP rings, landing pads + runways, tank lanes, NavNodes,
/// and existing bunkers/boulders clear.
#[inline(never)]
fn cover_site_clear(
    map: &MapSpec,
    arch: &ArchitectureWorld,
    props: &[StructureProp],
    x: f32,
    z: f32,
    r: f32,
    allow_flank_corridor: bool,
) -> bool {
    let p = Vec2::new(x, z);
    // 1. Architecture buildings (keep >= 8.5m perimeter lane so Hover Tanks flank buildings cleanly!)
    //    + exterior doorway / BlastDoor aprons
    if arch.overlaps_footprint(x, z, r + 8.5) {
        return false;
    }
    for op in &arch.outposts {
        for &dp in &op.exterior_doors {
            if (x - dp.x).hypot(z - dp.z) < r + 7.2 {
                return false;
            }
        }
    }
    for d in &arch.blast_doors {
        if (x - d.center.x).hypot(z - d.center.z) < r + 6.8 {
            return false;
        }
    }
    // 2. Command Post capture rings (`>= 26.0m + r`, matching foliage CP_CLEARANCE_M)
    for cp in map.cps() {
        if (x - cp.x).hypot(z - cp.z) < 26.0 + r {
            return false;
        }
    }
    // 3. Landing pads + forward takeoff runway corridors
    for pad in &map.landing_pads {
        let dx = x - pad.x;
        let dz = z - pad.z;
        if dx.hypot(dz) < pad.radius + r + 7.0 {
            return false;
        }
        let (sy, cy) = pad.yaw.sin_cos();
        let fwd = Vec2::new(-sy, -cy);
        let right = Vec2::new(-fwd.y, fwd.x);
        let rel = Vec2::new(dx, dz);
        let along = rel.dot(fwd);
        let lat = rel.dot(right).abs();
        if (-10.0..=66.0).contains(&along) && lat <= 16.0 + r {
            return false;
        }
    }
    // 4. Hover tank patrol lanes & corridor centerlines
    for lane in &map.tank_lanes {
        for k in 0..lane.len() {
            let a = lane[k];
            let b = lane[(k + 1) % lane.len()];
            let ab = b - a;
            let len_sq = ab.length_squared().max(1.0);
            let t = clamp((p - a).dot(ab) / len_sq, 0.0, 1.0);
            if (p - (a + ab * t)).length() < 12.5 + r {
                return false;
            }
        }
    }
    for (ci, c) in map.corridors().iter().enumerate() {
        let ab = c.b - c.a;
        let len_sq = ab.length_squared().max(1.0);
        let t = clamp((p - c.a).dot(ab) / len_sq, 0.0, 1.0);
        let d = (p - (c.a + ab * t)).length();
        let min_c = if ci < 2 {
            8.5 + r
        } else if allow_flank_corridor {
            4.2 + r
        } else {
            6.5 + r
        };
        if d < min_c {
            return false;
        }
    }
    // 5. NavGraph nodes
    for nd in &arch.nav.nodes {
        if (x - nd.pos.x).hypot(z - nd.pos.z) < 4.0 + r {
            return false;
        }
    }
    // 6. Terrain slope & liquid
    if map.terrain_normal(x, z).y < 0.78 {
        return false;
    }
    let y = map.terrain_height(x, z);
    if map.liquid_level.is_some_and(|ly| y < ly + 1.0) {
        return false;
    }
    // 7. Existing static props: wide navigation halo around Bunkers/Towers/Boulders so
    //    infantry & hover tanks steer cleanly around every landmark with zero tight gaps
    for prop in props {
        let extra = match prop.mesh {
            MeshId::Bunker => 20.0,
            MeshId::Asteroid => 17.0,
            MeshId::Tower => 14.5,
            _ => 1.8,
        };
        let pad = r + extra;
        if x >= prop.aabb.min.x - pad
            && x <= prop.aabb.max.x + pad
            && z >= prop.aabb.min.z - pad
            && z <= prop.aabb.max.z + pad
        {
            return false;
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn push_box_piece(
    map: &MapSpec,
    props: &mut Vec<StructureProp>,
    x: f32,
    z: f32,
    yaw: f32,
    size: Vec3,
    y_sink: f32,
    color: [f32; 4],
    material: [f32; 4],
) {
    let y = map.terrain_height(x, z);
    let pos = Vec3::new(x, y + size.y * 0.5 - y_sink, z);
    let rot = Quat::from_rotation_y(yaw);
    let obb = crate::physics::Obb::from_center_half(pos, size * 0.5, rot);
    props.push(StructureProp {
        mesh: MeshId::Cube,
        position: pos,
        rotation: rot,
        scale: size,
        color,
        material,
        aabb: obb.world_aabb(),
        blocks_movement: true,
    });
}

#[inline(never)]
fn push_rock_piece(
    map: &MapSpec,
    props: &mut Vec<StructureProp>,
    x: f32,
    z: f32,
    scale: Vec3,
    yaw: f32,
    color: [f32; 4],
) {
    let y = map.terrain_height(x, z);
    let pos = Vec3::new(x, y + scale.y * 0.38, z);
    let rot = Quat::from_euler_yxz(yaw, 0.12, -0.08);
    let aabb = Aabb::from_center_half_extents(pos, scale * 0.68);
    props.push(StructureProp {
        mesh: MeshId::Asteroid,
        position: pos,
        rotation: rot,
        scale,
        color,
        material: [0.06, 0.88, 0.0, 13.0],
        aabb,
        blocks_movement: true,
    });
}

/// Emits one bold, lean cover formation (`1..2` props per formation for `< 0.7ms` sim cost):
/// 0 = L-Corner Armored Wall (`9.5m` wide, `2.6m` tall + return wing)
/// 1 = Cargo Container Bay (`8.2m` long stack + perpendicular corner crate)
/// 2 = Ruined Wall Stub (`8.5m` broken masonry wall + stepped corner stub)
/// 3 = Twin-Parapet Trench Revetment (`9.0m` parallel trench walls with `3.8m` firing lane)
/// 4 = Wide Earthen Berm (`11.5m x 2.6m x 2.8m` single-prop sightline breaker!)
/// 5 = Broad Rock Outcrop (`6.2m x 4.2m x 5.2m` single-prop boulder landmark!)
/// 6 = Sandbag Firing Line (`7.0m` sandbag wall + head-high corner cheek wall)
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn emit_cover_piece(
    map: &MapSpec,
    props: &mut Vec<StructureProp>,
    kind: u8,
    cx: f32,
    cz: f32,
    yaw: f32,
    cols: &CoverColors,
    rng: &mut Rng,
) {
    let (sy, cy) = yaw.sin_cos();
    let loc = |lx: f32, lz: f32| -> (f32, f32) { (cx + lx * cy + lz * sy, cz - lx * sy + lz * cy) };
    let wall_mat = [0.32, 0.56, 0.0, 2.0];
    let sand_mat = [0.10, 0.86, 0.0, 0.0];
    let berm_mat = [0.06, 0.90, 0.0, 0.0];
    let crate_mat = [0.48, 0.40, 0.0, 2.0];

    match kind % 7 {
        0 => {
            // Bold L-Corner Armored Wall
            let (ax, az) = loc(0.0, 0.0);
            push_box_piece(
                map,
                props,
                ax,
                az,
                yaw,
                Vec3::new(9.2, 2.65, 1.15),
                0.28,
                cols.wall,
                wall_mat,
            );
            let (bx, bz) = loc(4.2, 2.25);
            push_box_piece(
                map,
                props,
                bx,
                bz,
                yaw + PI * 0.5,
                Vec3::new(4.8, 2.15, 1.05),
                0.24,
                cols.wall,
                wall_mat,
            );
        }
        1 => {
            // Military Cargo Container Bay
            let c1 = if rng.next_bool(0.5) {
                cols.crate_a
            } else {
                cols.crate_b
            };
            let c2 = if rng.next_bool(0.5) {
                cols.crate_b
            } else {
                cols.crate_a
            };
            let (ax, az) = loc(0.0, 0.0);
            push_box_piece(
                map,
                props,
                ax,
                az,
                yaw,
                Vec3::new(8.2, 2.85, 2.65),
                0.28,
                c1,
                crate_mat,
            );
            let (bx, bz) = loc(4.6, 2.9);
            push_box_piece(
                map,
                props,
                bx,
                bz,
                yaw + 1.40,
                Vec3::new(5.8, 2.55, 2.40),
                0.25,
                c2,
                crate_mat,
            );
        }
        2 => {
            // Stepped Ruined Wall Stub (`3.5m` tall main masonry + `2.2m` angled broken wing)
            let (ax, az) = loc(-1.6, 0.0);
            push_box_piece(
                map,
                props,
                ax,
                az,
                yaw,
                Vec3::new(6.8, 3.55, 1.25),
                0.32,
                cols.wall,
                wall_mat,
            );
            let (bx, bz) = loc(3.6, 1.0);
            push_box_piece(
                map,
                props,
                bx,
                bz,
                yaw + 0.42,
                Vec3::new(5.2, 2.25, 1.10),
                0.25,
                cols.wall,
                wall_mat,
            );
        }
        3 => {
            // Twin-Parapet Trench Revetment (`3.8m` walkable firing trench between parapets!)
            let (ax, az) = loc(0.0, -2.2);
            push_box_piece(
                map,
                props,
                ax,
                az,
                yaw,
                Vec3::new(9.0, 2.35, 1.35),
                0.28,
                cols.berm,
                berm_mat,
            );
            let (bx, bz) = loc(0.0, 2.2);
            push_box_piece(
                map,
                props,
                bx,
                bz,
                yaw,
                Vec3::new(7.4, 1.45, 1.15),
                0.22,
                cols.sandbag,
                sand_mat,
            );
        }
        4 => {
            // Wide Single-Prop Earthen Berm Rampart (`12.8m` wide, `2.75m` tall!)
            push_box_piece(
                map,
                props,
                cx,
                cz,
                yaw,
                Vec3::new(12.8, 2.75, 2.95),
                0.36,
                cols.berm,
                berm_mat,
            );
        }
        5 => {
            // Standalone Biome Rock Outcrop (crisp 4.4m boulder with wide open AI steering halo)
            let s1 = rng.range_f32(0.86, 1.12);
            let c1 = [
                clamp(cols.rock[0] * s1, 0.08, 0.94),
                clamp(cols.rock[1] * s1, 0.08, 0.94),
                clamp(cols.rock[2] * s1, 0.08, 0.94),
                1.0,
            ];
            push_rock_piece(map, props, cx, cz, Vec3::new(4.4, 3.3, 4.0), yaw, c1);
        }
        _ => {
            // Angled Sandbag Firing Line + Head-High Corner Cheek Wall
            let (ax, az) = loc(-1.0, 0.0);
            push_box_piece(
                map,
                props,
                ax,
                az,
                yaw,
                Vec3::new(6.8, 1.35, 1.15),
                0.20,
                cols.sandbag,
                sand_mat,
            );
            let (bx, bz) = loc(3.2, 1.5);
            push_box_piece(
                map,
                props,
                bx,
                bz,
                yaw + 0.92,
                Vec3::new(4.4, 2.35, 1.05),
                0.24,
                cols.wall,
                wall_mat,
            );
        }
    }
}

/// Populates a staggered 2-row theater-wing cover layout along all CP-to-CP corridors plus
/// targeted midfield sightline breakers, staying lean (`~90..130` props on Medium) so both
/// `sim_ms < 0.7 ms` and sharp eye-height sightline drops hold simultaneously.
#[inline(never)]
pub fn populate_tactical_cover(
    map: &MapSpec,
    arch: &ArchitectureWorld,
    props: &mut Vec<StructureProp>,
    rng: &mut Rng,
) {
    let cols = cover_colors(map.biome);
    let base_cap = match map.map_size {
        MapSize::Small => 64usize,
        MapSize::Medium => 92usize,
        MapSize::Large => 116usize,
    };
    // Keep VolcanicAsh leaner so rare volcanic groves preserve >= 12 trees
    let prop_cap = if map.biome == BiomeId::VolcanicAsh {
        base_cap / 2
    } else {
        base_cap
    };
    let is_outdoor = map.building_density == BuildingDensity::Outdoor;
    let seed_u = map.seed as usize;

    // -------------------------------------------------------------------------
    // Pass 1: Staggered 2-Row Theater-Wing Cover along BOTH sides of every CP-to-CP Corridor
    //   Row 1 (near shoulder): crisp peek corners parallel/angled along the corridor
    //   Row 2 (offset backing screen): wide berms/ruins/containers covering Row 1's gaps!
    // -------------------------------------------------------------------------
    for (c_idx, c) in map.corridors().iter().enumerate() {
        let len = (c.b - c.a).length();
        if len < 42.0 {
            continue;
        }
        let dir = (c.b - c.a) / len;
        let perp = Vec2::new(-dir.y, dir.x);
        let dir_yaw = (-dir.x).atan2(-dir.y);
        let is_main = c_idx < 2;
        let n_stations = (((len - 28.0) / 16.5).floor() as usize).clamp(2, 9);

        // Row 1: Near shoulders on BOTH left and right sides (angled slightly so they frame the lane!)
        for s in 0..n_stations {
            if props.len() + 2 > prop_cap {
                break;
            }
            let t = 0.16 + ((s as f32) + 0.5) / (n_stations as f32) * 0.68;
            for (si, &side) in [-1.0f32, 1.0].iter().enumerate() {
                if props.len() + 2 > prop_cap {
                    break;
                }
                // Stagger left/right along the corridor by half a spacing for natural zig-zag corners!
                let t_s = clamp(t + if si == 0 { -0.03 } else { 0.03 }, 0.14, 0.86);
                let st_pt = c.a.lerp(c.b, t_s);
                let lats: &[f32] = if map.biome == BiomeId::VolcanicAsh {
                    if is_main { &[13.0] } else { &[8.0] }
                } else if is_main {
                    &[13.2, 17.5, 20.5]
                } else {
                    &[8.0, 11.4]
                };
                // Pick wide LOS-breaking archetypes cleanly oriented along the corridor shoulder
                let raw_k = (c_idx * 3 + s * 2 + si + seed_u) % 6;
                // Keep standalone Asteroid boulders in pre-pass (wide open halos) and favor lean
                // single-prop berms + bold corners along open Outdoor highways!
                let kind = match raw_k {
                    1 | 3 if is_outdoor => 4u8,
                    5 => 6u8,
                    k => k as u8,
                };
                let clear_r = 3.8;
                // Parallel-ish to corridor (`dir_yaw + PI*0.5`) so the wide `8..11m` wall shields lateral sightlines!
                let ang = dir_yaw + PI * 0.5 + side * rng.range_f32(-0.28, 0.28);
                for &lat in lats {
                    let pt = st_pt + perp * (side * lat);
                    if cover_site_clear(map, arch, props, pt.x, pt.y, clear_r, !is_main) {
                        emit_cover_piece(map, props, kind, pt.x, pt.y, ang, &cols, rng);
                        break;
                    }
                }
            }
        }

        // Row 2: Offset backing screens (`1`-prop wide berms / ruined walls)
        // placed behind the gaps of Row 1 so lateral/diagonal sightlines never leak across open plains!
        // Skip Row 2 on VolcanicAsh so sparse outer volcanic groves keep >= 12 trees.
        if map.biome == BiomeId::VolcanicAsh {
            continue;
        }
        for s in 0..=n_stations {
            if props.len() + 1 > prop_cap {
                break;
            }
            let t = 0.14 + ((s as f32) / (n_stations.max(1) as f32)) * 0.72;
            let base_pt = c.a.lerp(c.b, t);
            let side = if (s + c_idx).is_multiple_of(2) {
                1.0f32
            } else {
                -1.0
            };
            let lat = if is_main { 22.5 } else { 16.5 };
            let pt = base_pt + perp * (side * lat);
            let ang = dir_yaw + PI * 0.5 + side * rng.range_f32(-0.35, 0.35);
            if cover_site_clear(map, arch, props, pt.x, pt.y, 4.2, false) {
                emit_cover_piece(map, props, 4, pt.x, pt.y, ang, &cols, rng);
            }
        }
    }

    // -------------------------------------------------------------------------
    // Pass 2: Place standalone `MeshId::Asteroid` boulders on flat open ground (wide 14m halo!)
    //         + targeted midfield berms within 40m of corridors
    // -------------------------------------------------------------------------
    if map.biome == BiomeId::VolcanicAsh {
        return;
    }
    let mut rock_n = props.iter().filter(|p| p.mesh == MeshId::Asteroid).count();
    let scale = map.map_size.outdoor_scale();
    let extent = 165.0 * scale;
    let max_pass2_cd = 40.0;
    let pass2_cap = prop_cap;
    let mut attempts = 0usize;
    while (props.len() < pass2_cap || rock_n < 4) && attempts < 220 {
        attempts += 1;
        let x = rng.range_f32(-extent, extent);
        let z = rng.range_f32(-extent, extent);
        if x.hypot(z) > extent * 1.05 {
            continue;
        }
        let cd = map.min_corridor_dist(x, z);
        if !(14.0..=max_pass2_cd).contains(&cd) {
            continue;
        }
        let want_rock = rock_n < 4 || attempts.is_multiple_of(5);
        if want_rock {
            let flat_halo = [(-11.0f32, 0.0f32), (11.0, 0.0), (0.0, -11.0), (0.0, 11.0)]
                .iter()
                .all(|&(dx, dz)| map.terrain_normal(x + dx, z + dz).y >= 0.88);
            if !flat_halo
                || map.terrain_normal(x, z).y < 0.90
                || arch.overlaps_footprint(x, z, 15.0)
            {
                continue;
            }
        }
        let clear_r = if want_rock { 13.0 } else { 4.4 };
        if !cover_site_clear(map, arch, props, x, z, clear_r, false) {
            continue;
        }
        let kind = if want_rock {
            rock_n += 1;
            5
        } else {
            4
        };
        let yaw = rng.range_f32(0.0, TAU);
        emit_cover_piece(map, props, kind, x, z, yaw, &cols, rng);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain_math::MapOverrides;

    /// Fixed seed set shared between PRD 043 BEFORE and AFTER sightline reporting.
    const SIGHTLINE_SEEDS: [u64; 6] = [1, 7, 42, 77, 256, 999];

    fn aggregate_sightlines(density: BuildingDensity) -> (f32, f32, f32) {
        let mut meds = Vec::new();
        let mut means = Vec::new();
        let mut longs = Vec::new();
        for &seed in &SIGHTLINE_SEEDS {
            for biome in [BiomeId::VerdantHigh, BiomeId::RedCanyon] {
                let map = MapSpec::generate(
                    seed,
                    MapOverrides {
                        biome: Some(biome),
                        building_density: Some(density),
                        map_size: Some(MapSize::Medium),
                        ..MapOverrides::default()
                    },
                );
                let world = World::from_map(map);
                let s = route_sightline_stats(&world);
                assert!(s.samples > 100);
                for (goal_cp, &dist) in world.arch.nav.dist_to_cp[0]
                    .iter()
                    .enumerate()
                    .take(world.map.cp_count)
                    .skip(1)
                {
                    assert!(
                        dist.is_finite(),
                        "seed {seed} ({density:?}/{biome:?}): CP {goal_cp} disconnected!"
                    );
                }
                meds.push(s.median_m);
                means.push(s.mean_m);
                longs.push(s.long_frac);
            }
        }
        meds.sort_by(|a, b| a.total_cmp(b));
        let n = meds.len() as f32;
        (
            meds[meds.len() / 2],
            means.iter().sum::<f32>() / n,
            longs.iter().sum::<f32>() / n,
        )
    }

    #[test]
    fn route_sightlines_drop_sharply_below_before_baseline_with_connected_nav() {
        // BEFORE baseline on origin/main (8893929):
        //   Mixed:   median = 101.9 m, mean = 113.9 m, >=100m = 51.5%
        //   Outdoor: median = 121.8 m, mean = 120.6 m, >=100m = 55.8%
        let (mix_med, mix_mean, mix_long) = aggregate_sightlines(BuildingDensity::Mixed);
        let (out_med, out_mean, out_long) = aggregate_sightlines(BuildingDensity::Outdoor);
        println!(
            "AFTER SIGHTLINE Mixed: median={mix_med:.1}m (BEFORE 101.9m), mean={mix_mean:.1}m, >=100m={:.1}%",
            mix_long * 100.0
        );
        println!(
            "AFTER SIGHTLINE Outdoor: median={out_med:.1}m (BEFORE 121.8m), mean={out_mean:.1}m, >=100m={:.1}%",
            out_long * 100.0
        );
        assert!(
            mix_med < 60.0,
            "Mixed median sightline {mix_med:.1}m must drop well below 101.9m BEFORE baseline (< 60m)"
        );
        assert!(
            out_med < 74.0,
            "Outdoor median sightline {out_med:.1}m must drop well below 121.8m BEFORE baseline (< 74m)"
        );
    }
}
