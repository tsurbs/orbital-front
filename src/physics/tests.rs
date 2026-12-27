//! Exhaustive automated physics stress & regression test suite (PRD 020).

use crate::math::{Quat, QuatExt, Vec2, Vec3, Vec3Swizzles};
use crate::physics::{
    INFANTRY_MAX_SLOPE_COS, Obb, TANK_MAX_SLOPE_COS, TERRAIN_CELL_STEP, TERRAIN_INNER_CELLS,
    TERRAIN_INNER_HALF, cruiser_sphere_contact, hover_tank_obb, move_and_slide_infantry,
    move_and_slide_starfighter, move_and_slide_tank, overlaps_any_solid_capsule,
    raycast_camera_fraction, starfighter_impact_damage, starfighter_obbs, structure_obb,
};
use crate::procgen::terrain::build_terrain_mesh;
use crate::sim::Simulation;
use crate::sim::flight::{can_land_and_disembark, disembark_starfighter};
use crate::sim::tank::disembark_hover_tank;
use crate::terrain_math::{MapArchetype, MapOverrides};
use crate::types::{GamePhase, InputState, Key, MeshId, TelemetrySnapshot};
use crate::world::{ArchBoxKind, PilotKind, World};

/// Helper: finds a terrain spot `(x, z)` where slope is strictly steeper than `max_cos`,
/// returning `(foot_pos, uphill_dir_xz, steep_spot_xz)`.
fn find_steep_hill(world: &World, max_cos: f32) -> (Vec3, Vec2, Vec2) {
    for ix in -40..=40 {
        for iz in -40..=40 {
            let x = (ix as f32) * 24.0;
            let z = (iz as f32) * 24.0;
            let (_, n) = world.terrain.sample(&world.map, x, z);
            if n.y < max_cos - 0.08 {
                let down = Vec2::new(n.x, n.z).normalize_or_zero();
                if down.length_squared() < 0.5 {
                    continue;
                }
                let uphill = -down;
                // Step slightly downhill to find a walkable launch spot right at the base
                let mut foot_x = x;
                let mut foot_z = z;
                for step in 1..=18 {
                    let tx = x + down.x * (step as f32) * 2.5;
                    let tz = z + down.y * (step as f32) * 2.5;
                    let (_, tn) = world.terrain.sample(&world.map, tx, tz);
                    if tn.y >= max_cos + 0.06 {
                        foot_x = tx;
                        foot_z = tz;
                        break;
                    }
                }
                let fy = world.ground_support_y(foot_x, foot_z);
                if !overlaps_any_solid_capsule(
                    world,
                    Vec3::new(foot_x, fy, foot_z),
                    1.85,
                    1.2,
                    None,
                    None,
                ) {
                    return (Vec3::new(foot_x, fy, foot_z), uphill, Vec2::new(x, z));
                }
            }
        }
    }
    panic!("expected steep hill on battlefield");
}

#[test]
fn terrain_collider_matches_rendered_mesh_triangles_exactly() {
    let world = World::new(42);
    let mesh = build_terrain_mesh(&world.map);
    let stride = TERRAIN_INNER_CELLS + 1;

    // Sample across interior cells covering both lower (u+v<=1) and upper (u+v>1) triangles
    let test_uvs: [(f32, f32); 6] = [
        (0.15, 0.20),
        (0.45, 0.45),
        (0.75, 0.15),
        (0.80, 0.75),
        (0.55, 0.60),
        (0.25, 0.90),
    ];
    for &(ix, iz) in &[
        (12usize, 18usize),
        (48, 92),
        (80, 80),
        (121, 37),
        (145, 130),
    ] {
        let v00 = Vec3::from_array(mesh.vertices[iz * stride + ix].position);
        let v10 = Vec3::from_array(mesh.vertices[iz * stride + ix + 1].position);
        let v01 = Vec3::from_array(mesh.vertices[(iz + 1) * stride + ix].position);
        let v11 = Vec3::from_array(mesh.vertices[(iz + 1) * stride + ix + 1].position);

        for &(u, v) in &test_uvs {
            let x = -TERRAIN_INNER_HALF + ((ix as f32) + u) * TERRAIN_CELL_STEP;
            let z = -TERRAIN_INNER_HALF + ((iz as f32) + v) * TERRAIN_CELL_STEP;
            let (h_phys, n_phys) = world.terrain.sample(&world.map, x, z);

            let (h_tri, n_tri) = if u + v <= 1.0 {
                let h = v00.y + (v10.y - v00.y) * u + (v01.y - v00.y) * v;
                let n = (v01 - v00).cross(v10 - v00).normalize_or_zero();
                (h, n)
            } else {
                let h = v11.y + (v01.y - v11.y) * (1.0 - u) + (v10.y - v11.y) * (1.0 - v);
                let n = (v01 - v10).cross(v11 - v10).normalize_or_zero();
                (h, n)
            };

            assert!(
                (h_phys - h_tri).abs() < 1e-3,
                "rendered mesh triangle y ({h_tri}) must match TerrainCollider y ({h_phys}) at ({x},{z})"
            );
            assert!(
                n_phys.dot(n_tri) > 0.9999,
                "rendered triangle normal ({n_tri:?}) must match TerrainCollider normal ({n_phys:?})"
            );
        }
    }
}

#[test]
fn thin_slab_capsule_sat_and_starfighter_damage_curve_are_exact() {
    // Thin roof slab (thickness 0.58m at y = 4.6..5.18) hit by upright capsule from BELOW
    let roof = Obb::from_center_half(
        Vec3::new(0.0, 4.89, 0.0),
        Vec3::new(8.0, 0.29, 8.0),
        Quat::IDENTITY,
    );
    let c_below = roof
        .capsule_contact(Vec3::new(0.0, 3.25, 0.0), 1.85, 0.65)
        .expect("head penetrates roof underside");
    assert!(
        c_below.normal.y < -0.95,
        "capsule hitting thin roof from below must separate downward (-Y), got {:?}",
        c_below.normal
    );

    // Same thin roof slab hit from ABOVE (standing on roof) must push upward (+Y)
    let c_above = roof
        .capsule_contact(Vec3::new(0.0, 5.05, 0.0), 1.85, 0.65)
        .expect("feet penetrate roof top");
    assert!(
        c_above.normal.y > 0.95,
        "capsule standing on roof must separate upward (+Y), got {:?}",
        c_above.normal
    );

    // Starfighter speed-scaled scrape damage curve: zero on slow bumps, never instakill
    assert_eq!(starfighter_impact_damage(0.0), 0.0);
    assert_eq!(starfighter_impact_damage(34.9), 0.0);
    let mid = starfighter_impact_damage(120.0);
    let max = starfighter_impact_damage(380.0);
    assert!(mid > 20.0 && mid < 60.0, "moderate scrape damage = {mid}");
    assert!(
        max > mid && max <= 95.0,
        "max boost crash damage must be capped <= 95 (got {max})"
    );
}

#[test]
fn infantry_steep_hill_blocking_and_contour_sliding() {
    let mut sim = Simulation::new_with_overrides(
        42,
        MapOverrides {
            archetype: Some(MapArchetype::MountainPass),
            ..MapOverrides::default()
        },
    );
    sim.game_phase = GamePhase::Playing;
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
    }

    let (foot_pos, uphill, steep_xz) = find_steep_hill(&sim.world, INFANTRY_MAX_SLOPE_COS);
    let steep_y = sim
        .world
        .terrain
        .height(&sim.world.map, steep_xz.x, steep_xz.y);
    let uphill_yaw = (-uphill.x).atan2(-uphill.y);

    // 1. Sprint + dodge-roll straight uphill into steep cliff face
    {
        let p = sim.world.player_mut();
        p.position = foot_pos;
        p.velocity = Vec3::ZERO;
        p.yaw = uphill_yaw;
        p.legs_yaw = uphill_yaw;
        p.grounded = true;
    }

    let mut input = InputState::default();
    input.set_key(Key::W, true);
    input.set_key(Key::Shift, true);
    for tick in 0..90 {
        input.begin_frame();
        if tick == 10 || tick == 45 {
            input.keys_pressed[Key::C as usize] = true; // trigger 24.5 m/s dodge roll straight into hill!
        }
        sim.step(1.0 / 60.0, &input);
        let p = sim.world.player();
        let mesh_y = sim
            .world
            .terrain
            .height(&sim.world.map, p.position.x, p.position.z);
        assert!(
            p.position.y >= mesh_y - 0.05,
            "tick {tick}: player clipped beneath rendered hillside (y={}, mesh_y={mesh_y})",
            p.position.y
        );
    }

    let final_p = sim.world.player().position;
    let (_, final_n) = sim
        .world
        .terrain
        .sample(&sim.world.map, final_p.x, final_p.z);
    assert!(
        final_p.y < steep_y + 1.5 && final_n.y >= INFANTRY_MAX_SLOPE_COS - 0.12,
        "player must not climb straight up steep >46 deg cliff (final_y={}, steep_y={steep_y}, normal_y={})",
        final_p.y,
        final_n.y
    );

    // 2. Oblique 45 deg approach into the steep hill must slide smoothly along the contour
    let tangent = Vec2::new(-uphill.y, uphill.x);
    let oblique = (uphill + tangent).normalize_or_zero();
    let ob_yaw = (-oblique.x).atan2(-oblique.y);
    {
        let p = sim.world.player_mut();
        p.position = foot_pos;
        p.velocity = Vec3::ZERO;
        p.yaw = ob_yaw;
        p.legs_yaw = ob_yaw;
        p.grounded = true;
    }
    input.begin_frame();
    for _ in 0..45 {
        sim.step(1.0 / 60.0, &input);
    }
    let end_ob = sim.world.player().position;
    let slide_disp = (end_ob.xz() - foot_pos.xz()).dot(tangent);
    let total_slide = (end_ob.xz() - foot_pos.xz()).length();
    assert!(
        slide_disp.abs() > 1.0 && total_slide > 1.5,
        "oblique hillside approach must slide smoothly along contour (tangent={slide_disp}, total={total_slide})"
    );
}

#[test]
fn infantry_dodge_roll_never_tunnels_thin_arch_walls_or_90deg_corners_and_doorways_stay_passable() {
    let world = World::new(42);
    // Find a building with a thin vertical perimeter SolidWall (`width <= 1.2m, length >= 2.0m`)
    let (b, wall) = world
        .arch
        .buildings
        .iter()
        .find_map(|b| {
            let s = b.box_start as usize;
            let e = s + b.box_len as usize;
            world.arch.boxes[s..e]
                .iter()
                .find(|bx| {
                    bx.kind == ArchBoxKind::SolidWall
                        && bx.min.y <= 0.1
                        && bx.max.y >= 4.0
                        && (bx.max.x - bx.min.x) <= 1.2
                        && (bx.max.z - bx.min.z) >= 2.0
                })
                .map(|w| (b, *w))
        })
        .expect("building with thin vertical SolidWall");

    let to_world = |lx: f32, ly: f32, lz: f32| b.origin + b.rot.mul_vec3(Vec3::new(lx, ly, lz));
    let dir_world = |lx: f32, lz: f32| b.rot.mul_vec3(Vec3::new(lx, 0.0, lz)).normalize_or_zero();

    let mid_z = 0.5 * (wall.min.z + wall.max.z);
    let wall_mid_x = 0.5 * (wall.min.x + wall.max.x);
    let start_side = if wall_mid_x > 0.0 { 1.0f32 } else { -1.0 };
    let start_lx = if start_side > 0.0 {
        wall.max.x + 1.2
    } else {
        wall.min.x - 1.2
    };
    let mut pos = to_world(start_lx, 0.15, mid_z);
    let into_wall = dir_world(-start_side, 0.0);

    // Slam straight into the 0.8-0.9m thin wall at 24.5 m/s (peak dodge-roll speed) with worst-case dt=0.05s!
    for _ in 0..25 {
        let mv = move_and_slide_infantry(
            &world,
            pos,
            into_wall * 24.5,
            0.05,
            0.65,
            1.85,
            true,
            1150.0,
        );
        pos = mv.position;
        let local = b.inv_rot.mul_vec3(pos - b.origin);
        if start_side > 0.0 {
            assert!(
                local.x >= wall.max.x + 0.55,
                "infantry tunneled through thin wall! local.x={}, wall.max.x={}",
                local.x,
                wall.max.x
            );
        } else {
            assert!(
                local.x <= wall.min.x - 0.55,
                "infantry tunneled through thin wall! local.x={}, wall.min.x={}",
                local.x,
                wall.min.x
            );
        }
    }

    // 90-degree interior corner wedge stress test: find a Walk-In Bunker (`x in -8.1..+8.1, z in -5.9..+5.9`)
    // and slam diagonally straight into its NW 90-degree corner at 22 m/s with dt = 0.04s!
    let corner_b = world
        .arch
        .buildings
        .iter()
        .find(|bi| {
            let bs = bi.box_start as usize;
            let be = bs + bi.box_len as usize;
            let has_w = world.arch.boxes[bs..be].iter().any(|bx| {
                bx.kind == ArchBoxKind::SolidWall
                    && (bx.min.x - (-9.0)).abs() < 0.2
                    && (bx.max.x - (-8.1)).abs() < 0.2
                    && bx.min.z <= -5.5
            });
            let has_n = world.arch.boxes[bs..be].iter().any(|bx| {
                bx.kind == ArchBoxKind::SolidWall
                    && (bx.min.z - (-6.8)).abs() < 0.2
                    && (bx.max.z - (-5.9)).abs() < 0.2
                    && bx.min.x <= -8.5
            });
            has_w && has_n
        })
        .expect("walk-in bunker with 90-deg NW corner walls");
    let corner_dir = corner_b
        .rot
        .mul_vec3(Vec3::new(-1.0, 0.0, -1.0))
        .normalize_or_zero();
    let mut corner_pos = corner_b.origin + corner_b.rot.mul_vec3(Vec3::new(-6.0, 0.15, -4.0));
    for _ in 0..35 {
        let mv = move_and_slide_infantry(
            &world,
            corner_pos,
            corner_dir * 22.0,
            0.04,
            0.65,
            1.85,
            true,
            1150.0,
        );
        corner_pos = mv.position;
        let cvel = mv.velocity;
        let loc = corner_b.inv_rot.mul_vec3(corner_pos - corner_b.origin);
        assert!(
            loc.x.is_finite() && loc.z.is_finite() && cvel.x.is_finite(),
            "90-deg corner produced non-finite state"
        );
        // Must remain strictly inside the NW corner walls (`x >= -8.1 + r`, `z >= -5.9 + r`)!
        assert!(
            loc.x >= -8.1 + 0.55 && loc.z >= -5.9 + 0.55,
            "90-deg corner wedge tunneled outside NW corner! local={loc:?}"
        );
    }

    // Doorway passability test: walk cleanly through the 3.6m-4.2m doorway!
    let door_b = world
        .arch
        .buildings
        .iter()
        .find(|bi| {
            let bs = bi.box_start as usize;
            let be = bs + bi.box_len as usize;
            // Walk-in bunker rear doorway at x = 0, z = +5.9..+6.8 (clear opening x in -2.1..+2.1)
            world.arch.boxes[bs..be].iter().any(|bx| {
                bx.kind == ArchBoxKind::SolidWall
                    && (bx.min.z - 5.9).abs() < 0.15
                    && (bx.max.x - (-2.1)).abs() < 0.15
            })
        })
        .expect("walk-in bunker with rear doorway");
    let mut dpos = door_b.origin + door_b.rot.mul_vec3(Vec3::new(0.0, 0.15, 9.2));
    let ddir = door_b
        .rot
        .mul_vec3(Vec3::new(0.0, 0.0, -1.0))
        .normalize_or_zero();
    for _ in 0..45 {
        let mv = move_and_slide_infantry(
            &world,
            dpos,
            ddir * 12.0,
            1.0 / 60.0,
            0.65,
            1.85,
            true,
            1150.0,
        );
        dpos = mv.position;
    }
    let dloc = door_b.inv_rot.mul_vec3(dpos - door_b.origin);
    assert!(
        dloc.z < 4.0,
        "infantry must walk cleanly through 4.2m doorway into interior (ended at local.z={})",
        dloc.z
    );
}

#[test]
fn infantry_blocked_by_parked_starfighter_hover_tank_and_cruiser_hangar_walls() {
    let mut sim = Simulation::new(42);
    sim.game_phase = GamePhase::Playing;
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
    }

    // 1. Walk straight into a parked Starfighter on a Landing Pad -> blocked outside hull, [E] works!
    let ship_idx = sim
        .world
        .starfighters
        .iter()
        .position(|s| s.pilot == PilotKind::Parked && s.home_pad.is_some())
        .expect("parked ground starfighter");
    let ship_pos = sim.world.starfighters[ship_idx].position;
    let ship_right = sim.world.starfighters[ship_idx].rotation.right();
    let ship_right_flat = Vec3::new(ship_right.x, 0.0, ship_right.z).normalize_or_zero();
    let start_pos = ship_pos + ship_right_flat * 8.5;
    let start_y = sim.world.ground_support_y(start_pos.x, start_pos.z);
    let toward_ship = -ship_right_flat;
    let yaw = (-toward_ship.x).atan2(-toward_ship.z);
    {
        let p = sim.world.player_mut();
        p.position = Vec3::new(start_pos.x, start_y, start_pos.z);
        p.velocity = Vec3::ZERO;
        p.yaw = yaw;
        p.legs_yaw = yaw;
        p.grounded = true;
    }
    let mut fwd = InputState::default();
    fwd.set_key(Key::W, true);
    fwd.set_key(Key::Shift, true);
    for _ in 0..50 {
        sim.step(1.0 / 60.0, &fwd);
        let p = sim.world.player().position;
        for obb in &starfighter_obbs(&sim.world.starfighters[ship_idx]) {
            assert!(
                obb.capsule_contact(p, 1.85, 0.55).is_none(),
                "trooper penetrated parked Starfighter hull! player={p:?}, ship={ship_pos:?}"
            );
        }
    }
    // Boarding prompt must still work smoothly from outside the fighter hull!
    assert!(
        sim.world
            .find_boarding_candidate(
                sim.world.player().position,
                sim.world.player().aim_dir(),
                sim.world.player().faction
            )
            .is_some(),
        "[E] starfighter boarding must work cleanly from outside solid hull"
    );

    // 2. Walk straight into a parked Hover Tank -> blocked outside hull, [E] works!
    let tank_idx = sim
        .world
        .hover_tanks
        .iter()
        .position(|t| t.pilot == PilotKind::Parked)
        .expect("parked hover tank");
    let tank_pos = sim.world.hover_tanks[tank_idx].position;
    let (ts, tc) = sim.world.hover_tanks[tank_idx].yaw.sin_cos();
    let tright = Vec3::new(tc, 0.0, -ts);
    let tstart = tank_pos + tright * 7.5;
    let tstart_y = sim.world.ground_support_y(tstart.x, tstart.z);
    let to_tank = -tright;
    let tyaw = (-to_tank.x).atan2(-to_tank.z);
    {
        let p = sim.world.player_mut();
        p.position = Vec3::new(tstart.x, tstart_y, tstart.z);
        p.velocity = Vec3::ZERO;
        p.yaw = tyaw;
        p.legs_yaw = tyaw;
        p.grounded = true;
    }
    for _ in 0..50 {
        sim.step(1.0 / 60.0, &fwd);
        let p = sim.world.player().position;
        assert!(
            hover_tank_obb(&sim.world.hover_tanks[tank_idx])
                .capsule_contact(p, 1.85, 0.55)
                .is_none(),
            "trooper penetrated Hover Tank hull! player={p:?}, tank={tank_pos:?}"
        );
    }
    assert!(
        sim.world
            .find_tank_boarding_candidate(sim.world.player().position, sim.world.player().faction)
            .is_some(),
        "[E] tank boarding must work cleanly from outside solid Hover Tank hull"
    );

    // 3. Cruiser Hangar Deck: walk into forward/aft bulkheads and Port/Starboard containment field!
    let cruiser = sim.world.capital_ships[0].clone();
    let deck_y = cruiser.hangar_deck_local_y;
    for &(dir_local, check_label) in &[
        (Vec3::new(0.0, 0.0, -1.0), "forward bulkhead"),
        (Vec3::new(0.0, 0.0, 1.0), "aft bulkhead"),
        (Vec3::new(1.0, 0.0, 0.0), "starboard containment"),
        (Vec3::new(-1.0, 0.0, 0.0), "port containment"),
    ] {
        let mut hpos = cruiser.local_to_world(Vec3::new(-12.0, deck_y, 22.0));
        let wdir = cruiser.rotation.mul_vec3(dir_local).normalize_or_zero();
        for _ in 0..160 {
            let mv = move_and_slide_infantry(
                &sim.world,
                hpos,
                wdir * 18.0,
                1.0 / 60.0,
                0.65,
                1.85,
                true,
                1150.0,
            );
            hpos = mv.position;
        }
        let loc = cruiser.world_to_local(hpos);
        assert!(
            loc.x.abs() <= 42.0 && loc.z >= -22.2 && loc.z <= 66.2 && (loc.y - deck_y).abs() < 0.3,
            "trooper escaped Cruiser hangar via {check_label}! local={loc:?}"
        );
    }
}

#[test]
fn safe_disembark_never_traps_player_inside_walls_cliffs_or_hangar_bulkheads() {
    let mut sim = Simulation::new(42);
    sim.game_phase = GamePhase::Playing;

    // 1. Disembark Hover Tank parked flush against a Bunker wall
    let tank_idx = sim
        .world
        .hover_tanks
        .iter()
        .position(|t| t.pilot == PilotKind::Parked)
        .unwrap();
    let bunker = sim
        .world
        .structures
        .iter()
        .find(|s| s.mesh == MeshId::Bunker && s.blocks_movement)
        .unwrap()
        .clone();
    let right_v = bunker.rotation.mul_vec3(Vec3::X);
    let tight_pos = bunker.position + right_v * 11.4;
    let gy = sim.world.ground_support_y(tight_pos.x, tight_pos.z);
    let tank_id = sim.world.hover_tanks[tank_idx].id;
    {
        let t = &mut sim.world.hover_tanks[tank_idx];
        t.pilot = PilotKind::Player;
        t.position = Vec3::new(tight_pos.x, gy + 1.45, tight_pos.z);
        t.yaw = (-right_v.z).atan2(right_v.x);
    }
    sim.world.player_mut().in_tank_id = Some(tank_id);
    let mut sounds = Vec::new();
    assert!(disembark_hover_tank(&mut sim.world, tank_id, &mut sounds));
    let exit_p = sim.world.player().position;
    assert!(
        !overlaps_any_solid_capsule(&sim.world, exit_p, 1.85, 0.60, None, None),
        "tank disembark exit point must be completely clear of tank & bunker walls! pos={exit_p:?}"
    );

    // 2. Disembark Starfighter parked tight in the corner of VCS RESOLUTE's hangar
    let ship_idx = sim
        .world
        .starfighters
        .iter()
        .position(|s| s.home_cruiser == Some(0))
        .unwrap();
    let ship_id = sim.world.starfighters[ship_idx].id;
    let cruiser = sim.world.capital_ships[0].clone();
    {
        let s = &mut sim.world.starfighters[ship_idx];
        s.pilot = PilotKind::Player;
        s.position =
            cruiser.local_to_world(Vec3::new(34.0, cruiser.hangar_deck_local_y + 2.4, 56.0));
        s.rotation = cruiser.rotation;
        s.speed = 0.0;
    }
    sim.world.player_mut().in_ship_id = Some(ship_id);
    assert!(disembark_starfighter(
        &mut sim.world,
        ship_id,
        Some(0),
        &mut sounds
    ));
    let hexit = sim.world.player().position;
    assert!(
        cruiser.is_in_hangar(hexit),
        "hangar disembark must stay inside Cruiser hangar bay! pos={hexit:?}"
    );
    assert!(
        !overlaps_any_solid_capsule(&sim.world, hexit, 1.85, 0.60, None, None),
        "hangar disembark exit point must not penetrate fighter or hangar bulkheads! pos={hexit:?}"
    );
}

#[test]
fn boosted_hover_tank_42ms_never_tunnels_walls_boulders_hills_tanks_or_parked_fighters() {
    let mut world = World::new(42);

    // 1. Boosted 42 m/s Hover Tank into thin ArchBox wall (worst-case dt = 0.05s)
    let (b, wall) = world
        .arch
        .buildings
        .iter()
        .find_map(|bi| {
            let s = bi.box_start as usize;
            let e = s + bi.box_len as usize;
            world.arch.boxes[s..e]
                .iter()
                .find(|bx| {
                    bx.kind == ArchBoxKind::SolidWall
                        && bx.min.y <= 0.1
                        && bx.max.y >= 4.0
                        && (bx.max.x - bx.min.x) <= 1.2
                        && (bx.max.z - bx.min.z) >= 2.0
                })
                .map(|w| (bi.clone(), *w))
        })
        .expect("building with thin vertical SolidWall");
    let wall_mid_x = 0.5 * (wall.min.x + wall.max.x);
    let side = if wall_mid_x > 0.0 { 1.0f32 } else { -1.0 };
    let start_lx = if side > 0.0 {
        wall.max.x + 6.5
    } else {
        wall.min.x - 6.5
    };
    let mut tpos = b.origin
        + b.rot
            .mul_vec3(Vec3::new(start_lx, 1.45, 0.5 * (wall.min.z + wall.max.z)));
    tpos.y = world.ground_support_y(tpos.x, tpos.z) + 1.45;
    let into = b
        .rot
        .mul_vec3(Vec3::new(-side, 0.0, 0.0))
        .normalize_or_zero();
    let yaw = (-into.x).atan2(-into.z);

    for _ in 0..30 {
        let mv = move_and_slide_tank(&mut world, 0, tpos, into * 42.0, yaw, 0.05, 1120.0);
        tpos = mv.position;
        let loc = b.inv_rot.mul_vec3(tpos - b.origin);
        if side > 0.0 {
            assert!(
                loc.x >= wall.max.x + 2.4,
                "42 m/s boosted Hover Tank tunneled thin building wall! loc.x={}, wall.max.x={}",
                loc.x,
                wall.max.x
            );
        } else {
            assert!(
                loc.x <= wall.min.x - 2.4,
                "42 m/s boosted Hover Tank tunneled thin building wall! loc.x={}, wall.min.x={}",
                loc.x,
                wall.min.x
            );
        }
    }

    // 2. Boosted 42 m/s Hover Tank into ground Boulder -> blocked outside boulder OBB!
    let boulder = world
        .structures
        .iter()
        .find(|p| p.mesh == MeshId::Asteroid && p.blocks_movement)
        .expect("ground boulder")
        .clone();
    let bob = structure_obb(&boulder);
    let mut bpos = Vec3::new(
        boulder.position.x,
        world.ground_support_y(boulder.position.x, boulder.position.z + 14.0) + 1.45,
        boulder.position.z + 14.0,
    );
    for _ in 0..30 {
        let mv = move_and_slide_tank(
            &mut world,
            0,
            bpos,
            Vec3::new(0.0, 0.0, -42.0),
            0.0,
            0.03,
            1120.0,
        );
        bpos = mv.position;
        assert!(
            bob.sphere_contact(bpos + Vec3::new(0.0, 1.35, 0.0), 2.8)
                .is_none(),
            "42 m/s Hover Tank penetrated boulder! pos={bpos:?}, boulder={:?}",
            boulder.position
        );
    }

    // 3. Boosted 42 m/s Hover Tank into parked Starfighter -> never passes through fighter!
    let sf_idx = world
        .starfighters
        .iter()
        .position(|s| s.pilot == PilotKind::Parked && s.home_pad.is_some())
        .unwrap();
    let sf_pos = world.starfighters[sf_idx].position;
    let sf_right = world.starfighters[sf_idx].rotation.right();
    let sf_right_f = Vec3::new(sf_right.x, 0.0, sf_right.z).normalize_or_zero();
    let mut spos = sf_pos + sf_right_f * 13.0;
    spos.y = world.ground_support_y(spos.x, spos.z) + 1.45;
    let to_sf = -sf_right_f;
    let syaw = (-to_sf.x).atan2(-to_sf.z);
    for _ in 0..30 {
        let mv = move_and_slide_tank(&mut world, 0, spos, to_sf * 42.0, syaw, 0.03, 1120.0);
        spos = mv.position;
        for obb in &starfighter_obbs(&world.starfighters[sf_idx]) {
            assert!(
                obb.sphere_contact(spos + Vec3::new(0.0, 1.35, 0.0), 2.75)
                    .is_none(),
                "42 m/s Hover Tank drove through parked Starfighter! tank={spos:?}, ship={sf_pos:?}"
            );
        }
    }

    // 4. Symmetric Hover Tank vs Hover Tank collision -> separation & momentum transfer, zero overlap!
    let cp2 = world.command_posts[2].position;
    let gy = world.ground_support_y(cp2.x, cp2.z);
    world.hover_tanks[0].position = Vec3::new(cp2.x, gy + 1.45, cp2.z + 12.0);
    world.hover_tanks[0].yaw = 0.0;
    world.hover_tanks[0].velocity = Vec3::new(0.0, 0.0, -35.0);
    world.hover_tanks[0].pilot = PilotKind::Ai;
    world.hover_tanks[1].position = Vec3::new(cp2.x, gy + 1.45, cp2.z);
    world.hover_tanks[1].yaw = 0.0;
    world.hover_tanks[1].velocity = Vec3::ZERO;
    world.hover_tanks[1].pilot = PilotKind::Ai;
    let mut hit_other = false;
    for _ in 0..25 {
        let p0 = world.hover_tanks[0].position;
        let v0 = world.hover_tanks[0].velocity;
        let mv = move_and_slide_tank(&mut world, 0, p0, v0, 0.0, 1.0 / 60.0, 1120.0);
        world.hover_tanks[0].position = mv.position;
        world.hover_tanks[0].velocity = mv.velocity;
        if mv.hit_wall {
            hit_other = true;
        }
    }
    assert!(
        hit_other,
        "ramming tank must register collision with opposing Hover Tank"
    );
    assert!(
        world.hover_tanks[0]
            .position
            .distance(world.hover_tanks[1].position)
            >= 7.0,
        "Hover Tanks must remain cleanly separated (dist={})",
        world.hover_tanks[0]
            .position
            .distance(world.hover_tanks[1].position)
    );
    assert!(
        world.hover_tanks[1].velocity.z < -2.0,
        "symmetric impulse must transfer momentum to impacted Hover Tank (v1={:?})",
        world.hover_tanks[1].velocity
    );

    // 5. Hover Tank driven into steep (>38 deg) hill stays above rendered terrain & slides!
    let (foot, uphill, _) = find_steep_hill(&world, TANK_MAX_SLOPE_COS);
    let hyaw = (-uphill.x).atan2(-uphill.y);
    let mut hpos = Vec3::new(foot.x, foot.y + 1.45, foot.z);
    for _ in 0..40 {
        let mv = move_and_slide_tank(
            &mut world,
            0,
            hpos,
            Vec3::new(uphill.x, 0.0, uphill.y) * 42.0,
            hyaw,
            1.0 / 60.0,
            1120.0,
        );
        hpos = mv.position;
        let ty = world.terrain.height(&world.map, hpos.x, hpos.z);
        assert!(
            hpos.y >= ty + 1.2,
            "Hover Tank hull clipped into steep hill! y={}, terrain_y={ty}",
            hpos.y
        );
    }
}

#[test]
fn boosted_starfighter_380ms_deflects_off_hills_towers_asteroids_ships_cruiser_and_flies_into_open_hangar()
 {
    let mut world = World::new(42);
    let ship_idx = 0usize;
    world.starfighters[ship_idx].pilot = PilotKind::Player;

    // 1. Boosted 380 m/s Starfighter diving into a terrain mountain -> deflected above terrain!
    let mut pos = Vec3::new(
        220.0,
        world.terrain.height(&world.map, 220.0, 220.0) + 45.0,
        220.0,
    );
    let dive_dir = Vec3::new(0.4, -0.85, 0.33).normalize();
    let rot = Quat::looking_to(dive_dir, Vec3::Y);
    let mut vel = dive_dir * 380.0;
    let mut deflected = false;
    for _ in 0..20 {
        let mv = move_and_slide_starfighter(
            &mut world,
            ship_idx,
            pos,
            vel,
            rot,
            1.0 / 60.0,
            2600.0,
            5500.0,
        );
        pos = mv.position;
        vel = mv.velocity;
        if mv.hit_wall {
            deflected = true;
        }
        let ty = world.terrain.height(&world.map, pos.x, pos.z);
        assert!(
            pos.y >= ty + 2.0,
            "380 m/s Starfighter clipped into terrain! y={}, ty={ty}",
            pos.y
        );
    }
    assert!(
        deflected,
        "diving 380 m/s Starfighter must deflect off terrain"
    );

    // 2. Boosted 380 m/s Starfighter straight into a Command Tower -> deflected, never tunnels!
    let tower = world
        .structures
        .iter()
        .find(|s| s.mesh == MeshId::Tower && s.blocks_movement)
        .expect("command tower")
        .clone();
    let tobb = structure_obb(&tower);
    let mut tpos = tower.position + Vec3::new(0.0, 12.0, 32.0);
    let mut tvel = Vec3::new(0.0, 0.0, -380.0);
    let mut hit_tower = false;
    for _ in 0..12 {
        let mv = move_and_slide_starfighter(
            &mut world,
            ship_idx,
            tpos,
            tvel,
            Quat::IDENTITY,
            1.0 / 60.0,
            2600.0,
            5500.0,
        );
        tpos = mv.position;
        tvel = mv.velocity;
        if mv.hit_wall {
            hit_tower = true;
        }
        assert!(
            tobb.sphere_contact(tpos, 2.5).is_none(),
            "380 m/s Starfighter penetrated Command Tower! pos={tpos:?}, tower={:?}",
            tower.position
        );
    }
    assert!(
        hit_tower,
        "Starfighter must collide solidly with Command Tower"
    );

    // 3. Boosted 380 m/s Starfighter straight into an Orbital Asteroid -> deflected outside rock!
    let rock = world.asteroids[0].clone();
    let mut apos = rock.position + Vec3::new(0.0, 0.0, rock.radius + 35.0);
    let mut avel = Vec3::new(0.0, 0.0, -380.0);
    let mut hit_rock = false;
    for _ in 0..15 {
        let mv = move_and_slide_starfighter(
            &mut world,
            ship_idx,
            apos,
            avel,
            Quat::IDENTITY,
            1.0 / 60.0,
            2600.0,
            5500.0,
        );
        apos = mv.position;
        avel = mv.velocity;
        if mv.hit_wall {
            hit_rock = true;
        }
        assert!(
            apos.distance(rock.position) >= rock.radius * 0.90,
            "380 m/s Starfighter penetrated orbital asteroid! dist={}, r={}",
            apos.distance(rock.position),
            rock.radius
        );
    }
    assert!(
        hit_rock,
        "Starfighter must deflect off solid orbital asteroid"
    );

    // 4. Boosted 380 m/s Starfighter straight into Capital Cruiser solid outer bow hull -> deflected!
    let cruiser = world.capital_ships[0].clone();
    let mut cpos = cruiser.local_to_world(Vec3::new(0.0, 5.0, -245.0));
    let into_bow = cruiser.rotation.mul_vec3(Vec3::Z).normalize();
    let mut cvel = into_bow * 380.0;
    let mut hit_cruiser = false;
    for _ in 0..15 {
        let mv = move_and_slide_starfighter(
            &mut world,
            ship_idx,
            cpos,
            cvel,
            cruiser.rotation,
            1.0 / 60.0,
            2600.0,
            5500.0,
        );
        cpos = mv.position;
        cvel = mv.velocity;
        if mv.hit_wall {
            hit_cruiser = true;
        }
        assert!(
            cruiser_sphere_contact(&cruiser, cpos, 2.0).is_none(),
            "380 m/s Starfighter clipped inside Capital Cruiser solid bow hull! local={:?}",
            cruiser.world_to_local(cpos)
        );
    }
    assert!(
        hit_cruiser,
        "Starfighter must deflect off solid Capital Cruiser bow hull"
    );

    // 5. Fly cleanly INTO the open Capital Cruiser Hangar Bay from Port (-X) and land on its deck!
    // Move parked hangar ship aside so test fighter has the centerline pad clear
    for s in &mut world.starfighters {
        if s.home_cruiser == Some(0) {
            s.position =
                cruiser.local_to_world(Vec3::new(26.0, cruiser.hangar_deck_local_y + 2.4, 48.0));
        }
    }
    let mut hpos = cruiser.local_to_world(Vec3::new(-85.0, -4.0, 22.0));
    let into_hangar = cruiser.rotation.mul_vec3(Vec3::X).normalize();
    let hrot = Quat::looking_to(into_hangar, Vec3::Y);
    for _ in 0..75 {
        let mv = move_and_slide_starfighter(
            &mut world,
            ship_idx,
            hpos,
            into_hangar * 68.0,
            hrot,
            1.0 / 60.0,
            2600.0,
            5500.0,
        );
        hpos = mv.position;
        assert!(
            !mv.hit_wall,
            "open Cruiser hangar mouth must be 100% unobstructed for Starfighter entry! local={:?}",
            cruiser.world_to_local(hpos)
        );
    }
    let hloc = cruiser.world_to_local(hpos);
    assert!(
        cruiser.is_in_hangar(hpos) && hloc.x.abs() < 12.0,
        "Starfighter must fly cleanly into open Capital Cruiser hangar center! local={hloc:?}"
    );
    // Descend gently onto hangar deck -> zero crash damage & landable!
    let mut max_touchdown_dmg = 0.0f32;
    for _ in 0..45 {
        let mv = move_and_slide_starfighter(
            &mut world,
            ship_idx,
            hpos,
            Vec3::new(0.0, -18.0, 0.0),
            hrot,
            1.0 / 60.0,
            2600.0,
            5500.0,
        );
        hpos = mv.position;
        max_touchdown_dmg = max_touchdown_dmg.max(starfighter_impact_damage(mv.max_impact_speed));
    }
    assert_eq!(
        max_touchdown_dmg, 0.0,
        "gentle hangar landing must deal 0 scrape damage"
    );
    world.starfighters[ship_idx].position = hpos;
    world.starfighters[ship_idx].speed = 5.0;
    let (can_land, hangar_ci) = can_land_and_disembark(&world, &world.starfighters[ship_idx]);
    assert!(
        can_land && hangar_ci == Some(0),
        "Starfighter landed on hangar deck must report landable in Cruiser 0 (can_land={can_land}, ci={hangar_ci:?})"
    );
}

#[test]
fn third_person_camera_stays_above_hills_and_outside_walls_and_cruiser_hulls() {
    let mut sim = Simulation::new_with_overrides(
        42,
        MapOverrides {
            archetype: Some(MapArchetype::MountainPass),
            ..MapOverrides::default()
        },
    );
    sim.game_phase = GamePhase::Playing;

    // 1. Camera raycast pointing straight INTO a steep hillside pulls back above terrain!
    let (foot, uphill, _) = find_steep_hill(&sim.world, INFANTRY_MAX_SLOPE_COS);
    let pivot = foot + Vec3::new(0.0, 1.62, 0.0);
    let into_hill_eye = pivot + Vec3::new(uphill.x, -0.15, uphill.y) * 10.0;
    let frac = raycast_camera_fraction(&sim.world, pivot, into_hill_eye);
    let clamped_eye = pivot.lerp(into_hill_eye, frac);
    let mesh_y = sim
        .world
        .terrain
        .height(&sim.world.map, clamped_eye.x, clamped_eye.z);
    assert!(
        clamped_eye.y >= mesh_y + 0.30,
        "3P camera must stay cleanly above rendered hill surface (eye.y={}, mesh_y={mesh_y}, frac={frac})",
        clamped_eye.y
    );

    // 2. Camera raycast inside Capital Cruiser hangar pointing through solid aft bulkhead (x = 18m)
    //    pulls cleanly inside, while center doorway (x = 0m) opens smoothly into Aft Reactor Corridor!
    let cruiser = sim.world.capital_ships[0].clone();
    let hpivot = cruiser.local_to_world(Vec3::new(18.0, cruiser.hangar_deck_local_y + 1.62, 63.0));
    let through_aft =
        cruiser.local_to_world(Vec3::new(18.0, cruiser.hangar_deck_local_y + 2.2, 72.0));
    let hfrac = raycast_camera_fraction(&sim.world, hpivot, through_aft);
    let heye = hpivot.lerp(through_aft, hfrac);
    let hloc = cruiser.world_to_local(heye);
    assert!(
        hfrac < 0.7 && hloc.z < 66.0,
        "hangar 3P camera must pull inside solid aft bulkhead (frac={hfrac}, local_z={})",
        hloc.z
    );
    let dpivot = cruiser.local_to_world(Vec3::new(0.0, cruiser.hangar_deck_local_y + 1.62, 63.0));
    let through_door =
        cruiser.local_to_world(Vec3::new(0.0, cruiser.hangar_deck_local_y + 2.2, 72.0));
    let dfrac = raycast_camera_fraction(&sim.world, dpivot, through_door);
    assert!(
        dfrac > 0.99,
        "center aft hangar doorway must allow unobstructed 3P camera sightline into Aft Corridor (dfrac={dfrac})"
    );

    // 3. Live Starfighter 3P snapshot right near Cruiser stern hull never clips inside Cruiser hull!
    let ship_idx = 0usize;
    let ship_id = sim.world.starfighters[ship_idx].id;
    {
        let s = &mut sim.world.starfighters[ship_idx];
        s.pilot = PilotKind::Player;
        // Position right in front of stern hull looking away so chase camera wants to push into stern!
        s.position = cruiser.local_to_world(Vec3::new(0.0, 0.0, 216.0));
        s.rotation = Quat::looking_to(cruiser.rotation.mul_vec3(Vec3::Z), Vec3::Y);
        s.speed = 60.0;
    }
    sim.world.player_mut().in_ship_id = Some(ship_id);
    sim.step(1.0 / 60.0, &InputState::default());
    let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
    assert!(
        cruiser_sphere_contact(&cruiser, snap.camera_eye, 0.1).is_none(),
        "Starfighter 3P camera must not clip inside Capital Cruiser hull! local={:?}",
        cruiser.world_to_local(snap.camera_eye)
    );
}

#[test]
fn starfighter_vs_starfighter_380ms_and_ai_hover_tank_solid_collisions() {
    let mut sim = Simulation::new(42);
    sim.game_phase = GamePhase::Playing;

    // 1. Starfighter vs Starfighter at 380 m/s -> deflected & separated (never flies through!)
    let target_idx = 1usize;
    let target_pos = Vec3::new(0.0, 3400.0, 0.0);
    sim.world.starfighters[target_idx].alive = true;
    sim.world.starfighters[target_idx].pilot = PilotKind::Ai;
    sim.world.starfighters[target_idx].position = target_pos;
    sim.world.starfighters[target_idx].velocity = Vec3::ZERO;
    sim.world.starfighters[target_idx].rotation = Quat::IDENTITY;

    let mut pos = Vec3::new(0.0, 3400.0, 38.0);
    let mut vel = Vec3::new(0.0, 0.0, -380.0);
    let mut hit_other = false;
    for _ in 0..12 {
        let mv = move_and_slide_starfighter(
            &mut sim.world,
            0,
            pos,
            vel,
            Quat::IDENTITY,
            1.0 / 60.0,
            2600.0,
            5500.0,
        );
        pos = mv.position;
        vel = mv.velocity;
        if mv.hit_wall {
            hit_other = true;
        }
        assert!(
            pos.distance(sim.world.starfighters[target_idx].position) >= 3.5,
            "380 m/s Starfighter clipped straight through another Starfighter!"
        );
    }
    assert!(
        hit_other && sim.world.starfighters[target_idx].velocity.z < -20.0,
        "Starfighter collision must deflect and impart momentum (hit={hit_other}, v_other={:?})",
        sim.world.starfighters[target_idx].velocity
    );

    // 2. AI Hover Tank driven straight toward a solid Bunker -> blocked outside Bunker OBB!
    let ai_tank_idx = sim
        .world
        .hover_tanks
        .iter()
        .position(|t| t.pilot == PilotKind::Ai)
        .expect("ai hover tank");
    let bunker = sim
        .world
        .structures
        .iter()
        .find(|s| s.mesh == MeshId::Bunker && s.blocks_movement)
        .expect("solid bunker")
        .clone();
    let bob = structure_obb(&bunker);
    let approach = bunker.position + Vec3::new(0.0, 0.0, 12.0);
    let gy = sim.world.ground_support_y(approach.x, approach.z);
    {
        let t = &mut sim.world.hover_tanks[ai_tank_idx];
        t.position = Vec3::new(approach.x, gy + 1.45, approach.z);
        t.velocity = Vec3::ZERO;
        t.yaw = 0.0;
    }
    // Point the AI tank's patrol lane directly through the bunker center!
    let lane_idx =
        usize::from(sim.world.hover_tanks[ai_tank_idx].faction != crate::types::Faction::Vanguard);
    let behind = Vec2::new(bunker.position.x, bunker.position.z - 40.0);
    sim.world.map.tank_lanes[lane_idx] = [behind, behind, behind, behind];
    for _ in 0..45 {
        sim.step(1.0 / 60.0, &InputState::default());
        let tp = sim.world.hover_tanks[ai_tank_idx].position;
        assert!(
            bob.sphere_contact(tp + Vec3::new(0.0, 1.35, 0.0), 2.8)
                .is_none(),
            "AI Hover Tank drove through solid Bunker! pos={tp:?}, bunker={:?}",
            bunker.position
        );
    }
}

#[test]
fn ai_infantry_gravity_prevents_floating_off_steep_hills_and_elevated_ledges() {
    let mut sim = Simulation::new_with_overrides(
        42,
        MapOverrides {
            archetype: Some(MapArchetype::MountainPass),
            ..MapOverrides::default()
        },
    );
    sim.game_phase = GamePhase::Playing;

    // 1. Place an AI trooper 4.5m above walkable ground (e.g. stepping off an elevated collider/ledge)
    let cp2 = sim.world.command_posts[2].position;
    let gy = sim.world.ground_support_y(cp2.x + 8.0, cp2.z);
    {
        let ai_t = &mut sim.world.troopers[1];
        ai_t.alive = true;
        ai_t.position = Vec3::new(cp2.x + 8.0, gy + 4.5, cp2.z);
        ai_t.velocity = Vec3::ZERO;
        ai_t.grounded = false;
    }
    for _ in 0..60 {
        sim.step(1.0 / 60.0, &InputState::default());
    }
    let landed = &sim.world.troopers[1];
    let final_gy = sim
        .world
        .ground_support_y(landed.position.x, landed.position.z);
    assert!(
        landed.grounded && (landed.position.y - final_gy).abs() < 0.25,
        "AI trooper must fall under gravity and land cleanly on ground (y={}, ground={final_gy}, grounded={})",
        landed.position.y,
        landed.grounded
    );

    // 2. Place AI trooper on a steep (>46 deg) slope crest and step -> never floats in mid-air!
    let (_, _, steep_xz) = find_steep_hill(&sim.world, INFANTRY_MAX_SLOPE_COS);
    let sy = sim
        .world
        .terrain
        .height(&sim.world.map, steep_xz.x, steep_xz.y);
    {
        let ai_t = &mut sim.world.troopers[2];
        ai_t.alive = true;
        ai_t.position = Vec3::new(steep_xz.x, sy + 2.5, steep_xz.y);
        ai_t.velocity = Vec3::ZERO;
        ai_t.grounded = true;
    }
    for _ in 0..90 {
        sim.step(1.0 / 60.0, &InputState::default());
    }
    let after = &sim.world.troopers[2];
    let after_gy = sim
        .world
        .ground_support_y(after.position.x, after.position.z);
    assert!(
        after.position.y <= after_gy + 0.45,
        "AI trooper descending steep hill must never float in mid-air (y={}, ground={after_gy})",
        after.position.y
    );
}

#[test]
fn cruiser_hangar_parked_starfighter_launches_straight_out_open_bay_with_zero_hits() {
    let mut sim = Simulation::new(42);
    sim.game_phase = GamePhase::Playing;
    // Disable enemy AI fighters/cruiser fire so only hangar collision geometry is tested
    for s in &mut sim.world.starfighters {
        if s.pilot == PilotKind::Ai {
            s.alive = false;
        }
    }

    let cruiser = sim.world.capital_ships[0].clone();
    let ship_idx = sim
        .world
        .starfighters
        .iter()
        .position(|s| s.home_cruiser == Some(0) && s.pilot == PilotKind::Parked)
        .expect("parked VCS RESOLUTE hangar starfighter");

    // Verify the parked hangar fighter faces straight out the open Starboard (+X) hangar bay!
    let ship_fwd_local = cruiser
        .rotation
        .conjugate()
        .mul_vec3(sim.world.starfighters[ship_idx].rotation.forward());
    assert!(
        ship_fwd_local.x > 0.98 && ship_fwd_local.z.abs() < 0.1,
        "parked hangar fighter must face straight out open Starboard (+X) exit, got local fwd={ship_fwd_local:?}"
    );

    // Spawn player beside the hangar fighter, board with [E], and launch straight ahead (W + Shift)!
    {
        let p = sim.world.player_mut();
        p.position = cruiser.local_to_world(Vec3::new(-10.5, cruiser.hangar_deck_local_y, 26.0));
        p.velocity = Vec3::ZERO;
        p.grounded = true;
        p.on_cruiser_hangar = Some(0);
    }
    let mut board_in = InputState::default();
    board_in.keys_pressed[Key::E as usize] = true;
    sim.step(1.0 / 60.0, &board_in);
    let ship_id = sim.world.starfighters[ship_idx].id;
    assert_eq!(
        sim.world.player().in_ship_id,
        Some(ship_id),
        "player must board VCS RESOLUTE parked hangar Starfighter via [E]"
    );

    let init_hp = sim.world.starfighters[ship_idx].health;
    let init_sh = sim.world.starfighters[ship_idx].shield;
    let mut launch_in = InputState::default();
    launch_in.set_key(Key::W, true);
    launch_in.set_key(Key::Shift, true);
    for _ in 0..90 {
        sim.step(1.0 / 60.0, &launch_in);
    }

    let s = &sim.world.starfighters[ship_idx];
    let loc = cruiser.world_to_local(s.position);
    assert!(
        loc.x > 60.0,
        "launching straight ahead from VCS RESOLUTE hangar must exit cleanly past Starboard mouth (local={loc:?})"
    );
    assert_eq!(
        (s.health, s.shield),
        (init_hp, init_sh),
        "clean hangar takeoff must suffer zero collision scrape damage"
    );
}

#[test]
fn sustained_combined_arms_physics_stress_zero_nan_inf() {
    for &seed in &[42u64, 77, 1337] {
        let mut sim = Simulation::new(seed);
        sim.game_phase = GamePhase::Playing;
        let mut input = InputState::default();
        input.set_key(Key::W, true);
        input.set_key(Key::Shift, true);

        for tick in 0..120 {
            input.begin_frame();
            if tick % 30 == 5 {
                input.keys_pressed[Key::C as usize] = true;
            }
            if tick % 40 == 20 {
                input.keys_pressed[Key::Space as usize] = true;
            }
            input.set_key(Key::D, (tick / 25) % 2 == 0);
            sim.step(1.0 / 60.0, &input);
        }

        for t in &sim.world.troopers {
            assert!(
                t.position.x.is_finite()
                    && t.position.y.is_finite()
                    && t.position.z.is_finite()
                    && t.velocity.x.is_finite()
                    && t.velocity.y.is_finite()
                    && t.velocity.z.is_finite(),
                "seed {seed}: non-finite trooper state pos={:?} vel={:?}",
                t.position,
                t.velocity
            );
        }
        for tank in &sim.world.hover_tanks {
            assert!(
                tank.position.x.is_finite()
                    && tank.position.y.is_finite()
                    && tank.position.z.is_finite()
                    && tank.velocity.x.is_finite()
                    && tank.velocity.z.is_finite(),
                "seed {seed}: non-finite tank state pos={:?} vel={:?}",
                tank.position,
                tank.velocity
            );
        }
        for s in &sim.world.starfighters {
            assert!(
                s.position.x.is_finite()
                    && s.position.y.is_finite()
                    && s.position.z.is_finite()
                    && s.velocity.x.is_finite()
                    && s.velocity.y.is_finite()
                    && s.velocity.z.is_finite(),
                "seed {seed}: non-finite starfighter state pos={:?} vel={:?}",
                s.position,
                s.velocity
            );
        }
    }
}

#[test]
fn cruiser_interior_walkthrough_reaches_all_four_cores_on_both_ships() {
    let world = World::new(42);
    // Walk seamlessly from Hangar Bay -> Fore Doorway -> Shield Core -> Turret Core -> Bridge Core
    // -> back through Hangar -> Aft Doorway -> Engine Reactor Core on BOTH cruisers!
    let waypoints: &[[f32; 3]] = &[
        [0.0, -15.5, -10.0],   // Hangar fore staging
        [0.0, -15.5, -26.0],   // Through Fore Hangar Doorway (z = -22)
        [0.0, -15.5, -55.0],   // Fore Corridor central junction
        [-17.5, -15.5, -55.0], // Port Fore Chamber (right beside Shield Generator Core!)
        [0.0, -15.5, -55.0],   // Back to Fore Corridor
        [17.5, -15.5, -55.0],  // Starboard Fore Chamber (right beside Turret Mainframe Core!)
        [0.0, -15.5, -55.0],   // Back to Fore Corridor
        [0.0, -15.5, -92.0],   // Forward Command Vault (right beside Bridge Core!)
        [0.0, -15.5, -55.0],   // Return down Fore Corridor
        [0.0, -15.5, -10.0],   // Re-enter Hangar Bay
        [14.0, -15.5, 22.0],   // Clear parked fighter on starboard hangar deck
        [0.0, -15.5, 58.0],    // Approach Aft Hangar Doorway
        [0.0, -15.5, 76.0],    // Through Aft Hangar Doorway (z = +66) into Aft Corridor
        [0.0, -15.5, 104.0],   // Stern Engine Reactor Bay (right beside Engine Core!)
    ];

    for ci in 0..world.capital_ships.len() {
        let ship = &world.capital_ships[ci];
        let deck_y = ship.position.y + ship.hangar_deck_local_y;
        let mut pos = ship.local_to_world(Vec3::from_array(waypoints[0]));
        let mut grounded = true;

        for (wi, &wp_local) in waypoints.iter().enumerate().skip(1) {
            let target = ship.local_to_world(Vec3::from_array(wp_local));
            for _ in 0..240 {
                let delta = target - pos;
                let flat = Vec3::new(delta.x, 0.0, delta.z);
                if flat.length() < 1.2 {
                    break;
                }
                let dir = flat.normalize_or_zero();
                let vel = Vec3::new(dir.x * 13.0, -4.0, dir.z * 13.0);
                let mv = move_and_slide_infantry(
                    &world,
                    pos,
                    vel,
                    1.0 / 60.0,
                    0.65,
                    1.85,
                    grounded,
                    1150.0,
                );
                pos = mv.position;
                grounded = mv.grounded;
                assert_eq!(
                    mv.on_cruiser_hangar,
                    Some(ci),
                    "{}: lost cruiser deck grounding walking to waypoint {wi} (local={:?})",
                    ship.name,
                    ship.world_to_local(pos)
                );
                assert!(
                    (pos.y - deck_y).abs() < 0.15,
                    "{}: fell off deck at waypoint {wi} (y={}, deck_y={deck_y})",
                    ship.name,
                    pos.y
                );
                assert!(
                    ship.is_in_interior(pos),
                    "{}: clipped outside interior at waypoint {wi} (local={:?})",
                    ship.name,
                    ship.world_to_local(pos)
                );
            }
            let dist_rem = Vec3::new(target.x - pos.x, 0.0, target.z - pos.z).length();
            assert!(
                dist_rem < 1.8,
                "{}: failed to reach waypoint {wi} ({wp_local:?}), stuck at local={:?} (rem={dist_rem:.2}m)",
                ship.name,
                ship.world_to_local(pos)
            );
        }
    }
}

#[test]
fn cruiser_interior_wall_ceiling_core_3p_camera_and_starfighter_hull_invariants() {
    let mut world = World::new(42);
    let ship = world.capital_ships[1].clone();
    let deck_y = ship.position.y + ship.hangar_deck_local_y;

    // 1. Interior wall containment: running hard into corridor, chamber, vault, stern walls & core housing
    type WallProbe<'a> = ([f32; 3], [f32; 3], fn(Vec3) -> bool, &'a str);
    let wall_tests: [WallProbe<'_>; 5] = [
        (
            [0.0, -15.5, -40.0],
            [18.0, 0.0, 0.0],
            |l| l.x <= 10.0,
            "fore corridor starboard wall",
        ),
        (
            [-28.0, -15.5, -55.0],
            [-18.0, 0.0, 0.0],
            |l| l.x >= -32.0,
            "port shield chamber outer wall",
        ),
        (
            [0.0, -15.5, -108.0],
            [0.0, 0.0, -18.0],
            |l| l.z >= -112.0,
            "bridge vault back wall",
        ),
        (
            [0.0, -15.5, 128.0],
            [0.0, 0.0, 18.0],
            |l| l.z <= 132.0,
            "stern engine bay back wall",
        ),
        (
            [-17.0, -15.5, -55.0],
            [-18.0, 0.0, 0.0],
            |l| l.x >= -20.6,
            "shield core solid pylon housing",
        ),
    ];
    for &(start_l, vel_l, pred, label) in &wall_tests {
        let mut pos = ship.local_to_world(Vec3::from_array(start_l));
        let vel = ship.rotation.mul_vec3(Vec3::from_array(vel_l));
        let mut hit = false;
        for _ in 0..45 {
            let mv =
                move_and_slide_infantry(&world, pos, vel, 1.0 / 60.0, 0.65, 1.85, true, 1150.0);
            pos = mv.position;
            hit |= mv.hit_wall;
            let loc = ship.world_to_local(pos);
            assert!(
                pred(loc),
                "{label}: trooper clipped through solid interior barrier (local={loc:?})"
            );
        }
        assert!(hit, "{label}: expected solid interior wall contact");
    }

    // 2. Interior ceiling containment: jumping/jetpacking straight upward hits y = -7.5 ceiling cleanly
    let mut pos = ship.local_to_world(Vec3::new(0.0, -15.5, -42.0));
    let mut hit_ceil = false;
    for _ in 0..40 {
        let mv = move_and_slide_infantry(
            &world,
            pos,
            Vec3::new(0.0, 18.0, 0.0),
            1.0 / 60.0,
            0.65,
            1.85,
            false,
            1150.0,
        );
        pos = mv.position;
        hit_ceil |= mv.hit_ceiling;
        let loc = ship.world_to_local(pos);
        assert!(
            loc.y + 1.80 <= -7.40 && pos.y >= deck_y - 0.05,
            "trooper clipped above interior ceiling (local_y={})",
            loc.y
        );
    }
    assert!(hit_ceil, "expected interior ceiling contact at y = -7.5");

    // 3. 3P camera raycast stays inside interior corridor walls & below ceiling
    let pivot = ship.local_to_world(Vec3::new(0.0, -13.9, -45.0));
    let out_wall = ship.local_to_world(Vec3::new(15.0, -13.5, -45.0));
    let frac_w = raycast_camera_fraction(&world, pivot, out_wall);
    let cam_w = ship.world_to_local(pivot.lerp(out_wall, frac_w));
    assert!(
        frac_w < 0.8 && cam_w.x < 10.0,
        "3P camera must pull inside corridor wall (frac={frac_w}, local_x={})",
        cam_w.x
    );
    let out_ceil = ship.local_to_world(Vec3::new(0.0, -3.0, -45.0));
    let frac_c = raycast_camera_fraction(&world, pivot, out_ceil);
    let cam_c = ship.world_to_local(pivot.lerp(out_ceil, frac_c));
    assert!(
        frac_c < 0.8 && cam_c.y < -7.5,
        "3P camera must pull below interior ceiling (frac={frac_c}, local_y={})",
        cam_c.y
    );

    // 4. Starfighter exterior hull & infantry doorways STAY SOLID for Starfighters, while Hangar stays OPEN!
    let sf_idx = 0usize;
    let sf_start = ship.local_to_world(Vec3::new(0.0, -12.0, -14.0));
    let sf_vel = ship.rotation.mul_vec3(Vec3::new(0.0, 0.0, -90.0));
    let mv_sf = move_and_slide_starfighter(
        &mut world,
        sf_idx,
        sf_start,
        sf_vel,
        ship.rotation,
        0.18,
        1400.0,
        4200.0,
    );
    let sf_loc = ship.world_to_local(mv_sf.position);
    assert!(
        mv_sf.hit_wall && sf_loc.z > -22.0,
        "Starfighters must stay blocked from entering narrow Fore infantry doorway (local={sf_loc:?})"
    );
    // Starfighter flying across Hangar Bay along +X exits freely with zero hits
    let hb_start = ship.local_to_world(Vec3::new(-18.0, -8.0, 22.0));
    let hb_vel = ship.rotation.mul_vec3(Vec3::new(120.0, 0.0, 0.0));
    let mv_hb = move_and_slide_starfighter(
        &mut world,
        sf_idx,
        hb_start,
        hb_vel,
        ship.rotation,
        0.65,
        1400.0,
        4200.0,
    );
    assert!(
        !mv_hb.hit_wall && ship.world_to_local(mv_hb.position).x > 50.0,
        "Starfighter Hangar Bay must remain 100% open & flyable! hit={}, local={:?}",
        mv_hb.hit_wall,
        ship.world_to_local(mv_hb.position)
    );
}
