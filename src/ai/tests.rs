//! Exhaustive AI wall avoidance, doorway navigation, Hover Tank steering,
//! Starfighter lookahead, and multi-seed anti-wall-pinning stress tests (PRD 022).

use super::*;
use crate::math::{QuatExt, Vec2, Vec3, Vec3Swizzles};
use crate::physics::{INFANTRY_MAX_SLOPE_COS, overlaps_any_solid_capsule, probe_ground_obstacle};
use crate::sim::Simulation;
use crate::types::{Faction, GamePhase, InputState, MeshId};
use crate::world::{InfantryAiState, PilotKind, World};

#[inline]
fn xz_dist(a: Vec3, b: Vec3) -> f32 {
    (a.xz() - b.xz()).length()
}

/// Disables all AI units except the specified trooper index (and optionally tank index)
/// so isolated obstacle-navigation tests run deterministically without combat interference.
fn isolate_world(world: &mut World, keep_trooper: Option<usize>, keep_tank: Option<usize>) {
    for (i, t) in world.troopers.iter_mut().enumerate() {
        let keep = Some(i) == keep_trooper;
        t.alive = keep;
        t.respawn_timer = 999.0;
        if keep {
            t.velocity = Vec3::ZERO;
            t.decision_timer = 99.0;
            t.patrol_offset = Vec3::ZERO;
            t.detour_side = 0;
            t.detour_timer = 0.0;
            t.stuck_timer = 0.0;
        }
    }
    for (i, tank) in world.hover_tanks.iter_mut().enumerate() {
        let keep = Some(i) == keep_tank;
        tank.alive = keep;
        tank.respawn_timer = 999.0;
        if keep {
            tank.velocity = Vec3::ZERO;
            tank.detour_side = 0;
            tank.detour_timer = 0.0;
            tank.reverse_timer = 0.0;
            tank.stuck_timer = 0.0;
        }
    }
    for ship in &mut world.starfighters {
        ship.alive = false;
        ship.respawn_timer = 999.0;
    }
}

/// Finds a clean unobstructed start/goal pair on opposite sides of an obstacle center
/// where the direct straight-line segment is verified to be blocked by that obstacle.
fn find_opposite_pair(
    world: &World,
    center_xz: Vec2,
    start_dist: f32,
    goal_dist: f32,
    clearance_r: f32,
    min_slope_cos: f32,
) -> Option<(Vec3, Vec3, Vec3)> {
    for k in 0..16 {
        let a = (k as f32) * (TAU / 16.0);
        let dir = Vec3::new(a.cos(), 0.0, a.sin());
        let sx = center_xz.x - dir.x * start_dist;
        let sz = center_xz.y - dir.z * start_dist;
        let gx = center_xz.x + dir.x * goal_dist;
        let gz = center_xz.y + dir.z * goal_dist;
        let (sy, sn) = world.terrain.sample(&world.map, sx, sz);
        let (gy, gn) = world.terrain.sample(&world.map, gx, gz);
        if sn.y < min_slope_cos + 0.04 || gn.y < min_slope_cos + 0.04 {
            continue;
        }
        let s_pos = Vec3::new(sx, world.ground_support_y(sx, sz).max(sy), sz);
        let g_pos = Vec3::new(gx, world.ground_support_y(gx, gz).max(gy), gz);
        if overlaps_any_solid_capsule(world, s_pos, 1.85, clearance_r, None, None)
            || overlaps_any_solid_capsule(world, g_pos, 1.85, clearance_r, None, None)
        {
            continue;
        }
        // Confirm the straight line from start to goal is genuinely blocked by the obstacle
        let feel_o = s_pos + Vec3::new(0.0, 0.72, 0.0);
        let blocked = probe_ground_obstacle(
            world,
            feel_o,
            dir,
            start_dist + goal_dist - 2.0,
            0.55,
            min_slope_cos,
            None,
        )
        .is_some();
        if blocked {
            return Some((s_pos, g_pos, dir));
        }
    }
    None
}

#[test]
fn trooper_navigates_around_bunker_barricade_tower_and_boulder() {
    let kinds: [(MeshId, &str, f32, f32); 4] = [
        (MeshId::Bunker, "Bunker", 11.0, 14.0),
        (MeshId::Cube, "Barricade", 5.5, 11.0),
        (MeshId::Tower, "CommandTower", 8.0, 13.0),
        (MeshId::Asteroid, "Boulder", 9.5, 13.5),
    ];

    for (mesh, label, s_dist, g_dist) in kinds {
        let mut world = World::new(42);
        // Disable NavGraph shortcuts so this test exercises pure obstacle avoidance directly
        world.arch.nav.nodes.clear();
        world.arch.nav.next_hop.clear();

        let (start, goal, _dir) = world
            .structures
            .iter()
            .filter(|p| p.blocks_movement && p.mesh == mesh)
            .find_map(|p| {
                let c = (p.aabb.min + p.aabb.max) * 0.5;
                find_opposite_pair(
                    &world,
                    Vec2::new(c.x, c.z),
                    s_dist,
                    g_dist,
                    1.0,
                    INFANTRY_MAX_SLOPE_COS,
                )
            })
            .unwrap_or_else(|| panic!("expected test site around {label}"));

        isolate_world(&mut world, Some(1), None);
        world.command_posts[2].position = goal;
        {
            let t = &mut world.troopers[1];
            t.position = start;
            t.stuck_anchor = start;
            t.target_cp = 2;
        }

        let mut ai = AiController::new(42);
        let dt = 1.0 / 60.0;
        let mut min_dist_to_goal = xz_dist(start, goal);
        let mut window_anchor = start;
        let mut window_ticks = 0u32;
        let mut max_stall_secs = 0.0f32;

        for _ in 0..420 {
            ai.tick(dt, &mut world, 150, 150, false);
            let p = world.troopers[1].position;
            assert!(
                p.x.is_finite() && p.y.is_finite() && p.z.is_finite(),
                "{label}: trooper position became non-finite"
            );
            let d = xz_dist(p, goal);
            min_dist_to_goal = min_dist_to_goal.min(d);
            if d < 8.0 {
                break;
            }
            if xz_dist(p, window_anchor) >= 1.2 {
                window_anchor = p;
                window_ticks = 0;
            } else {
                window_ticks += 1;
                max_stall_secs = max_stall_secs.max((window_ticks as f32) * dt);
            }
        }

        assert!(
            min_dist_to_goal < 10.5,
            "AI trooper failed to navigate around {label}: min_dist={min_dist_to_goal:.2}m (start_dist={:.2}m)",
            xz_dist(start, goal)
        );
        assert!(
            max_stall_secs < 1.5,
            "AI trooper stalled for {max_stall_secs:.2}s while routing around {label}"
        );
    }
}

#[test]
fn trooper_navigates_around_and_through_rotated_interior_building() {
    let mut world = World::new(42);
    let b = world
        .arch
        .buildings
        .iter()
        .find(|b| b.is_roofed && b.yaw.abs() > 0.1)
        .or_else(|| world.arch.buildings.iter().find(|b| b.is_roofed))
        .expect("expected rotated roofed building")
        .clone();

    let b_center = (b.world_aabb.min + b.world_aabb.max) * 0.5;
    let half_r = ((b.world_aabb.max.x - b.world_aabb.min.x) * 0.5)
        .max((b.world_aabb.max.z - b.world_aabb.min.z) * 0.5);
    let (start, goal, _) = find_opposite_pair(
        &world,
        Vec2::new(b_center.x, b_center.z),
        half_r + 3.5,
        half_r + 10.0,
        1.0,
        INFANTRY_MAX_SLOPE_COS,
    )
    .expect("expected unobstructed start/goal across rotated building");

    // Disable NavGraph for the first pass so even direct exterior-wall routing succeeds cleanly
    world.arch.nav.nodes.clear();
    world.arch.nav.next_hop.clear();
    isolate_world(&mut world, Some(1), None);
    world.command_posts[2].position = goal;
    {
        let t = &mut world.troopers[1];
        t.position = start;
        t.stuck_anchor = start;
        t.target_cp = 2;
    }

    let mut ai = AiController::new(77);
    let dt = 1.0 / 60.0;
    let mut min_dist = xz_dist(start, goal);
    for _ in 0..540 {
        ai.tick(dt, &mut world, 150, 150, false);
        let p = world.troopers[1].position;
        min_dist = min_dist.min(xz_dist(p, goal));
        if min_dist < 8.0 {
            break;
        }
    }
    assert!(
        min_dist < 11.0,
        "AI trooper must navigate around/through rotated building wall to opposite side (min_dist={min_dist:.2}m)"
    );

    // Second pass: with full NavGraph active, start inside a walk-in building and route cleanly out
    let mut world2 = World::new(42);
    let cp2 = world2.command_posts[2].position;
    let b2 = world2
        .arch
        .buildings
        .iter()
        .find(|b| b.is_roofed && b.origin.distance(cp2) > 90.0)
        .expect("roofed building away from CP2")
        .clone();
    let in_start = Vec3::new(
        b2.origin.x,
        world2.ground_support_y(b2.origin.x, b2.origin.z),
        b2.origin.z,
    );
    isolate_world(&mut world2, Some(1), None);
    {
        let t = &mut world2.troopers[1];
        t.position = in_start;
        t.stuck_anchor = in_start;
        t.target_cp = 2;
    }
    let mut ai2 = AiController::new(42);
    for _ in 0..240 {
        ai2.tick(dt, &mut world2, 150, 150, false);
    }
    let end_p = world2.troopers[1].position;
    let moved = xz_dist(end_p, in_start);
    assert!(
        moved >= 18.0 && !world2.arch.is_indoors(end_p),
        "AI trooper starting indoors must exit cleanly through doorway (moved={moved:.2}m, indoors={})",
        world2.arch.is_indoors(end_p)
    );
}

#[test]
fn trooper_combat_strafing_beside_wall_flips_instead_of_grinding() {
    let mut world = World::from_map(crate::terrain_math::MapSpec::generate(
        42,
        crate::terrain_math::MapOverrides {
            biome: Some(crate::terrain_math::BiomeId::RedCanyon),
            archetype: Some(crate::terrain_math::MapArchetype::CanyonCitadel),
            ..crate::terrain_math::MapOverrides::default()
        },
    ));
    // Find a spot beside a roofed building wall where diagonal combat strafe hits the wall
    let mut setup: Option<(Vec3, Vec3, f32)> = None;
    'buildings: for b in world.arch.buildings.iter().filter(|b| b.is_roofed).cloned() {
        let b_center = (b.world_aabb.min + b.world_aabb.max) * 0.5;
        let half_r = ((b.world_aabb.max.x - b.world_aabb.min.x) * 0.5)
            .max((b.world_aabb.max.z - b.world_aabb.min.z) * 0.5);
        for k in 0..16 {
            let a = (k as f32) * (TAU / 16.0);
            let out_dir = Vec3::new(a.cos(), 0.0, a.sin());
            let to_enemy = Vec3::new(out_dir.z, 0.0, -out_dir.x);
            let diag_into_wall = (to_enemy * 0.65 - out_dir * 0.75).normalize_or_zero();
            let mut edge_dist = half_r;
            let mut found_pos = None;
            while edge_dist < half_r + 8.0 {
                let cx = b_center.x + out_dir.x * edge_dist;
                let cz = b_center.z + out_dir.z * edge_dist;
                let p = Vec3::new(cx, world.ground_support_y(cx, cz), cz);
                if !overlaps_any_solid_capsule(&world, p, 1.85, 0.9, None, None) {
                    let feel = p + Vec3::new(0.0, 0.72, 0.0);
                    if probe_ground_obstacle(
                        &world,
                        feel,
                        -out_dir,
                        2.2,
                        0.58,
                        INFANTRY_MAX_SLOPE_COS,
                        None,
                    )
                    .is_some()
                        && probe_ground_obstacle(
                            &world,
                            feel,
                            diag_into_wall,
                            2.5,
                            0.58,
                            INFANTRY_MAX_SLOPE_COS,
                            None,
                        )
                        .is_some()
                        && probe_ground_obstacle(
                            &world,
                            feel,
                            out_dir,
                            6.0,
                            0.58,
                            INFANTRY_MAX_SLOPE_COS,
                            None,
                        )
                        .is_none()
                    {
                        found_pos = Some(p);
                        break;
                    }
                }
                edge_dist += 0.5;
            }
            let Some(t_pos) = found_pos else {
                continue;
            };
            // Place enemy 34m away along wall tangent so strafe_right = +out_dir,
            // and strafe_sign = -1.0 drives straight into -out_dir (the wall)!
            let ex = t_pos.x + to_enemy.x * 34.0;
            let ez = t_pos.z + to_enemy.z * 34.0;
            let e_pos = Vec3::new(ex, world.ground_support_y(ex, ez), ez);
            if !overlaps_any_solid_capsule(&world, e_pos, 1.85, 1.0, None, None)
                && world.has_line_of_sight(
                    t_pos + Vec3::new(0.0, 1.55, 0.0),
                    e_pos + Vec3::new(0.0, 1.25, 0.0),
                )
            {
                setup = Some((t_pos, e_pos, -1.0));
                break 'buildings;
            }
        }
    }
    let (t_pos, e_pos, bad_sign) = setup.expect("expected valid combat-beside-wall setup");

    isolate_world(&mut world, Some(1), None);
    {
        let t = &mut world.troopers[1];
        let to_e = (e_pos - t_pos).normalize_or_zero();
        t.faction = Faction::Vanguard;
        t.class = InfantryClass::Trooper;
        t.position = t_pos;
        t.stuck_anchor = t_pos;
        t.yaw = (-to_e.x).atan2(-to_e.z);
        t.strafe_sign = bad_sign; // initially points straight into wall!
        t.decision_timer = 99.0;
        t.fire_cooldown = 99.0; // focus purely on combat strafing movement
    }
    {
        // Enemy stands at e_pos without firing
        let e = &mut world.troopers[15];
        e.alive = true;
        e.faction = Faction::Dominion;
        e.apply_class(InfantryClass::Trooper);
        e.in_ship_id = None;
        e.in_tank_id = None;
        e.cloak_timer = 0.0;
        e.position = e_pos;
        e.stuck_anchor = e_pos;
        e.decision_timer = 99.0;
        e.fire_cooldown = 99.0;
    }

    let mut ai = AiController::new(123);
    let dt = 1.0 / 60.0;
    let mut flipped = false;
    for _ in 0..90 {
        ai.tick(dt, &mut world, 150, 150, false);
        // Freeze enemy at e_pos so combat geometry stays clean
        world.troopers[15].position = e_pos;
        world.troopers[15].fire_cooldown = 99.0;
        world.troopers[1].fire_cooldown = 99.0;
        if (world.troopers[1].strafe_sign - (-bad_sign)).abs() < 0.1 {
            flipped = true;
        }
    }

    let moved_away = xz_dist(world.troopers[1].position, t_pos);
    assert!(
        flipped,
        "AI trooper strafing into a solid wall must flip strafe_sign instead of grinding"
    );
    assert!(
        moved_away >= 3.0,
        "AI trooper must smoothly strafe away into open space (moved={moved_away:.2}m)"
    );
}

#[test]
fn trooper_steers_around_steep_cliff_without_pinning() {
    let mut world = World::from_map(crate::terrain_math::MapSpec::generate(
        42,
        crate::terrain_math::MapOverrides {
            biome: Some(crate::terrain_math::BiomeId::RedCanyon),
            archetype: Some(crate::terrain_math::MapArchetype::CanyonCitadel),
            ..crate::terrain_math::MapOverrides::default()
        },
    ));
    world.arch.nav.nodes.clear();
    world.arch.nav.next_hop.clear();

    // Find a walkable foot right in front of an unwalkable steep cliff (> 46 deg)
    let min_y = world
        .map
        .liquid_level
        .map_or(f32::NEG_INFINITY, |ly| ly + 3.0);
    let mut site: Option<(Vec3, Vec3)> = None;
    'search: for ix in -14..=14 {
        for iz in -14..=14 {
            let x = (ix as f32) * 26.0;
            let z = (iz as f32) * 26.0;
            let (_, n) = world.terrain.sample(&world.map, x, z);
            if n.y >= INFANTRY_MAX_SLOPE_COS - 0.10 {
                continue;
            }
            let down = Vec3::new(n.x, 0.0, n.z).normalize_or_zero();
            if down.length_squared() < 0.5 {
                continue;
            }
            let sx = x + down.x * 10.0;
            let sz = z + down.z * 10.0;
            let (sy, sn) = world.terrain.sample(&world.map, sx, sz);
            if sy < min_y || sn.y < INFANTRY_MAX_SLOPE_COS + 0.08 {
                continue;
            }
            let start = Vec3::new(sx, world.ground_support_y(sx, sz).max(sy), sz);
            if overlaps_any_solid_capsule(&world, start, 1.85, 1.0, None, None) {
                continue;
            }
            let feel = start + Vec3::new(0.0, 0.72, 0.0);
            let tang = Vec3::new(-down.z, 0.0, down.x);
            let open_contour = [tang, -tang].iter().any(|&dir| {
                probe_ground_obstacle(&world, feel, dir, 14.0, 0.58, INFANTRY_MAX_SLOPE_COS, None)
                    .is_none()
            });
            if !open_contour {
                continue;
            }
            let goal = Vec3::new(x - down.x * 24.0, sy, z - down.z * 24.0);
            site = Some((start, goal));
            break 'search;
        }
    }
    let (start, goal) = site.expect("expected steep cliff on seed 42 battlefield");

    isolate_world(&mut world, Some(1), None);
    world.command_posts[2].position = goal;
    {
        let t = &mut world.troopers[1];
        t.position = start;
        t.stuck_anchor = start;
        t.target_cp = 2;
    }

    let mut ai = AiController::new(42);
    let dt = 1.0 / 60.0;
    let mut max_disp = 0.0f32;
    let mut window_anchor = start;
    let mut stall_ticks = 0u32;
    let mut max_stall_secs = 0.0f32;
    for _ in 0..180 {
        ai.tick(dt, &mut world, 150, 150, false);
        let p = world.troopers[1].position;
        max_disp = max_disp.max(xz_dist(p, start));
        if xz_dist(p, window_anchor) >= 1.5 {
            window_anchor = p;
            stall_ticks = 0;
        } else {
            stall_ticks += 1;
            max_stall_secs = max_stall_secs.max((stall_ticks as f32) * dt);
        }
    }
    assert!(
        max_disp >= 12.0 && max_stall_secs < 1.2,
        "AI trooper facing steep unwalkable cliff must detour along contour without pinning (max_disp={max_disp:.2}m, max_stall={max_stall_secs:.2}s)"
    );
}

#[test]
fn hover_tank_steers_around_bunker_boulder_building_and_unsticks_head_on() {
    let dt = 1.0 / 60.0;

    // 1. Wide obstacle directly between Hover Tank and its patrol lane waypoint
    let test_cases: [(Option<MeshId>, &str, f32, f32); 3] = [
        (Some(MeshId::Bunker), "Bunker", 18.0, 42.0),
        (Some(MeshId::Asteroid), "Boulder", 17.0, 40.0),
        (None, "Building", 22.0, 45.0),
    ];

    for (mesh_opt, label, s_dist, g_dist) in test_cases {
        let mut world = World::new(42);
        let site = if let Some(mesh) = mesh_opt {
            world
                .structures
                .iter()
                .filter(|p| p.blocks_movement && p.mesh == mesh)
                .find_map(|p| {
                    let c = (p.aabb.min + p.aabb.max) * 0.5;
                    find_opposite_pair(
                        &world,
                        Vec2::new(c.x, c.z),
                        s_dist,
                        g_dist,
                        3.8,
                        TANK_MAX_SLOPE_COS,
                    )
                    .map(|(s, g, d)| (s, g, d, Vec2::new(c.x, c.z)))
                })
        } else {
            world
                .arch
                .buildings
                .iter()
                .filter(|b| b.is_roofed)
                .find_map(|b| {
                    let c = (b.world_aabb.min + b.world_aabb.max) * 0.5;
                    find_opposite_pair(
                        &world,
                        Vec2::new(c.x, c.z),
                        s_dist,
                        g_dist,
                        3.8,
                        TANK_MAX_SLOPE_COS,
                    )
                    .map(|(s, g, d)| (s, g, d, Vec2::new(c.x, c.z)))
                })
        };
        let (start_g, goal_g, dir, obs_c) =
            site.unwrap_or_else(|| panic!("expected tank avoidance site for {label}"));

        isolate_world(&mut world, None, Some(0));
        // Point all 4 patrol lane waypoints straight through the far side of the obstacle
        let g2 = Vec2::new(goal_g.x, goal_g.z);
        world.map.tank_lanes[0] = [g2, g2, g2, g2];
        let start = Vec3::new(start_g.x, start_g.y + 1.45, start_g.z);
        {
            let tank = &mut world.hover_tanks[0];
            tank.pilot = PilotKind::Ai;
            tank.faction = Faction::Vanguard;
            tank.position = start;
            tank.stuck_anchor = start;
            tank.yaw = (-dir.x).atan2(-dir.z);
            tank.patrol_phase = 0.0;
        }

        let mut ai = AiController::new(42);
        let mut best_along = f32::NEG_INFINITY;
        let mut window_anchor = start;
        let mut stall_ticks = 0u32;
        let mut max_stall_secs = 0.0f32;

        for _ in 0..480 {
            ai.tick(dt, &mut world, 150, 150, false);
            let p = world.hover_tanks[0].position;
            assert!(p.x.is_finite() && p.y.is_finite() && p.z.is_finite());
            let along = (p.x - obs_c.x) * dir.x + (p.z - obs_c.y) * dir.z;
            best_along = best_along.max(along);
            if (p.xz() - g2).length() < 12.0 {
                break;
            }
            if xz_dist(p, window_anchor) >= 2.0 {
                window_anchor = p;
                stall_ticks = 0;
            } else {
                stall_ticks += 1;
                max_stall_secs = max_stall_secs.max((stall_ticks as f32) * dt);
            }
        }

        assert!(
            best_along > 8.0,
            "AI Hover Tank must steer around {label} and advance past it (best_along={best_along:.2}m)"
        );
        assert!(
            max_stall_secs < 2.5,
            "AI Hover Tank stalled for {max_stall_secs:.2}s around {label}"
        );
    }

    // 2. Head-on wedged unstick recovery: tank starts nose-first right against a Bunker wall
    let mut world = World::new(42);
    let (start_g, goal_g, dir) = world
        .structures
        .iter()
        .filter(|p| p.blocks_movement && p.mesh == MeshId::Bunker)
        .find_map(|p| {
            let c = (p.aabb.min + p.aabb.max) * 0.5;
            find_opposite_pair(
                &world,
                Vec2::new(c.x, c.z),
                11.8,
                38.0,
                3.4,
                TANK_MAX_SLOPE_COS,
            )
        })
        .expect("expected head-on bunker site");
    isolate_world(&mut world, None, Some(0));
    let g2 = Vec2::new(goal_g.x, goal_g.z);
    world.map.tank_lanes[0] = [g2, g2, g2, g2];
    let start = Vec3::new(start_g.x, start_g.y + 1.45, start_g.z);
    {
        let tank = &mut world.hover_tanks[0];
        tank.pilot = PilotKind::Ai;
        tank.faction = Faction::Vanguard;
        tank.position = start;
        tank.stuck_anchor = start;
        tank.yaw = (-dir.x).atan2(-dir.z);
    }

    let mut ai = AiController::new(99);
    let mut max_disp = 0.0f32;
    for _ in 0..360 {
        ai.tick(dt, &mut world, 150, 150, false);
        let p = world.hover_tanks[0].position;
        max_disp = max_disp.max(xz_dist(p, start));
    }
    assert!(
        max_disp >= 18.0,
        "Head-on blocked AI Hover Tank must reverse/turn and clear obstacle (max_disp={max_disp:.2}m)"
    );
}

#[test]
fn starfighter_low_altitude_terrain_and_asteroid_lookahead_works() {
    let mut world = World::new(42);
    isolate_world(&mut world, None, None);

    // Activate 1 AI starfighter diving low toward terrain + 1 heading toward an orbital asteroid
    let ai_idxs: Vec<usize> = world
        .starfighters
        .iter()
        .enumerate()
        .filter(|(_, s)| s.pilot == PilotKind::Ai)
        .map(|(i, _)| i)
        .collect();
    let f_low = ai_idxs[0];
    let f_orb = ai_idxs[1];

    let ground_y = world.terrain.height(&world.map, 0.0, 0.0);
    {
        let f = &mut world.starfighters[f_low];
        f.alive = true;
        f.position = Vec3::new(0.0, ground_y + 52.0, 0.0);
        f.rotation = Quat::looking_to(Vec3::new(0.0, -0.35, -1.0).normalize_or_zero(), Vec3::Y);
        f.speed = 140.0;
        f.velocity = f.rotation.forward() * f.speed;
        f.ai_role = FighterAiRole::GroundStrafe;
        f.decision_timer = 99.0;
    }

    let rock = world.asteroids[0].clone();
    {
        let f = &mut world.starfighters[f_orb];
        f.alive = true;
        f.position = rock.position + Vec3::new(0.0, 0.0, rock.radius + 95.0);
        f.rotation = Quat::looking_to(Vec3::NEG_Z, Vec3::Y);
        f.speed = 155.0;
        f.velocity = f.rotation.forward() * f.speed;
        f.ai_role = FighterAiRole::OrbitalDogfight;
        f.decision_timer = 99.0;
    }

    let mut ai = AiController::new(42);
    let dt = 1.0 / 60.0;
    let mut min_clearance_y = f32::INFINITY;
    let mut min_rock_margin = f32::INFINITY;
    for _ in 0..150 {
        ai.tick(dt, &mut world, 150, 150, false);
        let p_low = world.starfighters[f_low].position;
        let ty = world.terrain.height(&world.map, p_low.x, p_low.z);
        min_clearance_y = min_clearance_y.min(p_low.y - ty);

        let p_orb = world.starfighters[f_orb].position;
        min_rock_margin = min_rock_margin.min(p_orb.distance(rock.position) - rock.radius);
    }
    assert!(
        min_clearance_y >= 40.0,
        "Low-altitude AI Starfighter must pull up cleanly above terrain (min_clear={min_clearance_y:.2}m)"
    );
    assert!(
        min_rock_margin > 2.0,
        "Orbital AI Starfighter must avoid asteroids cleanly (min_margin={min_rock_margin:.2}m)"
    );
}

#[test]
fn multi_seed_live_match_stress_test_has_zero_prolonged_wall_pinning() {
    let dt = 1.0 / 60.0;
    let idle = InputState::default();

    for &seed in &[42u64, 1337, 9001] {
        let mut sim = Simulation::new(seed);
        sim.game_phase = GamePhase::Playing;

        let n_troopers = sim.world.troopers.len();
        let n_tanks = sim.world.hover_tanks.len();
        let mut trooper_anchor = vec![Vec3::ZERO; n_troopers];
        let mut trooper_stall = vec![0.0f32; n_troopers];
        let mut trooper_was_alive = vec![false; n_troopers];
        let mut tank_anchor = vec![Vec3::ZERO; n_tanks];
        let mut tank_stall = vec![0.0f32; n_tanks];
        let mut tank_was_alive = vec![false; n_tanks];

        // 25 seconds (1500 ticks) of full live combined-arms simulation per seed!
        for tick in 0..1500 {
            sim.step(dt, &idle);

            for i in 1..n_troopers {
                let t = &sim.world.troopers[i];
                if !t.alive || t.in_vehicle() {
                    trooper_was_alive[i] = false;
                    trooper_stall[i] = 0.0;
                    continue;
                }
                assert!(
                    t.position.x.is_finite()
                        && t.position.y.is_finite()
                        && t.position.z.is_finite(),
                    "seed {seed}: trooper {i} became non-finite"
                );
                // Only audit advancing troopers (not stationary CapturePost guards or LOS cover fire)
                if t.ai_state != InfantryAiState::AdvanceToObjective {
                    trooper_anchor[i] = t.position;
                    trooper_stall[i] = 0.0;
                    trooper_was_alive[i] = true;
                    continue;
                }
                if !trooper_was_alive[i] {
                    trooper_anchor[i] = t.position;
                    trooper_stall[i] = 0.0;
                    trooper_was_alive[i] = true;
                } else if xz_dist(t.position, trooper_anchor[i]) >= 2.2 {
                    trooper_anchor[i] = t.position;
                    trooper_stall[i] = 0.0;
                } else {
                    trooper_stall[i] += dt;
                    assert!(
                        trooper_stall[i] < 3.5,
                        "seed {seed} tick={tick}: AI trooper {i} pinned advancing for {:.2}s at {:?} (vel={:?}, cp={}, detour={}/{:.2})",
                        trooper_stall[i],
                        t.position,
                        t.velocity,
                        t.target_cp,
                        t.detour_side,
                        t.detour_timer
                    );
                }
            }

            for i in 0..n_tanks {
                let tank = &sim.world.hover_tanks[i];
                if !tank.alive || tank.pilot != PilotKind::Ai {
                    tank_was_alive[i] = false;
                    tank_stall[i] = 0.0;
                    continue;
                }
                assert!(
                    tank.position.x.is_finite()
                        && tank.position.y.is_finite()
                        && tank.position.z.is_finite(),
                    "seed {seed}: hover tank {i} became non-finite"
                );
                if !tank_was_alive[i] {
                    tank_anchor[i] = tank.position;
                    tank_stall[i] = 0.0;
                    tank_was_alive[i] = true;
                } else if xz_dist(tank.position, tank_anchor[i]) >= 2.5 {
                    tank_anchor[i] = tank.position;
                    tank_stall[i] = 0.0;
                } else {
                    tank_stall[i] += dt;
                    assert!(
                        tank_stall[i] < 3.5,
                        "seed {seed}: AI Hover Tank {i} pinned for {:.2}s at {:?} (detour={}/{:.2}, rev={:.2})",
                        tank_stall[i],
                        tank.position,
                        tank.detour_side,
                        tank.detour_timer,
                        tank.reverse_timer
                    );
                }
            }
        }
    }
}

#[test]
fn mixed_large_and_outdoor_live_match_stress_test_has_zero_prolonged_wall_pinning() {
    use crate::terrain_math::{BuildingDensity, MapOverrides, MapSize};

    let dt = 1.0 / 60.0;
    let idle = InputState::default();

    for &(density, size) in &[
        (BuildingDensity::Mixed, MapSize::Large),
        (BuildingDensity::Outdoor, MapSize::Medium),
    ] {
        for &seed in &[42u64, 1337] {
            let mut sim = Simulation::new_with_overrides(
                seed,
                MapOverrides {
                    building_density: Some(density),
                    map_size: Some(size),
                    ..MapOverrides::default()
                },
            );
            sim.game_phase = GamePhase::Playing;

            let n_troopers = sim.world.troopers.len();
            let n_tanks = sim.world.hover_tanks.len();
            let mut trooper_anchor = vec![Vec3::ZERO; n_troopers];
            let mut trooper_stall = vec![0.0f32; n_troopers];
            let mut trooper_was_alive = vec![false; n_troopers];
            let mut tank_anchor = vec![Vec3::ZERO; n_tanks];
            let mut tank_stall = vec![0.0f32; n_tanks];
            let mut tank_was_alive = vec![false; n_tanks];

            for tick in 0..1200 {
                sim.step(dt, &idle);

                for i in 1..n_troopers {
                    let t = &sim.world.troopers[i];
                    if !t.alive || t.in_vehicle() {
                        trooper_was_alive[i] = false;
                        trooper_stall[i] = 0.0;
                        continue;
                    }
                    if t.ai_state != InfantryAiState::AdvanceToObjective {
                        trooper_anchor[i] = t.position;
                        trooper_stall[i] = 0.0;
                        trooper_was_alive[i] = true;
                        continue;
                    }
                    if !trooper_was_alive[i] {
                        trooper_anchor[i] = t.position;
                        trooper_stall[i] = 0.0;
                        trooper_was_alive[i] = true;
                    } else if xz_dist(t.position, trooper_anchor[i]) >= 2.2 {
                        trooper_anchor[i] = t.position;
                        trooper_stall[i] = 0.0;
                    } else {
                        trooper_stall[i] += dt;
                        assert!(
                            trooper_stall[i] < 3.5,
                            "{density:?} seed {seed} tick={tick}: AI trooper {i} pinned advancing for {:.2}s at {:?} (cp={}, detour={}/{:.2})",
                            trooper_stall[i],
                            t.position,
                            t.target_cp,
                            t.detour_side,
                            t.detour_timer
                        );
                    }
                }

                for i in 0..n_tanks {
                    let tank = &sim.world.hover_tanks[i];
                    if !tank.alive || tank.pilot != PilotKind::Ai {
                        tank_was_alive[i] = false;
                        tank_stall[i] = 0.0;
                        continue;
                    }
                    if !tank_was_alive[i] {
                        tank_anchor[i] = tank.position;
                        tank_stall[i] = 0.0;
                        tank_was_alive[i] = true;
                    } else if xz_dist(tank.position, tank_anchor[i]) >= 2.5 {
                        tank_anchor[i] = tank.position;
                        tank_stall[i] = 0.0;
                    } else {
                        tank_stall[i] += dt;
                        assert!(
                            tank_stall[i] < 3.5,
                            "{density:?} seed {seed} tick={tick}: AI Hover Tank {i} pinned for {:.2}s at {:?} (detour={}/{:.2}, rev={:.2})",
                            tank_stall[i],
                            tank.position,
                            tank.detour_side,
                            tank.detour_timer,
                            tank.reverse_timer
                        );
                    }
                }
            }
        }
    }
}

/// Clears static architecture, props, landing pads, and natural obstacles so synthetic terrain
/// pit/cliff/ravine tests isolate pure terrain-hazard & pit-escape physics cleanly.
fn clear_world_obstacles(world: &mut World) {
    world.arch.buildings.clear();
    world.arch.boxes.clear();
    world.arch.nav.nodes.clear();
    world.arch.nav.next_hop.clear();
    world.arch.is_indoor_base = false;
    world.structures.clear();
    world.natural_obstacles.clear();
    world.landing_pads.clear();
}

#[test]
fn pit_rim_risk_awareness_infantry_and_hover_tank() {
    use crate::physics::probe_terrain_drop_hazard;
    use crate::terrain_math::LiquidKind;

    // 1. False-positive check: gentle 20 deg downhill ramp must NEVER trigger drop hazard!
    let mut gentle_world = World::new(42);
    clear_world_obstacles(&mut gentle_world);
    gentle_world.map.liquid_kind = LiquidKind::None;
    gentle_world.map.liquid_level = None;
    let slope_20 = 20.0f32.to_radians().tan();
    gentle_world
        .terrain
        .set_height_fn(|x, _z| 30.0 - x.max(0.0) * slope_20);
    let g_origin_inf = Vec3::new(-1.0, 30.72, 0.0);
    let g_origin_tank = Vec3::new(-2.0, 31.45, 0.0);
    assert!(
        probe_terrain_drop_hazard(
            &gentle_world,
            g_origin_inf,
            Vec3::X,
            8.0,
            0.55,
            INFANTRY_MAX_SLOPE_COS
        )
        .is_none(),
        "Gentle 20 deg downhill ramp must NOT trigger infantry drop hazard"
    );
    assert!(
        probe_terrain_drop_hazard(
            &gentle_world,
            g_origin_tank,
            Vec3::X,
            18.0,
            3.35,
            TANK_MAX_SLOPE_COS
        )
        .is_none(),
        "Gentle 20 deg downhill ramp must NOT trigger Hover Tank drop hazard"
    );

    // 2. Infantry Pit-Rim Risk Awareness: steep circular pit directly between trooper & CP
    let mut world = World::new(42);
    clear_world_obstacles(&mut world);
    world.map.liquid_kind = LiquidKind::None;
    world.map.liquid_level = None;
    // Flat plateau y=24.0 with a deep steep-walled pit at (0,0): r<=18 -> y=-6.0, wall >55 deg
    world.terrain.set_height_fn(|x, z| {
        let r = (x * x + z * z).sqrt();
        if r <= 18.0 { -6.0 } else { 24.0 }
    });

    // Verify drop hazard probe fires approaching the rim from West (-33, 0) moving East (+X)
    let rim_probe = probe_terrain_drop_hazard(
        &world,
        Vec3::new(-33.0, 24.72, 0.0),
        Vec3::X,
        8.5,
        0.55,
        INFANTRY_MAX_SLOPE_COS,
    );
    assert!(
        rim_probe.is_some(),
        "Infantry drop-hazard probe must detect steep pit lip ahead"
    );

    isolate_world(&mut world, Some(1), None);
    let start = Vec3::new(-52.0, 24.0, 0.0);
    let goal = Vec3::new(52.0, 24.0, 0.0);
    world.command_posts[2].position = goal;
    {
        let t = &mut world.troopers[1];
        t.position = start;
        t.stuck_anchor = start;
        t.target_cp = 2;
    }

    let mut ai = AiController::new(42);
    let dt = 1.0 / 60.0;
    let mut min_y = f32::INFINITY;
    let mut min_dist_to_goal = xz_dist(start, goal);
    for _ in 0..900 {
        ai.tick(dt, &mut world, 150, 150, false);
        let p = world.troopers[1].position;
        assert!(p.x.is_finite() && p.y.is_finite() && p.z.is_finite());
        min_y = min_y.min(p.y);
        min_dist_to_goal = min_dist_to_goal.min(xz_dist(p, goal));
        if min_dist_to_goal < 10.5 {
            break;
        }
    }
    assert!(
        min_y >= 18.5,
        "AI trooper must skirt around steep pit rim without sliding in (min_y={min_y:.2}m vs rim=24.0m)"
    );
    assert!(
        min_dist_to_goal < 14.0,
        "AI trooper must navigate around pit rim to reach goal CP (min_dist={min_dist_to_goal:.2}m)"
    );

    // 3. Hover Tank Pit-Rim Risk Awareness: same steep pit directly on patrol corridor
    let mut tank_world = World::new(42);
    clear_world_obstacles(&mut tank_world);
    tank_world.map.liquid_kind = LiquidKind::None;
    tank_world.map.liquid_level = None;
    tank_world.terrain.set_height_fn(|x, z| {
        let r = (x * x + z * z).sqrt();
        if r <= 18.0 { -6.0 } else { 24.0 }
    });
    isolate_world(&mut tank_world, None, Some(0));
    let g2 = Vec2::new(76.0, 0.0);
    tank_world.map.tank_lanes[0] = [g2, g2, g2, g2];
    let t_start = Vec3::new(-72.0, 25.45, 0.0);
    {
        let tank = &mut tank_world.hover_tanks[0];
        tank.pilot = PilotKind::Ai;
        tank.faction = Faction::Vanguard;
        tank.position = t_start;
        tank.stuck_anchor = t_start;
        tank.yaw = (-1.0f32).atan2(0.0);
        tank.patrol_phase = 0.0;
    }

    let mut tank_ai = AiController::new(42);
    let mut tank_min_ground_y = f32::INFINITY;
    let mut tank_max_x = t_start.x;
    for _ in 0..1080 {
        tank_ai.tick(dt, &mut tank_world, 150, 150, false);
        let p = tank_world.hover_tanks[0].position;
        assert!(p.x.is_finite() && p.y.is_finite() && p.z.is_finite());
        let gy = tank_world.terrain.height(&tank_world.map, p.x, p.z);
        tank_min_ground_y = tank_min_ground_y.min(gy);
        tank_max_x = tank_max_x.max(p.x);
        if (p.xz() - g2).length() < 16.0 {
            break;
        }
    }
    assert!(
        tank_min_ground_y >= 17.5,
        "AI Hover Tank must skirt around steep pit rim without sliding in (min_ground_y={tank_min_ground_y:.2}m)"
    );
    assert!(
        tank_max_x > 20.0,
        "AI Hover Tank must detour cleanly past the steep pit toward its goal (max_x={tank_max_x:.2}m)"
    );
}

#[test]
fn combat_strafe_rim_guard_prevents_pit_and_lava_slide_in() {
    use crate::terrain_math::LiquidKind;

    let dt = 1.0 / 60.0;

    // A. Combat strafing right beside a steep pit lip (+X drops sharply from y=24 -> y=-8)
    let mut world = World::new(42);
    clear_world_obstacles(&mut world);
    world.map.liquid_kind = LiquidKind::None;
    world.map.liquid_level = None;
    // Grid vertex x=0 is plateau y=24.0; x>=16.25 drops to y=-8.0 (~63 deg cliff starting at x=0)
    world
        .terrain
        .set_height_fn(|x, _z| if x <= 0.1 { 24.0 } else { -8.0 });

    let t_pos = Vec3::new(-2.2, 24.0, 0.0);
    let e_pos = Vec3::new(-2.2, 24.0, -34.0);
    isolate_world(&mut world, Some(1), None);
    {
        let t = &mut world.troopers[1];
        t.faction = Faction::Vanguard;
        t.class = InfantryClass::Trooper;
        t.position = t_pos;
        t.stuck_anchor = t_pos;
        t.strafe_sign = 1.0; // to_enemy=(0,0,-1) => strafe_right=(+1,0,0) => straight over +X pit lip!
        t.decision_timer = 99.0;
        t.fire_cooldown = 99.0;
    }
    {
        let e = &mut world.troopers[15];
        e.alive = true;
        e.faction = Faction::Dominion;
        e.position = e_pos;
        e.stuck_anchor = e_pos;
        e.decision_timer = 99.0;
        e.fire_cooldown = 99.0;
    }

    let mut ai = AiController::new(42);
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    for _ in 0..120 {
        ai.tick(dt, &mut world, 150, 150, false);
        world.troopers[15].position = e_pos;
        world.troopers[15].fire_cooldown = 99.0;
        world.troopers[1].fire_cooldown = 99.0;
        let p = world.troopers[1].position;
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x);
    }
    assert!(
        min_y >= 21.5 && max_x < 1.5,
        "Combat-strafing trooper beside steep pit lip must reverse/stop instead of sliding in (min_y={min_y:.2}m, max_x={max_x:.2}m)"
    );

    // B. Combat strafing right beside a molten lava rim (+X descends into lava at y=16.0)
    let mut lava_world = World::new(42);
    clear_world_obstacles(&mut lava_world);
    lava_world.map.liquid_kind = LiquidKind::Lava;
    lava_world.map.liquid_level = Some(16.0);
    lava_world
        .terrain
        .set_height_fn(|x, _z| if x <= 0.1 { 22.0 } else { 10.0 });

    let lt_pos = Vec3::new(-3.0, 22.0, 0.0);
    let le_pos = Vec3::new(-3.0, 22.0, -34.0);
    isolate_world(&mut lava_world, Some(1), None);
    let init_hp = lava_world.troopers[1].health + lava_world.troopers[1].shield;
    {
        let t = &mut lava_world.troopers[1];
        t.faction = Faction::Vanguard;
        t.class = InfantryClass::Trooper;
        t.position = lt_pos;
        t.stuck_anchor = lt_pos;
        t.strafe_sign = 1.0; // straight into lava rim (+X)!
        t.decision_timer = 99.0;
        t.fire_cooldown = 99.0;
    }
    {
        let e = &mut lava_world.troopers[15];
        e.alive = true;
        e.faction = Faction::Dominion;
        e.position = le_pos;
        e.stuck_anchor = le_pos;
        e.decision_timer = 99.0;
        e.fire_cooldown = 99.0;
    }

    let mut lava_ai = AiController::new(42);
    let mut lava_min_y = f32::INFINITY;
    for _ in 0..120 {
        lava_ai.tick(dt, &mut lava_world, 150, 150, false);
        lava_world.troopers[15].position = le_pos;
        lava_world.troopers[15].fire_cooldown = 99.0;
        lava_world.troopers[1].fire_cooldown = 99.0;
        lava_min_y = lava_min_y.min(lava_world.troopers[1].position.y);
    }
    let end_hp = lava_world.troopers[1].health + lava_world.troopers[1].shield;
    assert!(
        lava_min_y >= 19.0 && (end_hp - init_hp).abs() < 1e-3,
        "Combat-strafing trooper beside molten lava rim must avoid lava cleanly (min_y={lava_min_y:.2}m, hp={end_hp:.1}/{init_hp:.1})"
    );
}

#[test]
fn infantry_active_pit_escape_switchback_and_jet_hop() {
    use crate::terrain_math::LiquidKind;

    let dt = 1.0 / 60.0;

    // A. Enclosed 51-60 deg crater bowl on ALL 360 deg sides -> physics-legal Jet-Hop pit escape!
    let mut world = World::new(42);
    clear_world_obstacles(&mut world);
    world.map.liquid_kind = LiquidKind::None;
    world.map.liquid_level = None;
    // Grid center (0,0) is y=0.0; all surrounding vertices r>=16.0 are y=20.0 (51-60 deg walls ALL around!)
    world.terrain.set_height_fn(|x, z| {
        if x.abs() < 1.0 && z.abs() < 1.0 {
            0.0
        } else {
            20.0
        }
    });

    isolate_world(&mut world, Some(1), None);
    let pit_start = Vec3::new(0.0, 0.0, 0.0);
    let goal = Vec3::new(55.0, 20.0, 0.0);
    world.command_posts[2].position = goal;
    {
        let t = &mut world.troopers[1];
        t.class = InfantryClass::Trooper;
        t.position = pit_start;
        t.stuck_anchor = pit_start;
        t.target_cp = 2;
        t.jet_fuel = 1.0;
    }

    let mut ai = AiController::new(42);
    let mut saw_jet_active = false;
    let mut min_fuel = 1.0f32;
    let mut max_step_dist = 0.0f32;
    let mut escaped_y = 0.0f32;
    let mut min_dist_to_goal = xz_dist(pit_start, goal);
    let mut prev_pos = pit_start;

    for _ in 0..720 {
        ai.tick(dt, &mut world, 150, 150, false);
        let t = &world.troopers[1];
        let p = t.position;
        assert!(p.x.is_finite() && p.y.is_finite() && p.z.is_finite());
        max_step_dist = max_step_dist.max(p.distance(prev_pos));
        prev_pos = p;
        if t.jet_active {
            saw_jet_active = true;
        }
        min_fuel = min_fuel.min(t.jet_fuel);
        escaped_y = escaped_y.max(p.y);
        min_dist_to_goal = min_dist_to_goal.min(xz_dist(p, goal));
        if min_dist_to_goal < 11.0 && p.y >= 19.0 {
            break;
        }
    }

    assert!(
        saw_jet_active && min_fuel < 0.85,
        "Trapped AI trooper must engage physics-legal Jet-Hop (jet_active={saw_jet_active}, min_fuel={min_fuel:.2})"
    );
    assert!(
        max_step_dist < 1.5,
        "Pit escape must be 100% physics-legal with zero teleporting (max_step={max_step_dist:.2}m)"
    );
    assert!(
        escaped_y >= 19.5 && world.troopers[1].position.y >= 19.0 && min_dist_to_goal < 14.0,
        "AI trooper must physically climb out of 51+ deg pit to rim height and reach CP (escaped_y={escaped_y:.2}m, end_y={:.2}m, min_goal_dist={min_dist_to_goal:.2}m)",
        world.troopers[1].position.y
    );

    // B. Steep pit with ONE gentler walk-out ramp to the West (-X) while goal is East (+X)
    let mut ramp_world = World::new(42);
    clear_world_obstacles(&mut ramp_world);
    ramp_world.map.liquid_kind = LiquidKind::None;
    ramp_world.map.liquid_level = None;
    ramp_world.terrain.set_height_fn(|x, z| {
        if z.abs() < 12.0 && x < 1.0 && x > -55.0 {
            // Gentle ~20 deg exit ramp heading West (-X)
            clamp((-x / 48.75) * 18.0, 0.0, 18.0)
        } else {
            18.0
        }
    });
    let plan = find_pit_escape_dir(
        &ramp_world,
        Vec3::ZERO,
        Vec3::X,
        0.55,
        INFANTRY_MAX_SLOPE_COS,
        None,
        0.72,
    );
    assert!(
        plan.has_walkable_ramp && plan.dir.x < -0.5,
        "12-dir scanner must select the gentler West exit ramp over steep East wall (plan={plan:?})"
    );
}

#[test]
fn hover_tank_active_ravine_escape() {
    use crate::terrain_math::LiquidKind;

    let mut world = World::new(42);
    clear_world_obstacles(&mut world);
    world.map.liquid_kind = LiquidKind::None;
    world.map.liquid_level = None;
    // Flat ravine floor around (0,0) wide enough for a 10m x 6.5m Hover Tank (|x|<=17, |z|<=17),
    // >52 deg steep walls on North, East, South, and one gentle ~19 deg ramp heading West (-X)!
    world.terrain.set_height_fn(|x, z| {
        if z.abs() <= 17.0 && x <= 17.0 && x > -90.0 {
            if x >= -17.0 {
                0.0
            } else {
                clamp(((-x - 17.0) / 65.0) * 22.0, 0.0, 22.0)
            }
        } else {
            22.0
        }
    });

    isolate_world(&mut world, None, Some(0));
    let g2 = Vec2::new(95.0, 0.0); // Goal is East straight behind the 53 deg dead-end wall!
    world.map.tank_lanes[0] = [g2, g2, g2, g2];
    let start = Vec3::new(0.0, 1.45, 0.0);
    {
        let tank = &mut world.hover_tanks[0];
        tank.pilot = PilotKind::Ai;
        tank.faction = Faction::Vanguard;
        tank.position = start;
        tank.stuck_anchor = start;
        tank.yaw = (-1.0f32).atan2(0.0); // Facing East (+X) directly into steep ravine wall!
        tank.patrol_phase = 0.0;
    }

    let mut ai = AiController::new(42);
    let dt = 1.0 / 60.0;
    let mut max_ground_y = 0.0f32;
    let mut min_x = 0.0f32;
    let mut max_step = 0.0f32;
    let mut prev_pos = start;

    for _ in 0..960 {
        ai.tick(dt, &mut world, 150, 150, false);
        let p = world.hover_tanks[0].position;
        assert!(p.x.is_finite() && p.y.is_finite() && p.z.is_finite());
        max_step = max_step.max(p.distance(prev_pos));
        prev_pos = p;
        let gy = world.terrain.height(&world.map, p.x, p.z);
        max_ground_y = max_ground_y.max(gy);
        min_x = min_x.min(p.x);
        if max_ground_y >= 20.5 {
            break;
        }
    }

    assert!(
        max_step < 1.5,
        "Hover Tank ravine escape must be strictly physics-legal (max_step={max_step:.2}m)"
    );
    assert!(
        max_ground_y >= 19.5 && min_x <= -60.0,
        "AI Hover Tank must scan, pivot, and drive cleanly out of steep ravine via gentle ramp (max_ground_y={max_ground_y:.2}m, min_x={min_x:.2}m)"
    );
}

#[test]
fn multi_biome_rough_terrain_volcanic_and_mountain_pass_stress_test() {
    use crate::terrain_math::{BiomeId, BuildingDensity, MapArchetype, MapOverrides};
    use std::time::Instant;

    let dt = 1.0 / 60.0;
    let idle = InputState::default();

    let configs: [(&str, u64, MapOverrides); 2] = [
        (
            "VolcanicAsh Caldera",
            42,
            MapOverrides {
                biome: Some(BiomeId::VolcanicAsh),
                archetype: Some(MapArchetype::CalderaBasin),
                building_density: Some(BuildingDensity::Outdoor),
                ..MapOverrides::default()
            },
        ),
        (
            "MountainPass",
            1337,
            MapOverrides {
                archetype: Some(MapArchetype::MountainPass),
                building_density: Some(BuildingDensity::Mixed),
                ..MapOverrides::default()
            },
        ),
    ];

    for (label, seed, overrides) in configs {
        let mut sim = Simulation::new_with_overrides(seed, overrides);
        sim.game_phase = GamePhase::Playing;

        let n_troopers = sim.world.troopers.len();
        let n_tanks = sim.world.hover_tanks.len();
        let mut trooper_anchor = vec![Vec3::ZERO; n_troopers];
        let mut trooper_stall = vec![0.0f32; n_troopers];
        let mut trooper_was_alive = vec![false; n_troopers];
        let mut tank_anchor = vec![Vec3::ZERO; n_tanks];
        let mut tank_stall = vec![0.0f32; n_tanks];
        let mut tank_was_alive = vec![false; n_tanks];

        let t0 = Instant::now();
        // 25 seconds (1500 ticks) of full live 32-trooper combined-arms simulation
        for tick in 0..1500 {
            sim.step(dt, &idle);

            for i in 1..n_troopers {
                let t = &sim.world.troopers[i];
                if !t.alive || t.in_vehicle() {
                    trooper_was_alive[i] = false;
                    trooper_stall[i] = 0.0;
                    continue;
                }
                assert!(
                    t.position.x.is_finite()
                        && t.position.y.is_finite()
                        && t.position.z.is_finite(),
                    "{label}: trooper {i} became non-finite"
                );
                if t.ai_state != InfantryAiState::AdvanceToObjective {
                    trooper_anchor[i] = t.position;
                    trooper_stall[i] = 0.0;
                    trooper_was_alive[i] = true;
                    continue;
                }
                if !trooper_was_alive[i] {
                    trooper_anchor[i] = t.position;
                    trooper_stall[i] = 0.0;
                    trooper_was_alive[i] = true;
                } else if xz_dist(t.position, trooper_anchor[i]) >= 2.2 {
                    trooper_anchor[i] = t.position;
                    trooper_stall[i] = 0.0;
                } else {
                    trooper_stall[i] += dt;
                    assert!(
                        trooper_stall[i] < 3.5,
                        "{label} tick={tick}: AI trooper {i} trapped/pinned for {:.2}s at {:?} (cp={}, esc={:.2}, jet={:.2}, fuel={:.2})",
                        trooper_stall[i],
                        t.position,
                        t.target_cp,
                        t.escape_timer,
                        t.jet_hop_timer,
                        t.jet_fuel
                    );
                }
            }

            for i in 0..n_tanks {
                let tank = &sim.world.hover_tanks[i];
                if !tank.alive || tank.pilot != PilotKind::Ai {
                    tank_was_alive[i] = false;
                    tank_stall[i] = 0.0;
                    continue;
                }
                assert!(
                    tank.position.x.is_finite()
                        && tank.position.y.is_finite()
                        && tank.position.z.is_finite(),
                    "{label}: Hover Tank {i} became non-finite"
                );
                if !tank_was_alive[i] {
                    tank_anchor[i] = tank.position;
                    tank_stall[i] = 0.0;
                    tank_was_alive[i] = true;
                } else if xz_dist(tank.position, tank_anchor[i]) >= 2.5 {
                    tank_anchor[i] = tank.position;
                    tank_stall[i] = 0.0;
                } else {
                    tank_stall[i] += dt;
                    assert!(
                        tank_stall[i] < 3.5,
                        "{label} tick={tick}: AI Hover Tank {i} trapped/pinned for {:.2}s at {:?} (esc={:.2}, rev={:.2})",
                        tank_stall[i],
                        tank.position,
                        tank.escape_timer,
                        tank.reverse_timer
                    );
                }
            }
        }

        let avg_sim_ms = (t0.elapsed().as_secs_f64() * 1000.0) / 1500.0;
        #[cfg(not(debug_assertions))]
        assert!(
            avg_sim_ms < 1.0,
            "{label}: release average sim_ms={avg_sim_ms:.3}ms exceeded 1.0ms budget"
        );
        #[cfg(debug_assertions)]
        assert!(
            avg_sim_ms < 25.0,
            "{label}: debug average sim_ms={avg_sim_ms:.3}ms unexpectedly slow"
        );
    }
}
