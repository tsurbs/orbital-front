//! `MapSize`-safe perimeter city skyline generator for Galactic Campaign `Mixed` city battles
//! (PRD 069 Section 5.3).
//!
//! Emits `18..=32` stepped monolith skyscrapers into a dedicated visual-only `Vec<RenderInstance>`
//! on `World` — stealing zero slots from `MAX_ARCH_VISUALS` or `MAX_NAV_NODES` and adding zero
//! ground colliders or extra draw calls (all geometry batches onto `MeshId::Cube` using the
//! dedicated `did == 17` world-space architectural curtain-wall / window shader).

use crate::campaign::galaxy::LightingMood;
use crate::math::{Aabb, Mat4, Quat, Rng, TAU, Vec2, Vec3, clamp};
use crate::terrain_math::{BiomeId, BuildingDensity, MapSize, MapSpec};
use crate::types::{MeshId, RenderInstance};
use crate::world::geom;

/// Dedicated world-space skyscraper curtain-wall & lit office window shader detail ID (`did == 17`).
/// Leaves `did == 4` (Capital Cruisers) and `did == 15` (armor/ships/tanks/troopers) untouched.
pub const SKYLINE_SHADER_DID: f32 = 17.0;
/// Base burial depth below the lowest terrain footprint corner so zero towers ever float.
pub const SKYLINE_BASE_SINK_M: f32 = 24.0;
/// Minimum stepped monolith towers generated on `city_skyline == true` `Mixed` maps.
pub const SKYLINE_MIN_TOWERS: usize = 18;
/// Maximum stepped monolith towers generated on `city_skyline == true` `Mixed` maps.
pub const SKYLINE_MAX_TOWERS: usize = 32;

const SALT_SKYLINE_RNG: u64 = 0x534B_594C_494E_4534;

/// Geometric metadata for each generated skyline monolith (used for clearance & grounding tests).
#[derive(Debug, Clone, Copy)]
pub struct SkylineTowerMeta {
    pub center_xz: Vec2,
    pub half_x: f32,
    pub half_z: f32,
    pub yaw: f32,
    pub base_y: f32,
    pub top_y: f32,
    pub terrain_min_y: f32,
    pub terrain_max_y: f32,
    pub normal_y: f32,
    pub world_aabb: Aabb,
}

/// Computes the `MapSize`-safe perimeter `(skyline_r_min, skyline_r_max)` radial band derived
/// directly from `src/terrain_math.rs` outer mountain ring bounds (`ring_in0`, `ring_in1`) and
/// active objective/landing-pad footprints.
#[inline]
pub fn skyline_ring_bounds(map: &MapSpec) -> (f32, f32) {
    let map_s = map.map_size.outdoor_scale();
    let ring_in0 = 420.0 * map_s.clamp(0.75, 1.38);
    let ring_in1 = 660.0 * map_s.clamp(0.78, 1.35);

    let mut max_obj_r = 0.0f32;
    for cp in map.cps() {
        let r = cp.x.hypot(cp.z) + cp.flat_radius + 24.0;
        max_obj_r = max_obj_r.max(r);
    }
    for pad in &map.landing_pads {
        let r = pad.x.hypot(pad.z) + pad.radius + 32.0;
        max_obj_r = max_obj_r.max(r);
    }

    let skyline_r_min = max_obj_r.max(ring_in0 * 0.72);
    let skyline_r_max = ring_in1 * 0.88;
    (skyline_r_min, skyline_r_max)
}

/// Generates visual-only perimeter city skyline instances for `World::from_map`.
/// Returns an empty `Vec` on standalone skirmish, `Outdoor`, or `Indoor` maps.
#[inline(never)]
pub fn generate_city_skyline(map: &MapSpec) -> Vec<RenderInstance> {
    generate_city_skyline_detailed(map).0
}

/// Generates both render instances and per-tower geometric metadata for verification tests.
#[inline(never)]
pub fn generate_city_skyline_detailed(
    map: &MapSpec,
) -> (Vec<RenderInstance>, Vec<SkylineTowerMeta>) {
    if !map.city_skyline || map.building_density != BuildingDensity::Mixed {
        return (Vec::new(), Vec::new());
    }

    let (r_min, r_max) = skyline_ring_bounds(map);
    if r_max <= r_min + 24.0 {
        return (Vec::new(), Vec::new());
    }

    let mut rng = Rng::from_seed(map.seed ^ SALT_SKYLINE_RNG);
    let target_towers = match map.map_size {
        MapSize::Small => rng.range_usize(20, 25),
        MapSize::Medium => rng.range_usize(24, 29),
        MapSize::Large => rng.range_usize(28, SKYLINE_MAX_TOWERS + 1),
    }
    .clamp(SKYLINE_MIN_TOWERS, SKYLINE_MAX_TOWERS);

    let size_h_scale = match map.map_size {
        MapSize::Small => 0.86f32,
        MapSize::Medium => 1.00f32,
        MapSize::Large => 1.18f32,
    };

    // Window glow boost adapts cleanly to planet LightingMood (brighter at Dusk/Night!)
    let win_boost = match map.lighting_mood {
        Some(LightingMood::Night) => 1.75f32,
        Some(LightingMood::Dusk) => 1.35f32,
        Some(LightingMood::Day) | None => 0.92f32,
    };

    let mut towers: Vec<SkylineTowerMeta> = Vec::with_capacity(target_towers);
    let mut visuals: Vec<RenderInstance> = Vec::with_capacity(target_towers * 4);

    // 3 deterministic passes:
    // Pass 0: generous spacing, full-width hero/mid towers, prefer dry terrain above liquid.
    // Pass 1: moderate spacing, allow waterfront foundations (still sunk -24m below seabed).
    // Pass 2: compact footprint fallback if a rugged Small/Archipelago seed needs more slots.
    const PASS_CFGS: [(usize, f32, f32, f32, bool); 3] = [
        (48, 12.0, 18.0, 12.0, true),
        (72, 10.5, 16.0, 6.0, false),
        (96, 8.5, 12.0, 3.5, false),
    ];

    for (pass_idx, &(az_steps, half_lo, half_hi, min_gap, require_dry)) in
        PASS_CFGS.iter().enumerate()
    {
        if towers.len() >= target_towers {
            break;
        }
        let az_offset = rng.range_f32(0.0, TAU);
        // Shuffle azimuth sector order deterministically so clusters wrap naturally around the ring
        let mut order: Vec<usize> = (0..az_steps).collect();
        for i in (1..order.len()).rev() {
            let j = (rng.next_u32() as usize) % (i + 1);
            order.swap(i, j);
        }

        const RAD_FRACS: [f32; 9] = [0.08, 0.16, 0.25, 0.34, 0.44, 0.55, 0.66, 0.77, 0.88];

        for &slot in &order {
            if towers.len() >= target_towers {
                break;
            }
            let base_ang = az_offset + (slot as f32) * (TAU / (az_steps as f32));
            let ang = base_ang + rng.range_f32(-0.03, 0.03);
            let hx = rng.range_f32(half_lo, half_hi);
            let hz = rng.range_f32(half_lo * 0.90, half_hi * 0.95);
            let foot_r = hx.hypot(hz);
            let r_lo = r_min + foot_r + 2.0;
            let r_hi = r_max - foot_r - 2.0;
            if r_hi <= r_lo + 4.0 {
                continue;
            }

            // Orient tower facade cleanly relative to the battlefield center with subtle city-grid variation
            let yaw = ang
                + if rng.next_bool(0.5) {
                    0.0
                } else {
                    core::f32::consts::FRAC_PI_4
                };

            // Probe radial tiers favoring flatter inner-ring benches first
            let start_ri = (rng.next_u32() as usize) % 3;
            let mut chosen: Option<(Vec2, f32, f32, f32, f32)> = None;
            for step in 0..RAD_FRACS.len() {
                let frac = RAD_FRACS[(start_ri + step) % RAD_FRACS.len()];
                let r = r_lo + (r_hi - r_lo) * frac;
                let x = ang.cos() * r;
                let z = ang.sin() * r;

                let Some((h_min, h_max, ny)) = validate_tower_candidate(
                    map,
                    &towers,
                    x,
                    z,
                    yaw,
                    hx,
                    hz,
                    foot_r,
                    r_min,
                    r_max,
                    min_gap,
                    require_dry,
                ) else {
                    continue;
                };
                chosen = Some((Vec2::new(x, z), h_min, h_max, ny, r));
                break;
            }

            let Some((center_xz, h_min, h_max, ny, _r)) = chosen else {
                continue;
            };

            // Hero skyline rhythm: mix tall landmark monoliths with flanking mid-rises
            let is_hero = towers.len().is_multiple_of(4) || (pass_idx == 0 && rng.next_bool(0.28));
            let base_vis_h = if is_hero {
                rng.range_f32(84.0, 128.0)
            } else {
                rng.range_f32(48.0, 86.0)
            } * size_h_scale;

            let base_y = h_min - SKYLINE_BASE_SINK_M;
            let tier1_top_y = h_max + base_vis_h;
            let tier1_h = tier1_top_y - base_y;

            let rot = Quat::from_rotation_y(yaw);
            let (base_col, upper_col, crown_col, beacon_col) =
                skyline_tower_palette(map.biome, &mut rng);

            // Tier 1: Primary skyscraper monolith (`did == 17` world-space windows)
            let tier1_mat = [0.54, 0.34, win_boost, SKYLINE_SHADER_DID];
            visuals.push(RenderInstance::new(
                MeshId::Cube,
                Mat4::from_scale_rotation_translation(
                    Vec3::new(hx * 2.0, tier1_h, hz * 2.0),
                    rot,
                    Vec3::new(center_xz.x, (base_y + tier1_top_y) * 0.5, center_xz.y),
                ),
                base_col,
                tier1_mat,
                false,
            ));

            // Tier 2: Stepped upper setback shaft (`did == 17`)
            let t2_sx = hx * 2.0 * rng.range_f32(0.60, 0.76);
            let t2_sz = hz * 2.0 * rng.range_f32(0.60, 0.76);
            let t2_vis_h = if is_hero {
                rng.range_f32(26.0, 44.0)
            } else {
                rng.range_f32(14.0, 28.0)
            } * size_h_scale;
            let t2_base_y = tier1_top_y - 2.0;
            let t2_top_y = tier1_top_y + t2_vis_h;
            let t2_off_local = Vec3::new(
                rng.range_f32(-0.12, 0.12) * hx,
                0.0,
                rng.range_f32(-0.12, 0.12) * hz,
            );
            let t2_off_w = rot.mul_vec3(t2_off_local);
            let t2_cx = center_xz.x + t2_off_w.x;
            let t2_cz = center_xz.y + t2_off_w.z;

            visuals.push(RenderInstance::new(
                MeshId::Cube,
                Mat4::from_scale_rotation_translation(
                    Vec3::new(t2_sx, t2_top_y - t2_base_y, t2_sz),
                    rot,
                    Vec3::new(t2_cx, (t2_base_y + t2_top_y) * 0.5, t2_cz),
                ),
                upper_col,
                [0.58, 0.30, win_boost * 1.06, SKYLINE_SHADER_DID],
                false,
            ));

            // Tier 3: Mechanical roof crown + spire / glowing aviation warning beacon on tall towers
            let mut overall_top_y = t2_top_y;
            if is_hero || rng.next_bool(0.55) {
                let crown_h = rng.range_f32(4.0, 7.5);
                let crown_y = t2_top_y + crown_h * 0.5 - 0.5;
                visuals.push(RenderInstance::new(
                    MeshId::Cube,
                    Mat4::from_scale_rotation_translation(
                        Vec3::new(t2_sx * 0.54, crown_h, t2_sz * 0.54),
                        rot,
                        Vec3::new(t2_cx, crown_y, t2_cz),
                    ),
                    crown_col,
                    [0.62, 0.42, 0.0, 2.0],
                    false,
                ));
                overall_top_y = t2_top_y + crown_h - 0.5;

                if is_hero || rng.next_bool(0.50) {
                    let spire_h = rng.range_f32(14.0, 28.0) * size_h_scale;
                    let spire_base = overall_top_y - 1.0;
                    let spire_top = spire_base + spire_h;
                    visuals.push(RenderInstance::new(
                        MeshId::Cube,
                        Mat4::from_scale_rotation_translation(
                            Vec3::new(1.35, spire_h, 1.35),
                            rot,
                            Vec3::new(t2_cx, (spire_base + spire_top) * 0.5, t2_cz),
                        ),
                        crown_col,
                        [0.72, 0.32, 0.0, 2.0],
                        false,
                    ));
                    // Glowing rooftop aviation beacon (`did == 3`)
                    visuals.push(RenderInstance::new(
                        MeshId::Cube,
                        Mat4::from_scale_rotation_translation(
                            Vec3::new(2.2, 2.2, 2.2),
                            Quat::IDENTITY,
                            Vec3::new(t2_cx, spire_top + 0.8, t2_cz),
                        ),
                        beacon_col,
                        [0.0, 0.85, 2.6, 3.0],
                        false,
                    ));
                    overall_top_y = spire_top + 1.9;
                }
            }

            let (sn, cs) = yaw.sin_cos();
            let (ca, sa) = (cs.abs(), sn.abs());
            let aabb_hx = ca * hx + sa * hz;
            let aabb_hz = sa * hx + ca * hz;
            let world_aabb = Aabb::new(
                Vec3::new(center_xz.x - aabb_hx, base_y, center_xz.y - aabb_hz),
                Vec3::new(center_xz.x + aabb_hx, overall_top_y, center_xz.y + aabb_hz),
            );

            towers.push(SkylineTowerMeta {
                center_xz,
                half_x: hx,
                half_z: hz,
                yaw,
                base_y,
                top_y: overall_top_y,
                terrain_min_y: h_min,
                terrain_max_y: h_max,
                normal_y: ny,
                world_aabb,
            });
        }
    }

    (visuals, towers)
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn validate_tower_candidate(
    map: &MapSpec,
    placed: &[SkylineTowerMeta],
    x: f32,
    z: f32,
    yaw: f32,
    hx: f32,
    hz: f32,
    foot_r: f32,
    r_min: f32,
    r_max: f32,
    min_gap: f32,
    require_dry: bool,
) -> Option<(f32, f32, f32)> {
    // 1. Entire AABB must stay strictly inside [r_min, r_max] perimeter ring
    let (sn, cs) = yaw.sin_cos();
    let (ca, sa) = (cs.abs(), sn.abs());
    let aabb_hx = ca * hx + sa * hz;
    let aabb_hz = sa * hx + ca * hz;
    for &(cx, cz) in &[
        (x - aabb_hx, z - aabb_hz),
        (x + aabb_hx, z - aabb_hz),
        (x - aabb_hx, z + aabb_hz),
        (x + aabb_hx, z + aabb_hz),
    ] {
        let cr = cx.hypot(cz);
        if cr > r_max || cr < r_min - 10.0 {
            return None;
        }
    }
    let center_r = x.hypot(z);
    if center_r < r_min || center_r + foot_r > r_max {
        return None;
    }

    // 2. Reject steep mountain cliffs (`normal.y < 0.82`)
    let n = map.terrain_normal(x, z);
    if n.y < 0.82 {
        return None;
    }
    let (_, h_min, h_max) = geom::footprint_height_range(map, x, z, yaw, hx, hz);
    if !h_min.is_finite() || !h_max.is_finite() || (h_max - h_min) > 22.0 {
        return None;
    }
    if require_dry && map.liquid_level.is_some_and(|ly| h_min < ly + 0.5) {
        return None;
    }

    // 3. Reject any overlap with Command Post flat radii
    for cp in map.cps() {
        let d = (x - cp.x).hypot(z - cp.z);
        if d < cp.flat_radius + foot_r + 16.0 {
            return None;
        }
    }

    // 4. Reject any intersection with Landing Pad aprons OR takeoff lanes (`along -10..110, |lat| < 30`)
    for pad in &map.landing_pads {
        if geom::pad_runway_blocked(
            pad,
            x,
            z,
            24.0 + foot_r,
            -10.0 - foot_r,
            110.0 + foot_r,
            30.0 + foot_r,
        ) {
            return None;
        }
    }

    // 5. Reject any intersection with carved corridors or hover-tank lanes
    let p = Vec2::new(x, z);
    for c in map.corridors() {
        if geom::dist_point_to_segment_2d(p, c.a, c.b) < c.half_width + foot_r + 8.0 {
            return None;
        }
    }
    if geom::point_near_tank_lanes(map, p, 16.0 + foot_r) {
        return None;
    }

    // 6. Reject overlap with previously placed skyline towers
    for t in placed {
        let tr = t.half_x.hypot(t.half_z);
        let min_d = foot_r + tr + min_gap;
        let dx = x - t.center_xz.x;
        let dz = z - t.center_xz.y;
        if dx * dx + dz * dz < min_d * min_d {
            return None;
        }
    }

    Some((h_min, h_max, n.y))
}

/// Biome-harmonized architectural glass-and-steel palette for perimeter skyline towers.
#[inline(never)]
fn skyline_tower_palette(
    biome: BiomeId,
    rng: &mut Rng,
) -> ([f32; 4], [f32; 4], [f32; 4], [f32; 4]) {
    // Indexed by BiomeId: [RedCanyon, CryoTundra, VolcanicAsh, VerdantHigh, DuskSaltFlat]
    const BASE_RGB: [[f32; 3]; 5] = [
        [0.44, 0.42, 0.44], // Red Canyon: warm titanium-sandstone steel
        [0.42, 0.50, 0.60], // Cryo Tundra: glacier glass-steel
        [0.24, 0.25, 0.28], // Volcanic Ash: obsidian gunmetal
        [0.46, 0.50, 0.52], // Verdant High: sleek silver-slate
        [0.46, 0.40, 0.46], // Dusk Salt: twilight rose-graphite
    ];
    const BEACON_RGB: [[f32; 3]; 2] = [
        [1.0, 0.34, 0.22], // Aviation warning red-orange
        [0.28, 0.86, 1.0], // Sci-fi orbital nav cyan
    ];
    let b = BASE_RGB[biome as usize];
    let shade = rng.range_f32(0.84, 1.18);
    let cool = rng.range_f32(-0.04, 0.05);
    let base_col = [
        clamp(b[0] * shade - cool, 0.14, 0.72),
        clamp(b[1] * shade, 0.14, 0.74),
        clamp(b[2] * shade + cool, 0.16, 0.78),
        1.0,
    ];
    let upper_col = [
        clamp(base_col[0] * 1.10, 0.16, 0.80),
        clamp(base_col[1] * 1.12, 0.16, 0.82),
        clamp(base_col[2] * 1.16, 0.18, 0.86),
        1.0,
    ];
    let crown_col = [
        clamp(base_col[0] * 0.58, 0.10, 0.45),
        clamp(base_col[1] * 0.60, 0.10, 0.45),
        clamp(base_col[2] * 0.64, 0.12, 0.50),
        1.0,
    ];
    let b_rgb = BEACON_RGB[usize::from(rng.next_bool(0.45))];
    let beacon_col = [b_rgb[0], b_rgb[1], b_rgb[2], 1.0];
    (base_col, upper_col, crown_col, beacon_col)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain_math::{MapArchetype, MapOverrides};
    use crate::world::World;
    use crate::world::architecture::{MAX_ARCH_VISUALS, MAX_NAV_NODES};
    use crate::world::dressing::{MAX_CITY_LIGHTS, MAX_DRESSING_VISUALS};

    #[test]
    fn city_skyline_disabled_on_default_skirmish_outdoor_and_indoor_maps() {
        // Default standalone skirmish (`city_skyline == false`)
        let default_world = World::from_map(MapSpec::generate(42, MapOverrides::default()));
        assert!(default_world.city_skyline.is_empty());

        // Outdoor map with `city_skyline: true` must still emit 0 towers (Mixed only!)
        let outdoor_world = World::from_map(MapSpec::generate(
            77,
            MapOverrides {
                building_density: Some(BuildingDensity::Outdoor),
                city_skyline: true,
                ..MapOverrides::default()
            },
        ));
        assert!(outdoor_world.city_skyline.is_empty());

        // Indoor map with `city_skyline: true` must emit 0 towers
        let indoor_world = World::from_map(MapSpec::generate(
            88,
            MapOverrides {
                building_density: Some(BuildingDensity::Indoor),
                city_skyline: true,
                ..MapOverrides::default()
            },
        ));
        assert!(indoor_world.city_skyline.is_empty());
    }

    #[test]
    fn city_skyline_clearance_grounding_and_budgets_across_sizes_archetypes_and_seeds() {
        let sizes = [MapSize::Small, MapSize::Medium, MapSize::Large];
        for (si, &size) in sizes.iter().enumerate() {
            for (ai, &arch) in MapArchetype::OUTDOOR.iter().enumerate() {
                for k in 0..3u64 {
                    let seed = 1000 + (si as u64) * 311 + (ai as u64) * 53 + k * 19;
                    let biome = BiomeId::ALL[(si + ai + (k as usize)) % BiomeId::ALL.len()];
                    let mood = [LightingMood::Day, LightingMood::Dusk, LightingMood::Night]
                        [(si + (k as usize)) % 3];
                    let map = MapSpec::generate(
                        seed,
                        MapOverrides {
                            biome: Some(biome),
                            archetype: Some(arch),
                            building_density: Some(BuildingDensity::Mixed),
                            map_size: Some(size),
                            city_skyline: true,
                            lighting_mood: Some(mood),
                            ..MapOverrides::default()
                        },
                    );
                    let (visuals, towers) = generate_city_skyline_detailed(&map);
                    assert!(
                        (SKYLINE_MIN_TOWERS..=SKYLINE_MAX_TOWERS).contains(&towers.len()),
                        "{size:?}/{arch:?} seed {seed}: expected {SKYLINE_MIN_TOWERS}..={SKYLINE_MAX_TOWERS} towers, got {}",
                        towers.len()
                    );
                    assert!(
                        visuals.len() >= towers.len() * 2,
                        "expected stepped monolith instances for every tower"
                    );
                    // Verify every primary tower shaft uses MeshId::Cube + did == 17
                    let did17_count = visuals
                        .iter()
                        .filter(|v| {
                            v.mesh == MeshId::Cube
                                && (v.material[3] - SKYLINE_SHADER_DID).abs() < 1e-3
                        })
                        .count();
                    assert_eq!(
                        did17_count,
                        towers.len() * 2,
                        "every tower should emit 2 did==17 Cube tiers"
                    );

                    let (_r_min, r_max) = skyline_ring_bounds(&map);
                    for (ti, t) in towers.iter().enumerate() {
                        // Zero floating bases: sunk >= 24m below lowest footprint corner
                        assert!(
                            t.base_y <= t.terrain_min_y - SKYLINE_BASE_SINK_M + 1e-3,
                            "{size:?}/{arch:?} seed {seed} tower {ti} floating base_y={} min_h={}",
                            t.base_y,
                            t.terrain_min_y
                        );
                        // Steep-slope rejection
                        assert!(
                            t.normal_y >= 0.82,
                            "{size:?}/{arch:?} seed {seed} tower {ti} steep slope normal.y={}",
                            t.normal_y
                        );

                        // Test AABB center + all 4 corners against CPs, landing pads/runways,
                        // corridors, and outer mountain boundary!
                        let pts = [
                            (t.center_xz.x, t.center_xz.y),
                            (t.world_aabb.min.x, t.world_aabb.min.z),
                            (t.world_aabb.max.x, t.world_aabb.min.z),
                            (t.world_aabb.min.x, t.world_aabb.max.z),
                            (t.world_aabb.max.x, t.world_aabb.max.z),
                        ];
                        for &(px, pz) in &pts {
                            let pr = px.hypot(pz);
                            assert!(
                                pr <= r_max + 0.5,
                                "{size:?}/{arch:?} seed {seed} tower {ti} corner r={pr:.1} exceeds mountain ring boundary r_max={r_max:.1}"
                            );
                            for cp in map.cps() {
                                let d = (px - cp.x).hypot(pz - cp.z);
                                assert!(
                                    d >= cp.flat_radius,
                                    "{size:?}/{arch:?} seed {seed} tower {ti} clips CP {} flat_radius ({d:.1} < {:.1})",
                                    cp.id,
                                    cp.flat_radius
                                );
                            }
                            for pad in &map.landing_pads {
                                assert!(
                                    !geom::pad_runway_blocked(pad, px, pz, 0.0, -10.0, 110.0, 30.0),
                                    "{size:?}/{arch:?} seed {seed} tower {ti} clips landing pad {} takeoff lane",
                                    pad.id
                                );
                            }
                            let pv = Vec2::new(px, pz);
                            for c in map.corridors() {
                                let d = geom::dist_point_to_segment_2d(pv, c.a, c.b);
                                assert!(
                                    d >= c.half_width,
                                    "{size:?}/{arch:?} seed {seed} tower {ti} clips corridor ({d:.1} < {:.1})",
                                    c.half_width
                                );
                            }
                        }
                    }

                    // Full World construction budget check on first seed per (size, archetype)
                    if k == 0 {
                        let world = World::from_map(map);
                        assert_eq!(world.city_skyline.len(), visuals.len());
                        assert!(
                            world.arch.visuals.len() <= MAX_ARCH_VISUALS,
                            "{size:?}/{arch:?}: arch visuals {} > {MAX_ARCH_VISUALS}",
                            world.arch.visuals.len()
                        );
                        assert!(
                            world.arch.nav.nodes.len() <= MAX_NAV_NODES,
                            "{size:?}/{arch:?}: nav nodes {} > {MAX_NAV_NODES}",
                            world.arch.nav.nodes.len()
                        );
                        assert!(
                            world.dressing.visuals.len() <= MAX_DRESSING_VISUALS,
                            "{size:?}/{arch:?}: dressing visuals {} > {MAX_DRESSING_VISUALS}",
                            world.dressing.visuals.len()
                        );
                        assert!(
                            world.dressing.lights.len() <= MAX_CITY_LIGHTS,
                            "{size:?}/{arch:?}: city lights {} > {MAX_CITY_LIGHTS}",
                            world.dressing.lights.len()
                        );
                        // Verify emit_city_skyline helper emits exact dedicated instances
                        let mut emitted = Vec::new();
                        world.emit_city_skyline(&mut emitted);
                        assert_eq!(emitted.len(), world.city_skyline.len());

                        // Verify ground-level urban cues (emissive neon signage bars + clearance)
                        let neon_bars = world
                            .dressing
                            .visuals
                            .iter()
                            .filter(|v| {
                                v.mesh == MeshId::Cube
                                    && (v.material[0] - 0.0).abs() < 1e-3
                                    && (v.material[1] - 0.9).abs() < 1e-3
                                    && (v.material[2] - 2.5).abs() < 1e-3
                                    && (v.material[3] - 3.0).abs() < 1e-3
                            })
                            .count();
                        assert!(
                            neon_bars >= 1,
                            "{size:?}/{arch:?} seed {seed}: expected emissive urban neon signage bars"
                        );
                        for a in &world.dressing.artifacts {
                            assert!(
                                world.is_placement_clear(a.position, 0.3),
                                "{size:?}/{arch:?} seed {seed}: city dressing artifact {:?} failed clearance",
                                a.kind
                            );
                        }
                    }
                }
            }
        }
    }
}
