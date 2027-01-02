use super::*;
use crate::ai::AiController;
use crate::physics::{
    INFANTRY_MAX_SLOPE_COS, TANK_MAX_SLOPE_COS, move_and_slide_infantry,
    move_and_slide_starfighter, move_and_slide_tank, probe_ground_obstacle,
    raycast_camera_fraction,
};
use crate::sim::combat::{MatchState, step_projectiles_and_explosions};
use crate::terrain_math::{BuildingDensity, IndoorLayoutKind, MapArchetype, MapOverrides, MapSize};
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
                    tree_noise_sum += tree_grove_noise(obs.position.x, obs.position.z, world.seed);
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
        .find(|(_, tk)| tk.alive && tk.pilot == PilotKind::Ai && tk.faction == Faction::Vanguard)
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
