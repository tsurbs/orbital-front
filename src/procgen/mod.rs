pub mod builder;
pub mod characters;
pub mod dressing_props;
pub mod grass;
pub mod planets;
pub mod props;
pub mod ships;
pub mod structures;
pub mod terrain;

use crate::terrain_math::MapSpec;
use crate::types::{MeshData, MeshId};

/// Builds every procedural 3D mesh referenced by `MeshId` in `MeshId::ALL` order.
pub fn build_all_meshes(map: &MapSpec) -> Vec<(MeshId, MeshData)> {
    vec![
        (MeshId::Terrain, terrain::build_terrain_mesh(map)),
        (MeshId::TrooperBody, characters::build_trooper_body()),
        (MeshId::TrooperHead, characters::build_trooper_head()),
        (MeshId::TrooperLimb, characters::build_trooper_limb()),
        (MeshId::TrooperRifle, characters::build_trooper_rifle()),
        (MeshId::VanguardFighter, ships::build_vanguard_fighter()),
        (MeshId::DominionFighter, ships::build_dominion_fighter()),
        (
            MeshId::CapitalCruiserHull,
            ships::build_capital_cruiser_hull(),
        ),
        (MeshId::CapitalSubsystem, ships::build_capital_subsystem()),
        (
            MeshId::CommandPostBase,
            structures::build_command_post_base(),
        ),
        (
            MeshId::CommandPostBeacon,
            structures::build_command_post_beacon(),
        ),
        (MeshId::Bunker, structures::build_bunker()),
        (MeshId::Tower, structures::build_tower()),
        (MeshId::LandingPad, structures::build_landing_pad()),
        (MeshId::Asteroid, props::build_asteroid()),
        (MeshId::BlasterBolt, props::build_blaster_bolt()),
        (MeshId::ExplosionSphere, props::build_explosion_sphere()),
        (MeshId::CloudPuff, props::build_cloud_puff()),
        (MeshId::Cube, props::build_unit_cube()),
        (MeshId::Cylinder, props::build_unit_cylinder()),
        (MeshId::Cone, props::build_unit_cone()),
        (MeshId::ShieldDome, props::build_shield_dome()),
        (MeshId::HoverTank, ships::build_hover_tank()),
        (MeshId::PlanetSphere, props::build_planet_sphere(map)),
        (MeshId::TreeTrunk, dressing_props::build_tree_trunk()),
        (MeshId::PineCanopy, dressing_props::build_pine_canopy()),
        (
            MeshId::BroadleafCanopy,
            dressing_props::build_broadleaf_canopy(),
        ),
        (MeshId::PalmCanopy, dressing_props::build_palm_canopy()),
        (MeshId::DeadSnag, dressing_props::build_dead_snag()),
        (MeshId::ShrubCluster, dressing_props::build_shrub_cluster()),
        (MeshId::FallenLog, dressing_props::build_fallen_log()),
        (MeshId::TreeStump, dressing_props::build_tree_stump()),
        (MeshId::SupplyCrate, dressing_props::build_supply_crate()),
        (MeshId::FuelBarrel, dressing_props::build_fuel_barrel()),
        (MeshId::SandbagPile, dressing_props::build_sandbag_pile()),
        (
            MeshId::JerseyBarrier,
            dressing_props::build_jersey_barrier(),
        ),
        (MeshId::MetalFence, dressing_props::build_metal_fence()),
        (MeshId::AntennaMast, dressing_props::build_antenna_mast()),
        (MeshId::CommDish, dressing_props::build_comm_dish()),
        (MeshId::LampPost, dressing_props::build_lamp_post()),
        (MeshId::TankWreck, dressing_props::build_tank_wreck()),
        (MeshId::FighterWreck, dressing_props::build_fighter_wreck()),
        (MeshId::ShellCrater, dressing_props::build_shell_crater()),
        (MeshId::TechConsole, dressing_props::build_tech_console()),
        (
            MeshId::HubPlanetRedCanyon,
            planets::build_hub_planet(crate::terrain_math::BiomeId::RedCanyon),
        ),
        (
            MeshId::HubPlanetCryoTundra,
            planets::build_hub_planet(crate::terrain_math::BiomeId::CryoTundra),
        ),
        (
            MeshId::HubPlanetVolcanicAsh,
            planets::build_hub_planet(crate::terrain_math::BiomeId::VolcanicAsh),
        ),
        (
            MeshId::HubPlanetVerdantHigh,
            planets::build_hub_planet(crate::terrain_math::BiomeId::VerdantHigh),
        ),
        (
            MeshId::HubPlanetDuskSalt,
            planets::build_hub_planet(crate::terrain_math::BiomeId::DuskSaltFlat),
        ),
    ]
}

/// Rebuilds only the seed/biome-dependent meshes (`Terrain` + `PlanetSphere`) for fast `< 5 ms`
/// live GPU hot-swap on rematch or Title screen reroll.
#[inline(never)]
pub fn build_map_meshes(map: &MapSpec) -> [(MeshId, MeshData); 2] {
    [
        (MeshId::Terrain, terrain::build_terrain_mesh(map)),
        (MeshId::PlanetSphere, props::build_planet_sphere(map)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Vec3;
    use crate::terrain_math::TERRAIN_OUTER_RADIUS;

    fn mesh_bounds(data: &MeshData) -> (Vec3, Vec3) {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for v in &data.vertices {
            let p = Vec3::from_array(v.position);
            min = min.min(p);
            max = max.max(p);
        }
        (min, max)
    }

    fn has_emissive_accents(data: &MeshData) -> bool {
        data.vertices.iter().any(|v| v.color[3] < 0.60)
    }

    #[test]
    fn all_24_meshes_are_valid_finite_ccw_and_non_degenerate() {
        let map = MapSpec::generate(42, crate::terrain_math::MapOverrides::default());
        let meshes = build_all_meshes(&map);
        assert_eq!(meshes.len(), MeshId::COUNT);

        for (idx, (id, data)) in meshes.iter().enumerate() {
            assert_eq!(*id, MeshId::ALL[idx], "mesh order mismatch at {idx}");
            assert!(!data.vertices.is_empty(), "empty vertices for {id:?}");
            assert!(!data.indices.is_empty(), "empty indices for {id:?}");
            assert_eq!(
                data.indices.len() % 3,
                0,
                "index count not multiple of 3 for {id:?}"
            );

            // Check every vertex for finite fields & unit normals
            for (vi, v) in data.vertices.iter().enumerate() {
                for c in v.position {
                    assert!(c.is_finite(), "{id:?} v{vi} non-finite position");
                }
                for c in v.normal {
                    assert!(c.is_finite(), "{id:?} v{vi} non-finite normal");
                }
                for c in v.uv {
                    assert!(c.is_finite(), "{id:?} v{vi} non-finite uv");
                }
                for c in v.color {
                    assert!(c.is_finite(), "{id:?} v{vi} non-finite color");
                }
                let n = Vec3::from_array(v.normal);
                let n_len = n.length();
                assert!(
                    (n_len - 1.0).abs() < 1e-3,
                    "{id:?} v{vi} normal not unit length: {n_len} ({:?})",
                    v.normal
                );
            }

            // Check every triangle for valid indices, non-zero area, and CCW normal agreement
            let vcount = data.vertices.len() as u32;
            for (ti, tri) in data.indices.as_chunks::<3>().0.iter().enumerate() {
                let (i0, i1, i2) = (tri[0], tri[1], tri[2]);
                assert!(i0 < vcount && i1 < vcount && i2 < vcount, "{id:?} oob idx");
                assert!(
                    i0 != i1 && i1 != i2 && i2 != i0,
                    "{id:?} t{ti} repeated vertex index"
                );
                let v0 = &data.vertices[i0 as usize];
                let v1 = &data.vertices[i1 as usize];
                let v2 = &data.vertices[i2 as usize];
                let p0 = Vec3::from_array(v0.position);
                let p1 = Vec3::from_array(v1.position);
                let p2 = Vec3::from_array(v2.position);
                let cross = (p1 - p0).cross(p2 - p0);
                let double_area = cross.length();
                assert!(
                    double_area > 1e-7,
                    "{id:?} t{ti} degenerate triangle area={double_area} ({p0:?}, {p1:?}, {p2:?})"
                );
                let geo_n = cross / double_area;
                let avg_n = (Vec3::from_array(v0.normal)
                    + Vec3::from_array(v1.normal)
                    + Vec3::from_array(v2.normal))
                .normalize_or_zero();
                let dot = geo_n.dot(avg_n);
                assert!(
                    dot > 0.0,
                    "{id:?} t{ti} winding disagrees with vertex normals: dot={dot}, geo={geo_n:?}, avg={avg_n:?}"
                );
            }

            let (min, max) = mesh_bounds(data);
            let ext = max - min;
            assert!(
                ext.x > 0.01 && ext.y > 0.01 && ext.z > 0.01,
                "{id:?} collapsed bounds: min={min:?} max={max:?}"
            );
        }
    }

    #[test]
    fn terrain_mesh_matches_analytical_heightfield_and_outer_radius() {
        for arch in crate::terrain_math::MapArchetype::ALL {
            let map = MapSpec::generate(
                1337,
                crate::terrain_math::MapOverrides {
                    archetype: Some(arch),
                    ..crate::terrain_math::MapOverrides::default()
                },
            );
            let mesh = terrain::build_terrain_mesh(&map);
            assert!(
                mesh.indices.len() / 3 >= 60_000,
                "expected high-detail terrain mesh, got {} tris",
                mesh.indices.len() / 3
            );
            let mut max_r = 0.0f32;
            for v in &mesh.vertices {
                let x = v.position[0];
                let y = v.position[1];
                let z = v.position[2];
                let expected = map.terrain_height(x, z);
                assert!(
                    (y - expected).abs() < 1e-3,
                    "terrain vertex ({x},{z}) y={y} != analytical {expected}"
                );
                assert!(
                    (v.color[3] - 1.0).abs() < 1e-5,
                    "terrain vertices must not have emissive alpha < 1"
                );
                max_r = max_r.max((x * x + z * z).sqrt());
            }
            assert!(
                (max_r - TERRAIN_OUTER_RADIUS).abs() < 1.0,
                "terrain outer apron radius {max_r} != {TERRAIN_OUTER_RADIUS}"
            );
        }
    }

    #[test]
    fn key_battlefront_mesh_dimensions_origins_and_accents_match_contracts() {
        let map = MapSpec::generate(7, crate::terrain_math::MapOverrides::default());
        let meshes = build_all_meshes(&map);
        let get = |id: MeshId| &meshes[id.index()].1;

        // CommandPostBase: strictly y >= 0, radius ~7m, emissive emitter
        let (min, max) = mesh_bounds(get(MeshId::CommandPostBase));
        assert!(min.y.abs() < 1e-4, "CP base min_y={}", min.y);
        assert!(max.x > 6.5 && max.x < 8.0);
        assert!(has_emissive_accents(get(MeshId::CommandPostBase)));

        // CommandPostBeacon: y = 0..180m, sleek non-blinding shaft & rings
        let beacon = get(MeshId::CommandPostBeacon);
        let (min, max) = mesh_bounds(beacon);
        assert!(min.y.abs() < 1e-4, "CP beacon min_y={}", min.y);
        assert!((max.y - 180.0).abs() < 1.0, "CP beacon max_y={}", max.y);
        assert!(
            max.x < 4.0,
            "CP beacon should stay sleek and non-obstructing, got max_x={}",
            max.x
        );
        assert!(
            beacon
                .vertices
                .iter()
                .all(|v| v.color[3] >= 0.65 && v.color[3] < 0.95),
            "CP beacon alpha should produce crisp faction glow without white blowout"
        );

        // Bunker & Tower & LandingPad: embedded -1.5m skirt
        let (bmin, bmax) = mesh_bounds(get(MeshId::Bunker));
        assert!((bmin.y - (-1.5)).abs() < 0.05);
        assert!(bmax.y > 5.0 && bmax.y < 6.2);
        assert!((bmax.x - bmin.x) > 15.5 && (bmax.z - bmin.z) > 11.5);

        let (tmin, tmax) = mesh_bounds(get(MeshId::Tower));
        assert!((tmin.y - (-1.5)).abs() < 0.05);
        assert!((tmax.y - 26.0).abs() < 0.5);

        let (lmin, lmax) = mesh_bounds(get(MeshId::LandingPad));
        assert!((lmin.y - (-1.5)).abs() < 0.05);
        assert!((lmax.x - lmin.x) >= 42.0);
        assert!(has_emissive_accents(get(MeshId::LandingPad)));

        // Starfighters & HoverTank
        let (vmin, vmax) = mesh_bounds(get(MeshId::VanguardFighter));
        assert!((vmax.z - vmin.z) > 12.0 && (vmax.z - vmin.z) < 14.5);
        assert!((vmax.x - vmin.x) > 10.0 && (vmax.x - vmin.x) < 12.0);
        assert!(has_emissive_accents(get(MeshId::VanguardFighter)));

        let (dmin, dmax) = mesh_bounds(get(MeshId::DominionFighter));
        assert!((dmax.z - dmin.z) > 10.0 && (dmax.z - dmin.z) < 12.5);
        assert!((dmax.x - dmin.x) > 8.5 && (dmax.x - dmin.x) < 10.5);
        assert!(has_emissive_accents(get(MeshId::DominionFighter)));

        let (hmin, hmax) = mesh_bounds(get(MeshId::HoverTank));
        assert!((hmax.z - hmin.z) > 9.5 && (hmax.z - hmin.z) < 11.5);
        assert!((hmax.x - hmin.x) > 6.0 && (hmax.x - hmin.x) < 7.2);
        assert!(has_emissive_accents(get(MeshId::HoverTank)));

        // CapitalCruiserHull: ~420m long, ~170m wide, ~90m tall, OPEN hangar interior!
        let cruiser = get(MeshId::CapitalCruiserHull);
        let (cmin, cmax) = mesh_bounds(cruiser);
        assert!((cmax.z - cmin.z) > 405.0 && (cmax.z - cmin.z) < 430.0);
        assert!((cmax.x - cmin.x) > 160.0 && (cmax.x - cmin.x) < 180.0);
        assert!((cmax.y - cmin.y) > 84.0 && (cmax.y - cmin.y) < 96.0);
        assert!(has_emissive_accents(cruiser));
        // Ensure NO vertex intrudes into the open hangar flight corridor around (0, -10, +20)!
        for v in &cruiser.vertices {
            let [x, y, z] = v.position;
            let in_corridor = x.abs() < 28.0 && y > -14.0 && y < 6.0 && z > -14.0 && z < 56.0;
            assert!(
                !in_corridor,
                "cruiser hangar corridor obstructed by vertex at ({x}, {y}, {z})"
            );
        }

        // CapitalSubsystem: ~24m scale
        let (smin, smax) = mesh_bounds(get(MeshId::CapitalSubsystem));
        assert!((smax.x - smin.x) > 20.0 && (smax.x - smin.x) < 26.0);
        assert!(has_emissive_accents(get(MeshId::CapitalSubsystem)));

        // Trooper pieces
        let (tbmin, tbmax) = mesh_bounds(get(MeshId::TrooperBody));
        assert!((tbmax.y - tbmin.y) > 0.85 && (tbmax.y - tbmin.y) < 1.05);
        let (thmin, thmax) = mesh_bounds(get(MeshId::TrooperHead));
        assert!((thmax.y - thmin.y) > 0.30 && (thmax.y - thmin.y) < 0.42);
        let (tlmin, tlmax) = mesh_bounds(get(MeshId::TrooperLimb));
        assert!(tlmin.y <= -0.44 && tlmax.y <= 0.05);
        let (trmin, trmax) = mesh_bounds(get(MeshId::TrooperRifle));
        assert!((trmax.z - trmin.z) > 0.88 && (trmax.z - trmin.z) < 1.05);

        // CloudPuff & PlanetSphere alpha strictly 1.0; smooth organic cloud & high-res planet
        let clouds = get(MeshId::CloudPuff);
        let (clmin, clmax) = mesh_bounds(clouds);
        let clext = clmax - clmin;
        assert!(
            clouds
                .vertices
                .iter()
                .all(|v| (v.color[3] - 1.0).abs() < 1e-5)
        );
        assert!(
            clouds.indices.len() / 3 >= 1000 && clext.x > clext.y * 1.5,
            "CloudPuff should be smooth billowing stratocumulus bank, got bounds {clext:?}"
        );
        let planet = get(MeshId::PlanetSphere);
        assert!(
            planet
                .vertices
                .iter()
                .all(|v| (v.color[3] - 1.0).abs() < 1e-5)
        );
        assert!(
            planet.indices.len() / 3 >= 9500,
            "PlanetSphere needs high-res segments for smooth orbital horizon, got {} tris",
            planet.indices.len() / 3
        );
        for v in &planet.vertices {
            let r = Vec3::from_array(v.position).length();
            assert!((r - 1.0).abs() < 1e-4, "planet vertex radius {r} != 1.0");
        }
    }

    #[test]
    fn terrain_apron_stitches_seamlessly_to_inner_grid_perimeter() {
        let map = MapSpec::generate(42, crate::terrain_math::MapOverrides::default());
        let mesh = terrain::build_terrain_mesh(&map);
        let inner_tris = 160 * 160 * 2;
        let inner_idx_end = inner_tris * 3;
        let stride = 161usize;

        let mut used_in_inner = vec![false; stride * stride];
        for &idx in &mesh.indices[..inner_idx_end] {
            used_in_inner[idx as usize] = true;
        }
        let mut stitched_from_outer = vec![false; stride * stride];
        for &idx in &mesh.indices[inner_idx_end..] {
            if (idx as usize) < stride * stride {
                stitched_from_outer[idx as usize] = true;
            }
        }

        // Every single inner grid boundary vertex must be shared directly by the outer skirt!
        for iz in 0..stride {
            for ix in 0..stride {
                let is_perim = ix == 0 || ix == 160 || iz == 0 || iz == 160;
                let vi = iz * stride + ix;
                assert!(used_in_inner[vi], "inner vertex {vi} unused");
                assert_eq!(
                    stitched_from_outer[vi], is_perim,
                    "perimeter stitch mismatch at ({ix}, {iz})"
                );
            }
        }
    }

    #[test]
    fn build_all_meshes_is_deterministic_and_reports_counts() {
        let map_a = MapSpec::generate(99, crate::terrain_math::MapOverrides::default());
        let map_b = MapSpec::generate(99, crate::terrain_math::MapOverrides::default());
        let a = build_all_meshes(&map_a);
        let b = build_all_meshes(&map_b);
        assert_eq!(a.len(), b.len());
        for ((id_a, ma), (id_b, mb)) in a.iter().zip(b.iter()) {
            assert_eq!(id_a, id_b);
            assert_eq!(ma.vertices.len(), mb.vertices.len());
            assert_eq!(ma.indices.len(), mb.indices.len());
            assert_eq!(ma.vertices, mb.vertices);
            assert_eq!(ma.indices, mb.indices);
            let (min, max) = mesh_bounds(ma);
            let ext = max - min;
            eprintln!(
                "{id_a:?}: {} verts, {} tris, bounds ({:.2} x {:.2} x {:.2})",
                ma.vertices.len(),
                ma.indices.len() / 3,
                ext.x,
                ext.y,
                ext.z
            );
        }
    }

    #[test]
    fn audit_closed_solid_meshes_watertight_ccw_winding() {
        use std::collections::HashMap;
        type QPos = (i64, i64, i64);
        let map = MapSpec::generate(42, crate::terrain_math::MapOverrides::default());
        let meshes = build_all_meshes(&map);
        for (id, data) in &meshes {
            // Quantize positions to 0.1 mm so split-normal box/cylinder seams match cleanly.
            let qpos = |p: [f32; 3]| -> QPos {
                (
                    (p[0] * 10_000.0).round() as i64,
                    (p[1] * 10_000.0).round() as i64,
                    (p[2] * 10_000.0).round() as i64,
                )
            };
            let mut dir_edges: HashMap<(QPos, QPos), i32> = HashMap::new();
            let mut signed_vol6 = 0.0f64;
            for tri in data.indices.as_chunks::<3>().0 {
                let p0 = data.vertices[tri[0] as usize].position;
                let p1 = data.vertices[tri[1] as usize].position;
                let p2 = data.vertices[tri[2] as usize].position;
                let a = [p0[0] as f64, p0[1] as f64, p0[2] as f64];
                let b = [p1[0] as f64, p1[1] as f64, p1[2] as f64];
                let c = [p2[0] as f64, p2[1] as f64, p2[2] as f64];
                let bc = [
                    b[1] * c[2] - b[2] * c[1],
                    b[2] * c[0] - b[0] * c[2],
                    b[0] * c[1] - b[1] * c[0],
                ];
                signed_vol6 += a[0] * bc[0] + a[1] * bc[1] + a[2] * bc[2];
                let q = [qpos(p0), qpos(p1), qpos(p2)];
                for e in [(q[0], q[1]), (q[1], q[2]), (q[2], q[0])] {
                    if e.0 == e.1 {
                        continue;
                    }
                    *dir_edges.entry(e).or_insert(0) += 1;
                }
            }
            let mut unmatched = 0usize;
            for (&(u, v), &cnt) in &dir_edges {
                let rev = dir_edges.get(&(v, u)).copied().unwrap_or(0);
                if cnt != rev {
                    unmatched += (cnt - rev).unsigned_abs() as usize;
                }
            }
            if crate::render::frame_pack::is_mesh_backface_cullable(id.index()) {
                assert_eq!(
                    unmatched, 0,
                    "backface-cullable mesh {id:?} must be 100% watertight (unmatched_edges={unmatched})"
                );
                assert!(
                    signed_vol6 > 0.0,
                    "backface-cullable mesh {id:?} must have positive outward CCW volume (vol={})",
                    signed_vol6 / 6.0
                );
            }
        }
    }

    #[test]
    fn five_hub_planet_biome_meshes_are_unit_spheres_cullable_and_distinct() {
        use crate::terrain_math::BiomeId;
        let map = MapSpec::generate(42, crate::terrain_math::MapOverrides::default());
        let meshes = build_all_meshes(&map);
        let mut avg_colors = Vec::new();
        for biome in BiomeId::ALL {
            let id = MeshId::hub_planet(biome);
            assert!(
                (44..=48).contains(&id.index()),
                "hub planet mesh id {id:?} must live in 44..=48"
            );
            assert!(
                crate::render::frame_pack::is_mesh_backface_cullable(id.index()),
                "{id:?} must be set in MESH_BACKFACE_CULLABLE_MASK"
            );
            let data = &meshes[id.index()].1;
            assert!(
                data.vertices.len() >= 590 && data.vertices.len() <= 660,
                "{id:?} unexpected vertex count {}",
                data.vertices.len()
            );
            assert!(
                data.indices.len() / 3 >= 1000 && data.indices.len() / 3 <= 1200,
                "{id:?} unexpected tri count {}",
                data.indices.len() / 3
            );
            let mut sum = [0.0f64; 3];
            for v in &data.vertices {
                let r = Vec3::from_array(v.position).length();
                assert!((r - 1.0).abs() < 1e-4, "{id:?} vertex radius {r} != 1.0");
                sum[0] += v.color[0] as f64;
                sum[1] += v.color[1] as f64;
                sum[2] += v.color[2] as f64;
            }
            let inv = 1.0 / (data.vertices.len() as f64);
            avg_colors.push([sum[0] * inv, sum[1] * inv, sum[2] * inv]);
        }
        // Every pair of biomes must have clearly distinct average surface color
        for i in 0..avg_colors.len() {
            for j in (i + 1)..avg_colors.len() {
                let dr = avg_colors[i][0] - avg_colors[j][0];
                let dg = avg_colors[i][1] - avg_colors[j][1];
                let db = avg_colors[i][2] - avg_colors[j][2];
                let dist = (dr * dr + dg * dg + db * db).sqrt();
                assert!(
                    dist > 0.08,
                    "hub planet biomes {i} and {j} too similar (rgb dist={dist:.3})"
                );
            }
        }
    }
}
