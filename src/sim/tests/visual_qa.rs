use super::helpers::*;

#[test]
fn prd029_visual_verification_scenes_build_and_optionally_render_pngs() {
    use crate::terrain_math::MapArchetype;

    // Scene 1: Indoor Base (RingComplex 7-CP) live gameplay with corner floorplan minimap + blast doors
    let mut sim1 = make_sim_ovr(42, indoor_ovr(IndoorLayoutKind::RingComplex));
    sim1.cursor_locked = true;
    step_idle(&mut sim1, 90);
    for (i, (st, f)) in [
        (BlastDoorState::Closed, 0.0),
        (BlastDoorState::Opening, 0.5),
        (BlastDoorState::Open, 1.0),
    ]
    .into_iter()
    .enumerate()
    {
        if let Some(d) = sim1.world.arch.blast_doors.get_mut(i) {
            d.state = st;
            d.open_frac = f;
        }
    }
    let hero = sim1.world.map.hero_focus_xz;
    let hy = sim1
        .world
        .arch
        .ground_floor_y(hero.x, hero.y)
        .unwrap_or(crate::world::floorplan::BASE_FLOOR_Y);
    place_player(&mut sim1, Vec3::new(hero.x, hy, hero.y), 0.62, -0.02);
    sim1.map_expanded = false;
    let snap1 = build_snap(&sim1);
    assert!(!snap1.hud.floorplan_rects.is_empty());
    assert!(!snap1.hud.blast_doors.is_empty());

    // Scene 2: Indoor Base (ResearchLabyrinth 9-CP) with expanded full-field Tactical Map open
    let mut sim2 = make_sim_ovr(
        42,
        MapOverrides {
            cp_count: Some(9),
            ..indoor_ovr(IndoorLayoutKind::ResearchLabyrinth)
        },
    );
    sim2.cursor_locked = true;
    step_idle(&mut sim2, 90);
    for (i, d) in sim2.world.arch.blast_doors.iter_mut().enumerate() {
        let (st, f) = match i % 3 {
            0 => (BlastDoorState::Closed, 0.0),
            1 => (BlastDoorState::Opening, 0.5),
            _ => (BlastDoorState::Open, 1.0),
        };
        d.state = st;
        d.open_frac = f;
    }
    if let Some(mid_cp) = sim2.world.command_posts.get_mut(4) {
        mid_cp.contested = true;
    }
    sim2.map_expanded = true;
    let snap2 = build_snap(&sim2);
    assert!(snap2.hud.map_expanded);
    assert_eq!(snap2.hud.respawn_cp_count, 9);

    // Scene 3: Outdoor/Mixed (CanyonCitadel Mixed) with expanded full-field Tactical Map open
    let mut sim3 = make_sim_ovr(
        42,
        MapOverrides {
            archetype: Some(MapArchetype::CanyonCitadel),
            building_density: Some(BuildingDensity::Mixed),
            ..MapOverrides::default()
        },
    );
    sim3.cursor_locked = true;
    step_idle(&mut sim3, 90);
    if let Some(mid_cp) = sim3.world.command_posts.get_mut(2) {
        mid_cp.contested = true;
    }
    sim3.map_expanded = true;
    let snap3 = build_snap(&sim3);
    assert!(snap3.hud.map_expanded);
    assert!(!snap3.hud.map_buildings.is_empty());

    render_shots_if_env(
        "PRD029_CAPTURE_DIR",
        &[
            ("01_indoor_corner_minimap.png", &sim1, &snap1),
            ("02_indoor_expanded_map.png", &sim2, &snap2),
            ("03_outdoor_expanded_map.png", &sim3, &snap3),
        ],
    );
}

#[test]
fn prd033_visual_verification_scenes_build_and_optionally_render_pngs() {
    // Scene 1: Redeployment screen showing 2-Primary Weapon Toggle + MK III Heavy badge
    let mut sim1 = make_sim(42);
    step_idle(&mut sim1, 90);
    sim1.player_score = 820;
    sim1.unlocked_jet = true;
    sim1.unlocked_infiltrator = true;
    sim1.class_mastery = [310, 650, 260, 620, 440, 120];
    sim1.selected_class = InfantryClass::Heavy;
    sim1.set_class_weapon(InfantryClass::Heavy, WeaponVariant::PrimaryA);
    sim1.game_phase = GamePhase::Respawn;
    sim1.world.player_mut().alive = false;
    sim1.world.player_mut().respawn_timer = 0.0;
    let snap1 = build_snap(&sim1);
    assert_eq!(snap1.hud.game_phase, GamePhase::Respawn);
    assert_eq!(snap1.hud.weapon_tier, AwardTier::Mk3);

    // Scene 2: Heavy MK III Rotary Chaingun in active firefight
    let mut sim2 = make_sim(42);
    sim2.cursor_locked = true;
    sim2.player_score = 640;
    sim2.unlocked_jet = true;
    sim2.class_mastery[InfantryClass::Heavy as usize] = 640;
    sim2.try_select_class(InfantryClass::Heavy, true);
    sim2.set_class_weapon(InfantryClass::Heavy, WeaponVariant::PrimaryA);
    step_idle(&mut sim2, 60);
    let cp_center = sim2.world.command_posts[sim2.world.map.center_cp_idx()].position;
    let ppos = Vec3::new(
        cp_center.x - 14.0,
        sim2.world
            .ground_support_y(cp_center.x - 14.0, cp_center.z - 14.0),
        cp_center.z - 14.0,
    );
    let aim_dir = (Vec3::new(cp_center.x + 16.0, ppos.y + 1.4, cp_center.z + 6.0)
        - (ppos + Vec3::new(0.0, 1.62, 0.0)))
    .normalize_or_zero();
    let yaw = (-aim_dir.x).atan2(-aim_dir.z);
    place_player(&mut sim2, ppos, yaw, 0.02);
    {
        let p = sim2.world.player_mut();
        p.weapon_heat = 0.56;
        p.spool_frac = 0.88;
        p.muzzle_flash_timer = 0.04;
        p.recoil_timer = 0.08;
    }
    sim2.upgrade_alert_text = "ELITE AWARD // MK III ROTARY CHAINGUN";
    sim2.upgrade_alert_timer = 3.2;
    let muzzle = sim2.world.player().eye_pos() + sim2.world.player().right_horizontal() * 0.24;
    for step in 0..4 {
        let off = 4.0 + (step as f32) * 7.5;
        sim2.world.spawn_projectile(Projectile {
            origin: muzzle,
            max_ttl: 1.8,
            ..make_proj(
                muzzle + aim_dir * off,
                aim_dir * 245.0,
                Faction::Vanguard,
                weapon_shot(2, 2, 0, 0, 0),
                true,
                19.0,
                0.0,
                1.5,
            )
        });
    }
    let snap2 = build_snap(&sim2);
    assert_eq!(snap2.hud.weapon_tier, AwardTier::Mk3);
    assert!(snap2.hud.weapon_charge_is_spool && snap2.hud.weapon_charge > 0.8);

    render_shots_if_env(
        "CAPTURE_PRD033_DIR",
        &[
            ("redeploy_weapon_toggle.png", &sim1, &snap1),
            ("weapons_mk3_hud.png", &sim2, &snap2),
        ],
    );
}

#[test]
fn prd032_visual_verification_scenes_build_and_optionally_render_pngs() {
    // Scene 1 & 2: Starfighter manual [X] LOCKED & mid-acquisition on Dominion Interceptor
    let mut sim1 = make_sim(42);
    sim1.cursor_locked = true;
    let p_ship = parked_ship_idx(&sim1, Faction::Vanguard);
    let e_ship = sim1
        .world
        .starfighters
        .iter()
        .position(|s| s.faction == Faction::Dominion && s.alive)
        .unwrap();
    let e_ship_id = sim1.world.starfighters[e_ship].id;
    sim1.world.player_mut().in_ship_id = Some(sim1.world.starfighters[p_ship].id);
    let f_pos = Vec3::new(-40.0, 220.0, 140.0);
    {
        let s = &mut sim1.world.starfighters[p_ship];
        s.pilot = PilotKind::Player;
        s.position = f_pos;
        s.yaw = 0.0;
        s.pitch = -0.06;
        s.roll = -0.14;
        s.visual_bank = -0.14;
        s.rotation = Quat::from_euler_yxz(s.yaw, s.pitch, s.roll);
        s.speed = 148.0;
        s.throttle = 0.82;
        s.velocity = s.rotation.forward() * 148.0;
        s.locked_target = Some(LockTarget::Starfighter(e_ship_id));
        s.missile_lock = 1.0;
    }
    {
        let e = &mut sim1.world.starfighters[e_ship];
        e.alive = true;
        e.position = f_pos + Vec3::new(16.0, -8.0, -185.0);
        e.velocity = Vec3::new(72.0, 12.0, -48.0);
        e.rotation = Quat::looking_to(e.velocity.normalize_or_zero(), Vec3::Y);
        e.health = 165.0;
        e.shield = 60.0;
    }
    sim1.cam_rig = CameraRig::default();
    let snap1 = build_snap(&sim1);
    assert!(snap1.hud.has_manual_lock && snap1.hud.missile_lock >= 1.0);
    assert!(snap1.hud.target_screen_pos.is_some() && snap1.hud.lead_pip_screen_pos.is_some());

    sim1.world.starfighters[p_ship].missile_lock = 0.56;
    let snap2 = build_snap(&sim1);
    assert!(snap2.hud.has_manual_lock && (snap2.hud.missile_lock - 0.56).abs() < 0.01);

    // Scene 3: Ground Heavy Infantry manual [X] LOCKED on enemy Dominion Hover Tank
    let mut sim3 = make_sim(42);
    sim3.cursor_locked = true;
    sim3.selected_class = InfantryClass::Heavy;
    step_idle(&mut sim3, 10);
    let cp = sim3.world.command_posts[2].position;
    let py = sim3.world.ground_support_y(cp.x, cp.z + 44.0);
    let ey = sim3.world.ground_support_y(cp.x + 5.0, cp.z - 6.0) + 1.45;
    let dti = sim3
        .world
        .hover_tanks
        .iter()
        .position(|t| t.faction == Faction::Dominion)
        .unwrap();
    let dt_id = sim3.world.hover_tanks[dti].id;
    sim3.world.player_mut().apply_class(InfantryClass::Heavy);
    place_player(&mut sim3, Vec3::new(cp.x, py, cp.z + 44.0), -0.08, -0.02);
    {
        let dt = &mut sim3.world.hover_tanks[dti];
        dt.alive = true;
        dt.position = Vec3::new(cp.x + 5.0, ey, cp.z - 6.0);
        dt.velocity = Vec3::new(14.0, 0.0, -4.0);
        dt.health = 340.0;
        dt.shield = 90.0;
    }
    sim3.ground_lock = TargetLockState {
        target: Some(LockTarget::HoverTank(dt_id)),
        progress: 1.0,
        lost_timer: 0.0,
        lock_tone_played: true,
    };
    sim3.cam_rig = CameraRig::default();
    let snap3 = build_snap(&sim3);
    assert!(snap3.hud.has_manual_lock);
    assert!(snap3.hud.target_screen_pos.is_some() && snap3.hud.lead_pip_screen_pos.is_some());

    // Scene 4: Hover Tank manual [X] ACQUIRING on enemy Dominion Hover Tank
    let mut sim4 = make_sim(42);
    sim4.cursor_locked = true;
    let vti = parked_tank_idx(&sim4, Faction::Vanguard);
    let dti4 = sim4
        .world
        .hover_tanks
        .iter()
        .position(|t| t.faction == Faction::Dominion)
        .unwrap();
    let dt4_id = sim4.world.hover_tanks[dti4].id;
    sim4.world.player_mut().in_tank_id = Some(sim4.world.hover_tanks[vti].id);
    {
        let vt = &mut sim4.world.hover_tanks[vti];
        vt.pilot = PilotKind::Player;
        vt.position = Vec3::new(cp.x, py + 1.45, cp.z + 28.0);
        vt.yaw = -0.06;
        vt.turret_yaw = -0.06;
        vt.turret_pitch = -0.02;
    }
    {
        let dt = &mut sim4.world.hover_tanks[dti4];
        dt.alive = true;
        dt.position = Vec3::new(cp.x + 5.0, ey, cp.z - 26.0);
        dt.velocity = Vec3::new(16.0, 0.0, 0.0);
        dt.health = 390.0;
        dt.shield = 120.0;
    }
    sim4.ground_lock = TargetLockState {
        target: Some(LockTarget::HoverTank(dt4_id)),
        progress: 0.62,
        lost_timer: 0.0,
        lock_tone_played: false,
    };
    sim4.cam_rig = CameraRig::default();
    let snap4 = build_snap(&sim4);
    assert!(
        snap4.hud.in_tank && snap4.hud.has_manual_lock && snap4.hud.target_screen_pos.is_some()
    );

    render_shots_if_env(
        "PRD032_CAPTURE_DIR",
        &[
            ("01_starfighter_manual_lock_locked.png", &sim1, &snap1),
            ("02_starfighter_manual_lock_acquiring.png", &sim1, &snap2),
            ("03_infantry_heavy_manual_lock.png", &sim3, &snap3),
            ("04_hover_tank_manual_lock_acquiring.png", &sim4, &snap4),
        ],
    );
}

#[test]
fn prd030_visual_verification_pause_and_endgame_overlays() {
    let mut sim = make_sim(42);
    step_idle(&mut sim, 90);
    sim.vanguard_tickets = 124;
    sim.dominion_tickets = 98;
    sim.player_kills = 11;
    sim.player_captures = 3;
    sim.player_subsystems_destroyed = 2;

    sim.game_phase = GamePhase::Paused;
    sim.hovered_menu_btn = Some(menu_layout::PauseButton::MainMenu as u8);
    let snap_pause = build_snap(&sim);
    assert_eq!(snap_pause.hud.game_phase, GamePhase::Paused);
    assert_eq!(
        snap_pause.hud.hovered_menu_btn,
        Some(menu_layout::PauseButton::MainMenu as u8)
    );

    sim.game_phase = GamePhase::Victory;
    sim.dominion_tickets = 0;
    sim.hovered_menu_btn = Some(menu_layout::EndgameButton::Rematch as u8);
    let snap_victory = build_snap(&sim);
    assert_eq!(snap_victory.hud.game_phase, GamePhase::Victory);

    sim.game_phase = GamePhase::Defeat;
    sim.vanguard_tickets = 0;
    sim.dominion_tickets = 47;
    sim.hovered_menu_btn = Some(menu_layout::EndgameButton::MainMenu as u8);
    let snap_defeat = build_snap(&sim);
    assert_eq!(snap_defeat.hud.game_phase, GamePhase::Defeat);

    render_same_map_if_env(
        "PRD030_CAPTURE_DIR",
        &sim,
        &[
            ("01_pause_menu_hover_main_menu.png", &snap_pause),
            ("02_victory_endscreen_hover_rematch.png", &snap_victory),
            ("03_defeat_endscreen_hover_main_menu.png", &snap_defeat),
        ],
    );
}

#[test]
fn prd037_visual_qa_gauntlet_and_turret_lock_capture() {
    let mut sim = make_sim(42);
    disable_ships(&mut sim, false);
    silence_cruisers(&mut sim);

    let sov = sim.world.capital_ships[1].clone();
    let ship_pos = sov.local_to_world(Vec3::new(92.0, 96.0, -34.0));
    let target_turret_idx = 1usize;
    let target_turret_pos =
        sov.turret_world_pos(target_turret_idx) + sov.turret_world_normal(target_turret_idx) * 1.8;
    let aim = (target_turret_pos - ship_pos).normalize();
    let (yaw, pitch, bank) = ((-aim.x).atan2(-aim.z), aim.y.asin(), -0.32);
    {
        let s = &mut sim.world.starfighters[0];
        s.alive = true;
        s.faction = Faction::Vanguard;
        s.chassis_faction = Faction::Vanguard;
        s.pilot = PilotKind::Player;
        s.position = ship_pos;
        s.velocity = aim * 210.0;
        s.speed = 210.0;
        s.throttle = 0.92;
        s.boost = 0.72;
        s.boosting = true;
        s.yaw = yaw;
        s.pitch = pitch;
        s.roll = bank;
        s.visual_bank = bank;
        s.rotation = Quat::from_euler_yxz(yaw, pitch, bank);
        s.locked_target = Some(LockTarget::CruiserTurret(1, target_turret_idx));
        s.missile_lock = 1.0;
        sim.world.player_mut().in_ship_id = Some(s.id);
    }

    for ti in [0usize, 1, 3, 6, 7, 9] {
        let tp = sim.world.capital_ships[1].turret_world_pos(ti);
        let tn = sim.world.capital_ships[1].turret_world_normal(ti);
        let dir = (ship_pos - tp).normalize();
        let t = &mut sim.world.capital_ships[1].turrets[ti];
        t.aim_dir = dir;
        t.muzzle_flash = if matches!(ti, 1 | 6 | 9) { 0.16 } else { 0.0 };
        let is_heavy = t.kind == ExteriorTurretKind::HeavyTurbolaser;
        let (bolt_col, bolt_scale, kind) = if is_heavy {
            (
                [1.0, 0.28, 0.16, 1.0],
                Vec3::new(3.2, 3.2, 9.0),
                ProjectileKind::Turbolaser,
            )
        } else {
            (
                [1.0, 0.45, 0.24, 1.0],
                Vec3::new(1.15, 1.15, 3.2),
                ProjectileKind::FighterLaser,
            )
        };
        let speed = t.kind.bolt_speed();
        for frac in [0.28f32, 0.62] {
            let bp = tp + tn * 2.5 + (ship_pos - tp) * frac + Vec3::new(6.0, 4.0, -5.0) * frac;
            sim.world.projectiles.push(Projectile {
                origin: tp,
                scale: bolt_scale,
                color: bolt_col,
                ..make_proj(
                    bp,
                    dir * speed,
                    Faction::Dominion,
                    kind,
                    false,
                    28.0,
                    7.0,
                    2.0,
                )
            });
        }
    }
    for rock in &mut sim.world.asteroids {
        if rock.position.distance(ship_pos) < 320.0 {
            rock.position += Vec3::new(0.0, 450.0, 0.0);
        }
    }

    sim.cam_rig.initialized = false;
    let snap_lock = build_snap(&sim);
    assert_eq!(
        snap_lock.hud.target_info.map(|t| t.name),
        Some("AUTO-TURRET")
    );
    assert!(snap_lock.hud.missile_lock >= 1.0);

    let mut cam_gauntlet = cam_ov(
        sov.local_to_world(Vec3::new(124.0, 108.0, -56.0)),
        sov.local_to_world(Vec3::new(30.0, 56.0, 32.0)),
        62.0,
    );
    cam_gauntlet.speed_factor = 0.55;
    let snap_gauntlet = sim.build_snapshot_with_override(
        &TelemetrySnapshot::default(),
        16.0 / 9.0,
        Some(&cam_gauntlet),
    );
    render_same_map_if_env(
        "PRD037_CAPTURE_DIR",
        &sim,
        &[
            ("cruiser_turret_lock.png", &snap_lock),
            ("cruiser_turrets_gauntlet.png", &snap_gauntlet),
        ],
    );
}

#[test]
fn prd041_visual_qa_broadside_duel_and_red_alert_capture() {
    let tel = TelemetrySnapshot::default();
    let mut sim = make_sim(42);
    silence_cruisers(&mut sim);
    let res = sim.world.capital_ships[0].clone();
    let sov = sim.world.capital_ships[1].clone();
    let orb_mid = (res.position + sov.position) * 0.5;
    let axis = (sov.position - res.position).normalize_or_zero();
    let lat = axis.cross(Vec3::Y).normalize_or_zero();
    let eye = orb_mid - lat * 980.0 + Vec3::Y * 220.0;

    let view = orb_mid - eye;
    let vlen2 = view.length_squared().max(1.0);
    for rock in &mut sim.world.asteroids {
        let t = clamp((rock.position - eye).dot(view) / vlen2, 0.0, 1.0);
        if rock.position.distance(eye + view * t) < 260.0 {
            rock.position += Vec3::Y * 520.0;
        }
    }
    sim.world.capital_ships[0].shield_flash = 0.25;
    sim.world.capital_ships[1].shield_flash = 0.35;
    sim.world.capital_ships[1].list_angle = cruiser_ops::DAMAGED_LIST_ANGLE_RAD;
    sim.world.capital_ships[1].rotation = (sim.world.capital_ships[1].base_rotation
        * Quat::from_rotation_z(cruiser_ops::DAMAGED_LIST_ANGLE_RAD))
    .normalize();

    sim.world.projectiles.clear();
    for k in 0..10 {
        let frac = 0.14 + (k as f32) * 0.08;
        let is_van = k % 2 == 0;
        let y_off = ((k % 4) as f32 - 1.5) * 26.0 + if is_van { 22.0 } else { -12.0 };
        let l_off = ((k % 3) as f32 - 1.0) * 58.0;
        let pos = res.position.lerp(sov.position, frac) + Vec3::Y * y_off + lat * l_off;
        let (dir, col, fac, origin) = if is_van {
            (
                axis,
                [0.22, 0.88, 1.0, 1.0],
                Faction::Vanguard,
                res.position,
            )
        } else {
            (
                -axis,
                [1.0, 0.24, 0.16, 1.0],
                Faction::Dominion,
                sov.position,
            )
        };
        sim.world.projectiles.push(Projectile {
            origin,
            scale: Vec3::new(9.0, 9.0, 26.0),
            color: col,
            ..make_proj(
                pos,
                dir * 520.0,
                fac,
                ProjectileKind::Turbolaser,
                false,
                22.0,
                12.0,
                2.0,
            )
        });
    }
    for (p, age, r, col, li) in [
        (
            sov.local_to_world(Vec3::new(-48.0, 18.0, -70.0)),
            0.25,
            56.0,
            [0.22, 0.88, 1.0, 1.0],
            24.0,
        ),
        (
            res.local_to_world(Vec3::new(50.0, 14.0, -60.0)),
            0.22,
            52.0,
            [1.0, 0.34, 0.14, 1.0],
            22.0,
        ),
    ] {
        sim.world.explosions.push(crate::world::Explosion {
            position: p,
            age,
            duration: 1.4,
            max_radius: r,
            color: col,
            light_intensity: li,
        });
    }
    sim.control_alert_text = "IDS SOVEREIGN ENGINES DESTROYED";
    sim.control_alert_timer = 3.5;
    sim.world.player_mut().position = eye;
    let cam_duel = cam_ov(eye, orb_mid, 58.0);
    let snap_duel = sim.build_snapshot_with_override(&tel, 16.0 / 9.0, Some(&cam_duel));
    assert!(
        snap_duel
            .hud
            .combat_alerts
            .iter()
            .any(|a| !a.text.is_empty())
    );

    let mut sim_int = make_sim(42);
    sim_int.time = 0.25;
    sim_int.world.capital_ships[1].subsystems[1].destroyed = true;
    sim_int.world.capital_ships[1].subsystems[2].destroyed = true;
    sim_int.world.capital_ships[1].list_angle = cruiser_ops::DAMAGED_LIST_ANGLE_RAD;
    sim_int.world.capital_ships[1].rotation = (sim_int.world.capital_ships[1].base_rotation
        * Quat::from_rotation_z(cruiser_ops::DAMAGED_LIST_ANGLE_RAD))
    .normalize();
    sim_int.control_alert_text = "IDS SOVEREIGN BRIDGE DESTROYED // FCS DEGRADED";
    sim_int.control_alert_timer = 4.2;
    let sov_int = sim_int.world.capital_ships[1].clone();
    {
        let p = sim_int.world.player_mut();
        p.in_ship_id = None;
        p.on_cruiser_hangar = Some(1);
        p.position = sov_int.local_to_world(Vec3::new(0.0, sov_int.hangar_deck_local_y, -84.0));
    }
    let mut cam_int = cam_ov(
        sov_int.local_to_world(Vec3::new(-4.5, -12.6, -78.0)),
        sov_int.local_to_world(Vec3::new(0.0, -12.0, -100.0)),
        68.0,
    );
    cam_int.up = sov_int.rotation.mul_vec3(Vec3::Y);
    let snap_int = sim_int.build_snapshot_with_override(&tel, 16.0 / 9.0, Some(&cam_int));
    assert!(
        snap_int
            .lights
            .iter()
            .any(|l| l.color_intensity[0] > 0.9 && l.color_intensity[1] < 0.2),
        "Bridge red alert snapshot must include red PointLights"
    );

    render_same_map_if_env(
        "PRD041_CAPTURE_DIR",
        &sim,
        &[
            ("cruiser_broadside_duel.png", &snap_duel),
            ("cruiser_bridge_red_alert.png", &snap_int),
        ],
    );
}

#[test]
fn prd038_capture_faction_title_and_dominion_hud_when_env_set() {
    if std::env::var("ORBITAL_CAPTURE_FACTION_DIR").is_err() {
        return;
    }
    let mut sim = Simulation::new_with_overrides(
        42,
        MapOverrides {
            map_size: Some(crate::terrain_math::MapSize::Large),
            building_density: Some(BuildingDensity::Mixed),
            ..MapOverrides::default()
        },
    );
    press_key(&mut sim, Key::F);
    assert_eq!(sim.world.player().faction, Faction::Dominion);
    let snap_title = build_snap(&sim);

    press_key(&mut sim, Key::Enter);
    step_idle(&mut sim, 90);
    let cp = sim.world.command_posts[sim.world.map.center_cp_idx()].position;
    let dom_home = sim.world.command_posts[sim.world.map.dominion_home_cp()].position;
    let fwd = Vec3::new(cp.x - dom_home.x, 0.0, cp.z - dom_home.z).normalize_or_zero();
    let right = Vec3::new(-fwd.z, 0.0, fwd.x);
    let ppos = cp - fwd * 26.0;
    let py = sim.world.ground_support_y(ppos.x, ppos.z);
    place_player(
        &mut sim,
        Vec3::new(ppos.x, py, ppos.z),
        (-fwd.x).atan2(-fwd.z),
        0.04,
    );
    sim.world.player_mut().health = 104.0;
    sim.world.player_mut().shield = 26.0;

    let (fx, fz) = (cp.x + fwd.x * 2.0, cp.z + fwd.z * 2.0);
    let fy = sim.world.ground_support_y(fx, fz);
    if let Some(foe) = sim
        .world
        .troopers
        .iter_mut()
        .skip(1)
        .find(|t| t.faction == Faction::Vanguard)
    {
        foe.alive = true;
        foe.position = Vec3::new(fx, fy, fz);
        foe.velocity = Vec3::ZERO;
        foe.grounded = true;
        foe.health = foe.max_health * 0.72;
        foe.shield = 0.0;
    }
    let (ax, az) = (
        ppos.x + fwd.x * 11.0 - right.x * 5.0,
        ppos.z + fwd.z * 11.0 - right.z * 5.0,
    );
    let ay = sim.world.ground_support_y(ax, az);
    if let Some(ally) = sim
        .world
        .troopers
        .iter_mut()
        .skip(1)
        .find(|t| t.faction == Faction::Dominion)
    {
        ally.alive = true;
        ally.position = Vec3::new(ax, ay, az);
        ally.velocity = Vec3::ZERO;
        ally.grounded = true;
    }
    sim.cam_rig = CameraRig::default();
    let snap_play = build_snap(&sim);
    render_same_map_if_env(
        "ORBITAL_CAPTURE_FACTION_DIR",
        &sim,
        &[
            ("faction_title_toggle.png", &snap_title),
            ("dominion_playing_hud.png", &snap_play),
        ],
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore]
fn prd064_capture_macos_desktop_screens() {
    let out_dir =
        std::env::var("PRD064_CAPTURE_DIR").expect("set PRD064_CAPTURE_DIR to output directory");
    std::fs::create_dir_all(&out_dir).expect("create capture dir");
    let (w, h) = (1280u32, 720u32);
    let aspect = (w as f32) / (h as f32);

    let mut sim = Simulation::new(2026);
    let mut renderer = crate::render::Renderer::new(w, h, true).expect("Metal renderer");
    let meshes = crate::procgen::build_all_meshes(&sim.world.map);
    renderer.upload_meshes(&meshes);

    let mut input = InputState {
        window_width: w,
        window_height: h,
        using_touch: false,
        has_hardware_keyboard: true,
        ..InputState::default()
    };
    sim.step(DT, &input);
    input.begin_frame();
    let snap_title = sim.build_snapshot(&TelemetrySnapshot::default(), aspect);
    renderer.update_grass(
        &sim.world,
        snap_title.camera_eye,
        snap_title.camera_altitude,
    );
    renderer
        .render_to_png(
            &snap_title,
            &std::path::Path::new(&out_dir).join("macos_desktop_title.png"),
        )
        .expect("render macos_desktop_title.png");

    tap_key(&mut sim, &mut input, Key::K);
    assert!(sim.controls_open && sim.controls_tab == 1);
    let snap_ctrl = sim.build_snapshot(&TelemetrySnapshot::default(), aspect);
    renderer
        .render_to_png(
            &snap_ctrl,
            &std::path::Path::new(&out_dir).join("macos_desktop_controls.png"),
        )
        .expect("render macos_desktop_controls.png");
}
