use super::helpers::*;

#[test]
fn trackpad_clickless_controls_sensitivity_invert_and_scroll_work() {
    let mut sim = make_sim(203);
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
    }

    // 1. Sensitivity hotkeys `[` / `]` clamp cleanly to 0.4..=2.2 and emit CombatAlert
    let mut input = InputState::default();
    for _ in 0..12 {
        input.begin_frame();
        input.set_key(Key::BracketLeft, true);
        sim.step(1.0 / 60.0, &input);
        input.set_key(Key::BracketLeft, false);
    }
    assert!((sim.look_sensitivity - 0.4).abs() < 1e-4);
    let snap_lo = build_snap(&sim);
    assert!(
        snap_lo
            .hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "SENS 40%")
    );

    for _ in 0..14 {
        input.begin_frame();
        input.set_key(Key::BracketRight, true);
        sim.step(1.0 / 60.0, &input);
        input.set_key(Key::BracketRight, false);
    }
    assert!((sim.look_sensitivity - 2.2).abs() < 1e-4);
    let snap_hi = build_snap(&sim);
    assert!(
        snap_hi
            .hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "SENS 220%")
    );

    // 2. Clickless `F` fires infantry blaster, `Z` engages ADS, `I/J/K/L` steers without conflict
    let mut inf_in = InputState::default();
    let yaw_before = sim.world.player().yaw;
    inf_in.set_key(Key::F, true);
    inf_in.set_key(Key::Z, true);
    inf_in.set_key(Key::L, true);
    let p_proj_before = sim
        .world
        .projectiles
        .iter()
        .filter(|p| p.owner_is_player)
        .count();
    sim.step(1.0 / 60.0, &inf_in);
    let p_proj_after = sim
        .world
        .projectiles
        .iter()
        .filter(|p| p.owner_is_player)
        .count();
    assert!(
        p_proj_after > p_proj_before,
        "clickless F should fire infantry blaster"
    );
    assert!(sim.ads_factor > 0.0, "Z should smoothly engage ADS");
    assert!(
        sim.world.player().yaw < yaw_before,
        "L key should smoothly turn yaw right"
    );

    // Two-finger scroll on foot adjusts 3P zoom when away from friendly CP
    let h_center = sim.world.map.terrain_height(0.0, 0.0);
    sim.world.player_mut().position = Vec3::new(0.0, h_center, 0.0);
    let zoom_before = sim.cam_zoom_offset;
    let scroll_in = InputState {
        scroll_delta: 2.0,
        ..Default::default()
    };
    sim.step(1.0 / 60.0, &scroll_in);
    assert!(
        sim.cam_zoom_offset < zoom_before,
        "scroll on foot should adjust 3P camera zoom"
    );

    // 3. In starfighter: `T` inverts pitch, scroll adjusts throttle & horizontal roll, `F` fires lasers, `Q` fires missile
    let pad_idx = parked_ship_idx(&sim, Faction::Vanguard);
    let ship_pos = sim.world.starfighters[pad_idx].position;
    sim.world.player_mut().position = ship_pos + Vec3::new(3.0, 0.0, 0.0);
    press_key(&mut sim, Key::E);
    assert!(sim.world.player().in_ship_id.is_some());

    // Move ship to open air for flight control checks
    {
        let s = &mut sim.world.starfighters[pad_idx];
        s.position = Vec3::new(0.0, 450.0, 0.0);
        s.throttle = 0.2;
        s.speed = 60.0;
        s.pitch = 0.0;
        s.pitch_rate = 0.0;
    }
    // Scroll throttle up + horizontal scroll strafe/bank + clickless F & Q
    let mut ship_in = InputState {
        scroll_delta: 3.0,
        scroll_delta_x: 2.0,
        ..Default::default()
    };
    ship_in.set_key(Key::F, true);
    ship_in.set_key(Key::Q, true);
    let before_ship_proj = sim.world.projectiles.len();
    sim.step(1.0 / 60.0, &ship_in);
    let s = &sim.world.starfighters[pad_idx];
    assert!(
        s.throttle > 0.35,
        "two-finger scroll_delta should raise ship throttle, got {}",
        s.throttle
    );
    assert!(
        s.visual_bank.abs() > 0.01,
        "two-finger scroll_delta_x should bank/strafe starfighter"
    );
    let spawned = &sim.world.projectiles[before_ship_proj..];
    assert!(
        spawned
            .iter()
            .any(|p| p.kind == ProjectileKind::FighterLaser),
        "clickless F should fire twin fighter lasers"
    );
    assert!(
        spawned.iter().any(|p| p.kind == ProjectileKind::Missile),
        "clickless Q should launch lock-on missile"
    );

    // `T` toggles invert_flight_pitch and reverses pitch input response
    press_key(&mut sim, Key::T);
    assert!(sim.invert_flight_pitch);
    let snap_inv = build_snap(&sim);
    assert!(
        snap_inv
            .hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "FLIGHT PITCH INVERT ON")
    );
    sim.world.starfighters[pad_idx].pitch = 0.0;
    sim.world.starfighters[pad_idx].pitch_rate = 0.0;
    press_key(&mut sim, Key::I);
    let pitch_inverted = sim.world.starfighters[pad_idx].pitch;
    assert!(
        pitch_inverted < 0.0,
        "inverted pitch with Key::I should nose down, got {pitch_inverted}"
    );
}

#[test]
fn pause_freezes_simulation_mutes_audio_and_allows_utility_hotkeys() {
    let mut sim = Simulation::new(210);
    // Esc / P on Title screen must not enter Paused
    let mut title_pause = key_input(Key::Escape);
    title_pause.set_key(Key::P, true);
    sim.step(1.0 / 60.0, &title_pause);
    assert_eq!(sim.game_phase, GamePhase::Title);

    sim.game_phase = GamePhase::Playing;
    step_idle(&mut sim, 30);
    sim.interact_prompt = Some("[E] BOARD STARFIGHTER".to_string());

    // Press P during Playing -> immediate Paused, cleared interact_prompt, muted audio
    let (ev, eng) = press_key(&mut sim, Key::P);
    assert_eq!(sim.game_phase, GamePhase::Paused);
    assert!(sim.interact_prompt.is_none());
    assert!(ev.is_empty());
    assert!(eng.muted, "continuous audio must be muted while paused");

    // Snapshot full simulation state
    let frozen_time = sim.time;
    let frozen_player_pos = sim.world.player().position;
    let frozen_cloud_pos = sim.world.clouds[0].position;
    let frozen_asteroid_rot = sim.world.asteroids[0].rotation;
    let frozen_ai_positions: Vec<Vec3> = sim.world.troopers.iter().map(|t| t.position).collect();
    let frozen_proj_count = sim.world.projectiles.len();
    let frozen_tickets = (sim.vanguard_tickets, sim.dominion_tickets);

    // Step 60 frames while paused with movement/look inputs -> everything stays completely frozen
    let mut busy = key_input(Key::W);
    busy.set_key(Key::Space, true);
    busy.set_key(Key::F, true);
    busy.mouse_delta = Vec2::new(24.0, -12.0);
    for _ in 0..60 {
        let (ev, eng) = sim.step(1.0 / 60.0, &busy);
        assert!(ev.is_empty());
        assert!(eng.muted);
        busy.begin_frame();
    }
    assert_eq!(sim.time, frozen_time);
    assert_eq!(sim.world.player().position, frozen_player_pos);
    assert_eq!(sim.world.clouds[0].position, frozen_cloud_pos);
    assert_eq!(sim.world.asteroids[0].rotation, frozen_asteroid_rot);
    let after_ai_positions: Vec<Vec3> = sim.world.troopers.iter().map(|t| t.position).collect();
    assert_eq!(after_ai_positions, frozen_ai_positions);
    assert_eq!(sim.world.projectiles.len(), frozen_proj_count);
    assert_eq!((sim.vanguard_tickets, sim.dominion_tickets), frozen_tickets);

    // Utility hotkeys (F3, [/], T) still work cleanly while paused without advancing time
    let base_sens = sim.look_sensitivity;
    let mut util = key_input(Key::F3);
    util.set_key(Key::BracketRight, true);
    util.set_key(Key::T, true);
    sim.step(1.0 / 60.0, &util);
    assert_eq!(sim.game_phase, GamePhase::Paused);
    assert_eq!(sim.time, frozen_time);
    assert!(sim.show_telemetry);
    assert!(sim.look_sensitivity > base_sens);
    assert!(sim.invert_flight_pitch);
}

#[test]
fn pause_resume_variants_prevent_stray_fire_and_r_restarts_match() {
    let mut sim = make_sim(211);

    // Verify Esc pauses and Esc / P / Enter each resume cleanly without firing
    for resume_key in [Key::Escape, Key::P, Key::Enter] {
        press_key(&mut sim, Key::Escape);
        assert_eq!(sim.game_phase, GamePhase::Paused);

        let proj_before = sim.world.projectiles.len();
        let mut res = InputState::default();
        res.set_key(resume_key, true);
        let (ev, eng) = sim.step(1.0 / 60.0, &res);
        assert_eq!(sim.game_phase, GamePhase::Playing);
        assert!(!eng.muted);
        assert!(ev.is_empty());
        assert_eq!(sim.world.projectiles.len(), proj_before);
    }

    // Click-to-resume on the RESUME button (held across multiple frames) must NEVER fire a stray infantry shot
    press_key(&mut sim, Key::P);
    assert_eq!(sim.game_phase, GamePhase::Paused);
    sim.world.player_mut().fire_cooldown = 0.0;
    let heat_before = sim.world.player().weapon_heat;

    let pause_layout = menu_layout::PauseMenuLayout::from_screen(1280.0, 720.0);
    let mut click = InputState {
        window_width: 1280,
        window_height: 720,
        mouse_pos: pause_layout.button_center_px(menu_layout::PauseButton::Resume),
        ..InputState::default()
    };
    click.set_mouse_left(true);
    let (ev0, eng0) = sim.step(1.0 / 60.0, &click);
    assert_eq!(sim.game_phase, GamePhase::Playing);
    assert!(!eng0.muted);
    assert!(ev0.is_empty());
    assert_eq!(sim.world.player().weapon_heat, heat_before);

    // Keep LMB held for 12 more frames -> still zero stray shots
    click.begin_frame();
    for _ in 0..12 {
        sim.step(1.0 / 60.0, &click);
        assert_eq!(
            sim.world.player().weapon_heat,
            heat_before,
            "holding resume click must not fire a stray infantry bolt"
        );
    }

    // Release LMB, let guard finish, then intentional click fires normally
    click.set_mouse_left(false);
    step_n(&mut sim, 10, &click);
    click.set_mouse_left(true);
    sim.step(1.0 / 60.0, &click);
    assert!(
        sim.world.player().weapon_heat > heat_before,
        "intentional click after releasing resume click must fire"
    );

    // Also verify click-to-resume guard while piloting a starfighter
    let pad_idx = parked_ship_idx(&sim, Faction::Vanguard);
    let ship_id = sim.world.starfighters[pad_idx].id;
    sim.world.starfighters[pad_idx].pilot = PilotKind::Player;
    sim.world.starfighters[pad_idx].fire_cooldown = 0.0;
    sim.world.starfighters[pad_idx].weapon_heat = 0.0;
    sim.world.player_mut().in_ship_id = Some(ship_id);

    let (_, eng_ship_paused) = press_key(&mut sim, Key::Escape);
    assert_eq!(sim.game_phase, GamePhase::Paused);
    assert!(eng_ship_paused.muted);

    let mut ship_click = InputState {
        window_width: 1280,
        window_height: 720,
        mouse_pos: pause_layout.button_center_px(menu_layout::PauseButton::Resume),
        ..InputState::default()
    };
    ship_click.set_mouse_left(true);
    sim.step(1.0 / 60.0, &ship_click);
    assert_eq!(sim.game_phase, GamePhase::Playing);
    ship_click.begin_frame();
    for _ in 0..6 {
        sim.step(1.0 / 60.0, &ship_click);
        assert_eq!(
            sim.world.fighter_by_id(ship_id).unwrap().weapon_heat,
            0.0,
            "holding resume click in starfighter must not fire stray lasers"
        );
    }

    // Press R while Paused -> clean reset_match() preserving user preferences & advancing seed/map rev
    sim.show_telemetry = true;
    sim.invert_flight_pitch = true;
    sim.vanguard_tickets = 77;
    sim.dominion_tickets = 42;
    let pre_restart_seed = sim.world.seed;
    let pre_restart_rev = sim.map_generation_rev;
    sim.game_phase = GamePhase::Paused;
    let (_, eng_restart) = press_key(&mut sim, Key::R);
    assert_eq!(sim.game_phase, GamePhase::Playing);
    assert!(!eng_restart.muted);
    assert_eq!(sim.vanguard_tickets, sim.starting_tickets);
    assert_eq!(sim.dominion_tickets, sim.starting_tickets);
    assert_eq!(sim.time, 0.0);
    assert_eq!(sim.world.seed, pre_restart_seed.wrapping_add(1));
    assert_eq!(sim.map_generation_rev, pre_restart_rev + 1);
    assert!(sim.show_telemetry);
    assert!(sim.invert_flight_pitch);
}

#[test]
fn title_map_controls_and_rematch_regenerate_seed_and_bump_revision() {
    let mut sim = Simulation::new(42);
    assert_eq!(sim.game_phase, GamePhase::Title);
    let rev0 = sim.map_generation_rev;
    let biome0 = sim.world.map.biome;
    let arch0 = sim.world.map.archetype;

    // [B] cycles biome live on Title screen and bumps map_generation_rev
    let mut inp = key_input(Key::B);
    sim.step(1.0 / 60.0, &inp);
    assert_eq!(sim.game_phase, GamePhase::Title);
    assert_eq!(sim.world.map.biome, biome0.next());
    assert_eq!(sim.map_generation_rev, rev0 + 1);

    // [M] cycles the 5 outdoor terrain archetypes live on Title screen
    inp.begin_frame();
    inp.set_key(Key::B, false);
    inp.set_key(Key::M, true);
    sim.step(1.0 / 60.0, &inp);
    assert_eq!(sim.world.map.archetype, arch0.next());
    assert_eq!(sim.map_generation_rev, rev0 + 2);

    let mut expected_rev = rev0 + 2;

    // [N] rolls a brand-new seed and clears manual outdoor biome/archetype overrides
    let pre_outdoor_seed = sim.world.seed;
    inp.begin_frame();
    inp.set_key(Key::M, false);
    inp.set_key(Key::N, true);
    sim.step(1.0 / 60.0, &inp);
    expected_rev += 1;
    assert_ne!(sim.world.seed, pre_outdoor_seed);
    assert!(sim.map_overrides.biome.is_none());
    assert!(sim.map_overrides.archetype.is_none());
    assert_eq!(sim.map_generation_rev, expected_rev);

    // Rematch via reset_match advances seed & bumps revision for GPU hot-swap
    let pre_seed = sim.world.seed;
    sim.reset_match();
    assert_eq!(sim.world.seed, pre_seed.wrapping_add(1));
    assert_eq!(sim.map_generation_rev, expected_rev + 1);
    assert_eq!(sim.game_phase, GamePhase::Playing);
}

#[test]
fn respawn_map_projection_keeps_all_cps_inside_bounds_across_all_five_archetypes() {
    use crate::terrain_math::{MapArchetype, MapOverrides, SymmetryMode};

    for (ai, &arch) in MapArchetype::ALL.iter().enumerate() {
        for &sym in &[
            SymmetryMode::Rotational180,
            SymmetryMode::MirrorAxis,
            SymmetryMode::Asymmetric,
        ] {
            let ovr = MapOverrides {
                archetype: Some(arch),
                symmetry: Some(sym),
                ..MapOverrides::default()
            };
            let mut sim = make_sim_ovr(700 + ai as u64 * 17, ovr);
            let cp_pos = sim.compute_respawn_cp_map_pos();
            let cp_n = sim.world.command_posts.len();
            for (i, p) in cp_pos[..cp_n].iter().enumerate() {
                assert!(
                    (0.10..=0.90).contains(&p.x) && (0.10..=0.90).contains(&p.y),
                    "archetype {arch:?} sym {sym:?} CP{i} projected out of [0.10..0.90]: {p:?}"
                );
            }

            // North (-Z) maps toward top (y < 0.5) and East (+X) maps toward right (x > 0.5)
            let ext = sim.respawn_map_extent();
            let north = Simulation::project_world_to_map(0.0, -300.0, ext);
            let east = Simulation::project_world_to_map(300.0, 0.0, ext);
            assert!(north.y < 0.4 && (north.x - 0.5).abs() < 1e-4);
            assert!(east.x > 0.6 && (east.y - 0.5).abs() < 1e-4);

            // Populated strictly during GamePhase::Respawn (empty in Playing)
            sim.game_phase = GamePhase::Playing;
            let snap_play = build_snap(&sim);
            assert!(snap_play.hud.respawn_dots.is_empty());

            sim.game_phase = GamePhase::Respawn;
            let snap_resp = build_snap(&sim);
            assert_eq!(snap_resp.hud.respawn_cp_map_pos, cp_pos);
            assert_eq!(snap_resp.hud.respawn_cp_count, cp_n);
            assert!(snap_resp.hud.orbital_spawn_available);
            assert!(snap_resp.hud.respawn_corridor_count >= cp_n - 1);
            assert!(
                snap_resp.hud.respawn_corridors[..snap_resp.hud.respawn_corridor_count]
                    .iter()
                    .all(|(a, b)| (*b - *a).length_squared() > 1e-4),
                "all active outdoor corridors must project as non-degenerate segments"
            );
            assert!(
                snap_resp
                    .hud
                    .respawn_dots
                    .iter()
                    .any(|d| d.kind == RadarBlipKind::Infantry)
                    && snap_resp
                        .hud
                        .respawn_dots
                        .iter()
                        .any(|d| d.kind == RadarBlipKind::HoverTank)
                    && snap_resp
                        .hud
                        .respawn_dots
                        .iter()
                        .any(|d| d.kind == RadarBlipKind::Starfighter),
                "respawn map dots must include infantry, hover tanks, and landing pads"
            );
        }
    }
}

#[test]
fn respawn_map_mouse_hover_click_select_double_click_class_and_cycle_work() {
    let mut sim = Simulation::new_with_overrides(
        42,
        MapOverrides {
            cp_count: Some(5),
            ..MapOverrides::default()
        },
    );
    sim.game_phase = GamePhase::Respawn;
    sim.world.player_mut().alive = false;
    sim.world.player_mut().respawn_timer = 1.2;
    let cp_states = [
        (Faction::Vanguard, 1.0),
        (Faction::Vanguard, 1.0),
        (Faction::Vanguard, 1.0),
        (Faction::Neutral, 0.0),
        (Faction::Dominion, -1.0),
    ];
    for (cp, (owner, prog)) in sim.world.command_posts.iter_mut().zip(cp_states) {
        cp.owner = owner;
        cp.capture_progress = prog;
    }
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
    }
    sim.selected_spawn_cp = 0;
    sim.selected_class = InfantryClass::Trooper;

    let layout = respawn_layout::RespawnLayout::from_screen(1280.0, 720.0);
    let cp_pos = sim.compute_respawn_cp_map_pos();

    // 1. Hovering friendly CP1 sets hovered_spawn_id; clicking selects CP1 without premature deploy
    hover_px_at(&mut sim, 1280, 720, layout.cp_center_px(cp_pos[1]));
    assert_eq!(sim.hovered_spawn_id, Some(1));
    assert_eq!(sim.selected_spawn_cp, 0);

    click_px(&mut sim, layout.cp_center_px(cp_pos[1]));
    assert_eq!(sim.selected_spawn_cp, 1);
    assert_eq!(sim.game_phase, GamePhase::Respawn);

    // 2. Even with respawn_timer == 0: clicking a DIFFERENT friendly CP selects it without deploying!
    sim.world.player_mut().respawn_timer = 0.0;
    let cp2_px = layout.cp_center_px(cp_pos[2]);
    click_px(&mut sim, cp2_px);
    assert_eq!(sim.selected_spawn_cp, 2);
    assert_eq!(sim.game_phase, GamePhase::Respawn);

    // 3. Clicking enemy (CP4) or neutral (CP3) or blank canvas is safely ignored
    for &bad_pos in &[
        layout.cp_center_px(cp_pos[3]),
        layout.cp_center_px(cp_pos[4]),
        Vec2::new(20.0, 20.0),
    ] {
        click_px(&mut sim, bad_pos);
        assert_eq!(sim.hovered_spawn_id, None);
        assert_eq!(sim.selected_spawn_cp, 2);
        assert_eq!(sim.game_phase, GamePhase::Respawn);
    }

    // 4. Clicking class cards switches selected_class without deploying
    click_px(&mut sim, layout.class_cards[1].center() * layout.scale);
    assert_eq!(sim.selected_class, InfantryClass::Heavy);
    assert_eq!(sim.game_phase, GamePhase::Respawn);

    // 5. Quick double-click (clicking ALREADY selected CP2 when timer == 0) deploys immediately!
    click_px(&mut sim, cp2_px);
    assert_eq!(sim.game_phase, GamePhase::Playing);
    assert!(sim.world.player().alive);
    assert_eq!(sim.world.player().class, InfantryClass::Heavy);

    // 6. Clicking [DEPLOY] button deploys when timer == 0 (and does nothing while timer > 0)
    sim.game_phase = GamePhase::Respawn;
    sim.world.player_mut().alive = false;
    sim.world.player_mut().respawn_timer = 1.0;
    let deploy_px = layout.deploy_btn.center() * layout.scale;
    click_px(&mut sim, deploy_px);
    assert_eq!(sim.game_phase, GamePhase::Respawn);

    sim.world.player_mut().respawn_timer = 0.0;
    click_px(&mut sim, deploy_px);
    assert_eq!(sim.game_phase, GamePhase::Playing);

    // 7. Keyboard Left/Right/Tab cycles across owned friendly CPs (0, 1, 2) + ORBITAL_SPAWN_ID (5)
    sim.game_phase = GamePhase::Respawn;
    sim.world.player_mut().alive = false;
    sim.world.player_mut().respawn_timer = 0.5;
    sim.selected_spawn_cp = 0;

    for (key, want) in [
        (Key::Right, 1),
        (Key::Tab, 2),
        (Key::Right, ORBITAL_SPAWN_ID),
        (Key::Right, 0),
        (Key::Left, ORBITAL_SPAWN_ID),
    ] {
        press_key(&mut sim, key);
        assert_eq!(sim.selected_spawn_cp, want);
    }

    // Destroying VCS RESOLUTE removes orbital spawn and auto-shifts selection back to friendly CP
    sim.world.capital_ships[0].hull = 0.0;
    step_idle(&mut sim, 1);
    assert_ne!(sim.selected_spawn_cp, ORBITAL_SPAWN_ID);
    assert!(!sim.orbital_spawn_available());
}

#[test]
fn respawn_orbital_hangar_deploy_and_live_preview_camera_work() {
    let mut sim = Simulation::new(88);
    sim.game_phase = GamePhase::Respawn;
    sim.world.player_mut().alive = false;
    sim.world.player_mut().respawn_timer = 0.0;
    sim.selected_spawn_cp = 1;

    // 1. Live preview camera orbits elevated above selected ground CP1
    let cp1_pos = sim.world.command_posts[1].position;
    let snap_ground = build_snap(&sim);
    assert!(
        snap_ground.camera_target.distance(cp1_pos) < 25.0,
        "respawn preview camera must target selected CP1"
    );
    assert!(
        snap_ground.camera_eye.y > cp1_pos.y + 30.0 && snap_ground.camera_eye.y < 500.0,
        "ground preview camera must orbit at elevated tactical altitude"
    );

    // 2. Click VCS RESOLUTE orbital badge -> selects ORBITAL_SPAWN_ID & camera snaps to orbit cruiser
    let layout = respawn_layout::RespawnLayout::from_screen(1280.0, 720.0);
    click_px(&mut sim, layout.orbital_center_px());
    assert_eq!(sim.selected_spawn_cp, ORBITAL_SPAWN_ID);
    assert_eq!(sim.game_phase, GamePhase::Respawn);

    let cruiser_pos = sim.world.capital_ships[0].position;
    let snap_orb = build_snap(&sim);
    assert!(
        snap_orb.camera_target.distance(cruiser_pos) < 30.0 && snap_orb.camera_eye.y > 3200.0,
        "orbital preview camera must orbit VCS RESOLUTE (eye={:?}, cruiser={:?})",
        snap_orb.camera_eye,
        cruiser_pos
    );

    // 3. Deploy to Orbital Hangar -> spawns safely inside VCS RESOLUTE hangar deck beside Starfighter!
    press_key(&mut sim, Key::Enter);
    assert_eq!(sim.game_phase, GamePhase::Playing);
    let p = sim.world.player();
    assert!(p.alive);
    assert_eq!(p.on_cruiser_hangar, Some(0));
    assert!((p.spawn_invuln_timer - 1.5).abs() < 0.05);
    assert!(
        sim.world.capital_ships[0].is_in_hangar(p.position),
        "orbital respawn must place player strictly inside VCS RESOLUTE hangar"
    );
    let fighter_pos = sim.world.capital_ships[0].hangar_center_world();
    let dist_to_fighter = p.position.distance(fighter_pos);
    assert!(
        (4.0..=20.0).contains(&dist_to_fighter),
        "player must spawn right beside parked hangar Starfighter (dist={dist_to_fighter})"
    );
    let cand = sim
        .world
        .find_boarding_candidate(p.position, p.aim_dir(), p.faction);
    assert!(
        cand.is_some(),
        "player spawning in orbital hangar must immediately be able to board the Starfighter"
    );
}

#[test]
fn xbox_gamepad_end_to_end_covers_menus_infantry_tank_starfighter_and_hotplug() {
    let idle_gp = gp_idle();

    let mut sim = Simulation::new(42);
    let mut input = InputState::default();
    assert_eq!(sim.game_phase, GamePhase::Title);

    // 1. Title screen: [X] seed, [Y] biome, [RB] weather, D-Pad mode/size/terrain, [A] deploy
    let seed0 = sim.world.seed;
    step_gp(&mut sim, &mut input, GamepadSnapshot { x: true, ..idle_gp });
    assert_ne!(sim.world.seed, seed0, "[X] must reroll seed on Title");
    assert!(sim.gamepad_connected && sim.using_gamepad);

    let biome0 = sim.world.map.biome;
    tap_gp(&mut sim, &mut input, GamepadSnapshot { y: true, ..idle_gp });
    assert_ne!(sim.world.map.biome, biome0, "[Y] must cycle biome on Title");

    let weather0 = sim.world.map.weather;
    tap_gp(
        &mut sim,
        &mut input,
        GamepadSnapshot {
            rb: true,
            ..idle_gp
        },
    );
    assert_ne!(
        sim.world.map.weather, weather0,
        "[RB] must cycle weather on Title"
    );

    let density0 = sim.world.map.building_density;
    tap_gp(
        &mut sim,
        &mut input,
        GamepadSnapshot {
            dpad_right: true,
            ..idle_gp
        },
    );
    assert_ne!(
        sim.world.map.building_density, density0,
        "D-Pad Right must cycle density mode on Title"
    );

    // Ensure outdoor/mixed map for tank & starfighter tests, then deploy with [A]
    sim.rebuild_map(42, MapOverrides::default(), GamePhase::Title);
    tap_gp(&mut sim, &mut input, GamepadSnapshot { a: true, ..idle_gp });
    assert_eq!(
        sim.game_phase,
        GamePhase::Playing,
        "[A] must deploy from Title"
    );
    step_gp(&mut sim, &mut input, idle_gp);

    // 2. Infantry: analog Left Stick move + L3 sprint, Right Stick look, RT fire, LT ADS, RB sec,
    // LB dodge, A jump/jetpack, R3/D-Pad Down camera, View/D-Pad Up map, D-Pad L/R class cycle
    let (pos0, yaw0, pitch0) = (
        sim.world.player().position,
        sim.world.player().yaw,
        sim.world.player().pitch,
    );
    for i in 0..10 {
        step_gp(
            &mut sim,
            &mut input,
            GamepadSnapshot {
                ly: 0.9,
                rx: 0.85,
                ry: 0.65,
                l3: i == 0,
                ..idle_gp
            },
        );
    }
    assert!(
        sim.world.player().position.distance(pos0) > 0.3,
        "Left Stick must move infantry"
    );
    assert!(
        (sim.world.player().yaw - yaw0).abs() > 0.05,
        "Right Stick X must rotate infantry yaw"
    );
    assert!(
        (sim.world.player().pitch - pitch0).abs() > 0.02,
        "Right Stick Y must rotate infantry pitch"
    );

    sim.world.player_mut().fire_cooldown = 0.0;
    let (proj0, ammo0) = (sim.world.projectiles.len(), sim.world.player().ammo);
    step_gp(
        &mut sim,
        &mut input,
        GamepadSnapshot {
            lt: 0.9,
            rt: 0.9,
            rb: true,
            ..idle_gp
        },
    );
    assert!(sim.world.player().aiming, "[LT] must engage ADS");
    assert!(
        sim.world.projectiles.len() > proj0,
        "[RT] must fire primary weapon"
    );
    assert_eq!(
        sim.world.player().ammo,
        ammo0 - 1,
        "[RB] must trigger secondary ability"
    );

    tap_gp(
        &mut sim,
        &mut input,
        GamepadSnapshot {
            lb: true,
            ..idle_gp
        },
    );
    assert!(
        sim.world.player().dodge_timer > 0.0,
        "[LB] must trigger combat dodge roll"
    );

    sim.world.player_mut().dodge_timer = 0.0;
    sim.world.player_mut().grounded = true;
    tap_gp(&mut sim, &mut input, GamepadSnapshot { a: true, ..idle_gp });
    assert!(
        sim.world.player().velocity.y > 5.0,
        "[A] must jump from ground"
    );
    for _ in 0..12 {
        step_gp(&mut sim, &mut input, GamepadSnapshot { a: true, ..idle_gp });
    }
    assert!(
        sim.world.player().jet_fuel < 0.98,
        "Holding [A] airborne must engage jetpack"
    );

    let fp0 = sim.first_person;
    tap_gp(
        &mut sim,
        &mut input,
        GamepadSnapshot {
            dpad_down: true,
            ..idle_gp
        },
    );
    assert_ne!(
        sim.first_person, fp0,
        "[D-Pad Down] must toggle 1P/3P camera"
    );
    tap_gp(
        &mut sim,
        &mut input,
        GamepadSnapshot {
            view: true,
            ..idle_gp
        },
    );
    assert!(sim.map_expanded, "[View] must open expanded tactical map");
    tap_gp(
        &mut sim,
        &mut input,
        GamepadSnapshot {
            dpad_up: true,
            ..idle_gp
        },
    );
    assert!(!sim.map_expanded, "[D-Pad Up] must close expanded map");

    let cp0_pos = sim.world.command_posts[0].position;
    sim.world.player_mut().position = cp0_pos + Vec3::new(2.0, 0.0, 0.0);
    let cls0 = sim.selected_class;
    tap_gp(
        &mut sim,
        &mut input,
        GamepadSnapshot {
            dpad_right: true,
            ..idle_gp
        },
    );
    assert_ne!(
        sim.selected_class, cls0,
        "[D-Pad Right] must cycle unlocked class at friendly CP"
    );

    // 3. Hover Tank: board via [X], drive via Left Stick, aim turret via Right Stick, fire [RT]/[RB], exit [X]
    let tank_idx = parked_tank_idx(&sim, Faction::Vanguard);
    sim.world.player_mut().position =
        sim.world.hover_tanks[tank_idx].position + Vec3::new(3.0, 0.0, 0.0);
    tap_gp(&mut sim, &mut input, GamepadSnapshot { x: true, ..idle_gp });
    assert!(
        sim.world.player().in_tank_id.is_some(),
        "[X] must board nearby Hover Tank"
    );
    let tyaw0 = sim.world.hover_tanks[tank_idx].turret_yaw;
    sim.world.projectiles.clear();
    step_gp(&mut sim, &mut input, idle_gp);
    let mut fired_tank_shot = false;
    for _ in 0..8 {
        step_gp(
            &mut sim,
            &mut input,
            GamepadSnapshot {
                ly: 1.0,
                rx: 0.85,
                l3: true,
                rt: 0.9,
                rb: true,
                ..idle_gp
            },
        );
        fired_tank_shot |= sim.world.projectiles.iter().any(|p| p.owner_is_player);
    }
    assert!(
        (sim.world.hover_tanks[tank_idx].turret_yaw - tyaw0).abs() > 0.05,
        "Right Stick must rotate Hover Tank turret"
    );
    assert!(fired_tank_shot, "[RT]/[RB] must fire Hover Tank weapons");
    tap_gp(&mut sim, &mut input, GamepadSnapshot { x: true, ..idle_gp });
    assert!(
        sim.world.player().in_tank_id.is_none(),
        "[X] must disembark Hover Tank"
    );

    // 4. Starfighter: board via [X], throttle/steer/boost/fire/missile/barrel-roll/disembark
    let ship_idx = parked_ship_idx(&sim, Faction::Vanguard);
    sim.world.player_mut().position =
        sim.world.starfighters[ship_idx].position + Vec3::new(4.0, 0.0, 0.0);
    tap_gp(&mut sim, &mut input, GamepadSnapshot { x: true, ..idle_gp });
    assert!(
        sim.world.player().in_ship_id.is_some(),
        "[X] must board Starfighter"
    );
    let syaw0 = sim.world.starfighters[ship_idx].yaw;
    sim.world.starfighters[ship_idx].fire_cooldown = 0.0;
    sim.world.starfighters[ship_idx].missile_cooldown = 0.0;
    sim.world.starfighters[ship_idx].weapon_heat = 0.0;
    step_gp(&mut sim, &mut input, idle_gp);
    for _ in 0..10 {
        step_gp(
            &mut sim,
            &mut input,
            GamepadSnapshot {
                ly: 1.0,
                rx: 0.85,
                lt: 0.9,
                rt: 0.9,
                rb: true,
                ..idle_gp
            },
        );
    }
    assert!(
        sim.world.starfighters[ship_idx].throttle > 0.5,
        "Left Stick Y + [LT] boost must advance Starfighter throttle"
    );
    assert!(
        (sim.world.starfighters[ship_idx].yaw - syaw0).abs() > 0.05,
        "Right Stick must steer Starfighter"
    );
    assert!(
        sim.world.starfighters[ship_idx].weapon_heat > 0.0
            && sim.world.starfighters[ship_idx].missile_cooldown > 0.0,
        "[RT]/[RB] must fire Starfighter lasers and missile"
    );
    sim.world.starfighters[ship_idx].speed = 120.0;
    sim.world.starfighters[ship_idx].position.y = 400.0;
    tap_gp(
        &mut sim,
        &mut input,
        GamepadSnapshot {
            lb: true,
            ..idle_gp
        },
    );
    assert!(
        sim.world.starfighters[ship_idx].dodge_roll_timer > 0.0,
        "[LB] must trigger Starfighter barrel roll at cruising speed"
    );

    // 5. Pause Menu: [Menu] pauses, [A] resumes
    tap_gp(
        &mut sim,
        &mut input,
        GamepadSnapshot {
            menu: true,
            ..idle_gp
        },
    );
    assert_eq!(sim.game_phase, GamePhase::Paused, "[Menu] must pause");
    tap_gp(&mut sim, &mut input, GamepadSnapshot { a: true, ..idle_gp });
    assert_eq!(sim.game_phase, GamePhase::Playing, "[A] must resume");

    // 6. Redeployment screen: LB/RB class cycle, D-Pad spawn cycle, [Y] Primary A/B toggle, [A] deploy
    sim.game_phase = GamePhase::Respawn;
    sim.world.player_mut().alive = false;
    sim.world.player_mut().in_ship_id = None;
    sim.world.player_mut().respawn_timer = 0.0;
    let (rcls0, rcp0) = (sim.selected_class, sim.selected_spawn_cp);
    tap_gp(
        &mut sim,
        &mut input,
        GamepadSnapshot {
            rb: true,
            dpad_right: true,
            ..idle_gp
        },
    );
    assert_ne!(
        sim.selected_class, rcls0,
        "[RB] must cycle class on Redeploy"
    );
    assert_ne!(
        sim.selected_spawn_cp, rcp0,
        "[D-Pad Right] must cycle friendly spawn on Redeploy"
    );
    let wvar0 = sim.active_weapon_variant(sim.selected_class);
    tap_gp(&mut sim, &mut input, GamepadSnapshot { y: true, ..idle_gp });
    assert_ne!(
        sim.active_weapon_variant(sim.selected_class),
        wvar0,
        "[Y] on Redeploy must toggle Primary A/B weapon"
    );
    tap_gp(&mut sim, &mut input, GamepadSnapshot { a: true, ..idle_gp });
    assert_eq!(
        sim.game_phase,
        GamePhase::Playing,
        "[A] must deploy from Redeploy"
    );
    assert!(sim.world.player().alive);
    assert_eq!(sim.world.player().weapon_variant, wvar0.toggle());

    // 7. Victory screen: [B] returns to Main Menu, and keyboard flips using_gamepad = false
    sim.game_phase = GamePhase::Victory;
    tap_gp(&mut sim, &mut input, GamepadSnapshot { b: true, ..idle_gp });
    assert_eq!(
        sim.game_phase,
        GamePhase::Title,
        "[B] on Victory must return to Title"
    );

    input.set_key(Key::W, true);
    assert!(
        !input.using_gamepad,
        "Keyboard press must flip using_gamepad to false"
    );
    input.set_key(Key::W, false);
    input.apply_gamepad_snapshot(&GamepadSnapshot {
        connected: true,
        rt: 1.0,
        lx: 1.0,
        ..GamepadSnapshot::default()
    });
    assert!(input.using_gamepad && input.primary_fire_down());
    input.apply_gamepad_snapshot(&GamepadSnapshot::default());
    assert!(!input.gamepad_connected && !input.using_gamepad);
    assert!(
        !input.primary_fire_down(),
        "Disconnect must zero held triggers immediately"
    );
    assert_eq!(input.gamepad.move_stick, Vec2::ZERO);

    if let Ok(_dir) = std::env::var("CAPTURE_PRD034_DIR") {
        let mut sim_vis = Simulation::new(42);
        let mut gp_in = InputState::default();
        step_gp(
            &mut sim_vis,
            &mut gp_in,
            GamepadSnapshot {
                lx: 0.25,
                ..idle_gp
            },
        );
        let snap = build_snap(&sim_vis);
        assert!(snap.hud.gamepad_connected && snap.hud.using_gamepad);
        render_same_map_if_env(
            "CAPTURE_PRD034_DIR",
            &sim_vis,
            &[("xbox_hud_prompts.png", &snap)],
        );
    }
}

#[test]
fn pause_and_endgame_main_menu_navigation_hotkeys_and_button_clicks_work() {
    use crate::terrain_math::{BiomeId, BuildingDensity, MapArchetype, MapSize, WeatherKind};
    let custom_ovr = MapOverrides {
        biome: Some(BiomeId::CryoTundra),
        archetype: Some(MapArchetype::CalderaBasin),
        building_density: Some(BuildingDensity::Outdoor),
        map_size: Some(MapSize::Large),
        weather: Some(WeatherKind::Blizzard),
        ..MapOverrides::default()
    };
    let mut sim = Simulation::new_with_overrides(731, custom_ovr);
    sim.look_sensitivity = 1.6;
    sim.sens_step = 6;
    sim.invert_flight_pitch = true;
    sim.show_telemetry = true;

    // Deploy into Playing, dirty state, pause, then press [M] -> Title
    sim.game_phase = GamePhase::Playing;
    sim.map_expanded = true;
    sim.selected_spawn_cp = 2;
    sim.player_score = 450;
    sim.vanguard_tickets = 92;
    sim.control_alert_text = "TEST ALERT";
    sim.control_alert_timer = 2.0;

    let pause = key_input(Key::P);
    sim.step(1.0 / 60.0, &pause);
    assert_eq!(sim.game_phase, GamePhase::Paused);
    assert!(!sim.map_expanded);

    // Clicking outside all Pause buttons does NOT accidentally unpause
    let mut stray_click = InputState {
        window_width: 2560,
        window_height: 1440,
        mouse_pos: Vec2::new(20.0, 20.0),
        ..InputState::default()
    };
    stray_click.set_mouse_left(true);
    sim.step(1.0 / 60.0, &stray_click);
    assert_eq!(sim.game_phase, GamePhase::Paused);
    assert_eq!(sim.hovered_menu_btn, None);

    // [M] hotkey in Paused -> Title preserving seed, overrides & user preferences
    let (cues, eng) = press_key(&mut sim, Key::M);
    assert_eq!(sim.game_phase, GamePhase::Title);
    assert!(cues.is_empty());
    assert!(eng.muted, "Title phase must mute continuous combat audio");
    assert!(!sim.cursor_locked);
    assert!(!sim.map_expanded);
    assert_eq!(sim.selected_spawn_cp, 0);
    assert_eq!(sim.player_score, 0);
    assert_eq!(sim.vanguard_tickets, sim.starting_tickets);
    assert_eq!(sim.dominion_tickets, sim.starting_tickets);
    assert_eq!(sim.control_alert_timer, 0.0);
    assert_eq!(sim.world.seed, 731);
    assert_eq!(sim.world.map.biome, BiomeId::CryoTundra);
    assert_eq!(sim.world.map.archetype, MapArchetype::CalderaBasin);
    assert_eq!(sim.world.map.building_density, BuildingDensity::Outdoor);
    assert_eq!(sim.world.map.map_size, MapSize::Large);
    assert_eq!(sim.world.map.weather, WeatherKind::Blizzard);
    assert!((sim.look_sensitivity - 1.6).abs() < 1e-4);
    assert!(sim.invert_flight_pitch);
    assert!(sim.show_telemetry);

    // Mouse hover + click on Pause MAIN MENU button at Retina 2560x1440
    sim.game_phase = GamePhase::Paused;
    let pl = menu_layout::PauseMenuLayout::from_screen(2560.0, 1440.0);
    let menu_btn_pos = pl.button_center_px(menu_layout::PauseButton::MainMenu);
    hover_px_at(&mut sim, 2560, 1440, menu_btn_pos);
    assert_eq!(
        sim.hovered_menu_btn,
        Some(menu_layout::PauseButton::MainMenu as u8)
    );
    let (_, eng_title) = click_px_at(&mut sim, 2560, 1440, menu_btn_pos);
    assert_eq!(sim.game_phase, GamePhase::Title);
    assert!(eng_title.muted);
    assert_eq!(sim.world.seed, 731);

    // Mouse click on Pause RESTART MATCH button -> Playing with incremented seed & click fire guard
    sim.game_phase = GamePhase::Paused;
    let pre_seed = sim.world.seed;
    click_px_at(
        &mut sim,
        2560,
        1440,
        pl.button_center_px(menu_layout::PauseButton::Restart),
    );
    assert_eq!(sim.game_phase, GamePhase::Playing);
    assert_eq!(sim.world.seed, pre_seed.wrapping_add(1));
    assert!(sim.world.player().fire_cooldown >= 0.14);

    // End-of-Match (Victory AND Defeat): [M], [Esc], click MAIN MENU -> Title; [Enter], [R], click REMATCH -> Playing
    let el = menu_layout::EndgameLayout::from_screen(2560.0, 1440.0);
    for end_phase in [GamePhase::Victory, GamePhase::Defeat] {
        sim.game_phase = end_phase;
        click_px_at(&mut sim, 2560, 1440, Vec2::new(16.0, 16.0));
        assert_eq!(sim.game_phase, end_phase);

        sim.game_phase = end_phase;
        let seed_keep = sim.world.seed;
        let (_, eng_m) = press_key(&mut sim, Key::M);
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert!(eng_m.muted);
        assert_eq!(sim.world.seed, seed_keep);

        sim.game_phase = end_phase;
        press_key(&mut sim, Key::Escape);
        assert_eq!(sim.game_phase, GamePhase::Title);

        sim.game_phase = end_phase;
        let end_menu_pos = el.button_center_px(menu_layout::EndgameButton::MainMenu);
        hover_px_at(&mut sim, 2560, 1440, end_menu_pos);
        assert_eq!(
            sim.hovered_menu_btn,
            Some(menu_layout::EndgameButton::MainMenu as u8)
        );
        click_px_at(&mut sim, 2560, 1440, end_menu_pos);
        assert_eq!(sim.game_phase, GamePhase::Title);

        for rematch_key in [Key::Enter, Key::R] {
            sim.game_phase = end_phase;
            let s0 = sim.world.seed;
            press_key(&mut sim, rematch_key);
            assert_eq!(sim.game_phase, GamePhase::Playing);
            assert_eq!(sim.world.seed, s0.wrapping_add(1));
        }

        sim.game_phase = end_phase;
        let s2 = sim.world.seed;
        let rem_pos = el.button_center_px(menu_layout::EndgameButton::Rematch);
        hover_px_at(&mut sim, 2560, 1440, rem_pos);
        assert_eq!(
            sim.hovered_menu_btn,
            Some(menu_layout::EndgameButton::Rematch as u8)
        );
        click_px_at(&mut sim, 2560, 1440, rem_pos);
        assert_eq!(sim.game_phase, GamePhase::Playing);
        assert_eq!(sim.world.seed, s2.wrapping_add(1));
        assert!(sim.world.player().fire_cooldown >= 0.14);
    }
}

#[test]
fn title_deploy_resets_match_cleanly_with_fresh_cp_anchored_ai_spawns() {
    use crate::terrain_math::{
        BiomeId, BuildingDensity, IndoorLayoutKind, MapArchetype, MapSize, WeatherKind,
    };
    let configs = [
        (
            42u64,
            MapOverrides {
                biome: Some(BiomeId::CryoTundra),
                archetype: Some(MapArchetype::TwinRidges),
                building_density: Some(BuildingDensity::Mixed),
                map_size: Some(MapSize::Medium),
                weather: Some(WeatherKind::Blizzard),
                ..MapOverrides::default()
            },
            false,
        ),
        (
            909u64,
            MapOverrides {
                building_density: Some(BuildingDensity::Indoor),
                indoor_layout: Some(IndoorLayoutKind::RingComplex),
                map_size: Some(MapSize::Medium),
                ..MapOverrides::default()
            },
            true,
        ),
    ];

    for (seed, ovr, click_deploy) in configs {
        let mut sim = Simulation::new_with_overrides(seed, ovr);
        assert_eq!(sim.game_phase, GamePhase::Title);
        let preview_biome = sim.world.map.biome;
        let preview_arch = sim.world.map.archetype;
        let preview_dens = sim.world.map.building_density;
        let preview_size = sim.world.map.map_size;
        let preview_weather = sim.world.map.weather;
        let preview_layout = sim.world.map.indoor_layout;

        // Advance live Title screen preview for 12 seconds (720 ticks) so AIs run away & fight
        step_idle(&mut sim, 720);
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert!(sim.time >= 11.9);

        // Confirm preview AIs actually marched far away from their owned CPs during Title
        let max_preview_dist = sim
            .world
            .troopers
            .iter()
            .filter(|t| !t.is_player && t.alive && t.cruiser_home.is_none())
            .map(|t| {
                sim.world
                    .command_posts
                    .iter()
                    .filter(|cp| cp.spec.initial_faction == t.faction)
                    .map(|cp| (t.position - cp.position).xz().length())
                    .fold(f32::INFINITY, f32::min)
            })
            .fold(0.0f32, f32::max);
        assert!(
            max_preview_dist > 25.0,
            "seed {seed}: preview battle on Title must advance AIs away from home CPs (max={max_preview_dist:.1}m)"
        );

        // Deploy from Title -> Playing (Enter or Click on Deploy button)
        let mut deploy = InputState {
            window_width: 1280,
            window_height: 720,
            ..InputState::default()
        };
        if click_deploy {
            let tl = menu_layout::TitleLayout::from_screen(1280.0, 720.0);
            deploy.mouse_pos = tl.button_center_px(menu_layout::TitleButton::Deploy);
            deploy.set_mouse_left(true);
        } else {
            deploy.set_key(Key::Enter, true);
        }
        let (cues, eng) = sim.step(1.0 / 60.0, &deploy);
        assert_eq!(sim.game_phase, GamePhase::Playing);
        assert!(cues.is_empty());
        assert!(!eng.muted);

        // Exact previewed seed & map config preserved; match state freshly reset
        assert_eq!(sim.world.seed, seed);
        assert_eq!(sim.world.map.biome, preview_biome);
        assert_eq!(sim.world.map.archetype, preview_arch);
        assert_eq!(sim.world.map.building_density, preview_dens);
        assert_eq!(sim.world.map.map_size, preview_size);
        assert_eq!(sim.world.map.weather, preview_weather);
        assert_eq!(sim.world.map.indoor_layout, preview_layout);
        assert_eq!(sim.vanguard_tickets, sim.starting_tickets);
        assert_eq!(sim.dominion_tickets, sim.starting_tickets);
        assert_eq!(sim.player_score, 0);
        assert_eq!(sim.time, 0.0);

        for cp in &sim.world.command_posts {
            assert_eq!(cp.owner, cp.spec.initial_faction);
        }

        // Every alive ground AI trooper starts freshly within <= 16m of one of its faction's
        // owned starting Command Posts with zero structure overlap!
        let mut ground_ai_count = 0usize;
        let mut marine_count = 0usize;
        let mut cp_spawn_hits = vec![0usize; sim.world.command_posts.len()];
        for (ti, t) in sim.world.troopers.iter().enumerate() {
            if t.is_player {
                continue;
            }
            if t.cruiser_home.is_some() {
                marine_count += 1;
                assert!(t.alive);
                continue;
            }
            ground_ai_count += 1;
            assert!(
                t.alive,
                "seed {seed}: ground AI trooper {ti} must start alive"
            );
            assert!(
                !sim.world.overlaps_any_structure(t.position, 0.35, 1.85),
                "seed {seed}: ground AI trooper {ti} overlaps structure at {:?}",
                t.position
            );
            let mut best_cp = None;
            let mut best_d = f32::INFINITY;
            for (ci, cp) in sim.world.command_posts.iter().enumerate() {
                if cp.owner == t.faction {
                    let d = (t.position - cp.position).xz().length();
                    if d < best_d {
                        best_d = d;
                        best_cp = Some(ci);
                    }
                }
            }
            let ci = best_cp.expect("faction must own at least one starting CP");
            cp_spawn_hits[ci] += 1;
            assert!(
                best_d <= 16.0,
                "seed {seed}: ground AI trooper {ti} ({:?}) spawned {:.1}m from nearest owned CP (expected <= 16m)",
                t.faction,
                best_d
            );
        }
        let exp_roster =
            crate::world::roster_for_size(sim.world.map.map_size, sim.world.arch.is_indoor_base);
        assert_eq!(ground_ai_count, exp_roster.ground_ai_per_side * 2);
        assert_eq!(marine_count, exp_roster.cruiser_marines_per_ship * 2);
        // Verify every faction-owned starting CP received troopers (round-robin distribution)
        for (ci, cp) in sim.world.command_posts.iter().enumerate() {
            if cp.owner != Faction::Neutral {
                assert!(
                    cp_spawn_hits[ci] > 0,
                    "seed {seed}: owned starting CP {ci} ({:?}) must receive initial AI troopers",
                    cp.owner
                );
            }
        }
    }
}

#[test]
fn prd046_pause_menu_haptics_toggle_and_persistence() {
    let mut sim = make_sim(4601);
    assert!(sim.haptics_enabled);
    step_idle(&mut sim, 1);
    let _ = sim.take_haptic();

    // Enter Pause menu
    press_key(&mut sim, Key::P);
    assert_eq!(sim.game_phase, GamePhase::Paused);
    let frozen_t = sim.time;

    // Press [H] while Paused: ON -> OFF (silent, stays paused, time frozen)
    let (ev_off, eng_off) = press_key(&mut sim, Key::H);
    assert_eq!(sim.game_phase, GamePhase::Paused);
    assert_eq!(sim.time, frozen_t);
    assert!(!sim.haptics_enabled);
    assert!(ev_off.is_empty());
    assert!(eng_off.muted);
    assert_eq!(
        sim.take_haptic(),
        None,
        "toggling haptics OFF must emit zero pulse"
    );
    let snap_off = build_snap(&sim);
    assert!(!snap_off.hud.haptics_enabled);

    // Click HAPTICS button at 1920x1080: OFF -> ON (emits single UiSelect tick)
    let pl = menu_layout::PauseMenuLayout::from_screen(1920.0, 1080.0);
    click_px_at(
        &mut sim,
        1920,
        1080,
        pl.button_center_px(menu_layout::PauseButton::Haptics),
    );
    assert_eq!(sim.game_phase, GamePhase::Paused);
    assert_eq!(sim.time, frozen_t);
    assert!(sim.haptics_enabled);
    assert_eq!(
        sim.take_haptic(),
        Some(HapticCue::UiSelect),
        "toggling haptics ON must emit immediate UiSelect detent"
    );
    let snap_on = build_snap(&sim);
    assert!(snap_on.hud.haptics_enabled);

    // Preference persists across reset_match() and return_to_title()
    sim.set_haptics_enabled(false);
    sim.reset_match();
    assert!(!sim.haptics_enabled);
    sim.return_to_title();
    assert!(!sim.haptics_enabled);
}

#[test]
fn prd056_web_haptics_engine_pause_toggle_and_packed_rumble_pipeline() {
    use crate::platform::HapticsEngine;

    let mut sim = Simulation::new(5601);
    let mut engine = HapticsEngine::new(true, false);
    sim.game_phase = GamePhase::Playing;

    let step_web_frame =
        |sim: &mut Simulation, engine: &mut HapticsEngine, input: &InputState, dt: f32| -> u32 {
            let _ = sim.step(1.0 / 60.0, input);
            engine.set_enabled(sim.haptics_enabled);
            if let Some(cue) = sim.take_haptic() {
                engine.queue(cue);
            }
            engine.set_enabled(sim.haptics_enabled);
            let _ = engine.flush_rumble(dt);
            engine.take_rumble_packed()
        };

    // Enter Pause menu
    let pause_in = key_input(Key::P);
    let _ = step_web_frame(&mut sim, &mut engine, &pause_in, 0.20);
    assert_eq!(sim.game_phase, GamePhase::Paused);

    // Press [H] while paused -> disables both sim and web HapticsEngine (returns 0)
    let press_h = key_input(Key::H);
    let packed_off = step_web_frame(&mut sim, &mut engine, &press_h, 0.20);
    assert!(!sim.haptics_enabled);
    assert!(!engine.is_enabled());
    assert_eq!(packed_off, 0);

    // Press [H] again -> re-enables and emits immediate packed UiSelect rumble
    let press_h_on = key_input(Key::H);
    let packed_on = step_web_frame(&mut sim, &mut engine, &press_h_on, 0.20);
    assert!(sim.haptics_enabled);
    assert!(engine.is_enabled());
    assert_eq!(packed_on, HapticCue::UiSelect.pack_u32());
    let (cue, dur_ms, strong, weak) =
        HapticCue::unpack_u32(packed_on).expect("valid packed UiSelect");
    assert_eq!(cue, HapticCue::UiSelect);
    assert_eq!(dur_ms, 22);
    assert!(strong.abs() < 1e-6);
    assert!((weak - 0.18).abs() <= 0.5 / 255.0 + 1e-6);
    // Consumed once -> subsequent poll without new cue yields 0
    assert_eq!(engine.take_rumble_packed(), 0);
}

#[test]
fn prd046_weapons_automatic_never_emit_heavy_shot_while_ordnance_does() {
    let quiet = || {
        let mut sim = make_quiet_sim(4602);
        let _ = sim.take_haptic();
        sim
    };

    // 1. Automatic / rapid-fire primaries MUST NOT emit HeavyShot
    for (class, variant) in [
        (InfantryClass::Trooper, WeaponVariant::PrimaryA),
        (InfantryClass::Trooper, WeaponVariant::PrimaryB),
        (InfantryClass::Engineer, WeaponVariant::PrimaryB),
        (InfantryClass::Jet, WeaponVariant::PrimaryA),
        (InfantryClass::Infiltrator, WeaponVariant::PrimaryA),
        (InfantryClass::Aegis, WeaponVariant::PrimaryA),
    ] {
        let mut sim = quiet();
        sim.selected_class = class;
        sim.set_class_weapon(class, variant);
        {
            let p = sim.world.player_mut();
            p.apply_class(class);
            p.weapon_variant = variant;
            p.pitch = 0.35;
            p.fire_cooldown = 0.0;
        }
        let mut fire = key_input(Key::F);
        for _ in 0..8 {
            sim.step(DT, &fire);
            assert_ne!(
                sim.take_haptic(),
                Some(HapticCue::HeavyShot),
                "automatic weapon {:?}/{:?} must never emit HeavyShot",
                class,
                variant
            );
            fire.begin_frame();
        }
    }

    // 2. Heavy single-shot primaries (Rail Rifle, Scattergun, Plasma Mortar) DO emit HeavyShot
    for (class, variant) in [
        (InfantryClass::Marksman, WeaponVariant::PrimaryA),
        (InfantryClass::Engineer, WeaponVariant::PrimaryA),
        (InfantryClass::Heavy, WeaponVariant::PrimaryB),
    ] {
        let mut sim = quiet();
        sim.selected_class = class;
        sim.set_class_weapon(class, variant);
        {
            let p = sim.world.player_mut();
            p.apply_class(class);
            p.weapon_variant = variant;
            p.pitch = 0.35;
            p.fire_cooldown = 0.0;
        }
        press_key(&mut sim, Key::F);
        assert_eq!(
            sim.take_haptic(),
            Some(HapticCue::HeavyShot),
            "heavy primary {:?}/{:?} must emit HeavyShot",
            class,
            variant
        );
    }

    // 3. Heavy AV Rocket secondary emits HeavyShot
    {
        let mut sim = quiet();
        sim.selected_class = InfantryClass::Heavy;
        {
            let p = sim.world.player_mut();
            p.apply_class(InfantryClass::Heavy);
            p.pitch = 0.35;
            p.secondary_cooldown = 0.0;
            p.ammo = 4;
        }
        press_key(&mut sim, Key::Q);
        assert_eq!(sim.take_haptic(), Some(HapticCue::HeavyShot));
    }

    // 4. Starfighter rapid lasers MUST NOT emit HeavyShot, while Missile launch DOES emit HeavyShot
    {
        let mut sim = quiet();
        board_parked_ship(&mut sim, Faction::Vanguard, 180.0);
        let _ = sim.take_haptic();
        press_key(&mut sim, Key::F);
        assert_ne!(
            sim.take_haptic(),
            Some(HapticCue::HeavyShot),
            "starfighter rapid lasers must never emit HeavyShot"
        );
        press_key(&mut sim, Key::Q);
        assert_eq!(
            sim.take_haptic(),
            Some(HapticCue::HeavyShot),
            "starfighter missile/torpedo launch must emit HeavyShot"
        );
    }

    // 5. Hover Tank main cannon DOES emit HeavyShot; rapid coax blasters do NOT
    {
        let mut sim = quiet();
        board_parked_tank(&mut sim, Faction::Vanguard);
        let _ = sim.take_haptic();
        press_key(&mut sim, Key::Q);
        assert_ne!(
            sim.take_haptic(),
            Some(HapticCue::HeavyShot),
            "tank rapid coax blasters must never emit HeavyShot"
        );
        press_key(&mut sim, Key::F);
        assert_eq!(
            sim.take_haptic(),
            Some(HapticCue::HeavyShot),
            "tank main cannon must emit HeavyShot"
        );
    }
}

#[test]
fn prd046_combat_lock_shield_board_overheat_landing_and_cp_cues() {
    let make_quiet_sim = || {
        let mut sim = make_quiet_sim(4603);
        let _ = sim.take_haptic();
        sim
    };

    // 1. Manual [X] target lock acquisition -> TargetLock
    {
        let mut sim = make_quiet_sim();
        let p_pos = sim.world.player().position;
        let p_fwd = sim.world.player().forward_horizontal();
        let e_pos = Vec3::new(
            p_pos.x + p_fwd.x * 16.0,
            sim.world
                .ground_support_y(p_pos.x + p_fwd.x * 16.0, p_pos.z + p_fwd.z * 16.0),
            p_pos.z + p_fwd.z * 16.0,
        );
        let enemy = sim
            .world
            .troopers
            .iter_mut()
            .find(|t| !t.is_player && t.faction == Faction::Dominion)
            .unwrap();
        enemy.alive = true;
        enemy.in_ship_id = None;
        enemy.in_tank_id = None;
        enemy.position = e_pos;
        enemy.cloak_timer = 0.0;
        sim.world.player_mut().pitch = 0.0;

        press_key(&mut sim, Key::X);
        assert_eq!(sim.take_haptic(), Some(HapticCue::TargetLock));
    }

    // 2. HitConfirm (non-lethal) and KillConfirm preemption over HitConfirm (lethal)
    {
        let mut sim = make_quiet_sim();
        let p_pos = sim.world.player().position;
        let enemy_idx = sim
            .world
            .troopers
            .iter()
            .position(|t| !t.is_player && t.faction == Faction::Dominion)
            .unwrap();
        let e_pos = p_pos + Vec3::new(12.0, 0.0, 0.0);
        {
            let e = &mut sim.world.troopers[enemy_idx];
            e.alive = true;
            e.in_ship_id = None;
            e.in_tank_id = None;
            e.spawn_invuln_timer = 0.0;
            e.riot_shield_max_hp = 0.0;
            e.riot_shield_hp = 0.0;
            e.position = e_pos;
            e.health = 100.0;
            e.shield = 40.0;
        }
        // Non-lethal player bolt -> HitConfirm
        spawn_proj(
            &mut sim.world,
            e_pos + Vec3::new(-1.0, 1.05, 0.0),
            Vec3::new(240.0, 0.0, 0.0),
            Faction::Vanguard,
            ProjectileKind::InfantryBlaster,
            true,
            20.0,
            0.0,
            1.0,
        );
        step_idle(&mut sim, 1);
        assert_eq!(sim.take_haptic(), Some(HapticCue::HitConfirm));

        // Lethal player bolt -> HitConfirm + KillConfirm on same tick => KillConfirm wins!
        sim.world.troopers[enemy_idx].health = 10.0;
        sim.world.troopers[enemy_idx].shield = 0.0;
        spawn_proj(
            &mut sim.world,
            e_pos + Vec3::new(-1.0, 1.05, 0.0),
            Vec3::new(240.0, 0.0, 0.0),
            Faction::Vanguard,
            ProjectileKind::InfantryBlaster,
            true,
            50.0,
            0.0,
            1.0,
        );
        step_idle(&mut sim, 1);
        assert_eq!(sim.take_haptic(), Some(HapticCue::KillConfirm));
    }

    // 3. Player ShieldBreak (shield > 0 -> 0) and HeavyDamage (>= 24 dmg when shield = 0)
    {
        let mut sim = make_quiet_sim();
        let p_pos = sim.world.player().position;
        {
            let p = sim.world.player_mut();
            p.spawn_invuln_timer = 0.0;
            p.riot_shield_max_hp = 0.0;
            p.riot_shield_hp = 0.0;
            p.shield = 15.0;
            p.health = 100.0;
        }
        spawn_proj(
            &mut sim.world,
            p_pos + Vec3::new(1.0, 1.05, 0.0),
            Vec3::new(-240.0, 0.0, 0.0),
            Faction::Dominion,
            ProjectileKind::InfantryBlaster,
            false,
            30.0,
            0.0,
            1.0,
        );
        step_idle(&mut sim, 1);
        assert_eq!(
            sim.take_haptic(),
            Some(HapticCue::ShieldBreak),
            "shield drop >0 -> 0 must emit ShieldBreak"
        );

        // Shield is now 0: heavy hit (>= 24 dmg) emits HeavyDamage
        spawn_proj(
            &mut sim.world,
            p_pos + Vec3::new(1.0, 1.05, 0.0),
            Vec3::new(-240.0, 0.0, 0.0),
            Faction::Dominion,
            ProjectileKind::InfantryBlaster,
            false,
            28.0,
            0.0,
            1.0,
        );
        step_idle(&mut sim, 1);
        assert_eq!(sim.take_haptic(), Some(HapticCue::HeavyDamage));

        // Shield is 0: light chip hit (< 24 dmg, non-explosive) emits None
        spawn_proj(
            &mut sim.world,
            p_pos + Vec3::new(1.0, 1.05, 0.0),
            Vec3::new(-240.0, 0.0, 0.0),
            Faction::Dominion,
            ProjectileKind::InfantryBlaster,
            false,
            12.0,
            0.0,
            1.0,
        );
        step_idle(&mut sim, 1);
        assert_eq!(sim.take_haptic(), None);
    }

    // 4. VehicleBoard (boarding & disembarking Starfighter)
    {
        let mut sim = make_quiet_sim();
        let s_idx = parked_ship_idx(&sim, Faction::Vanguard);
        let s_pos = sim.world.starfighters[s_idx].position;
        sim.world.player_mut().position = Vec3::new(
            s_pos.x + 2.0,
            sim.world.ground_support_y(s_pos.x + 2.0, s_pos.z),
            s_pos.z,
        );
        press_key(&mut sim, Key::E);
        assert!(sim.world.player().in_ship_id.is_some());
        assert_eq!(sim.take_haptic(), Some(HapticCue::VehicleBoard));

        // Disembark while parked/slow near ground -> VehicleBoard
        press_key(&mut sim, Key::E);
        assert!(sim.world.player().in_ship_id.is_none());
        assert_eq!(sim.take_haptic(), Some(HapticCue::VehicleBoard));
    }

    // 5. WeaponOverheat rising edge
    {
        let mut sim = make_quiet_sim();
        {
            let p = sim.world.player_mut();
            p.weapon_heat = 0.96;
            p.overheated = false;
            p.fire_cooldown = 0.0;
            p.pitch = 0.35;
        }
        press_key(&mut sim, Key::F);
        assert!(sim.world.player().overheated);
        assert_eq!(sim.take_haptic(), Some(HapticCue::WeaponOverheat));
    }

    // 6. HardLanding (vy <= -11.0 triggers; soft landing does not)
    {
        let mut sim = make_quiet_sim();
        let p_pos = sim.world.player().position;
        let gy = sim.world.ground_support_y(p_pos.x, p_pos.z);
        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(p_pos.x, gy + 0.08, p_pos.z);
            p.velocity = Vec3::new(0.0, -12.5, 0.0);
            p.grounded = false;
        }
        step_idle(&mut sim, 1);
        assert!(sim.world.player().grounded);
        assert_eq!(sim.take_haptic(), Some(HapticCue::HardLanding));

        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(p_pos.x, gy + 0.05, p_pos.z);
            p.velocity = Vec3::new(0.0, -5.0, 0.0);
            p.grounded = false;
        }
        step_idle(&mut sim, 1);
        assert_eq!(sim.take_haptic(), None);
    }

    // 7. Player CP Capture emits CpCapture; disabled haptics suppresses it
    {
        let mut sim = make_quiet_sim();
        let cp_idx = sim.world.map.center_cp_idx();
        let cp_pos = sim.world.command_posts[cp_idx].position;
        sim.world.command_posts[cp_idx].owner = Faction::Neutral;
        sim.world.command_posts[cp_idx].capture_progress = 0.998;
        sim.world.player_mut().position = cp_pos;
        step_idle(&mut sim, 1);
        assert_eq!(sim.world.command_posts[cp_idx].owner, Faction::Vanguard);
        assert_eq!(sim.take_haptic(), Some(HapticCue::CpCapture));

        // When haptics disabled (--no-haptics / Pause OFF), CP capture emits None
        sim.set_haptics_enabled(false);
        sim.world.command_posts[cp_idx].owner = Faction::Neutral;
        sim.world.command_posts[cp_idx].capture_progress = 0.998;
        step_idle(&mut sim, 1);
        assert_eq!(sim.take_haptic(), None);
    }
}

#[test]
fn prd062_rich_rumble_cues_across_infantry_vehicles_combat_and_trackpad_isolation() {
    let make_rumble_sim = || {
        let mut sim = make_quiet_sim(6201);
        let _ = sim.take_haptics();
        sim
    };

    // 1. Infantry automatic primary fire -> PrimaryShot on rumble, None on trackpad
    {
        let mut sim = make_rumble_sim();
        {
            let p = sim.world.player_mut();
            p.apply_class(InfantryClass::Trooper);
            p.pitch = 0.35;
            p.fire_cooldown = 0.0;
        }
        press_key(&mut sim, Key::F);
        assert_eq!(
            sim.take_haptics(),
            PendingHaptics {
                trackpad: None,
                rumble: Some(HapticCue::PrimaryShot)
            }
        );
    }

    // 2. Infantry dodge roll, mid-air jet-dash, and jetpack thrust -> DashBurst / JetpackPulse on rumble ONLY
    {
        let mut sim = make_rumble_sim();
        sim.world.player_mut().grounded = true;
        sim.world.player_mut().dodge_timer = 0.0;
        press_key(&mut sim, Key::C);
        assert_eq!(
            sim.take_haptics(),
            PendingHaptics {
                trackpad: None,
                rumble: Some(HapticCue::DashBurst)
            }
        );

        // Mid-air Jet-Dash (Jet Commando)
        {
            let p = sim.world.player_mut();
            p.apply_class(InfantryClass::Jet);
            p.grounded = false;
            p.position.y += 8.0;
            p.velocity = Vec3::ZERO;
            p.dodge_timer = 0.0;
            p.jet_fuel = 1.0;
        }
        sim.stamina = 1.0;
        press_key(&mut sim, Key::C);
        assert_eq!(
            sim.take_haptics(),
            PendingHaptics {
                trackpad: None,
                rumble: Some(HapticCue::DashBurst)
            }
        );

        // Active Jetpack thrusting -> JetpackPulse on rumble ONLY
        {
            let p = sim.world.player_mut();
            p.grounded = false;
            p.position.y += 8.0;
            p.velocity = Vec3::new(0.0, 1.0, 0.0);
            p.dodge_timer = 0.0;
            p.coyote_timer = 0.0;
            p.jump_buffer = 0.0;
            p.air_time = 0.3;
            p.jet_fuel = 1.0;
        }
        press_key(&mut sim, Key::Space);
        assert_eq!(
            sim.take_haptics(),
            PendingHaptics {
                trackpad: None,
                rumble: Some(HapticCue::JetpackPulse)
            }
        );
    }

    // 3. Infantry secondary ordnance -> OrdnanceLaunch on rumble, HeavyShot (or None for utility) on trackpad
    {
        let mut sim = make_rumble_sim();
        for (cls, ammo, exp_tp) in [
            (InfantryClass::Trooper, 3, Some(HapticCue::HeavyShot)),
            (InfantryClass::Infiltrator, 2, None),
        ] {
            let p = sim.world.player_mut();
            p.apply_class(cls);
            p.secondary_cooldown = 0.0;
            p.ammo = ammo;
            press_key(&mut sim, Key::Q);
            assert_eq!(
                sim.take_haptics(),
                PendingHaptics {
                    trackpad: exp_tp,
                    rumble: Some(HapticCue::OrdnanceLaunch)
                }
            );
        }
    }

    // 4. Hover Tank main cannon & coax -> VehicleFire on rumble; trackpad unchanged (HeavyShot / None)
    {
        let mut sim = make_rumble_sim();
        board_parked_tank(&mut sim, Faction::Vanguard);
        let _ = sim.take_haptics();
        for (key, exp_tp) in [(Key::F, Some(HapticCue::HeavyShot)), (Key::Q, None)] {
            press_key(&mut sim, key);
            assert_eq!(
                sim.take_haptics(),
                PendingHaptics {
                    trackpad: exp_tp,
                    rumble: Some(HapticCue::VehicleFire)
                }
            );
        }
    }

    // 5. Starfighter lasers, missiles, and afterburner boost
    {
        let mut sim = make_rumble_sim();
        board_parked_ship(&mut sim, Faction::Vanguard, 220.0);
        let _ = sim.take_haptics();
        for (key, exp_tp, exp_rb) in [
            (Key::F, None, HapticCue::VehicleFire),
            (
                Key::Q,
                Some(HapticCue::HeavyShot),
                HapticCue::OrdnanceLaunch,
            ),
            (Key::Shift, None, HapticCue::AfterburnerPulse),
        ] {
            press_key(&mut sim, key);
            assert_eq!(
                sim.take_haptics(),
                PendingHaptics {
                    trackpad: exp_tp,
                    rumble: Some(exp_rb)
                }
            );
        }
    }

    // 6. Headshot hit -> HeadshotConfirm on rumble, HitConfirm on trackpad
    {
        let mut sim = make_rumble_sim();
        let e_pos = sim.world.player().position + Vec3::new(14.0, 0.0, 0.0);
        let enemy_idx = ai_trooper_idx(&sim, Faction::Dominion);
        stage_ai_trooper(&mut sim, enemy_idx, e_pos, 200.0, 50.0);
        spawn_proj(
            &mut sim.world,
            e_pos + Vec3::new(-1.0, 1.62, 0.0),
            Vec3::new(240.0, 0.0, 0.0),
            Faction::Vanguard,
            ProjectileKind::InfantryBlaster,
            true,
            20.0,
            0.0,
            1.0,
        );
        step_idle(&mut sim, 1);
        assert_eq!(
            sim.take_haptics(),
            PendingHaptics {
                trackpad: Some(HapticCue::HitConfirm),
                rumble: Some(HapticCue::HeadshotConfirm)
            }
        );
    }

    // 7. Light damage (< 24 dmg) -> LightDamage on rumble ONLY; lethal hit -> PlayerEliminated on rumble ONLY
    {
        let mut sim = make_rumble_sim();
        let p_pos = sim.world.player().position;
        {
            let p = sim.world.player_mut();
            p.spawn_invuln_timer = 0.0;
            p.riot_shield_max_hp = 0.0;
            p.riot_shield_hp = 0.0;
            p.shield = 0.0;
            p.shield_regen_delay = 5.0;
            p.health = 100.0;
        }
        for (hp, dmg, exp_tp, exp_rb) in [
            (100.0, 10.0, None, HapticCue::LightDamage),
            (
                10.0,
                40.0,
                Some(HapticCue::HeavyDamage),
                HapticCue::PlayerEliminated,
            ),
        ] {
            sim.world.player_mut().health = hp;
            spawn_proj(
                &mut sim.world,
                p_pos + Vec3::new(1.0, 1.05, 0.0),
                Vec3::new(-240.0, 0.0, 0.0),
                Faction::Dominion,
                ProjectileKind::InfantryBlaster,
                false,
                dmg,
                0.0,
                1.0,
            );
            step_idle(&mut sim, 1);
            assert_eq!(
                sim.take_haptics(),
                PendingHaptics {
                    trackpad: exp_tp,
                    rumble: Some(exp_rb)
                }
            );
        }
    }

    // 8. Nearby explosion (< 24 m) -> ExplosionNear on rumble ONLY; distant AI-on-AI explosion -> None on BOTH!
    {
        let mut sim = make_rumble_sim();
        let p_pos = sim.world.player().position;
        for (off, exp_rb, msg) in [
            (
                Vec3::new(120.0, 2.0, 0.0),
                None,
                "distant AI blast must never trigger haptics",
            ),
            (
                Vec3::new(14.0, 1.5, 0.0),
                Some(HapticCue::ExplosionNear),
                "near blast -> ExplosionNear",
            ),
        ] {
            sim.world.spawn_projectile(Projectile {
                max_ttl: 1.0,
                ..make_proj(
                    p_pos + off,
                    Vec3::ZERO,
                    Faction::Dominion,
                    ProjectileKind::Grenade,
                    false,
                    60.0,
                    9.0,
                    0.001,
                )
            });
            step_idle(&mut sim, 1);
            assert_eq!(
                sim.take_haptics(),
                PendingHaptics {
                    trackpad: None,
                    rumble: exp_rb
                },
                "{msg}"
            );
        }
    }

    // 9. Capital Cruiser Subsystem Destroy -> SubsystemDestroy on rumble, KillConfirm on trackpad
    {
        let mut sim = make_rumble_sim();
        let sub_pos = sim.world.capital_ships[1].subsystem_world_pos(1);
        sim.world.capital_ships[1].subsystems[1].destroyed = false;
        sim.world.capital_ships[1].subsystems[1].health = 20.0;
        sim.world.capital_ships[1].subsystems[1].max_health = 800.0;
        spawn_proj(
            &mut sim.world,
            sub_pos + Vec3::new(-4.0, 0.0, 0.0),
            Vec3::new(320.0, 0.0, 0.0),
            Faction::Vanguard,
            ProjectileKind::ProtonTorpedo,
            true,
            150.0,
            10.0,
            1.0,
        );
        step_idle(&mut sim, 1);
        assert_eq!(
            sim.take_haptics(),
            PendingHaptics {
                trackpad: Some(HapticCue::KillConfirm),
                rumble: Some(HapticCue::SubsystemDestroy)
            }
        );
    }

    // 10. Bonus class unlock -> CpCapture on rumble ONLY; AI-on-AI hit -> None on BOTH!
    {
        let mut sim = make_rumble_sim();
        sim.unlocked_jet = false;
        sim.player_score = InfantryClass::Jet.unlock_threshold();
        step_idle(&mut sim, 1);
        assert_eq!(
            sim.take_haptics(),
            PendingHaptics {
                trackpad: None,
                rumble: Some(HapticCue::CpCapture)
            }
        );

        // AI-on-AI combat far away emits ZERO haptics on both channels
        let v_pos = sim.world.player().position + Vec3::new(90.0, 0.0, 0.0);
        let victim_idx = ai_trooper_idx(&sim, Faction::Dominion);
        stage_ai_trooper(&mut sim, victim_idx, v_pos, 10.0, 0.0);
        spawn_proj(
            &mut sim.world,
            v_pos + Vec3::new(-1.0, 1.05, 0.0),
            Vec3::new(240.0, 0.0, 0.0),
            Faction::Vanguard,
            ProjectileKind::InfantryBlaster,
            false,
            50.0,
            0.0,
            1.0,
        );
        step_idle(&mut sim, 1);
        assert_eq!(
            sim.take_haptics(),
            PendingHaptics {
                trackpad: None,
                rumble: None
            }
        );
    }
}

#[test]
fn controls_overlay_live_remapping_conflict_swap_tuning_and_gameplay_dispatch() {
    use crate::controls::{ControlBindings, GameAction, KeyOrMouse};
    use crate::platform::gamepad::GamepadSnapshot;

    let dt = 1.0 / 60.0;
    let mut sim = Simulation::new(42);
    let mut inp = InputState::default();
    assert_eq!(sim.game_phase, GamePhase::Title);
    assert!(!sim.controls_open);

    // 1. Open Controls from Title screen via [K], switch to Controller tab [1], rebind Fire -> RB (conflict swaps Secondary -> RT)
    tap_key(&mut sim, &mut inp, Key::K);
    assert!(sim.controls_open, "[K] on Title must open Controls overlay");
    assert_eq!(sim.game_phase, GamePhase::Title);

    tap_key(&mut sim, &mut inp, Key::Num1);
    assert_eq!(sim.controls_tab, 0);

    // Enter listen mode on row 0 (Fire) via Enter -> must NOT self-bind on same tick
    tap_key(&mut sim, &mut inp, Key::Enter);
    assert_eq!(sim.controls_listening, Some(GameAction::Fire));

    // Press RB on controller -> binds Fire=RB and auto-swaps Secondary=RT!
    let idle_gp = GamepadSnapshot {
        connected: true,
        ..GamepadSnapshot::default()
    };
    inp.apply_gamepad_snapshot(&GamepadSnapshot {
        rb: true,
        ..idle_gp
    });
    sim.step(dt, &inp);
    inp.begin_frame();
    inp.apply_gamepad_snapshot(&idle_gp);
    assert_eq!(sim.controls_listening, None);
    assert_eq!(
        sim.controls.gamepad_binding(GameAction::Fire),
        GamepadButton::Rb
    );
    assert_eq!(
        sim.controls.gamepad_binding(GameAction::Secondary),
        GamepadButton::Rt
    );
    assert!(
        sim.take_controls_dirty(),
        "rebinding must mark controls dirty"
    );

    // 2. Switch to KBM tab [2], click row 0 (Fire), cancel via Escape, then rebind Fire -> Key::H
    tap_key(&mut sim, &mut inp, Key::Num2);
    assert_eq!(sim.controls_tab, 1);

    let cl = menu_layout::ControlsLayout::from_screen(1280.0, 720.0);
    inp.mouse_pos = cl.action_rows[0].center() * cl.scale;
    inp.set_mouse_left(true);
    sim.step(dt, &inp);
    inp.begin_frame();
    inp.set_mouse_left(false);
    assert_eq!(sim.controls_listening, Some(GameAction::Fire));

    // Escape cancels listen mode cleanly without closing the overlay
    tap_key(&mut sim, &mut inp, Key::Escape);
    assert!(sim.controls_open);
    assert_eq!(sim.controls_listening, None);
    assert_eq!(
        sim.controls.kbm_binding(GameAction::Fire),
        KeyOrMouse::MouseLeft
    );

    // Re-enter listen on Fire and bind Key::H
    tap_key(&mut sim, &mut inp, Key::Enter);
    tap_key(&mut sim, &mut inp, Key::H);
    assert_eq!(
        sim.controls.kbm_binding(GameAction::Fire),
        KeyOrMouse::Key(Key::H)
    );

    // 3. Switch to Tuning tab [3], click Sensitivity +, Deadzone +, Invert Y toggle, and Aim Assist +
    tap_key(&mut sim, &mut inp, Key::Num3);
    assert_eq!(sim.controls_tab, 2);
    assert_eq!(
        sim.controls.aim_assist,
        crate::controls::AimAssistLevel::Standard
    );

    for target in [
        cl.sens_plus,
        cl.deadzone_plus,
        cl.invert_toggle,
        cl.aim_assist_plus,
    ] {
        inp.mouse_pos = target.center() * cl.scale;
        inp.set_mouse_left(true);
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.set_mouse_left(false);
    }
    assert!((sim.controls.look_sensitivity - 1.10).abs() < 1e-4);
    assert!((sim.look_sensitivity - 1.10).abs() < 1e-4);
    assert!((sim.controls.deadzone - 0.16).abs() < 1e-4);
    assert!(sim.controls.invert_y && sim.invert_flight_pitch);
    assert_eq!(
        sim.controls.aim_assist,
        crate::controls::AimAssistLevel::Strong
    );
    // Click Aim Assist minus twice -> Strong -> Standard -> Light
    for _ in 0..2 {
        inp.mouse_pos = cl.aim_assist_minus.center() * cl.scale;
        inp.set_mouse_left(true);
        sim.step(dt, &inp);
        inp.begin_frame();
        inp.set_mouse_left(false);
    }
    assert_eq!(
        sim.controls.aim_assist,
        crate::controls::AimAssistLevel::Light
    );

    // 4. Close via Escape -> returns to Title; deploy into Playing -> verify remapped Fire (Key::H & RB) fires!
    tap_key(&mut sim, &mut inp, Key::Escape);
    assert!(!sim.controls_open);
    assert_eq!(sim.game_phase, GamePhase::Title);

    sim.game_phase = GamePhase::Playing;
    sim.world.player_mut().fire_cooldown = 0.0;
    let p0 = sim.world.projectiles.len();
    tap_key(&mut sim, &mut inp, Key::H);
    assert!(
        sim.world.projectiles.len() > p0,
        "remapped Fire key [H] must fire primary weapon in Playing"
    );

    // Remapped controller Fire = RB fires, while RT now triggers Secondary instead of primary fire!
    sim.world.player_mut().fire_cooldown = 0.0;
    let p1 = sim.world.projectiles.len();
    let ammo0 = sim.world.player().ammo;
    inp.apply_gamepad_snapshot(&GamepadSnapshot {
        rb: true,
        ..idle_gp
    });
    sim.step(dt, &inp);
    inp.begin_frame();
    assert!(
        sim.world.projectiles.len() > p1,
        "remapped controller [RB] must fire primary weapon"
    );
    assert_eq!(sim.world.player().ammo, ammo0);

    // Pull RT -> triggers swapped Secondary ability!
    inp.apply_gamepad_snapshot(&GamepadSnapshot { rt: 0.9, ..idle_gp });
    sim.step(dt, &inp);
    inp.begin_frame();
    inp.apply_gamepad_snapshot(&idle_gp);
    assert_eq!(
        sim.world.player().ammo,
        ammo0 - 1,
        "swapped controller [RT] must fire secondary ability"
    );

    // 5. Open Controls from Pause Menu via [K] and verify [R] Reset Defaults restores canonical bindings
    sim.game_phase = GamePhase::Paused;
    tap_key(&mut sim, &mut inp, Key::K);
    assert!(sim.controls_open, "[K] in Pause must open Controls overlay");

    tap_key(&mut sim, &mut inp, Key::R);
    assert_eq!(sim.controls, ControlBindings::defaults());
    assert!(!sim.invert_flight_pitch);
    assert!((sim.look_sensitivity - 1.0).abs() < 1e-4);
}

#[test]
fn title_shared_map_config_tiles_side_switch_and_touch_safe_deploy() {
    use crate::terrain_math::{BiomeId, BuildingDensity, MapArchetype, MapSize, WeatherKind};
    use menu_layout::{MapConfigField, TitleButton, TitleLayout};

    let mut sim = Simulation::new_with_overrides(
        42,
        MapOverrides {
            archetype: Some(MapArchetype::CanyonCitadel),
            building_density: Some(BuildingDensity::Outdoor),
            map_size: Some(MapSize::Small),
            biome: Some(BiomeId::RedCanyon),
            weather: Some(WeatherKind::Clear),
            player_faction: Some(Faction::Vanguard),
            ..MapOverrides::default()
        },
    );
    assert_eq!(sim.game_phase, GamePhase::Title);

    let (w, h) = (2400u32, 1080u32);
    let tl = TitleLayout::from_screen(w as f32, h as f32);

    // 1. Touch-safe miss protection: clicking empty background space or near-miss gap does NOT deploy!
    let rev0 = sim.map_generation_rev;
    let (cues_miss, _) = click_px_at(&mut sim, w, h, Vec2::new(w as f32 * 0.5, h as f32 * 0.45));
    assert_eq!(sim.game_phase, GamePhase::Title);
    assert_eq!(sim.map_generation_rev, rev0);
    assert!(cues_miss.is_empty());

    // 2. Clicking each of the 6 MapConfigField tiles mutates the exact property, increments rev, plays click + haptic
    let click_tile = |sim: &mut Simulation, btn: TitleButton| {
        let rev = sim.map_generation_rev;
        let (cues, _) = click_px_at(sim, w, h, tl.button_center_px(btn));
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert_eq!(sim.map_generation_rev, rev + 1);
        assert!(cues.iter().any(|c| c.event == SoundEvent::CaptureTick));
        assert_eq!(sim.take_haptic(), Some(HapticCue::UiSelect));
    };

    click_tile(&mut sim, TitleButton::MapField(MapConfigField::Mode));
    assert_eq!(sim.world.map.building_density, BuildingDensity::Mixed);

    click_tile(&mut sim, TitleButton::MapField(MapConfigField::Size));
    assert_eq!(sim.world.map.map_size, MapSize::Medium);

    let arch0 = sim.world.map.archetype;
    click_tile(&mut sim, TitleButton::MapField(MapConfigField::Terrain));
    assert_eq!(sim.world.map.archetype, arch0.next());

    let biome0 = sim.world.map.biome;
    click_tile(&mut sim, TitleButton::MapField(MapConfigField::Biome));
    assert_eq!(sim.world.map.biome, biome0.next());

    let weather0 = sim.world.map.weather;
    click_tile(&mut sim, TitleButton::MapField(MapConfigField::Weather));
    assert_eq!(sim.world.map.weather, weather0.next());

    let seed0 = sim.world.seed;
    click_tile(&mut sim, TitleButton::MapField(MapConfigField::Seed));
    assert_ne!(sim.world.seed, seed0);

    // 3. Mode -> Indoor, then Terrain tile cycles IndoorLayoutKind and Weather tile is a safe indoor no-op
    click_tile(&mut sim, TitleButton::MapField(MapConfigField::Mode));
    assert_eq!(sim.world.map.building_density, BuildingDensity::Indoor);
    assert!(sim.world.map.is_indoor());

    let layout0 = sim.world.map.indoor_layout;
    click_tile(&mut sim, TitleButton::MapField(MapConfigField::Terrain));
    assert!(sim.world.map.is_indoor());
    assert_eq!(sim.world.map.indoor_layout, layout0.next());

    let rev = sim.map_generation_rev;
    click_px_at(
        &mut sim,
        w,
        h,
        tl.button_center_px(TitleButton::MapField(MapConfigField::Weather)),
    );
    assert_eq!(sim.game_phase, GamePhase::Title);
    assert_eq!(sim.map_generation_rev, rev);

    // 4. Clicking SwitchSide flips Vanguard -> Dominion while staying on Title
    assert_eq!(sim.world.map.player_faction, Faction::Vanguard);
    click_tile(&mut sim, TitleButton::SwitchSide);
    assert_eq!(sim.world.map.player_faction, Faction::Dominion);
    assert_eq!(sim.world.player().faction, Faction::Dominion);

    // 5. Clicking Deploy enters GamePhase::Playing cleanly with click-fire guard active!
    let (cues_deploy, eng_deploy) =
        click_px_at(&mut sim, w, h, tl.button_center_px(TitleButton::Deploy));
    assert_eq!(sim.game_phase, GamePhase::Playing);
    assert!(cues_deploy.is_empty());
    assert!(!eng_deploy.muted);
    assert!(sim.world.player().fire_cooldown >= 0.14);
}

#[test]
fn touch_only_controls_defaults_to_tuning_skips_kbm_and_hardware_kb_restores_all_tabs() {
    use crate::types::menu_layout::{ControlsLayout, TitleButton, TitleLayout};

    let (w, h) = (2400u32, 1080u32);
    let tl = TitleLayout::from_screen(w as f32, h as f32);
    let c2 = ControlsLayout::from_screen_for(w as f32, h as f32, false);
    let c3 = ControlsLayout::from_screen_for(w as f32, h as f32, true);

    let mut sim = Simulation::new(42);
    let mut input = InputState {
        window_width: w,
        window_height: h,
        using_touch: true,
        has_hardware_keyboard: false,
        ..InputState::default()
    };
    sim.step(1.0 / 60.0, &input);
    let snap0 = sim.build_snapshot(&TelemetrySnapshot::default(), w as f32 / h as f32);
    assert!(snap0.hud.is_touch_only());
    assert!(!snap0.hud.show_keyboard_ui());

    // 1. Tapping CONTROLS on Title in touch-only mode opens directly on TUNING (tab 2)
    input.mouse_pos = tl.button_center_px(TitleButton::Controls);
    input.set_mouse_left(true);
    sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);
    sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    assert!(sim.controls_open);
    assert_eq!(
        sim.controls_tab, 2,
        "touch-only Controls must open directly on TUNING tab (2)"
    );

    // 2. Tapping CONTROLLER tab in 2-tab layout switches cleanly to tab 0, and back to tab 2
    input.mouse_pos = c2.tabs[0].center() * c2.scale;
    input.set_mouse_left(true);
    sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);
    assert_eq!(sim.controls_tab, 0);

    // Pressing virtual Key::Num2 skips hidden KBM tab (1) and lands on TUNING (2)
    tap_key(&mut sim, &mut input, Key::Num2);
    assert_eq!(sim.controls_tab, 2);

    // 3. Connecting a physical hardware keyboard immediately restores KBM tab (1) & keyboard UI
    input.set_hardware_keyboard(true);
    sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    let snap_kb = sim.build_snapshot(&TelemetrySnapshot::default(), w as f32 / h as f32);
    assert!(!snap_kb.hud.is_touch_only());
    assert!(snap_kb.hud.show_keyboard_ui());

    input.mouse_pos = c3.tabs[1].center() * c3.scale;
    input.set_mouse_left(true);
    sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);
    assert_eq!(
        sim.controls_tab, 1,
        "hardware keyboard connected must allow selecting KEYBOARD & MOUSE tab (1)"
    );
}
