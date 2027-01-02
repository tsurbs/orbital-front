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
use super::geom::{
    aabb_xz_contains, dist_point_to_segment_2d, pad_runway_blocked, point_near_tank_lanes, rot_xz,
};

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
        if let Some((t, _)) = self.raycast_obstacles(eye, dir, best, false, true, false) {
            best = best.min(t);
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
    // Indexed by BiomeId as usize: [RedCanyon, CryoTundra, VolcanicAsh, VerdantHigh, DuskSaltFlat]
    type CoverRow = ([f32; 3], [f32; 3], [f32; 3], [f32; 3], [f32; 3]);
    const TABLE: [CoverRow; 5] = [
        (
            [0.68, 0.58, 0.48],
            [0.68, 0.56, 0.42],
            [0.58, 0.38, 0.28],
            [0.40, 0.44, 0.48],
            [0.66, 0.42, 0.26],
        ),
        (
            [0.66, 0.72, 0.78],
            [0.68, 0.70, 0.74],
            [0.72, 0.78, 0.84],
            [0.32, 0.48, 0.62],
            [0.68, 0.46, 0.28],
        ),
        (
            [0.32, 0.30, 0.32],
            [0.38, 0.34, 0.32],
            [0.24, 0.22, 0.23],
            [0.44, 0.32, 0.24],
            [0.28, 0.34, 0.40],
        ),
        (
            [0.64, 0.63, 0.58],
            [0.62, 0.56, 0.44],
            [0.36, 0.40, 0.28],
            [0.30, 0.42, 0.36],
            [0.58, 0.46, 0.28],
        ),
        (
            [0.66, 0.60, 0.58],
            [0.64, 0.56, 0.50],
            [0.56, 0.48, 0.46],
            [0.38, 0.42, 0.48],
            [0.62, 0.38, 0.34],
        ),
    ];
    let b = biome.def();
    let (w, s, bm, ca, cb) = TABLE[biome as usize];
    let rgba = |c: [f32; 3]| [c[0], c[1], c[2], 1.0];
    CoverColors {
        wall: rgba(w),
        sandbag: rgba(s),
        berm: rgba(bm),
        rock: rgba(b.boulder),
        crate_a: rgba(ca),
        crate_b: rgba(cb),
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
    if arch.overlaps_footprint(x, z, r + 8.5)
        || arch.outposts.iter().any(|op| {
            op.exterior_doors
                .iter()
                .any(|dp| (x - dp.x).hypot(z - dp.z) < r + 7.2)
        })
        || arch
            .blast_doors
            .iter()
            .any(|d| (x - d.center.x).hypot(z - d.center.z) < r + 6.8)
        || map
            .cps()
            .iter()
            .any(|cp| (x - cp.x).hypot(z - cp.z) < 26.0 + r)
        || map
            .landing_pads
            .iter()
            .any(|pad| pad_runway_blocked(pad, x, z, r + 7.0, -10.0, 66.0, 16.0 + r))
        || point_near_tank_lanes(map, p, 12.5 + r)
    {
        return false;
    }
    for (ci, c) in map.corridors().iter().enumerate() {
        let min_c = if ci < 2 {
            8.5 + r
        } else if allow_flank_corridor {
            4.2 + r
        } else {
            6.5 + r
        };
        if dist_point_to_segment_2d(p, c.a, c.b) < min_c {
            return false;
        }
    }
    if arch
        .nav
        .nodes
        .iter()
        .any(|nd| (x - nd.pos.x).hypot(z - nd.pos.z) < 4.0 + r)
        || map.terrain_normal(x, z).y < 0.78
        || map
            .liquid_level
            .is_some_and(|ly| map.terrain_height(x, z) < ly + 1.0)
    {
        return false;
    }
    for prop in props {
        let extra = match prop.mesh {
            MeshId::Bunker => 20.0,
            MeshId::Asteroid => 17.0,
            MeshId::Tower => 14.5,
            _ => 1.8,
        };
        if aabb_xz_contains(&prop.aabb, x, z, r + extra) {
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
    // Material/color slots: 0=wall, 1=sandbag, 2=berm, 3=crate_a, 4=crate_b
    const MATS: [[f32; 4]; 5] = [
        [0.32, 0.56, 0.0, 2.0],
        [0.10, 0.86, 0.0, 0.0],
        [0.06, 0.90, 0.0, 0.0],
        [0.48, 0.40, 0.0, 2.0],
        [0.48, 0.40, 0.0, 2.0],
    ];
    let pal = [
        cols.wall,
        cols.sandbag,
        cols.berm,
        cols.crate_a,
        cols.crate_b,
    ];
    // (lx, lz, dyaw, sx, sy, sz, sink, style_idx)
    type Piece = (f32, f32, f32, f32, f32, f32, f32, u8);
    let mut emit_pieces = |pieces: &[Piece]| {
        for &(lx, lz, dyaw, sx, sy, sz, sink, si) in pieces {
            let (px, pz) = rot_xz(cx, cz, lx, lz, yaw);
            push_box_piece(
                map,
                props,
                px,
                pz,
                yaw + dyaw,
                Vec3::new(sx, sy, sz),
                sink,
                pal[si as usize],
                MATS[si as usize],
            );
        }
    };
    match kind % 7 {
        0 => emit_pieces(&[
            (0.0, 0.0, 0.0, 9.2, 2.65, 1.15, 0.28, 0),
            (4.2, 2.25, PI * 0.5, 4.8, 2.15, 1.05, 0.24, 0),
        ]),
        1 => {
            let s1 = if rng.next_bool(0.5) { 3u8 } else { 4u8 };
            let s2 = if rng.next_bool(0.5) { 4u8 } else { 3u8 };
            emit_pieces(&[
                (0.0, 0.0, 0.0, 8.2, 2.85, 2.65, 0.28, s1),
                (4.6, 2.9, 1.40, 5.8, 2.55, 2.40, 0.25, s2),
            ]);
        }
        2 => emit_pieces(&[
            (-1.6, 0.0, 0.0, 6.8, 3.55, 1.25, 0.32, 0),
            (3.6, 1.0, 0.42, 5.2, 2.25, 1.10, 0.25, 0),
        ]),
        3 => emit_pieces(&[
            (0.0, -2.2, 0.0, 9.0, 2.35, 1.35, 0.28, 2),
            (0.0, 2.2, 0.0, 7.4, 1.45, 1.15, 0.22, 1),
        ]),
        4 => emit_pieces(&[(0.0, 0.0, 0.0, 12.8, 2.75, 2.95, 0.36, 2)]),
        5 => {
            let s1 = rng.range_f32(0.86, 1.12);
            let c1 = [
                clamp(cols.rock[0] * s1, 0.08, 0.94),
                clamp(cols.rock[1] * s1, 0.08, 0.94),
                clamp(cols.rock[2] * s1, 0.08, 0.94),
                1.0,
            ];
            push_rock_piece(map, props, cx, cz, Vec3::new(4.4, 3.3, 4.0), yaw, c1);
        }
        _ => emit_pieces(&[
            (-1.0, 0.0, 0.0, 6.8, 1.35, 1.15, 0.20, 1),
            (3.2, 1.5, 0.92, 4.4, 2.35, 1.05, 0.24, 0),
        ]),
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
