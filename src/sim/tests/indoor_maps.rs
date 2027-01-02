use super::helpers::*;

#[test]
fn indoor_ceiling_clamps_jump_and_3p_camera_spring_arm_pulls_inside_room() {
    let mut sim = make_sim(42);
    sim.first_person = false;
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
        t.respawn_timer = 999.0;
    }

    // Put player inside a roofed building with low 4.5m ceiling
    let b = sim
        .world
        .arch
        .buildings
        .iter()
        .find(|b| {
            b.is_roofed
                && sim
                    .world
                    .arch
                    .ceiling_limit_y(b.origin + Vec3::new(0.0, 0.2, 0.0), 0.65)
                    .is_some_and(|cy| cy - b.origin.y < 5.0)
        })
        .expect("roofed room")
        .clone();
    let floor_y = sim.world.ground_support_y(b.origin.x, b.origin.z);
    let inside = Vec3::new(b.origin.x, floor_y, b.origin.z);
    let ceil_y = sim.world.ceiling_limit_y(inside, 0.65).unwrap();
    {
        let p = sim.world.player_mut();
        p.position = inside;
        p.velocity = Vec3::ZERO;
        p.grounded = true;
        p.pitch = -0.35; // look slightly downward so 3P chase arm wants to rise toward ceiling
    }

    // Hold Space (jump + jetpack) indoors -> head height must never clip through ceiling!
    for _ in 0..40 {
        press_key(&mut sim, Key::Space);
        let py = sim.world.player().position.y;
        assert!(
            py + 1.80 <= ceil_y + 0.05,
            "player head (y+1.8={}) must stay clamped beneath indoor ceiling ({ceil_y})",
            py + 1.80
        );
    }

    // Verify 3P camera spring-arm pulls cleanly inside the room without crossing solid walls/roofs
    let p = sim.world.player();
    let pivot = p.eye_pos() + p.right_horizontal() * 0.22;
    let snap = build_snap(&sim);
    let frac = sim.world.raycast_camera_fraction(pivot, snap.camera_eye);
    assert!(
        frac > 0.92,
        "3P spring-arm camera inside room must remain unobstructed from pivot (frac={frac})"
    );
    assert!(
        snap.camera_eye.y <= ceil_y + 0.05,
        "3P camera eye (y={}) must not clip above indoor ceiling ({ceil_y})",
        snap.camera_eye.y
    );
}

#[test]
fn ai_infantry_navigates_indoor_doorways_and_corners() {
    let mut sim = make_sim(42);
    // Silence enemies so AI trooper focuses purely on advancing via NavGraph toward CP 2
    for t in sim.world.troopers.iter_mut() {
        if t.faction != Faction::Vanguard || t.is_player {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
    }
    disable_tanks(&mut sim);
    disable_ships(&mut sim, false);

    // Place Vanguard trooper #1 inside a roofed building near CP 0 or mid-lane and target CP 2
    let cp2 = sim.world.command_posts[2].position;
    let b = sim
        .world
        .arch
        .buildings
        .iter()
        .find(|b| b.is_roofed && b.origin.distance(cp2) > 90.0)
        .expect("non-CP2 roofed building")
        .clone();
    let start = Vec3::new(
        b.origin.x,
        sim.world.ground_support_y(b.origin.x, b.origin.z),
        b.origin.z,
    );
    {
        let ai = &mut sim.world.troopers[1];
        ai.alive = true;
        ai.position = start;
        ai.target_cp = 2;
        ai.decision_timer = 10.0;
        ai.patrol_offset = Vec3::ZERO;
    }
    step_idle(&mut sim, 180);
    let end = sim.world.troopers[1].position;
    let moved = (end.xz() - start.xz()).length();
    assert!(
        moved >= 10.0,
        "AI trooper starting inside a building must navigate out through doorways (moved={moved:.2}m)"
    );
}

#[test]
fn unified_density_and_map_size_title_keys_d_s_l_m_cycle_live_and_update_hud_and_caps() {
    use crate::terrain_math::{BuildingDensity, MapSize};

    let mut sim = Simulation::new(42);
    assert_eq!(sim.game_phase, GamePhase::Title);
    assert_eq!(sim.world.map.building_density, BuildingDensity::Mixed);
    assert_eq!(sim.world.map.map_size, MapSize::Medium);

    let snap0 = build_snap(&sim);
    assert_eq!(snap0.hud.density_label, "MIXED");
    assert_eq!(snap0.hud.map_size_label, "MEDIUM");

    // Pressing [D] on Title screen cycles Mixed -> Indoor -> Outdoor -> Mixed live!
    let expected_cycle = [
        BuildingDensity::Indoor,
        BuildingDensity::Outdoor,
        BuildingDensity::Mixed,
    ];
    let mut prev_rev = sim.map_generation_rev;
    for expected in expected_cycle {
        let input = key_input(Key::D);
        sim.step(1.0 / 60.0, &input);

        assert_eq!(sim.game_phase, GamePhase::Title);
        assert_eq!(sim.world.map.building_density, expected);
        assert_eq!(sim.world.arch.is_indoor_base, expected.is_indoor());
        assert!(
            sim.map_generation_rev > prev_rev,
            "Title [D] must bump map_generation_rev for {expected:?}"
        );
        prev_rev = sim.map_generation_rev;

        let snap = build_snap(&sim);
        assert_eq!(snap.hud.density_label, expected.label());
        assert_eq!(snap.hud.is_indoor_base, expected.is_indoor());

        // Render snapshot stays cleanly within Metal instance caps and has zero NaN
        assert!(
            snap.opaque.len() <= 3500,
            "{expected:?} opaque instance count {} too high",
            snap.opaque.len()
        );
        assert!(
            snap.opaque.iter().all(|inst| inst.model.is_finite()),
            "{expected:?} snapshot emitted non-finite matrix"
        );

        // HUD builds cleanly on Title screen across all 3 unified modes
        let mut quads = Vec::new();
        crate::render::hud::build_hud_quads(
            &snap.hud,
            snap.camera_eye,
            1280.0,
            720.0,
            snap.time,
            &mut quads,
        );
        assert!(!quads.is_empty());

        // Player, all AI troopers, and all Hover Tanks spawn clear of architectural walls!
        for (idx, t) in sim.world.troopers.iter().enumerate() {
            assert!(
                !sim.world.arch.overlaps_solid(t.position, 0.55, 1.8),
                "{expected:?} trooper {idx} spawned inside architectural wall at {:?}",
                t.position
            );
        }
        for (idx, tank) in sim.world.hover_tanks.iter().enumerate() {
            let ground = Vec3::new(
                tank.position.x,
                sim.world.ground_support_y(tank.position.x, tank.position.z),
                tank.position.z,
            );
            assert!(
                !sim.world.arch.overlaps_solid(ground, 3.6, 3.2),
                "{expected:?} hover tank {idx} spawned inside architectural wall at {:?}",
                tank.position
            );
        }
    }

    // Pressing [S] on Title screen cycles Medium -> Large -> Small -> Medium live!
    for expected_sz in [MapSize::Large, MapSize::Small, MapSize::Medium] {
        let input = key_input(Key::S);
        sim.step(1.0 / 60.0, &input);
        assert_eq!(sim.world.map.map_size, expected_sz);
        let snap = build_snap(&sim);
        assert_eq!(snap.hud.map_size_label, expected_sz.label());
    }

    // Pressing [L] while in Mixed cleanly enters Indoor mode, and pressing [L] again cycles layout!
    assert!(!sim.world.map.is_indoor());
    press_key(&mut sim, Key::L);
    assert!(sim.world.map.is_indoor());
    let layout0 = sim.world.map.indoor_layout;
    press_key(&mut sim, Key::L);
    assert!(sim.world.map.is_indoor());
    assert_eq!(sim.world.map.indoor_layout, layout0.next());

    // Pressing [M] while in Indoor mode exits cleanly into Mixed outdoor terrain!
    press_key(&mut sim, Key::M);
    assert_eq!(sim.world.map.building_density, BuildingDensity::Mixed);
    assert!(!sim.world.arch.is_indoor_base);
}

#[test]
fn indoor_base_title_cycling_reroll_and_biome_retheme() {
    use crate::terrain_math::{BiomeId, BuildingDensity, MapArchetype};

    let mut sim = Simulation::new_with_overrides(
        42,
        MapOverrides {
            archetype: Some(MapArchetype::CanyonCitadel),
            building_density: Some(BuildingDensity::Mixed),
            ..MapOverrides::default()
        },
    );
    assert_eq!(sim.game_phase, GamePhase::Title);

    // Press [D] to switch Mixed -> Indoor live!
    let mut inp = InputState::default();
    tap_key(&mut sim, &mut inp, Key::D);
    assert!(sim.world.map.is_indoor());
    assert!(sim.world.arch.is_indoor_base);

    // Title camera sits inside the generated hero chamber
    let snap = build_snap(&sim);
    assert_eq!(snap.hud.archetype_label, "INDOOR BASE");
    assert_eq!(snap.hud.density_label, "INDOOR");
    assert!(
        sim.world.arch.is_indoors(snap.camera_eye),
        "IndoorBase Title camera must be inside hero chamber, got {:?}",
        snap.camera_eye
    );

    // [N] live-generates a brand-new seeded procedural indoor base floorplan while staying Indoor
    let prev_seed = sim.world.seed;
    inp.begin_frame();
    inp.set_key(Key::N, true);
    sim.step(1.0 / 60.0, &inp);
    assert_ne!(sim.world.seed, prev_seed);
    assert!(sim.world.map.is_indoor());
    assert!(sim.world.arch.is_indoor_base);

    // [B] live-rethemes across all 5 facility interior palettes while staying in Indoor mode
    let mut seen = [false; 5];
    for _ in 0..BiomeId::ALL.len() {
        seen[sim.world.map.biome as usize] = true;
        inp.begin_frame();
        inp.set_key(Key::N, false);
        tap_key(&mut sim, &mut inp, Key::B);
        assert!(sim.world.map.is_indoor());
    }
    assert!(
        seen.iter().all(|&v| v),
        "[B] must cycle all 5 biomes in Indoor mode"
    );
}

#[test]
fn indoor_base_timed_blast_doors_timing_physics_ballistics_and_anti_crush() {
    use crate::terrain_math::BuildingDensity;
    use crate::world::BlastDoorState;

    let mut sim = Simulation::new_with_overrides(
        42,
        MapOverrides {
            building_density: Some(BuildingDensity::Indoor),
            ..MapOverrides::default()
        },
    );
    assert!(
        !sim.world.arch.blast_doors.is_empty(),
        "IndoorBase must contain motorized BlastDoors"
    );

    // Move all AI troopers far away from door 0 so we test door 0 cleanly in isolation
    let door0 = sim.world.arch.blast_doors[0];
    let normal = if door0.axis_x { Vec3::Z } else { Vec3::X };
    let side_a = door0.center - normal * 2.4 + Vec3::new(0.0, 0.12, 0.0);
    let side_b = door0.center + normal * 2.4 + Vec3::new(0.0, 0.12, 0.0);
    let far_pos = door0.center + Vec3::new(0.0, 0.12, 0.0) - normal * 22.0;

    for t in sim.world.troopers.iter_mut() {
        t.position = far_pos;
        t.alive = false;
        t.respawn_timer = 999.0;
    }
    sim.world.arch.blast_doors[0].open_frac = 0.0;
    sim.world.arch.blast_doors[0].state = BlastDoorState::Closed;

    // 1. While Closed: blocks movement, blocks LOS, and blocks blaster projectiles!
    assert_eq!(sim.world.arch.blast_doors[0].state, BlastDoorState::Closed);
    assert!(
        sim.world
            .arch
            .overlaps_solid(door0.center + Vec3::new(0.0, 0.12, 0.0), 0.65, 1.85)
    );
    assert!(
        !sim.world.has_line_of_sight(
            side_a + Vec3::new(0.0, 1.5, 0.0),
            side_b + Vec3::new(0.0, 1.5, 0.0)
        ),
        "closed BlastDoor must block line of sight"
    );
    assert!(
        sim.world
            .raycast_solid_hit(
                side_a + Vec3::new(0.0, 1.5, 0.0),
                side_b + Vec3::new(0.0, 1.5, 0.0)
            )
            .is_some(),
        "closed BlastDoor must block blaster shots & grenades"
    );

    // 2. Trigger opening by bringing player within trigger radius (~4m) -> NOT instant!
    sim.world.player_mut().alive = true;
    sim.world.player_mut().position = door0.center - normal * 4.0 + Vec3::new(0.0, 0.12, 0.0);
    for _ in 0..24 {
        // 0.40 s (< 1.1 s): visibly opening, still < 0.72 so still solid!
        step_idle(&mut sim, 1);
    }
    let mid_door = sim.world.arch.blast_doors[0];
    assert_eq!(mid_door.state, BlastDoorState::Opening);
    assert!(
        mid_door.open_frac > 0.25 && mid_door.open_frac < 0.65,
        "BlastDoor must open smoothly over ~1.1s (not instant!), got {}",
        mid_door.open_frac
    );
    assert!(
        !mid_door.is_passable()
            && sim
                .world
                .raycast_solid_hit(
                    side_a + Vec3::new(0.0, 1.5, 0.0),
                    side_b + Vec3::new(0.0, 1.5, 0.0)
                )
                .is_some(),
        "partially open BlastDoor (<0.72) must still block shots"
    );

    // 3. After another 0.85 s (total 1.25 s > 1.1 s): fully Open -> clear passage & LOS!
    step_idle(&mut sim, 52);
    let open_door = sim.world.arch.blast_doors[0];
    assert_eq!(open_door.state, BlastDoorState::Open);
    assert!(open_door.is_passable());
    assert!(
        !sim.world
            .arch
            .overlaps_solid(door0.center + Vec3::new(0.0, 0.12, 0.0), 0.65, 1.85),
        "open BlastDoor must allow unobstructed infantry passage"
    );
    assert!(
        sim.world.has_line_of_sight(
            side_a + Vec3::new(0.0, 1.5, 0.0),
            side_b + Vec3::new(0.0, 1.5, 0.0)
        ),
        "open BlastDoor must allow clear LOS & fire"
    );

    // 4. Move away -> after hold timer (~3.5s) transitions to Closing; re-entering reverses!
    sim.world.player_mut().position = far_pos;
    for _ in 0..240 {
        // 4.0 s -> past 3.5 s hold timer, into Closing
        step_idle(&mut sim, 1);
    }
    assert_eq!(
        sim.world.arch.blast_doors[0].state,
        BlastDoorState::Closing,
        "unattended open BlastDoor must begin closing after hold timer"
    );
    // Re-enter doorway threshold while Closing -> anti-crush reverses immediately to Opening!
    sim.world.player_mut().position = door0.center + Vec3::new(0.0, 0.12, 0.0);
    step_idle(&mut sim, 1);
    assert_eq!(
        sim.world.arch.blast_doors[0].state,
        BlastDoorState::Opening,
        "trooper entering closing BlastDoor must immediately reverse it to Opening"
    );
}

#[test]
fn indoor_base_hangar_starfighter_launch_land_magcon_and_hull_solidity() {
    use crate::terrain_math::BuildingDensity;

    let mut sim = make_sim_ovr(
        42,
        MapOverrides {
            building_density: Some(BuildingDensity::Indoor),
            ..MapOverrides::default()
        },
    );

    let bay = sim.world.arch.hangar_bays[0].expect("Vanguard Launch Hangar Bay");
    let ship_idx = sim
        .world
        .starfighters
        .iter()
        .position(|s| s.home_indoor_bay == Some(0))
        .expect("parked Starfighter inside Vanguard Hangar Bay");

    // 1. Infantry on foot CANNOT walk out through the glowing Mag-Con Launch Bay Mouth!
    let p_mouth = Vec3::new(
        bay.mouth_center.x,
        bay.min.y + 0.12,
        bay.mouth_center.z + 2.0,
    );
    let mv_foot = crate::physics::move_and_slide_infantry(
        &sim.world,
        p_mouth,
        Vec3::new(0.0, 0.0, -14.0),
        0.5,
        0.65,
        1.85,
        true,
        1150.0,
    );
    assert!(
        mv_foot.position.z >= bay.mouth_center.z,
        "Mag-Con HangarShield must keep infantry on foot inside the hangar (z={})",
        mv_foot.position.z
    );

    // 2. Exterior roof & outer wall of the indoor base are solid against flying Starfighters!
    let roof_probe = Vec3::new(
        bay.mouth_center.x,
        bay.max.y + 1.5,
        (bay.min.z + bay.max.z) * 0.5,
    );
    assert!(
        crate::physics::world_colliders::arch_sphere_deepest_contact(
            &sim.world, roof_probe, 3.8, true,
        )
        .is_some(),
        "exterior base roof must collide solidly with flying Starfighters"
    );

    // 3. Board the parked Starfighter with [E] and launch straight out (W + Shift) with ZERO hits!
    sim.world.player_mut().position = bay.ship_spawn + Vec3::new(-4.5, -2.2, 0.0);
    press_key(&mut sim, Key::E);
    assert_eq!(
        sim.world.player().in_ship_id,
        Some(sim.world.starfighters[ship_idx].id),
        "player must board parked Starfighter inside Indoor Base Hangar Bay"
    );
    let max_hp = sim.world.starfighters[ship_idx].max_health;
    let max_sh = sim.world.starfighters[ship_idx].max_shield;

    let mut launch = key_input(Key::W);
    launch.set_key(Key::Shift, true);
    step_n(&mut sim, 90, &launch);
    let launched = &sim.world.starfighters[ship_idx];
    assert!(
        launched.position.z < bay.mouth_center.z - 80.0,
        "Starfighter must exit straight out Launch Bay Mouth into open sky, got z={}",
        launched.position.z
    );
    assert!(
        (launched.health - max_hp).abs() < 1e-3 && (launched.shield - max_sh).abs() < 1e-3,
        "clean Hangar Bay launch must suffer ZERO wall/roof collision damage (hp={}, sh={})",
        launched.health,
        launched.shield
    );

    // 4. Flying back into the Hangar Bay at low speed allows [E] landing & disembarking on foot!
    {
        let s = &mut sim.world.starfighters[ship_idx];
        s.position = bay.ship_spawn + Vec3::new(0.0, 1.2, 0.0);
        s.velocity = Vec3::ZERO;
        s.speed = 4.0;
        s.throttle = 0.0;
        s.boosting = false;
    }
    press_key(&mut sim, Key::E);
    assert!(
        sim.world.player().in_ship_id.is_none(),
        "player must land & disembark cleanly back inside the Indoor Base Hangar Bay"
    );
    assert!(
        bay.contains(sim.world.player().position),
        "disembarked pilot must stand safely inside the Hangar Bay, got {:?}",
        sim.world.player().position
    );
}

#[test]
fn indoor_base_25s_live_battle_stress_test_across_three_seeds() {
    use crate::terrain_math::BuildingDensity;
    use crate::world::floorplan::{BASE_FLOOR_Y, CEIL_HANGAR};

    for &seed in &[42u64, 7, 1337] {
        let mut sim = make_sim_ovr(
            seed,
            MapOverrides {
                building_density: Some(BuildingDensity::Indoor),
                ..MapOverrides::default()
            },
        );
        let ground_ai_count = sim
            .world
            .troopers
            .iter()
            .skip(1)
            .filter(|t| t.cruiser_home.is_none())
            .count();
        assert!(
            ground_ai_count >= 32,
            "seed {seed}: IndoorBase must field >= 32 ground AI troopers, got {ground_ai_count}"
        );
        assert!(
            sim.world.hover_tanks.is_empty(),
            "seed {seed}: outdoor hover tanks must be disabled in IndoorBase"
        );
        let n_troopers = sim.world.troopers.len();
        let mut window_anchor: Vec<Vec3> = sim.world.troopers.iter().map(|t| t.position).collect();
        let mut window_secs = vec![0.0f32; n_troopers];
        let mut pinned_events = 0usize;
        let mut doors_opened = 0usize;
        let mut cp_contested_or_moved = false;
        let mut any_damage_or_death = false;

        // Step 25.0 full seconds (1500 fixed 60 Hz ticks)
        let dt = 1.0 / 60.0;
        for tick in 0..1500usize {
            step_idle(&mut sim, 1);

            if tick % 15 == 0 {
                for door in &sim.world.arch.blast_doors {
                    if door.open_frac > 0.5 {
                        doors_opened += 1;
                    }
                }
                for cp in &sim.world.command_posts {
                    if cp.contested
                        || cp.owner != cp.spec.initial_faction
                        || (cp.spec.initial_faction == Faction::Neutral
                            && cp.capture_progress.abs() > 0.05)
                    {
                        cp_contested_or_moved = true;
                    }
                }
            }

            for (i, t) in sim.world.troopers.iter().enumerate().skip(1) {
                if t.cruiser_home.is_some() {
                    continue;
                }
                assert!(
                    t.position.x.is_finite()
                        && t.position.y.is_finite()
                        && t.position.z.is_finite()
                        && t.velocity.x.is_finite()
                        && t.velocity.y.is_finite()
                        && t.velocity.z.is_finite(),
                    "seed {seed}: trooper {i} became NaN/Inf at tick {tick}"
                );
                if !t.alive || t.health < t.max_health || t.shield < t.max_shield {
                    any_damage_or_death = true;
                }
                if !t.alive || t.in_vehicle() {
                    window_anchor[i] = t.position;
                    window_secs[i] = 0.0;
                    continue;
                }
                // 100% containment strictly inside the enclosed procedural base!
                assert!(
                    t.position.x.abs() <= 96.0
                        && t.position.z.abs() <= 120.0
                        && t.position.y >= BASE_FLOOR_Y - 1.0
                        && t.position.y <= BASE_FLOOR_Y + CEIL_HANGAR + 1.0,
                    "seed {seed}: trooper {i} escaped indoor base at {:?} (tick {tick})",
                    t.position
                );
                // Track prolonged wall-pinning while actively advancing (not guarding CP / waiting on door)
                if t.ai_state == crate::world::InfantryAiState::AdvanceToObjective {
                    if (t.position.xz() - window_anchor[i].xz()).length() >= 1.5 {
                        window_anchor[i] = t.position;
                        window_secs[i] = 0.0;
                    } else {
                        let near_closed_door = sim.world.arch.blast_doors.iter().any(|d| {
                            !d.is_passable() && (d.center.xz() - t.position.xz()).length() <= 6.0
                        });
                        if !near_closed_door {
                            window_secs[i] += dt;
                            if window_secs[i] >= 5.0 {
                                pinned_events += 1;
                                window_anchor[i] = t.position;
                                window_secs[i] = 0.0;
                            }
                        }
                    }
                } else {
                    window_anchor[i] = t.position;
                    window_secs[i] = 0.0;
                }
            }
        }

        assert!(
            doors_opened > 0,
            "seed {seed}: AI troopers must trigger and traverse BlastDoors during 25s battle"
        );
        assert!(
            any_damage_or_death,
            "seed {seed}: troopers must engage and deal combat damage during 25s battle"
        );
        assert!(
            cp_contested_or_moved,
            "seed {seed}: Command Posts must be contested/captured during 25s battle"
        );
        assert_eq!(
            pinned_events, 0,
            "seed {seed}: detected {pinned_events} prolonged (>=5s) wall-pinning event(s)"
        );
    }
}

#[test]
fn all_six_indoor_topologies_launch_starfighters_cleanly_across_small_medium_large() {
    use crate::terrain_math::{BuildingDensity, IndoorLayoutKind, MapSize};

    for map_size in MapSize::ALL {
        for layout in IndoorLayoutKind::ALL {
            let cp_n = match map_size {
                MapSize::Small => 5,
                MapSize::Medium => 7,
                MapSize::Large => 8,
            };
            let mut sim = make_sim_ovr(
                42,
                MapOverrides {
                    building_density: Some(BuildingDensity::Indoor),
                    map_size: Some(map_size),
                    indoor_layout: Some(layout),
                    cp_count: Some(cp_n),
                    ..MapOverrides::default()
                },
            );
            // 1. Title preview camera must sit on a valid lit room (NOT in a solid void!)
            sim.game_phase = GamePhase::Title;
            let snap = build_snap(&sim);
            assert!(snap.camera_eye.x.is_finite() && snap.camera_eye.y.is_finite());
            assert_eq!(snap.hud.layout_label, layout.label());
            assert_eq!(snap.hud.map_size_label, map_size.label());
            assert!(
                sim.world
                    .arch
                    .ground_floor_y(sim.world.map.hero_focus_xz.x, sim.world.map.hero_focus_xz.y)
                    .is_some(),
                "{layout:?}/{map_size:?}: hero_focus_xz must be walkable"
            );
            if layout == IndoorLayoutKind::RingComplex {
                assert!(
                    sim.world.arch.ground_floor_y(0.0, 0.0).is_none(),
                    "RingComplex ({map_size:?}) center (0,0) must be a sealed solid void"
                );
            }

            // 2. Clean unobstructed Starfighter launch straight out of BOTH Hangar Bays!
            sim.game_phase = GamePhase::Playing;
            for bay_idx in 0..2usize {
                let bay = sim.world.arch.hangar_bays[bay_idx]
                    .expect("every topology must have both Vanguard & Dominion Hangar Bays");
                let ship_idx = sim
                    .world
                    .starfighters
                    .iter()
                    .position(|s| s.home_indoor_bay == Some(bay_idx))
                    .expect("parked Starfighter inside Hangar Bay");
                let ship_id = sim.world.starfighters[ship_idx].id;
                let max_hp = sim.world.starfighters[ship_idx].max_health;
                let max_sh = sim.world.starfighters[ship_idx].max_shield;
                sim.world.starfighters[ship_idx].pilot = PilotKind::Player;
                sim.world.player_mut().in_ship_id = Some(ship_id);
                for t in sim.world.troopers.iter_mut().skip(1) {
                    t.alive = false;
                    t.respawn_timer = 999.0;
                }
                sim.world.projectiles.clear();

                let mut launch = key_input(Key::W);
                launch.set_key(Key::Shift, true);
                step_n(&mut sim, 90, &launch);
                let launched = &sim.world.starfighters[ship_idx];
                let out_progress = (launched.position - bay.mouth_center).dot(bay.launch_dir);
                assert!(
                    out_progress > 80.0,
                    "{layout:?}/{map_size:?} bay {bay_idx}: Starfighter failed to exit mouth (progress={out_progress:.1}m)"
                );
                assert!(
                    (launched.health - max_hp).abs() < 1e-3
                        && (launched.shield - max_sh).abs() < 1e-3,
                    "{layout:?}/{map_size:?} bay {bay_idx}: Hangar launch suffered collision damage (hp={}, sh={})",
                    launched.health,
                    launched.shield
                );
            }
        }
    }
}

#[test]
fn respawn_supports_9_cps_and_direct_a_through_i_hotkeys() {
    use crate::terrain_math::{BuildingDensity, IndoorLayoutKind};

    let mut sim = Simulation::new_with_overrides(
        1337,
        MapOverrides {
            building_density: Some(BuildingDensity::Indoor),
            indoor_layout: Some(IndoorLayoutKind::RingComplex),
            cp_count: Some(9),
            ..MapOverrides::default()
        },
    );
    assert_eq!(sim.world.command_posts.len(), 9);
    for cp in &mut sim.world.command_posts {
        cp.owner = Faction::Vanguard;
        cp.capture_progress = 1.0;
    }
    sim.game_phase = GamePhase::Respawn;
    sim.world.player_mut().alive = false;
    sim.world.player_mut().respawn_timer = 1.0;

    for (expected_idx, key) in [
        (0usize, Key::A),
        (3, Key::D),
        (5, Key::F),
        (7, Key::H),
        (8, Key::I),
    ] {
        let mut inp = InputState::default();
        inp.set_key(key, true);
        sim.step(1.0 / 60.0, &inp);
        assert_eq!(
            sim.selected_spawn_cp, expected_idx,
            "hotkey {key:?} must select CP {expected_idx}"
        );
    }

    // Also confirm IndoorBase respawn map emits floorplan rects & indoor infantry dots
    let snap_resp = build_snap(&sim);
    assert!(snap_resp.hud.is_indoor_base);
    assert!(!snap_resp.hud.respawn_floorplan.is_empty());
    assert!(
        snap_resp
            .hud
            .respawn_dots
            .iter()
            .any(|d| d.kind == RadarBlipKind::Infantry)
    );
}

#[test]
fn multi_front_ai_dispersion_stress_test_on_ring_complex_and_twin_atriums() {
    use crate::terrain_math::{BuildingDensity, IndoorLayoutKind};
    use crate::world::floorplan::{BASE_FLOOR_Y, CEIL_HANGAR};

    for &(layout, cp_n, seed) in &[
        (IndoorLayoutKind::RingComplex, 7usize, 42u64),
        (IndoorLayoutKind::TwinAtriums, 6usize, 42u64),
    ] {
        let mut sim = make_sim_ovr(
            seed,
            MapOverrides {
                building_density: Some(BuildingDensity::Indoor),
                indoor_layout: Some(layout),
                cp_count: Some(cp_n),
                ..MapOverrides::default()
            },
        );
        assert_eq!(sim.world.command_posts.len(), cp_n);
        let n_troopers = sim.world.troopers.len();
        let mut window_anchor: Vec<Vec3> = sim.world.troopers.iter().map(|t| t.position).collect();
        let mut window_secs = vec![0.0f32; n_troopers];
        let mut pinned_events = 0usize;
        let mut active_cp_touched = [false; crate::terrain_math::MAX_CPS];
        let mut max_simultaneous_targeted_cps = 0usize;
        let dt = 1.0 / 60.0;

        for tick in 0..1500usize {
            step_idle(&mut sim, 1);

            if tick % 30 == 0 {
                let mut targeted = [false; crate::terrain_math::MAX_CPS];
                for t in sim.world.troopers.iter().skip(1) {
                    if t.alive && t.cruiser_home.is_none() && t.target_cp < cp_n {
                        targeted[t.target_cp] = true;
                    }
                }
                let sim_t = targeted[..cp_n].iter().filter(|&&v| v).count();
                max_simultaneous_targeted_cps = max_simultaneous_targeted_cps.max(sim_t);

                for (ci, cp) in sim.world.command_posts.iter().enumerate() {
                    if cp.contested
                        || cp.owner != cp.spec.initial_faction
                        || (cp.spec.initial_faction == Faction::Neutral
                            && cp.capture_progress.abs() > 0.05)
                    {
                        active_cp_touched[ci] = true;
                    }
                }
            }

            for (i, t) in sim.world.troopers.iter().enumerate().skip(1) {
                if t.cruiser_home.is_some() {
                    continue;
                }
                assert!(
                    t.position.x.is_finite()
                        && t.position.y.is_finite()
                        && t.position.z.is_finite()
                        && t.velocity.x.is_finite()
                        && t.velocity.y.is_finite()
                        && t.velocity.z.is_finite()
                );
                if !t.alive || t.in_vehicle() {
                    window_anchor[i] = t.position;
                    window_secs[i] = 0.0;
                    continue;
                }
                assert!(
                    t.position.x.abs() <= 96.0
                        && t.position.z.abs() <= 120.0
                        && t.position.y >= BASE_FLOOR_Y - 1.0
                        && t.position.y <= BASE_FLOOR_Y + CEIL_HANGAR + 1.0
                );
                if t.ai_state == crate::world::InfantryAiState::AdvanceToObjective {
                    if (t.position.xz() - window_anchor[i].xz()).length() >= 1.5 {
                        window_anchor[i] = t.position;
                        window_secs[i] = 0.0;
                    } else {
                        let near_closed = sim.world.arch.blast_doors.iter().any(|d| {
                            !d.is_passable() && (d.center.xz() - t.position.xz()).length() <= 6.0
                        });
                        if !near_closed {
                            window_secs[i] += dt;
                            if window_secs[i] >= 5.0 {
                                pinned_events += 1;
                                window_anchor[i] = t.position;
                                window_secs[i] = 0.0;
                            }
                        }
                    }
                } else {
                    window_anchor[i] = t.position;
                    window_secs[i] = 0.0;
                }
            }
        }

        let touched_count = active_cp_touched[..cp_n].iter().filter(|&&v| v).count();
        assert!(
            max_simultaneous_targeted_cps >= 3,
            "{layout:?} ({cp_n} CPs): AI must target >= 3 distinct CPs simultaneously, got {max_simultaneous_targeted_cps}"
        );
        assert!(
            touched_count >= 2,
            "{layout:?} ({cp_n} CPs): AI must actively contest/capture >= 2 distinct CPs, got {touched_count}"
        );
        assert_eq!(
            pinned_events, 0,
            "{layout:?} ({cp_n} CPs): detected {pinned_events} prolonged (>=5s) wall-pinning event(s)"
        );
    }
}
