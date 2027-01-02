use super::helpers::*;

#[test]
fn world_initializes_full_space_to_ground_battlefield() {
    let sim = Simulation::new(42);
    assert!(
        (3..=9).contains(&sim.world.command_posts.len()),
        "dynamic CP count must lie in 3..=9, got {}",
        sim.world.command_posts.len()
    );
    assert_eq!(sim.world.landing_pads.len(), 6);
    assert_eq!(sim.world.capital_ships.len(), 2);
    assert!(sim.world.clouds.len() >= 70, "expected ~75 cloud puffs");
    assert!(
        (25..=40).contains(&sim.world.asteroids.len()),
        "expected 25-35 asteroids, got {}",
        sim.world.asteroids.len()
    );
    // Scaled Medium roster: 1 player + 2*18 ground AI + 2*5 cruiser marines = 47 troopers
    let roster =
        crate::world::roster_for_size(sim.world.map.map_size, sim.world.arch.is_indoor_base);
    assert_eq!(
        sim.world.troopers.len(),
        1 + roster.ground_ai_per_side * 2 + roster.cruiser_marines_per_ship * 2
    );
    assert_eq!(
        sim.world.hover_tanks.len(),
        roster.hover_tanks_per_side() * 2
    );
    // 6 ground pad ships + 2 cruiser hangar ships + 2*8 AI starfighters = 24 starfighters
    assert_eq!(
        sim.world.starfighters.len(),
        6 + 2 + roster.ai_fighters_per_side * 2
    );
    // Verify fortifications grounded accurately
    assert!(sim.world.structures.len() >= 30);
}

#[test]
fn command_post_capture_flips_owner_and_bleeds_enemy_tickets() {
    let mut sim = make_sim(11);

    // Place player + 3 Vanguard troopers on a Neutral CP (holding majority - 1 already) and clear enemies
    let cp_n = sim.world.command_posts.len();
    let majority = cp_n / 2 + 1;
    let target_cp = sim.world.map.center_cp_idx();
    for (i, cp) in sim.world.command_posts.iter_mut().enumerate() {
        if i == target_cp {
            cp.owner = Faction::Neutral;
            cp.capture_progress = 0.0;
        } else if i < majority - 1 || (i == majority - 1 && target_cp < majority - 1) {
            cp.owner = Faction::Vanguard;
            cp.capture_progress = 1.0;
        } else {
            cp.owner = Faction::Dominion;
            cp.capture_progress = -1.0;
        }
    }
    let citadel = sim.world.command_posts[target_cp].position;
    let dom_home = sim.world.command_posts[cp_n - 1].position;
    for t in &mut sim.world.troopers {
        if t.faction == Faction::Dominion {
            t.position = dom_home;
        }
    }
    sim.world.player_mut().position = citadel + Vec3::new(2.0, 0.0, 2.0);
    for t in sim
        .world
        .troopers
        .iter_mut()
        .filter(|t| !t.is_player && t.faction == Faction::Vanguard)
        .take(3)
    {
        t.position = citadel + Vec3::new(-4.0, 0.0, 3.0);
    }

    let start_dom_tickets = sim.dominion_tickets;
    let idle = InputState::default();
    let mut captured_event = false;
    for _ in 0..360 {
        let (ev, _) = sim.step(1.0 / 60.0, &idle);
        if ev.iter().any(|c| c.event == SoundEvent::CaptureComplete) {
            captured_event = true;
        }
    }
    assert_eq!(
        sim.world.command_posts[target_cp].owner,
        Faction::Vanguard,
        "target CP should flip to Vanguard"
    );
    assert!(captured_event, "CaptureComplete sound should trigger");
    assert!(
        sim.dominion_tickets < start_dom_tickets,
        "holding majority Command Posts must bleed enemy tickets"
    );
}

#[test]
fn autonomous_ai_moves_and_fires_across_ground_and_orbit() {
    let mut sim = make_sim(23);
    let initial_trooper_pos: Vec<Vec3> = sim
        .world
        .troopers
        .iter()
        .skip(1)
        .map(|t| t.position)
        .collect();
    let initial_fighter_pos: Vec<Vec3> = sim
        .world
        .starfighters
        .iter()
        .filter(|s| s.pilot == PilotKind::Ai)
        .map(|s| s.position)
        .collect();
    let mut max_projectiles = 0usize;
    for _ in 0..180 {
        step_idle(&mut sim, 1);
        max_projectiles = max_projectiles.max(sim.world.projectiles.len());
    }

    let moved_troopers = sim
        .world
        .troopers
        .iter()
        .skip(1)
        .zip(initial_trooper_pos.iter())
        .filter(|(t, p0)| t.position.distance(**p0) > 1.0)
        .count();
    let moved_fighters = sim
        .world
        .starfighters
        .iter()
        .filter(|s| s.pilot == PilotKind::Ai)
        .zip(initial_fighter_pos.iter())
        .filter(|(s, p0)| s.position.distance(**p0) > 50.0)
        .count();

    assert!(
        moved_troopers >= 20,
        "expected AI troopers moving, got {moved_troopers}"
    );
    assert!(
        moved_fighters >= 10,
        "expected AI starfighters flying, got {moved_fighters}"
    );
    assert!(
        max_projectiles >= 10,
        "expected lively AI gunfire & turbolasers, got max {max_projectiles}"
    );
}

#[test]
fn capture_tour_produces_all_seven_rich_shots() {
    let mut sim = Simulation::new(42);
    let shots = sim.build_capture_tour(1280.0 / 720.0);
    assert_eq!(shots.len(), 7);

    let expected_names = [
        "01_title_overview",
        "02_ground_infantry_combat",
        "03_starfighter_takeoff",
        "04_cloud_deck_ascent",
        "05_orbital_space_battle",
        "06_reentry_dive",
        "07_telemetry_and_hud",
    ];

    for (shot, &expected) in shots.iter().zip(expected_names.iter()) {
        assert_eq!(shot.name, expected);
        assert!(
            shot.snapshot.opaque.len() >= 150,
            "{}: opaque count too low ({})",
            shot.name,
            shot.snapshot.opaque.len()
        );
        assert!(
            shot.snapshot.additive.len() >= 75,
            "{}: additive count too low ({})",
            shot.name,
            shot.snapshot.additive.len()
        );
        assert!(
            !shot.snapshot.lights.is_empty(),
            "{}: expected dynamic lights",
            shot.name
        );
        assert_eq!(
            shot.snapshot.hud.command_posts.len(),
            sim.world.command_posts.len()
        );
        assert_eq!(shot.snapshot.hud.vanguard_cruiser.subsystems.len(), 4);
        assert_eq!(shot.snapshot.hud.dominion_cruiser.subsystems.len(), 4);
    }

    // Verify distinct regimes, phases, and telemetry flags across shots
    assert_eq!(shots[0].snapshot.hud.game_phase, GamePhase::Title);
    assert_eq!(shots[1].snapshot.hud.game_phase, GamePhase::Playing);
    assert!(!shots[1].snapshot.hud.in_ship);
    assert!(shots[2].snapshot.hud.in_ship);
    assert!(shots[2].snapshot.hud.target_screen_pos.is_some());
    assert_eq!(shots[3].snapshot.hud.regime, AltitudeRegime::CloudDeck);
    assert!(shots[3].snapshot.speed_factor >= 0.7);
    assert_eq!(shots[4].snapshot.hud.regime, AltitudeRegime::LowOrbit);
    assert_eq!(
        shots[5].snapshot.hud.regime,
        AltitudeRegime::UpperAtmosphere
    );
    assert!(shots[5].snapshot.reentry_intensity >= 0.7);
    assert!(shots[6].snapshot.hud.show_telemetry);
    assert!(!shots[6].snapshot.hud.radar_blips.is_empty());
    assert!(!shots[6].snapshot.hud.kill_feed.is_empty());

    // Geometric framing verification for Shot 5 (both Capital Cruisers visible in frame!)
    let s5 = &shots[4].snapshot;
    let v5 = Mat4::look_at_rh(s5.camera_eye, s5.camera_target, s5.camera_up);
    let p5 = Mat4::perspective_rev_z(
        deg_to_rad(s5.camera_fov_deg),
        1280.0 / 720.0,
        0.25,
        45_000.0,
    );
    let vp5 = p5 * v5;
    for ship in &sim.world.capital_ships {
        let sp = world_to_screen(&vp5, ship.position, 1.0, 1.0)
            .expect("both cruisers must be in front of orbital camera");
        assert!(
            (0.05..=0.95).contains(&sp.x) && (0.05..=0.90).contains(&sp.y),
            "cruiser {} out of frame at ({:.2}, {:.2})",
            ship.name,
            sp.x,
            sp.y
        );
    }

    // Geometric framing verification for Shot 6 (Central Citadel visible near center in re-entry dive!)
    let s6 = &shots[5].snapshot;
    let citadel_sp = s6.hud.command_posts[2]
        .screen_pos
        .expect("Central Citadel must project on-screen during re-entry dive");
    assert!(
        (0.25..=0.75).contains(&citadel_sp.x) && (0.25..=0.75).contains(&citadel_sp.y),
        "Central Citadel off-center during re-entry dive: {:?}",
        citadel_sp
    );
}

#[test]
fn capture_tour_succeeds_across_diverse_seeds_and_archetypes() {
    for (seed, biome, arch) in [
        (
            101,
            crate::terrain_math::BiomeId::CryoTundra,
            crate::terrain_math::MapArchetype::CalderaBasin,
        ),
        (
            777,
            crate::terrain_math::BiomeId::VolcanicAsh,
            crate::terrain_math::MapArchetype::TwinRidges,
        ),
    ] {
        let mut sim = make_sim_ovr(
            seed,
            MapOverrides {
                biome: Some(biome),
                archetype: Some(arch),
                ..MapOverrides::default()
            },
        );
        let shots = sim.build_capture_tour(1280.0 / 720.0);
        assert_eq!(shots.len(), 7);
        // Verify both orbital cruisers project cleanly in Shot 5 on every seed
        let s5 = &shots[4].snapshot;
        let v5 = Mat4::look_at_rh(s5.camera_eye, s5.camera_target, s5.camera_up);
        let p5 = Mat4::perspective_rev_z(
            deg_to_rad(s5.camera_fov_deg),
            1280.0 / 720.0,
            0.25,
            45_000.0,
        );
        let vp5 = p5 * v5;
        for ship in &sim.world.capital_ships {
            let sp =
                world_to_screen(&vp5, ship.position, 1.0, 1.0).expect("cruiser must be in frame");
            assert!((0.05..=0.95).contains(&sp.x) && (0.05..=0.90).contains(&sp.y));
        }
        // Verify Central CP projects cleanly in Shot 6 re-entry dive
        let cp_sp = shots[5].snapshot.hud.command_posts[2]
            .screen_pos
            .expect("CP2 visible in dive");
        assert!((0.20..=0.80).contains(&cp_sp.x) && (0.20..=0.80).contains(&cp_sp.y));
    }
}

#[test]
fn initial_units_and_safe_spawns_never_overlap_structures_across_ten_seeds() {
    for s in 0..10u64 {
        let world = World::new(300 + s * 37);
        // 1. ZERO initial troopers intersect any blocking StructureProp AABB
        for (ti, t) in world.troopers.iter().enumerate() {
            assert!(
                !world.overlaps_any_structure(t.position, 0.35, 1.85),
                "seed {}: initial trooper {ti} overlaps structure at {:?}",
                world.seed,
                t.position
            );
        }
        // 2. ZERO initial hover tanks intersect any blocking StructureProp AABB
        for (hi, tank) in world.hover_tanks.iter().enumerate() {
            assert!(
                !world.overlaps_any_structure(tank.position, 1.5, 2.2),
                "seed {}: initial tank {hi} overlaps structure at {:?}",
                world.seed,
                tank.position
            );
        }
        // 3. safe_spawn_point_for_cp NEVER intersects any StructureProp AABB for any CP/faction
        for cp_idx in 0..world.command_posts.len() {
            let cp_pos = world.command_posts[cp_idx].position;
            let pref = (world.command_posts[2].position - cp_pos).normalize_or_zero();
            for fac in [Faction::Vanguard, Faction::Dominion] {
                let pt = world.safe_spawn_point_for_cp(cp_idx, pref, fac, (s as f32) * 0.7);
                assert!(
                    !world.overlaps_any_structure(pt, 0.35, 1.85),
                    "seed {}: safe_spawn_point_for_cp({cp_idx}, {fac:?}) overlaps structure",
                    world.seed
                );
            }
        }
    }

    // Verify enemy-aware selection picks a candidate away from a close enemy camping the CP
    let mut world = World::new(42);
    for t in &mut world.troopers {
        t.alive = false;
    }
    for tank in &mut world.hover_tanks {
        tank.alive = false;
    }
    let cp0 = world.command_posts[0].position;
    let camper_pos = cp0 + Vec3::new(22.0, 0.0, 0.0);
    world.troopers[15].alive = true;
    world.troopers[15].faction = Faction::Dominion;
    world.troopers[15].position = camper_pos;
    let chosen = world.safe_spawn_point_for_cp(0, Vec3::X, Faction::Vanguard, 0.0);
    assert!(
        chosen.distance(camper_pos) > 28.0,
        "safe spawn must steer away from nearby enemy camper, got dist={}",
        chosen.distance(camper_pos)
    );
}

#[test]
fn line_of_sight_detects_bunkers_and_open_space_and_barricade_aabb_matches_rotation() {
    let world = World::new(42);
    let bunker = world
        .structures
        .iter()
        .find(|p| p.mesh == MeshId::Bunker)
        .expect("map must contain bunkers");
    let c = bunker.aabb.center();
    let half = bunker.aabb.half_extents();
    let a = Vec3::new(c.x - half.x - 6.0, c.y, c.z);
    let b = Vec3::new(c.x + half.x + 6.0, c.y, c.z);
    assert!(
        !world.has_line_of_sight(a, b),
        "ray straight through bunker must be blocked"
    );
    let a_high = Vec3::new(a.x, bunker.aabb.max.y + 8.0, a.z);
    let b_high = Vec3::new(b.x, bunker.aabb.max.y + 8.0, b.z);
    assert!(
        world.has_line_of_sight(a_high, b_high),
        "open air ray above bunker must have clear LOS"
    );

    // Verify chest-high barricades use tight orientation-matched AABBs (not fat 2.2x2.2 boxes)
    let barricade = world
        .structures
        .iter()
        .find(|p| p.mesh == MeshId::Cube)
        .expect("map must contain tactical barricades");
    let bhalf = barricade.aabb.half_extents();
    assert!(
        bhalf.x.min(bhalf.z) < 2.2 || (bhalf.x - bhalf.z).abs() < 0.5,
        "barricade AABB must reflect rotated 5.6x1.25 geometry, got {bhalf:?}"
    );
    assert!((bhalf.y - 0.7).abs() < 0.05);
}

#[test]
fn spawn_protection_blocks_damage_until_expiry_or_firing_and_defaults_to_frontline_cp() {
    let mut sim = make_sim(404);
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
    }
    // Vanguard holds home & focal CP -> death should default spawn cursor to focal frontline CP!
    let center_id = sim.world.map.center_cp_idx();
    sim.world.command_posts[0].owner = Faction::Vanguard;
    sim.world.command_posts[center_id].owner = Faction::Vanguard;
    sim.selected_spawn_cp = 0;

    sim.world.player_mut().alive = false;
    sim.world.player_mut().respawn_timer = 0.0;
    step_idle(&mut sim, 1);
    assert_eq!(sim.game_phase, GamePhase::Respawn);
    assert_eq!(
        sim.selected_spawn_cp, center_id,
        "Respawn cursor should default to friendly CP closest to center ({center_id})"
    );

    // Deploy via Enter -> grants 1.5s spawn_invuln_timer
    press_key(&mut sim, Key::Enter);
    assert_eq!(sim.game_phase, GamePhase::Playing);
    assert!((sim.world.player().spawn_invuln_timer - 1.5).abs() < 0.05);

    // Damage is blocked while spawn-protected
    let hp0 = sim.world.player().health;
    let sh0 = sim.world.player().shield;
    let (sh_hit, killed) = sim.world.player_mut().take_damage(80.0);
    assert!(!sh_hit && !killed);
    assert_eq!(sim.world.player().health, hp0);
    assert_eq!(sim.world.player().shield, sh0);

    // Firing primary immediately cancels spawn protection!
    press_key(&mut sim, Key::F);
    assert_eq!(sim.world.player().spawn_invuln_timer, 0.0);
    sim.world.player_mut().take_damage(25.0);
    assert!(
        sim.world.player().shield < sh0 || sim.world.player().health < hp0,
        "player must take damage immediately after cancelling spawn protection by firing"
    );

    // Natural expiry after > 1.5s also restores vulnerability
    sim.world.player_mut().spawn_invuln_timer = 1.5;
    step_idle(&mut sim, 96);
    assert_eq!(sim.world.player().spawn_invuln_timer, 0.0);
    let sh_before = sim.world.player().shield;
    sim.world.player_mut().take_damage(20.0);
    assert!(sim.world.player().shield < sh_before);
}

#[test]
fn friendly_cp_resupply_aura_heals_health_and_restores_ammo() {
    let mut sim = make_sim(405);
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
        t.respawn_timer = 999.0;
    }
    for s in &mut sim.world.starfighters {
        if s.pilot == PilotKind::Ai {
            s.alive = false;
            s.respawn_timer = 999.0;
        }
    }
    disable_tanks(&mut sim);
    // Stand inside friendly Vanguard CP0 with damaged HP and expended ordnance
    let cp0 = sim.world.command_posts[0].position;
    {
        let p = sim.world.player_mut();
        p.position = cp0 + Vec3::new(4.0, 0.0, 4.0);
        p.health = 50.0;
        p.ammo = 2;
        p.resupply_timer = 0.0;
    }
    for _ in 0..372 {
        // 6.2 seconds at 60 Hz -> +62 HP (capped at 100) and +1 ammo
        step_idle(&mut sim, 1);
    }
    assert!(
        (sim.world.player().health - sim.world.player().max_health).abs() < 0.05,
        "friendly CP aura should heal +10 HP/s up to max_health, got {}",
        sim.world.player().health
    );
    assert_eq!(
        sim.world.player().ammo,
        3,
        "friendly CP aura should restore +1 secondary ammo every 6s"
    );

    // Outside friendly CP (Neutral CP2) -> no heal & no resupply
    let cp2 = sim.world.command_posts[2].position;
    sim.world.command_posts[2].owner = Faction::Neutral;
    {
        let p = sim.world.player_mut();
        p.position = cp2 + Vec3::new(4.0, 0.0, 4.0);
        p.health = 60.0;
        p.ammo = 2;
        p.resupply_timer = 0.0;
    }
    step_idle(&mut sim, 60);
    assert!((sim.world.player().health - 60.0).abs() < 0.01);
    assert_eq!(sim.world.player().ammo, 2);
}

#[test]
fn ai_infantry_withholds_fire_and_flanks_when_bunker_blocks_los() {
    let mut sim = make_sim(42);

    // Clear all units except two opposing AI troopers placed on opposite sides of a Bunker
    for t in &mut sim.world.troopers {
        t.alive = false;
        t.respawn_timer = 999.0;
    }
    disable_tanks(&mut sim);
    disable_ships(&mut sim, false);
    // Keep cruisers quiet so projectile counts reflect infantry only
    for c in &mut sim.world.capital_ships {
        c.broadside_cooldown = 999.0;
        c.flak_cooldown = 999.0;
    }

    let bunker = sim
        .world
        .structures
        .iter()
        .find(|p| p.mesh == MeshId::Bunker)
        .expect("map must have bunkers")
        .clone();
    let center = bunker.aabb.center();
    let half = bunker.aabb.half_extents();
    let pos_v = Vec3::new(
        center.x - half.x - 4.0,
        sim.world
            .ground_support_y(center.x - half.x - 4.0, center.z),
        center.z,
    );
    let pos_d = Vec3::new(
        center.x + half.x + 4.0,
        sim.world
            .ground_support_y(center.x + half.x + 4.0, center.z),
        center.z,
    );
    assert!(
        !sim.world.has_line_of_sight(
            pos_v + Vec3::new(0.0, 1.55, 0.0),
            pos_d + Vec3::new(0.0, 1.25, 0.0)
        ),
        "bunker must block LOS between the two test troopers"
    );

    let v_idx = 1usize;
    let d_idx = sim
        .world
        .troopers
        .iter()
        .position(|t| t.faction == Faction::Dominion)
        .unwrap();
    {
        let tv = &mut sim.world.troopers[v_idx];
        tv.alive = true;
        tv.faction = Faction::Vanguard;
        tv.apply_class(InfantryClass::Trooper);
        tv.position = pos_v;
        tv.yaw = (-1.0f32).atan2(0.0); // facing +X toward enemy
        tv.decision_timer = 10.0;
        tv.strafe_sign = 1.0;
        tv.fire_cooldown = 0.0;
        tv.burst_pause = 0.0;
    }
    {
        let td = &mut sim.world.troopers[d_idx];
        td.alive = true;
        td.faction = Faction::Dominion;
        td.apply_class(InfantryClass::Trooper);
        td.position = pos_d;
        td.yaw = (1.0f32).atan2(0.0); // facing -X toward enemy
        td.decision_timer = 10.0;
        td.strafe_sign = -1.0; // flank toward the same +Z bunker corner so LOS opens naturally
        td.fire_cooldown = 0.0;
        td.burst_pause = 0.0;
    }
    // Step while LOS is obstructed: AI must NOT fire into the bunker and must flank laterally!
    let mut blocked_ticks = 0u32;
    for _ in 0..24 {
        let still_blocked = !sim.world.has_line_of_sight(
            sim.world.troopers[v_idx].position + Vec3::new(0.0, 1.55, 0.0),
            sim.world.troopers[d_idx].position + Vec3::new(0.0, 1.25, 0.0),
        );
        step_idle(&mut sim, 1);
        if still_blocked {
            blocked_ticks += 1;
            assert!(
                sim.world.projectiles.is_empty(),
                "AI fired blindly into bunker wall while LOS was blocked (tick {blocked_ticks})"
            );
            assert_eq!(
                sim.world.troopers[v_idx].ai_state,
                crate::world::InfantryAiState::TakeCoverStrafe,
                "blocked AI must enter flanking strafe"
            );
        }
    }
    assert!(
        blocked_ticks >= 10,
        "expected at least 10 ticks behind bunker before clearing corner"
    );
    let lat_shift = (sim.world.troopers[v_idx].position.z - pos_v.z).abs();
    assert!(
        lat_shift > 1.0,
        "blocked AI should actively flank laterally around bunker, z shift={lat_shift}"
    );

    // Continue flanking until LOS opens -> firefights resume naturally!
    let mut fired_after_flank = false;
    for _ in 0..240 {
        step_idle(&mut sim, 1);
        if !sim.world.projectiles.is_empty() {
            fired_after_flank = true;
            break;
        }
    }
    assert!(
        fired_after_flank,
        "AI should open fire cleanly once flanking establishes clear LOS"
    );
}

#[test]
fn multi_seed_fairness_and_combat_vitality_audit() {
    for seed in [42u64, 101, 777] {
        let mut sim = make_sim_ovr(
            seed,
            MapOverrides {
                cp_count: Some(5),
                ..MapOverrides::default()
            },
        );

        let mut van_proj_seen = 0u32;
        let mut dom_proj_seen = 0u32;
        let mut total_damage_events = 0u32;
        let mut cp_activity = false;
        let mut prev_hp: Vec<f32> = sim
            .world
            .troopers
            .iter()
            .map(|t| t.health + t.shield)
            .collect();

        // Step 45 seconds of autonomous combined-arms warfare (2700 ticks at 60 Hz)
        // so CP-anchored starting squads have realistic march time across up to 400+ m gaps
        // from their owned starting Command Posts to mid-field neutral CPs.
        for _ in 0..2700 {
            // Keep idle test player out of ticket skew during autonomous AI audit
            sim.world.player_mut().spawn_invuln_timer = 1.0;
            step_idle(&mut sim, 1);

            for p in &sim.world.projectiles {
                assert!(p.position.x.is_finite() && p.position.y.is_finite());
                match p.faction {
                    Faction::Vanguard => van_proj_seen += 1,
                    Faction::Dominion => dom_proj_seen += 1,
                    Faction::Neutral => {}
                }
            }
            for (i, t) in sim.world.troopers.iter().enumerate() {
                assert!(
                    t.position.x.is_finite()
                        && t.position.y.is_finite()
                        && t.position.z.is_finite()
                        && t.health.is_finite()
                        && t.shield.is_finite(),
                    "seed {seed}: non-finite trooper state"
                );
                let cur = if t.alive { t.health + t.shield } else { 0.0 };
                if cur + 1.0 < prev_hp[i] {
                    total_damage_events += 1;
                }
                prev_hp[i] = cur;
            }
            if sim.world.command_posts.iter().any(|cp| {
                cp.contested
                    || cp.owner != cp.spec.initial_faction
                    || (cp.spec.initial_faction == Faction::Neutral
                        && cp.capture_progress.abs() > 0.05)
            }) {
                cp_activity = true;
            }
        }

        for tank in &sim.world.hover_tanks {
            assert!(tank.position.x.is_finite() && tank.health.is_finite());
        }
        for ship in &sim.world.starfighters {
            assert!(ship.position.x.is_finite() && ship.health.is_finite());
        }
        for cruiser in &sim.world.capital_ships {
            assert!(cruiser.hull.is_finite() && cruiser.shield.is_finite());
        }

        assert!(
            van_proj_seen >= 200 && dom_proj_seen >= 200,
            "seed {seed}: both factions must actively fire (van={van_proj_seen}, dom={dom_proj_seen})"
        );
        assert!(
            total_damage_events >= 10,
            "seed {seed}: both sides must land real combat damage (events={total_damage_events})"
        );
        assert!(
            cp_activity,
            "seed {seed}: Central Citadel CP2 must be actively contested/captured within 20s"
        );
        assert!(
            sim.vanguard_tickets > 60 && sim.dominion_tickets > 60,
            "seed {seed}: neither faction should suffer an instant wipeout (van={}, dom={})",
            sim.vanguard_tickets,
            sim.dominion_tickets
        );
        assert!(
            (sim.vanguard_tickets - sim.dominion_tickets).abs() < 65,
            "seed {seed}: match pacing should stay balanced without asymmetric stomp (van={}, dom={})",
            sim.vanguard_tickets,
            sim.dominion_tickets
        );
    }
}

#[test]
fn spatialize_cue_attenuates_by_distance_and_pans_stereo() {
    let listener_pos = Vec3::new(0.0, 30.0, 0.0);
    let listener_right = Vec3::X; // Facing North (-Z)

    // Tank shell 400 m away -> silent cull (None)
    assert!(
        spatialize_cue(
            SoundEvent::Explosion,
            Vec3::new(0.0, 30.0, -400.0),
            listener_pos,
            listener_right,
            24.0,
            190.0,
        )
        .is_none(),
        "tank shell 400 m away must return None"
    );

    // Tank shell from Low Orbit (3600 m up) -> silent cull (None)
    assert!(
        spatialize_cue(
            SoundEvent::Explosion,
            Vec3::new(0.0, 30.0, 0.0),
            Vec3::new(0.0, 3600.0, 0.0),
            listener_right,
            24.0,
            190.0,
        )
        .is_none(),
        "ground tank shell heard from Low Orbit (3600 m) must return None"
    );

    // Explosion 140 m away -> subtle attenuated distant rumble (< 0.25)
    let mid = spatialize_cue(
        SoundEvent::Explosion,
        Vec3::new(0.0, 30.0, -140.0),
        listener_pos,
        listener_right,
        24.0,
        190.0,
    )
    .expect("explosion at 140 m must be audible as subtle distant rumble");
    assert!(
        mid.gain > 0.015 && mid.gain < 0.25,
        "explosion at 140 m should have subtle attenuated gain (< 0.25), got {}",
        mid.gain
    );
    assert!(
        mid.pan.abs() < 1e-4,
        "straight-ahead cue should be centered"
    );

    // Explosion 20 m to the right -> full gain (1.0) and strong right pan (> 0.7)
    let right = spatialize_cue(
        SoundEvent::Explosion,
        Vec3::new(20.0, 30.0, 0.0),
        listener_pos,
        listener_right,
        24.0,
        190.0,
    )
    .expect("explosion 20 m to the right must be audible");
    assert_eq!(right.gain, 1.0);
    assert!(
        right.pan > 0.7,
        "explosion 20 m right must pan right (> 0.7), got {}",
        right.pan
    );

    // Explosion 20 m to the left -> full gain (1.0) and strong left pan (< -0.7)
    let left = spatialize_cue(
        SoundEvent::Explosion,
        Vec3::new(-20.0, 30.0, 0.0),
        listener_pos,
        listener_right,
        24.0,
        190.0,
    )
    .expect("explosion 20 m to the left must be audible");
    assert_eq!(left.gain, 1.0);
    assert!(
        left.pan < -0.7,
        "explosion 20 m left must pan left (< -0.7), got {}",
        left.pan
    );

    // Capital cruiser subsystem explosion: audible across orbit, completely silent from ground
    let orbital_sub = spatialize_cue(
        SoundEvent::Explosion,
        Vec3::new(300.0, 3600.0, -400.0),
        Vec3::new(0.0, 3600.0, 0.0),
        listener_right,
        260.0,
        1500.0,
    )
    .expect("cruiser subsystem explosion 500 m away in orbit must be audible");
    assert!(orbital_sub.gain > 0.5 && orbital_sub.pan > 0.4);
    assert!(
        spatialize_cue(
            SoundEvent::Explosion,
            Vec3::new(0.0, 3600.0, 0.0),
            listener_pos,
            listener_right,
            260.0,
            1500.0,
        )
        .is_none(),
        "cruiser subsystem explosion in orbit must be silent from ground"
    );
}

#[test]
fn weather_cli_title_cycling_particles_indoor_shelter_and_orbit_cutoff_work() {
    use crate::terrain_math::WeatherKind;

    // 1. CLI parsing covers all 5 weather regimes
    assert_eq!(WeatherKind::from_cli("clear"), Some(WeatherKind::Clear));
    assert_eq!(WeatherKind::from_cli("rain"), Some(WeatherKind::Rainstorm));
    assert_eq!(WeatherKind::from_cli("snow"), Some(WeatherKind::Blizzard));
    assert_eq!(WeatherKind::from_cli("sand"), Some(WeatherKind::Sandstorm));
    assert_eq!(WeatherKind::from_cli("ash"), Some(WeatherKind::Ashfall));

    // 2. Title screen [W] live-cycles all 5 weather regimes cleanly
    let mut sim = Simulation::new_with_overrides(
        42,
        MapOverrides {
            weather: Some(WeatherKind::Clear),
            ..MapOverrides::default()
        },
    );
    assert_eq!(sim.world.weather.kind, WeatherKind::Clear);
    let expected_seq = [
        WeatherKind::Rainstorm,
        WeatherKind::Blizzard,
        WeatherKind::Sandstorm,
        WeatherKind::Ashfall,
        WeatherKind::Clear,
    ];
    for expected in expected_seq {
        press_key(&mut sim, Key::W);
        assert_eq!(sim.world.weather.kind, expected);
        let snap = build_snap(&sim);
        assert_eq!(snap.hud.weather_label, expected.label());
    }

    // 3. Monsoon Storm emits rain streaks (`detail_id == 7.0`), wetness sheen, and shelters indoors
    let mut rain_sim = Simulation::new_with_overrides(
        42,
        MapOverrides {
            weather: Some(WeatherKind::Rainstorm),
            ..MapOverrides::default()
        },
    );
    rain_sim.game_phase = GamePhase::Playing;
    let gnd_snap = build_snap(&rain_sim);
    let rain_count = gnd_snap
        .additive
        .iter()
        .filter(|i| (i.material[3] - 7.0).abs() < 0.25)
        .count();
    assert!(
        rain_count >= 40,
        "Rainstorm on ground must emit dense rain streaks, got {rain_count}"
    );
    assert!(gnd_snap.weather_params[1] > 0.5 && gnd_snap.weather_params[3] > 0.5);

    // Inside a roofed building -> EngineAudioState marks sheltered = true!
    let roofed = rain_sim
        .world
        .arch
        .buildings
        .iter()
        .find(|b| {
            b.is_roofed
                && rain_sim
                    .world
                    .arch
                    .is_indoors(b.origin + Vec3::new(0.0, 0.2, 0.0))
        })
        .expect("roofed building")
        .clone();
    rain_sim.world.player_mut().position = Vec3::new(
        roofed.origin.x,
        rain_sim
            .world
            .ground_support_y(roofed.origin.x, roofed.origin.z),
        roofed.origin.z,
    );
    let (_, audio_in) = rain_sim.step(DT, &InputState::default());
    assert!(
        audio_in.sheltered,
        "roofed interior must report sheltered=true"
    );
    assert!(audio_in.rain_level > 0.4);

    // 4. Low Orbit altitude fades all weather parameters & particles cleanly to zero!
    let orb_cam = CameraOverride {
        eye: Vec3::new(0.0, 3600.0, 0.0),
        target: Vec3::new(0.0, 3600.0, -100.0),
        up: Vec3::Y,
        fov_deg: 65.0,
        reentry_intensity: 0.0,
        speed_factor: 0.0,
        damage_flash: 0.0,
    };
    let orb_snap = rain_sim.build_snapshot_with_override(
        &TelemetrySnapshot::default(),
        16.0 / 9.0,
        Some(&orb_cam),
    );
    assert_eq!(orb_snap.weather_params[1], 0.0);
    assert_eq!(orb_snap.weather_params[3], 0.0);
    assert_eq!(
        orb_snap
            .additive
            .iter()
            .filter(|i| (i.material[3] - 7.0).abs() < 0.25)
            .count(),
        0,
        "Low Orbit must emit zero precipitation particles"
    );

    // 5. Stepping Rainstorm long enough triggers both lightning flash and delayed SoundEvent::Thunder
    let mut saw_lightning = false;
    let mut saw_thunder = false;
    let idle = InputState::default();
    for _ in 0..720 {
        let (cues, _) = rain_sim.step(1.0 / 60.0, &idle);
        if rain_sim.world.weather.lightning_flash > 0.5 {
            saw_lightning = true;
        }
        if cues.iter().any(|c| c.event == SoundEvent::Thunder) {
            saw_thunder = true;
        }
        if saw_lightning && saw_thunder {
            break;
        }
    }
    assert!(
        saw_lightning,
        "Rainstorm must produce periodic lightning flashes"
    );
    assert!(
        saw_thunder,
        "Lightning strike must trigger delayed SoundEvent::Thunder"
    );
}

#[test]
fn prd038_title_f_toggle_dominion_spawns_orbital_hangar_and_ticket_inversion() {
    let mut sim = Simulation::new(42);
    assert_eq!(sim.game_phase, GamePhase::Title);
    assert_eq!(sim.world.player().faction, Faction::Vanguard);
    let seed0 = sim.world.seed;
    let van_spawn = sim.world.player().position;
    let rev0 = sim.map_generation_rev;

    // 1. Live Title [F] toggles Vanguard -> Dominion while staying on Title & preserving seed
    press_key(&mut sim, Key::F);
    assert_eq!(sim.game_phase, GamePhase::Title);
    assert_eq!(sim.world.seed, seed0);
    assert_eq!(sim.map_generation_rev, rev0 + 1);
    assert_eq!(sim.world.player().faction, Faction::Dominion);
    assert_eq!(sim.map_overrides.player_faction, Some(Faction::Dominion));
    let dom_home = sim.world.command_posts[sim.world.map.dominion_home_cp()].position;
    let dom_spawn = sim.world.player().position;
    assert!(
        dom_spawn.distance(dom_home) < 42.0,
        "Dominion player must spawn near Dominion Home CP (dist={})",
        dom_spawn.distance(dom_home)
    );
    assert!(dom_spawn.distance(van_spawn) > 60.0);

    // Title HUD reflects Dominion side
    let snap_title = build_snap(&sim);
    assert_eq!(snap_title.hud.player_faction, Faction::Dominion);

    // 2. Xbox [LB] on Title toggles Dominion -> Vanguard
    let mut lb_in = InputState::default();
    lb_in
        .gamepad
        .update(&crate::platform::gamepad::GamepadSnapshot {
            connected: true,
            lb: true,
            ..Default::default()
        });
    sim.step(1.0 / 60.0, &lb_in);
    assert_eq!(sim.game_phase, GamePhase::Title);
    assert_eq!(sim.world.player().faction, Faction::Vanguard);

    // 3. Indoor mode with --faction dominion spawns inside Dominion side near Dominion Home CP
    let dom_ind_ovr = MapOverrides {
        building_density: Some(crate::terrain_math::BuildingDensity::Indoor),
        player_faction: Some(Faction::Dominion),
        ..MapOverrides::default()
    };
    let sim_ind = Simulation::new_with_overrides(77, dom_ind_ovr);
    assert_eq!(sim_ind.world.player().faction, Faction::Dominion);
    let dom_ind_home = sim_ind.world.command_posts[sim_ind.world.map.dominion_home_cp()].position;
    assert!(
        sim_ind.world.player().position.distance(dom_ind_home) < 48.0,
        "Dominion indoor spawn must sit near Dominion home hangar bay"
    );

    // 4. Dominion friendly-CP filtering & IDS SOVEREIGN orbital hangar spawn + preview camera
    let dom_ovr = MapOverrides {
        player_faction: Some(Faction::Dominion),
        ..MapOverrides::default()
    };
    let mut dom_sim = Simulation::new_with_overrides(101, dom_ovr);
    dom_sim.game_phase = GamePhase::Respawn;
    for (i, cp) in dom_sim.world.command_posts.iter_mut().enumerate() {
        cp.owner = if i == dom_sim.world.map.dominion_home_cp() {
            Faction::Dominion
        } else {
            Faction::Vanguard
        };
    }
    assert!(!dom_sim.is_valid_spawn_id(dom_sim.world.map.vanguard_home_cp()));
    assert!(dom_sim.is_valid_spawn_id(dom_sim.world.map.dominion_home_cp()));
    assert!(dom_sim.orbital_spawn_available());
    dom_sim.selected_spawn_cp = ORBITAL_SPAWN_ID;
    let cam_orb = dom_sim.compute_instant_camera();
    let sov_pos = dom_sim.world.capital_ships[1].position;
    assert!(
        cam_orb.target.distance(sov_pos) < 12.0,
        "Dominion orbital respawn preview camera must orbit IDS SOVEREIGN"
    );
    dom_sim.respawn_player();
    assert_eq!(dom_sim.world.player().on_cruiser_hangar, Some(1));
    assert!(
        dom_sim.world.capital_ships[1].is_in_hangar(dom_sim.world.player().position),
        "Dominion orbital respawn must land inside IDS SOVEREIGN hangar"
    );

    // 5. Boarding VCS RESOLUTE as Dominion fires enemy flagship boarding alert
    dom_sim.game_phase = GamePhase::Playing;
    let res_hangar = dom_sim.world.capital_ships[0].hangar_center_world();
    {
        let p = dom_sim.world.player_mut();
        p.position = res_hangar;
        p.velocity = Vec3::ZERO;
        p.on_cruiser_hangar = Some(0);
    }
    dom_sim.boarded_enemy_cruiser_alerted = false;
    step_idle(&mut dom_sim, 1);
    assert_eq!(
        dom_sim.control_alert_text,
        "BOARDED VCS RESOLUTE // SABOTAGE CORES"
    );

    // 6. Ticket deduction & Victory/Defeat inversion for Dominion
    let mut s_die = Simulation::new_with_overrides(42, dom_ovr);
    s_die.game_phase = GamePhase::Playing;
    let start_d = s_die.dominion_tickets;
    let start_v = s_die.vanguard_tickets;
    s_die.world.player_mut().alive = false;
    step_idle(&mut s_die, 1);
    assert_eq!(s_die.dominion_tickets, start_d - 1);
    assert_eq!(s_die.vanguard_tickets, start_v);
    assert_eq!(s_die.game_phase, GamePhase::Respawn);

    let mut s_win = Simulation::new_with_overrides(42, dom_ovr);
    s_win.game_phase = GamePhase::Playing;
    s_win.vanguard_tickets = 0;
    s_win.dominion_tickets = 60;
    step_idle(&mut s_win, 1);
    assert_eq!(s_win.game_phase, GamePhase::Victory);

    let mut s_lose = Simulation::new_with_overrides(42, dom_ovr);
    s_lose.game_phase = GamePhase::Playing;
    s_lose.vanguard_tickets = 45;
    s_lose.dominion_tickets = 0;
    step_idle(&mut s_lose, 1);
    assert_eq!(s_lose.game_phase, GamePhase::Defeat);

    // 7. Dominion ticket bleed alert triggers ONLY on dominion_ticket_bleed
    let mut s_bleed = Simulation::new_with_overrides(42, dom_ovr);
    s_bleed.game_phase = GamePhase::Playing;
    for cp in &mut s_bleed.world.command_posts {
        cp.owner = Faction::Vanguard;
    }
    let bleed_snap = build_snap(&s_bleed);
    assert!(bleed_snap.hud.dominion_ticket_bleed);
    assert!(
        bleed_snap
            .hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "TICKET BLEED"),
        "Dominion must see TICKET BLEED when Vanguard holds majority"
    );
}

#[test]
fn prd038_combat_doctrine_modifiers_damage_cooling_rof_and_hs_bonus() {
    let spec = weapons::weapon_spec(InfantryClass::Trooper, WeaponVariant::PrimaryA);
    let mut van_sim = Simulation::new(11);
    let mut dom_sim = Simulation::new_with_overrides(
        11,
        MapOverrides {
            player_faction: Some(Faction::Dominion),
            ..MapOverrides::default()
        },
    );
    van_sim.world.projectiles.clear();
    dom_sim.world.projectiles.clear();
    weapons::spawn_weapon_shots(
        &mut van_sim.world,
        spec,
        AwardTier::Mk1,
        Faction::Vanguard,
        true,
        Vec3::ZERO,
        Vec3::NEG_Z,
        Vec3::X,
        1.0,
        0.0,
        false,
        false,
        0.0,
        1,
    );
    weapons::spawn_weapon_shots(
        &mut dom_sim.world,
        spec,
        AwardTier::Mk1,
        Faction::Dominion,
        true,
        Vec3::ZERO,
        Vec3::NEG_Z,
        Vec3::X,
        1.0,
        0.0,
        false,
        false,
        0.0,
        1,
    );
    let v_dmg = van_sim.world.projectiles[0].damage;
    let d_dmg = dom_sim.world.projectiles[0].damage;
    assert!(
        (d_dmg - v_dmg * 1.08).abs() < 1e-3,
        "Dominion weapon damage must be 1.08x Vanguard ({d_dmg} vs {v_dmg})"
    );

    // Vanguard WeaponShot gets +0.05 precision headshot bonus; Dominion gets +0.00
    let target_base = Vec3::new(0.0, van_sim.world.map.terrain_height(0.0, 0.0), 0.0);
    for (sim, atk_fac, vic_fac, expected_mul) in [
        (
            &mut van_sim,
            Faction::Vanguard,
            Faction::Dominion,
            1.45 + 0.05,
        ),
        (&mut dom_sim, Faction::Dominion, Faction::Vanguard, 1.45),
    ] {
        sim.game_phase = GamePhase::Playing;
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        let start_ehp = {
            let v = &mut sim.world.troopers[1];
            v.alive = true;
            v.faction = vic_fac;
            v.apply_class(InfantryClass::Heavy);
            v.spawn_invuln_timer = 0.0;
            v.position = target_base;
            v.max_health + v.max_shield
        };
        let base_d = 40.0;
        sim.world.projectiles.clear();
        spawn_proj(
            &mut sim.world,
            target_base + Vec3::new(0.0, 1.62, -2.0),
            Vec3::new(0.0, 0.0, 500.0),
            atk_fac,
            weapon_shot(spec.id, 0, 0, 0, 0),
            true,
            base_d,
            0.0,
            1.0,
        );
        step_idle(&mut *sim, 1);
        let rem = sim.world.troopers[1].health + sim.world.troopers[1].shield;
        let dealt = start_ehp - rem;
        assert!(
            (dealt - base_d * expected_mul).abs() < 0.2,
            "{atk_fac:?} HS expected {}, got {dealt}",
            base_d * expected_mul
        );
    }

    // Cooling rate: Vanguard (1.12x) cools faster than Dominion (0.94x)
    van_sim.world.player_mut().weapon_heat = 0.8;
    dom_sim.world.player_mut().weapon_heat = 0.8;
    van_sim.step(0.25, &InputState::default());
    dom_sim.step(0.25, &InputState::default());
    assert!(
        van_sim.world.player().weapon_heat < dom_sim.world.player().weapon_heat,
        "Vanguard heat must cool faster than Dominion"
    );
}

#[test]
fn prd043_ai_enters_compounds_reaches_cps_and_walks_rooftop_ramp_with_zero_pinning() {
    use crate::terrain_math::{BiomeId, BuildingDensity, MapOverrides, MapSize};
    use crate::world::InfantryAiState;

    let cases = [(42u64, BiomeId::VerdantHigh), (77u64, BiomeId::RedCanyon)];
    let dt = 1.0 / 60.0;

    for (seed, biome) in cases {
        let mut sim = Simulation::new_with_overrides(
            seed,
            MapOverrides {
                biome: Some(biome),
                building_density: Some(BuildingDensity::Mixed),
                map_size: Some(MapSize::Medium),
                ..MapOverrides::default()
            },
        );
        sim.world.player_mut().alive = false;
        sim.world.player_mut().respawn_timer = 999.0;

        // 1. Zero initial ground troopers spawned inside solid walls or cover
        for t in sim.world.troopers.iter().skip(1) {
            if t.alive && t.cruiser_home.is_none() {
                assert!(
                    !sim.world.overlaps_any_structure(t.position, 0.42, 1.80),
                    "seed {seed} ({biome:?}): initial trooper {} spawned inside solid at {:?}",
                    t.id,
                    t.position
                );
            }
        }

        // 2. Verify walkable exterior rooftop ramp climbs cleanly onto the compound roof deck
        if let Some(&ramp) = sim.world.arch.outpost_ramps.first() {
            let mut pos = ramp.foot_pos - Vec3::new(ramp.up_dir.x * 1.4, 0.0, ramp.up_dir.y * 1.4);
            pos.y = sim.world.ground_support_y(pos.x, pos.z);
            let mut vel = Vec3::ZERO;
            let mut grounded = true;
            let mut max_y = pos.y;
            for _ in 0..160 {
                let wish = Vec3::new(ramp.up_dir.x * 6.5, vel.y, ramp.up_dir.y * 6.5);
                let mv = crate::physics::move_and_slide_infantry(
                    &sim.world, pos, wish, dt, 0.55, 1.85, grounded, 1080.0,
                );
                pos = mv.position;
                vel = mv.velocity;
                grounded = mv.grounded;
                max_y = max_y.max(pos.y);
            }
            assert!(
                max_y >= ramp.foot_pos.y + ramp.rise - 0.65,
                "seed {seed} ({biome:?}): trooper failed to walk up rooftop ramp (max_y={max_y:.2}, target>={:.2})",
                ramp.foot_pos.y + ramp.rise - 0.65
            );
        }

        // 3. 25 s live combat sim: verify AI enters compounds, reaches CPs, never respawns in walls,
        //    and never suffers prolonged wall pinning!
        let n = sim.world.troopers.len();
        let mut prev_alive = vec![false; n];
        let mut anchor: Vec<Vec3> = sim.world.troopers.iter().map(|t| t.position).collect();
        let mut stall_ticks = vec![0u32; n];
        let mut max_stall_s = 0.0f32;
        let mut ever_indoor = vec![false; n];
        let mut ever_reached_cp = vec![false; n];
        let mut ever_entered_compound_cp = 0usize;
        for (i, t) in sim.world.troopers.iter().enumerate() {
            prev_alive[i] = t.alive;
        }

        let van_home = sim.world.map.vanguard_home_cp();
        let dom_home = sim.world.map.dominion_home_cp();
        for _step in 0..1500 {
            step_idle(&mut sim, 1);
            for (i, t) in sim.world.troopers.iter().enumerate().skip(1) {
                if t.cruiser_home.is_some() || t.in_vehicle() {
                    continue;
                }
                if t.alive && !prev_alive[i] {
                    assert!(
                        !sim.world.overlaps_any_structure(t.position, 0.42, 1.80),
                        "seed {seed} ({biome:?}): respawned trooper {} inside wall at {:?}",
                        t.id,
                        t.position
                    );
                    anchor[i] = t.position;
                    stall_ticks[i] = 0;
                }
                prev_alive[i] = t.alive;
                if !t.alive {
                    continue;
                }
                if sim.world.arch.is_in_floorplan(t.position) {
                    ever_indoor[i] = true;
                }
                let own_home = if t.faction == Faction::Vanguard {
                    van_home
                } else {
                    dom_home
                };
                for cp in &sim.world.command_posts {
                    if cp.spec.id == own_home {
                        continue;
                    }
                    let d_xz = (t.position.x - cp.position.x).hypot(t.position.z - cp.position.z);
                    if d_xz <= 28.0 {
                        ever_reached_cp[i] = true;
                        if sim.world.arch.is_in_floorplan(t.position) {
                            ever_entered_compound_cp += 1;
                        }
                    }
                }
                if (t.position - anchor[i]).xz().length() >= 1.2 {
                    anchor[i] = t.position;
                    stall_ticks[i] = 0;
                } else if t.ai_state == InfantryAiState::AdvanceToObjective {
                    stall_ticks[i] += 1;
                    max_stall_s = max_stall_s.max((stall_ticks[i] as f32) * dt);
                } else {
                    stall_ticks[i] = 0;
                    anchor[i] = t.position;
                }
            }
        }

        let indoor_ai = ever_indoor.iter().filter(|&&v| v).count();
        let cp_ai = ever_reached_cp.iter().filter(|&&v| v).count();
        assert!(
            indoor_ai >= 4,
            "seed {seed} ({biome:?}): expected >= 4 AI troopers entering compounds in 25s, got {indoor_ai}"
        );
        assert!(
            cp_ai >= 6,
            "seed {seed} ({biome:?}): expected >= 6 AI troopers reaching non-home CPs in 25s, got {cp_ai}"
        );
        assert!(
            ever_entered_compound_cp >= 10,
            "seed {seed} ({biome:?}): expected sustained indoor CP compound presence, got {ever_entered_compound_cp} ticks"
        );
        assert!(
            max_stall_s < 3.5,
            "seed {seed} ({biome:?}): prolonged wall pinning detected ({max_stall_s:.2}s)"
        );
    }
}
