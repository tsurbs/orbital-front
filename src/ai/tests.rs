//! Exhaustive AI wall avoidance, doorway navigation, Hover Tank steering,
//! Starfighter lookahead, and multi-seed anti-wall-pinning stress tests (PRD 022).

use super::*;
use crate::math::{Vec2, Vec3};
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
    let mut world = World::new(42);
    let b = world
        .arch
        .buildings
        .iter()
        .find(|b| b.is_roofed)
        .expect("roofed building")
        .clone();
    let b_center = (b.world_aabb.min + b.world_aabb.max) * 0.5;
    let half_r = ((b.world_aabb.max.x - b.world_aabb.min.x) * 0.5)
        .max((b.world_aabb.max.z - b.world_aabb.min.z) * 0.5);

    // Find a spot 1.4m outside the building wall with an enemy visible parallel to the wall
    let mut setup: Option<(Vec3, Vec3, f32)> = None;
    for k in 0..16 {
        let a = (k as f32) * (TAU / 16.0);
        let out_dir = Vec3::new(a.cos(), 0.0, a.sin());
        // Walk outward from building edge until clear, then place trooper right beside the wall
        let mut edge_dist = half_r;
        let mut found_pos = None;
        while edge_dist < half_r + 8.0 {
            let cx = b_center.x + out_dir.x * edge_dist;
            let cz = b_center.z + out_dir.z * edge_dist;
            let p = Vec3::new(cx, world.ground_support_y(cx, cz), cz);
            if !overlaps_any_solid_capsule(&world, p, 1.85, 0.9, None, None) {
                // Confirm the wall is immediately behind (-out_dir) within 2.0m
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
        // Place enemy 34m away along wall tangent so strafe_right = -out_dir (STRAIGHT INTO WALL!)
        let to_enemy = Vec3::new(out_dir.z, 0.0, -out_dir.x);
        // Check: strafe_right = (-to_enemy.z, 0, to_enemy.x) = (out_dir.x, 0, out_dir.z) = +out_dir,
        // so strafe_sign = -1.0 drives straight into -out_dir (the wall)!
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
            break;
        }
    }
    let (t_pos, e_pos, bad_sign) = setup.expect("expected valid combat-beside-wall setup");

    isolate_world(&mut world, Some(1), None);
    {
        let t = &mut world.troopers[1];
        t.faction = Faction::Vanguard;
        t.class = InfantryClass::Trooper;
        t.position = t_pos;
        t.stuck_anchor = t_pos;
        t.strafe_sign = bad_sign; // initially points straight into wall!
        t.decision_timer = 99.0;
        t.fire_cooldown = 99.0; // focus purely on combat strafing movement
    }
    {
        // Enemy stands at e_pos without firing
        let e = &mut world.troopers[15];
        e.alive = true;
        e.faction = Faction::Dominion;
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
    let mut world = World::new(42);
    world.arch.nav.nodes.clear();
    world.arch.nav.next_hop.clear();

    // Find a walkable foot right in front of an unwalkable steep cliff (> 46 deg)
    let mut site: Option<(Vec3, Vec3)> = None;
    'search: for ix in -36..=36 {
        for iz in -36..=36 {
            let x = (ix as f32) * 26.0;
            let z = (iz as f32) * 26.0;
            let (_, n) = world.terrain.sample(&world.map, x, z);
            if n.y >= INFANTRY_MAX_SLOPE_COS - 0.10 {
                continue;
            }
            let down = Vec3::new(n.x, 0.0, n.z).normalize_or_zero();
            if down.length_sq() < 0.5 {
                continue;
            }
            let sx = x + down.x * 10.0;
            let sz = z + down.z * 10.0;
            let (sy, sn) = world.terrain.sample(&world.map, sx, sz);
            if sn.y < INFANTRY_MAX_SLOPE_COS + 0.08 {
                continue;
            }
            let start = Vec3::new(sx, world.ground_support_y(sx, sz).max(sy), sz);
            if overlaps_any_solid_capsule(&world, start, 1.85, 1.0, None, None) {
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
        f.rotation = Quat::looking_to(Vec3::new(0.0, -0.35, -1.0).normalize_or_zero(), Vec3::UP);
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
        f.rotation = Quat::looking_to(Vec3::NEG_Z, Vec3::UP);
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
