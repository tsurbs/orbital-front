use super::*;
use crate::physics::{
    INFANTRY_MAX_SLOPE_COS, TANK_MAX_SLOPE_COS, move_and_slide_infantry, probe_ground_obstacle,
};
use crate::sim::Simulation;
use crate::terrain_math::{BuildingDensity, IndoorLayoutKind, MapArchetype, MapOverrides, MapSize};
use crate::types::{GamePhase, InputState};
use crate::world::World;

#[test]
fn dressing_determinism_biome_size_counts_and_indoor_rooms() {
    // 1. Seed determinism
    let wa = World::from_map(MapSpec::generate(42, MapOverrides::default()));
    let wb = World::from_map(MapSpec::generate(42, MapOverrides::default()));
    assert_eq!(wa.dressing.artifacts.len(), wb.dressing.artifacts.len());
    assert_eq!(wa.dressing.colliders.len(), wb.dressing.colliders.len());
    assert_eq!(wa.dressing.visuals.len(), wb.dressing.visuals.len());
    assert_eq!(wa.dressing.lights.len(), wb.dressing.lights.len());

    let wc = World::from_map(MapSpec::generate(999, MapOverrides::default()));
    assert_ne!(
        wa.dressing.artifacts[0].position,
        wc.dressing.artifacts[0].position
    );

    // 2. All 5 biomes & all 3 MapSizes produce rich clustered artifacts, wrecks, craters, and lamp lights
    for biome in BiomeId::ALL {
        for size in [MapSize::Small, MapSize::Medium, MapSize::Large] {
            let map = MapSpec::generate(
                137 + (biome as u64) * 29 + (size as u64) * 7,
                MapOverrides {
                    biome: Some(biome),
                    map_size: Some(size),
                    building_density: Some(BuildingDensity::Mixed),
                    ..MapOverrides::default()
                },
            );
            let world = World::from_map(map);
            if size == MapSize::Medium {
                let trees = world
                    .natural_obstacles
                    .iter()
                    .filter(|o| o.kind == crate::world::NaturalObstacleKind::Tree)
                    .count();
                let rocks = world
                    .natural_obstacles
                    .iter()
                    .filter(|o| o.kind == crate::world::NaturalObstacleKind::RockFormation)
                    .count();
                let logs = world
                    .natural_obstacles
                    .iter()
                    .filter(|o| {
                        matches!(
                            o.kind,
                            crate::world::NaturalObstacleKind::FallenLog
                                | crate::world::NaturalObstacleKind::TreeStump
                        )
                    })
                    .count();
                println!(
                    "{biome:?}/Medium: trees={trees}, bushes={}, logs_stumps={logs}, rocks={rocks}, artifacts={}, solid_colliders={}, lights={}",
                    world.foliage_bushes.len(),
                    world.dressing.artifacts.len(),
                    world.dressing.colliders.len(),
                    world.dressing.lights.len(),
                );
            }
            let min_artifacts = match size {
                MapSize::Small => 28,
                MapSize::Medium => 45,
                MapSize::Large => 48,
            };
            assert!(
                world.dressing.artifacts.len() >= min_artifacts,
                "{biome:?}/{size:?} expected >= {min_artifacts} artifacts, got {}",
                world.dressing.artifacts.len()
            );
            let min_solids = match size {
                MapSize::Small => 12,
                MapSize::Medium => 20,
                MapSize::Large => 20,
            };
            assert!(
                world.dressing.colliders.len() >= min_solids,
                "{biome:?}/{size:?} expected >= {min_solids} solid colliders, got {}",
                world.dressing.colliders.len()
            );
            assert!(
                !world.dressing.lights.is_empty(),
                "{biome:?}/{size:?} expected working lamp/wreck point lights"
            );
            assert!(
                world.dressing.visuals.len() <= MAX_DRESSING_VISUALS,
                "{biome:?}/{size:?} exceeded dressing visual cap"
            );
            let has_wreck =
                world.dressing.artifacts.iter().any(|a| {
                    matches!(a.kind, ArtifactKind::TankWreck | ArtifactKind::FighterWreck)
                });
            let has_crater = world
                .dressing
                .artifacts
                .iter()
                .any(|a| a.kind == ArtifactKind::ShellCrater);
            let has_lamp = world
                .dressing
                .artifacts
                .iter()
                .any(|a| a.kind == ArtifactKind::LampPost);
            assert!(has_wreck, "{biome:?}/{size:?} missing battlefield wreckage");
            assert!(has_crater, "{biome:?}/{size:?} missing shell craters");
            assert!(has_lamp, "{biome:?}/{size:?} missing compound lamp posts");
        }
    }

    // 3. Indoor Base layouts place crates, barrels, consoles & cables cleanly inside rooms
    for (i, layout) in IndoorLayoutKind::ALL.iter().enumerate() {
        let map = MapSpec::generate(
            300 + (i as u64) * 17,
            MapOverrides {
                building_density: Some(BuildingDensity::Indoor),
                indoor_layout: Some(*layout),
                ..MapOverrides::default()
            },
        );
        let world = World::from_map(map);
        assert!(
            world.dressing.artifacts.len() >= 16,
            "Indoor {layout:?} expected >= 16 room props, got {}",
            world.dressing.artifacts.len()
        );
        assert!(
            world
                .dressing
                .artifacts
                .iter()
                .any(|a| a.kind == ArtifactKind::TechConsole
                    || a.kind == ArtifactKind::SupplyCrate),
            "Indoor {layout:?} missing consoles/crates"
        );
        // Verify zero indoor props intrude on blast doors or CPs or initial trooper spawns
        for a in &world.dressing.artifacts {
            for door in &world.arch.blast_doors {
                let d = (a.position.x - door.center.x).hypot(a.position.z - door.center.z);
                assert!(
                    d >= 5.0,
                    "Indoor {layout:?} prop {:?} blocks blast door ({d:.1}m)",
                    a.kind
                );
            }
            for cp in &world.command_posts {
                let d = (a.position.x - cp.position.x).hypot(a.position.z - cp.position.z);
                assert!(
                    d >= 10.5,
                    "Indoor {layout:?} prop {:?} too close to CP pedestal rim ({d:.1}m < 10.5m)",
                    a.kind
                );
            }
        }
        for t in &world.troopers {
            if t.cruiser_home.is_none() {
                assert!(
                    !world.overlaps_any_structure(t.position, 0.35, 1.85),
                    "Indoor {layout:?} trooper overlaps indoor dressing prop"
                );
            }
        }
    }
}

#[test]
fn outdoor_dressing_clearance_invariants_across_biomes_and_archetypes() {
    for i in 0..10usize {
        let map = MapSpec::generate(
            55 + (i as u64) * 89,
            MapOverrides {
                biome: Some(BiomeId::ALL[i % 5]),
                archetype: Some(MapArchetype::ALL[i % 5]),
                building_density: Some(if i % 2 == 0 {
                    BuildingDensity::Mixed
                } else {
                    BuildingDensity::Outdoor
                }),
                map_size: Some([MapSize::Small, MapSize::Medium, MapSize::Large][i % 3]),
                ..MapOverrides::default()
            },
        );
        let world = World::from_map(map);
        for a in &world.dressing.artifacts {
            assert!(
                world.is_placement_clear(a.position, 0.3),
                "artifact {:?} failed World::is_placement_clear on seed {} (flags={:#b})",
                a.kind,
                world.seed,
                world.placement_clearance_flags(a.position, 0.3)
            );
            if let Some(ly) = world.map.liquid_level {
                assert!(
                    a.position.y >= ly + 0.8,
                    "artifact {:?} submerged in liquid on seed {}",
                    a.kind,
                    world.seed
                );
            }
            for cp in world.map.cps() {
                let d = (a.position.x - cp.x).hypot(a.position.z - cp.z);
                assert!(
                    d >= 18.0,
                    "artifact {:?} intrudes on CP {} ({d:.1}m)",
                    a.kind,
                    cp.id
                );
            }
            for pad in &world.map.landing_pads {
                let d = (a.position.x - pad.x).hypot(a.position.z - pad.z);
                assert!(
                    d >= pad.radius + 7.5,
                    "artifact {:?} intrudes on pad {} ({d:.1}m)",
                    a.kind,
                    pad.id
                );
            }
            if a.solid {
                assert!(
                    !world.arch.overlaps_solid(a.position, 0.4, 1.8),
                    "solid artifact {:?} clips inside building wall",
                    a.kind
                );
            }
        }
        for t in &world.troopers {
            if t.cruiser_home.is_none() {
                assert!(
                    !world.overlaps_any_structure(t.position, 0.35, 1.85),
                    "initial trooper overlaps dressing on seed {}",
                    world.seed
                );
            }
        }
    }
}

#[test]
fn solid_artifacts_block_movement_bolts_los_and_trigger_ai_probe() {
    let map = MapSpec::generate(
        42,
        MapOverrides {
            biome: Some(BiomeId::VerdantHigh),
            archetype: Some(MapArchetype::CanyonCitadel),
            ..MapOverrides::default()
        },
    );
    let mut world = World::from_map(map);
    let base = world.command_posts[0].position + Vec3::new(0.0, 0.0, 18.0);
    let y = world.terrain.height(&world.map, base.x, base.z);
    world.natural_obstacles.clear();
    world.foliage_bushes.clear();
    world.dressing = DressingWorld::default();
    world.dressing.push_collider(
        ArtifactKind::CargoContainer,
        Vec3::new(base.x, y + 1.2, base.z),
        Vec3::new(2.0, 1.25, 1.3),
        Quat::IDENTITY,
        true,
    );

    // 1. Infantry movement blocked by solid cargo container
    let mut p = Vec3::new(base.x - 5.5, y, base.z);
    let mut hit = false;
    for _ in 0..60 {
        let mv = move_and_slide_infantry(
            &world,
            p,
            Vec3::new(10.0, 0.0, 0.0),
            1.0 / 60.0,
            0.52,
            1.85,
            true,
            1150.0,
        );
        p = mv.position;
        hit |= mv.hit_wall;
    }
    assert!(
        hit && p.x < base.x - 1.5,
        "container must block infantry (hit={hit}, x={})",
        p.x
    );

    // 2. Blaster raycast & LOS blocked
    let a = Vec3::new(base.x - 7.0, y + 1.4, base.z);
    let b = Vec3::new(base.x + 7.0, y + 1.4, base.z);
    assert!(
        world.raycast_solid_hit(a, b).is_some(),
        "container must stop bolts"
    );
    assert!(
        !world.has_line_of_sight(a, b),
        "tall container must block LOS"
    );

    // 3. AI obstacle probe detects solid dressing for both infantry & tanks
    let inf_probe = probe_ground_obstacle(
        &world,
        Vec3::new(base.x - 8.0, y + 1.0, base.z),
        Vec3::X,
        16.0,
        0.75,
        INFANTRY_MAX_SLOPE_COS,
        None,
    );
    assert!(inf_probe.is_some(), "AI infantry feeler must see container");
    let tank_probe = probe_ground_obstacle(
        &world,
        Vec3::new(base.x - 10.0, y + 1.4, base.z),
        Vec3::X,
        18.0,
        3.2,
        TANK_MAX_SLOPE_COS,
        None,
    );
    assert!(tank_probe.is_some(), "AI tank feeler must see container");
}

#[test]
fn ai_navigation_reaches_all_cps_over_25s_without_prolonged_pinning() {
    // 1. Small Mixed battlefield: full 25 s live match verifies AI squads physically reach ALL CPs
    //    with zero prolonged pinning around dense trees, bushes, logs, and solid dressing artifacts!
    let mut sim = Simulation::new_with_overrides(
        42,
        MapOverrides {
            biome: Some(BiomeId::VerdantHigh),
            map_size: Some(MapSize::Small),
            building_density: Some(BuildingDensity::Mixed),
            ..MapOverrides::default()
        },
    );
    sim.game_phase = GamePhase::Playing;
    let cp_count = sim.world.command_posts.len();
    let mut cp_visited = vec![false; cp_count];
    let mut last_pos: Vec<Vec3> = sim.world.troopers.iter().map(|t| t.position).collect();
    let mut pinned_seconds = vec![0usize; sim.world.troopers.len()];
    let input = InputState::default();

    for sec in 0..25 {
        for _ in 0..60 {
            sim.step(1.0 / 60.0, &input);
        }
        for (ci, cp) in sim.world.command_posts.iter().enumerate() {
            if sim.world.troopers.iter().skip(1).any(|t| {
                t.alive
                    && t.cruiser_home.is_none()
                    && t.position.distance_squared(cp.position) < 36.0 * 36.0
            }) {
                cp_visited[ci] = true;
            }
        }
        if sec >= 3 {
            for (ti, t) in sim.world.troopers.iter().enumerate().skip(1) {
                if !t.alive
                    || t.cruiser_home.is_some()
                    || t.in_ship_id.is_some()
                    || t.in_tank_id.is_some()
                {
                    pinned_seconds[ti] = 0;
                    continue;
                }
                let moved = (t.position - last_pos[ti]).length();
                let near_cp = sim
                    .world
                    .command_posts
                    .iter()
                    .any(|cp| t.position.distance_squared(cp.position) < 28.0 * 28.0);
                let near_dressing_or_foliage = sim.world.dressing.colliders.iter().any(|c| {
                    t.position.distance_squared(c.bound_center) < (c.bound_radius + 6.0).powi(2)
                }) || sim.world.natural_obstacles.iter().any(|o| {
                    t.position.distance_squared(o.position) < (o.footprint_radius + 6.0).powi(2)
                });
                if moved < 0.8 && !near_cp && near_dressing_or_foliage {
                    pinned_seconds[ti] += 1;
                } else {
                    pinned_seconds[ti] = 0;
                }
            }
        }
        for (ti, t) in sim.world.troopers.iter().enumerate() {
            last_pos[ti] = t.position;
        }
    }

    let visited_n = cp_visited.iter().filter(|&&v| v).count();
    assert_eq!(
        visited_n, cp_count,
        "AI must reach all {cp_count} CPs within 25s with dense foliage + dressing (visited={cp_visited:?})"
    );
    let max_pin = pinned_seconds.iter().copied().max().unwrap_or(0);
    assert!(
        max_pin < 5,
        "AI trooper suffered prolonged pinning against foliage/dressing ({max_pin}s consecutive)"
    );

    // 2. Medium Mixed battlefield: spawn an opposing attacker 75 m outside EVERY Command Post
    //    so AI actively assaults every CP (including both home CPs!) and reaches all of them within 25s!
    let mut med = Simulation::new_with_overrides(
        42,
        MapOverrides {
            biome: Some(BiomeId::VerdantHigh),
            map_size: Some(MapSize::Medium),
            building_density: Some(BuildingDensity::Mixed),
            ..MapOverrides::default()
        },
    );
    med.game_phase = GamePhase::Playing;
    let med_cps = med.world.command_posts.len();
    let mut runners: Vec<(usize, usize)> = Vec::new();
    for ci in 0..med_cps {
        let cp_owner = med.world.command_posts[ci].owner;
        let attacker_faction = if cp_owner == Faction::Vanguard {
            Faction::Dominion
        } else {
            Faction::Vanguard
        };
        let Some(ti) = med
            .world
            .troopers
            .iter()
            .enumerate()
            .skip(1)
            .find_map(|(i, t)| {
                (t.alive
                    && t.cruiser_home.is_none()
                    && t.faction == attacker_faction
                    && !runners.iter().any(|&(used, _)| used == i))
                .then_some(i)
            })
        else {
            continue;
        };
        let cp = med.world.command_posts[ci].position;
        let mut start = cp + Vec3::new(72.0, 0.0, 0.0);
        for k in 0..16 {
            let a = (k as f32) * (TAU / 16.0);
            let cand = Vec3::new(cp.x + a.cos() * 72.0, 0.0, cp.z + a.sin() * 72.0);
            let y = med.world.ground_support_y(cand.x, cand.z);
            let n = med.world.map.terrain_normal(cand.x, cand.z);
            let p = Vec3::new(cand.x, y, cand.z);
            if n.y >= 0.85
                && med.world.map.liquid_level.is_none_or(|ly| y >= ly + 1.5)
                && !med.world.overlaps_any_structure(p, 0.8, 1.85)
            {
                start = p;
                break;
            }
        }
        med.world.troopers[ti].position = start;
        med.world.troopers[ti].target_cp = ci;
        runners.push((ti, ci));
    }
    let mut med_visited = vec![false; med_cps];
    for _ in 0..1500 {
        for &(ti, ci) in &runners {
            med.world.troopers[ti].target_cp = ci;
        }
        med.step(1.0 / 60.0, &input);
        for (ci, cp) in med.world.command_posts.iter().enumerate() {
            if med.world.troopers.iter().skip(1).any(|t| {
                t.alive
                    && t.cruiser_home.is_none()
                    && t.position.distance_squared(cp.position) < 34.0 * 34.0
            }) {
                med_visited[ci] = true;
            }
        }
    }
    assert!(
        med_visited.iter().all(|&v| v),
        "Medium Mixed AI must reach all {med_cps} CPs within 25s (visited={med_visited:?})"
    );
}
