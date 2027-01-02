use super::helpers::*;

#[test]
fn radar_blips_rotate_into_heading_frame_and_scale_with_altitude() {
    let mut sim = make_sim(55);

    // Place player at origin facing straight North (-Z, yaw = 0)
    let h_origin = sim.world.map.terrain_height(0.0, 0.0);
    let h_ahead = sim.world.map.terrain_height(0.0, -100.0);
    let h_right = sim.world.map.terrain_height(80.0, 0.0);
    {
        let p = sim.world.player_mut();
        p.position = Vec3::new(0.0, h_origin, 0.0);
        p.yaw = 0.0;
        p.pitch = 0.0;
    }
    // Place one enemy trooper 100m straight ahead (-Z) and one 80m to the right (+X)
    sim.world.troopers[1].position = Vec3::new(0.0, h_ahead, -100.0);
    sim.world.troopers[2].position = Vec3::new(80.0, h_right, 0.0);

    let snap = build_snap(&sim);
    assert!((snap.hud.radar_range - 360.0).abs() < 1.0);
    // Entity straight ahead (-Z) must have rel_z ~ -100, rel_x ~ 0
    assert!(
        snap.hud
            .radar_blips
            .iter()
            .any(|b| b.kind == RadarBlipKind::Infantry
                && b.rel_x.abs() < 3.0
                && (b.rel_z + 100.0).abs() < 3.0)
    );
    // Entity to right (+X) must have rel_x ~ +80, rel_z ~ 0
    assert!(
        snap.hud
            .radar_blips
            .iter()
            .any(|b| b.kind == RadarBlipKind::Infantry
                && (b.rel_x - 80.0).abs() < 3.0
                && b.rel_z.abs() < 3.0)
    );

    // Move player into orbit -> radar_range scales up to 2200m and includes Capital Ships!
    sim.world.player_mut().position = Vec3::new(0.0, 3600.0, 0.0);
    let orb_snap = build_snap(&sim);
    assert!((orb_snap.hud.radar_range - 2200.0).abs() < 1.0);
    assert!(
        orb_snap
            .hud
            .radar_blips
            .iter()
            .any(|b| b.kind == RadarBlipKind::CapitalShip)
    );
}

#[test]
fn bearing_and_offscreen_angle_conventions_match_prd007() {
    // Facing North (-Z): right is East (+X)
    let fwd_n = Vec3::NEG_Z;
    let right_n = Vec3::X;
    assert!(relative_bearing_xz(Vec2::new(0.0, -1.0), fwd_n, right_n).abs() < 1e-4);
    assert!((relative_bearing_xz(Vec2::new(1.0, 0.0), fwd_n, right_n) - PI * 0.5).abs() < 1e-4);
    assert!((relative_bearing_xz(Vec2::new(-1.0, 0.0), fwd_n, right_n) + PI * 0.5).abs() < 1e-4);
    assert!((relative_bearing_xz(Vec2::new(0.0, 1.0), fwd_n, right_n).abs() - PI).abs() < 1e-4);

    // Camera compass yaw: N=0, E=+PI/2, W=-PI/2, S=+-PI
    let mut sim = make_sim(101);
    sim.first_person = true;
    for (yaw, expected_compass) in [
        (0.0f32, 0.0f32),
        (-PI * 0.5, PI * 0.5),
        (PI * 0.5, -PI * 0.5),
        (PI, PI),
    ] {
        sim.world.player_mut().yaw = yaw;
        sim.world.player_mut().pitch = 0.0;
        let snap = build_snap(&sim);
        let diff = (snap.hud.camera_yaw_rad - expected_compass)
            .sin()
            .atan2((snap.hud.camera_yaw_rad - expected_compass).cos());
        assert!(
            diff.abs() < 1e-3,
            "yaw {yaw}: got {}, expected {expected_compass}",
            snap.hud.camera_yaw_rad
        );
    }

    // Off-screen angle checks: on-screen returns None; right=+PI/2, left=-PI/2, top=0, behind=+-PI
    let eye = Vec3::ZERO;
    let target = Vec3::NEG_Z;
    let view = Mat4::look_at_rh(eye, target, Vec3::Y);
    let proj = Mat4::perspective_rev_z(deg_to_rad(65.0), 16.0 / 9.0, 0.25, 1000.0);
    let vp = proj * view;
    assert!(offscreen_angle(&vp, eye, Vec3::X, Vec3::NEG_Z, Vec3::new(0.0, 0.0, -50.0)).is_none());
    let a_right =
        offscreen_angle(&vp, eye, Vec3::X, Vec3::NEG_Z, Vec3::new(200.0, 0.0, -20.0)).unwrap();
    assert!((a_right - PI * 0.5).abs() < 0.05, "got {a_right}");
    let a_left = offscreen_angle(
        &vp,
        eye,
        Vec3::X,
        Vec3::NEG_Z,
        Vec3::new(-200.0, 0.0, -20.0),
    )
    .unwrap();
    assert!((a_left + PI * 0.5).abs() < 0.05, "got {a_left}");
    let a_top =
        offscreen_angle(&vp, eye, Vec3::X, Vec3::NEG_Z, Vec3::new(0.0, 200.0, -20.0)).unwrap();
    assert!(a_top.abs() < 0.05, "got {a_top}");
    let a_behind =
        offscreen_angle(&vp, eye, Vec3::X, Vec3::NEG_Z, Vec3::new(0.0, 0.0, 100.0)).unwrap();
    assert!((a_behind.abs() - PI).abs() < 0.05, "got {a_behind}");
}

#[test]
fn damage_indicators_track_attacker_bearing_rotate_with_camera_and_fade() {
    let mut sim = make_sim(102);
    sim.first_person = true;

    // Place player in a quiet corner facing North (-Z) so AI crossfire doesn't re-trigger decay
    let px = -900.0;
    let pz = -900.0;
    let py = sim.world.map.terrain_height(px, pz);
    {
        let p = sim.world.player_mut();
        p.position = Vec3::new(px, py, pz);
        p.yaw = 0.0;
        p.pitch = 0.0;
    }
    // Spawn Dominion bolt coming from the East (+X) flying West (-X) into player's chest
    spawn_proj(
        &mut sim.world,
        Vec3::new(px + 2.0, py + 1.05, pz),
        Vec3::new(-220.0, 0.0, 0.0),
        Faction::Dominion,
        ProjectileKind::InfantryBlaster,
        false,
        15.0,
        0.0,
        1.0,
    );
    step_idle(&mut sim, 1);

    let snap = build_snap(&sim);
    assert_eq!(snap.hud.damage_indicators.len(), 1);
    assert!(
        (snap.hud.damage_indicators[0].rel_angle_rad - PI * 0.5).abs() < 0.08,
        "East attacker while facing North should be +PI/2 (right), got {}",
        snap.hud.damage_indicators[0].rel_angle_rad
    );
    assert!(snap.hud.damage_indicators[0].intensity > 0.9);

    // Turn player right to face East (yaw = -PI/2) -> indicator dynamically rotates to Front (0 rad)!
    sim.world.player_mut().yaw = -PI * 0.5;
    let snap_turned = build_snap(&sim);
    assert!(
        snap_turned.hud.damage_indicators[0].rel_angle_rad.abs() < 0.08,
        "turning to face attacker must rotate damage arc to 0, got {}",
        snap_turned.hud.damage_indicators[0].rel_angle_rad
    );

    // Advance past 1.4s duration -> indicator fades out completely
    step_idle(&mut sim, 95);
    let snap_faded = build_snap(&sim);
    assert!(snap_faded.hud.damage_indicators.is_empty());
}

#[test]
fn score_popups_trigger_on_kills_subsystems_and_expire() {
    let mut sim = make_sim(103);

    // Spawn a lethal player shot into a Dominion trooper
    let enemy_pos = sim
        .world
        .troopers
        .iter()
        .find(|t| t.alive && t.faction == Faction::Dominion)
        .expect("living Dominion trooper")
        .position;
    spawn_proj(
        &mut sim.world,
        enemy_pos + Vec3::new(0.0, 1.05, -2.0),
        Vec3::new(0.0, 0.0, 300.0),
        Faction::Vanguard,
        ProjectileKind::SniperBolt,
        true,
        300.0,
        0.0,
        1.0,
    );

    // Also hit IDS SOVEREIGN Bridge subsystem with a non-lethal shot then lethal shots
    let bridge_pos = sim.world.capital_ships[1].subsystem_world_pos(1);
    spawn_proj(
        &mut sim.world,
        bridge_pos + Vec3::new(0.0, 0.0, -4.0),
        Vec3::new(0.0, 0.0, 400.0),
        Faction::Vanguard,
        ProjectileKind::FighterLaser,
        true,
        60.0,
        0.0,
        1.0,
    );
    spawn_proj(
        &mut sim.world,
        bridge_pos + Vec3::new(0.0, 0.0, -8.0),
        Vec3::new(0.0, 0.0, 400.0),
        Faction::Vanguard,
        ProjectileKind::Missile,
        true,
        680.0,
        5.0,
        1.0,
    );

    step_idle(&mut sim, 4);

    let snap = build_snap(&sim);
    assert!(
        snap.hud
            .score_popups
            .iter()
            .any(|p| p.text == "ELIMINATION" && p.points == 100),
        "expected +100 ELIMINATION popup, got {:?}",
        snap.hud.score_popups
    );
    assert!(
        snap.hud
            .score_popups
            .iter()
            .any(|p| p.text == "SUBSYSTEM HIT" && p.points == 25),
        "expected +25 SUBSYSTEM HIT popup, got {:?}",
        snap.hud.score_popups
    );
    assert!(
        snap.hud
            .score_popups
            .iter()
            .any(|p| p.text == "SUBSYSTEM DESTROYED" && p.points == 250),
        "expected +250 SUBSYSTEM DESTROYED popup, got {:?}",
        snap.hud.score_popups
    );

    // Expire after > 2.4s
    step_idle(&mut sim, 160);
    let snap_after = build_snap(&sim);
    assert!(snap_after.hud.score_popups.is_empty());
}

#[test]
fn combat_alerts_trigger_contextually_for_all_conditions() {
    let mut sim = make_sim(105);

    // Put player in starfighter
    let ship_idx = parked_ship_idx(&sim, Faction::Vanguard);
    let ship_id = sim.world.starfighters[ship_idx].id;
    sim.world.starfighters[ship_idx].pilot = PilotKind::Player;
    sim.world.player_mut().in_ship_id = Some(ship_id);

    // 1. PULL UP + WEAPON OVERHEAT + SHIELD LOW
    let gy = sim.world.ground_support_y(0.0, 0.0);
    {
        let s = &mut sim.world.starfighters[ship_idx];
        s.position = Vec3::new(0.0, gy + 70.0, 0.0);
        s.velocity = Vec3::new(0.0, -75.0, -120.0);
        s.overheated = true;
        s.shield = 5.0;
        s.health = 160.0;
    }
    let snap = build_snap(&sim);
    assert!(
        snap.hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "PULL UP" && a.severity == AlertSeverity::Critical)
    );
    assert!(
        snap.hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "WEAPON OVERHEAT" && a.severity == AlertSeverity::Critical)
    );
    assert!(
        snap.hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "SHIELD LOW" && a.severity == AlertSeverity::Warning)
    );

    // 2. ATMOSPHERIC RE-ENTRY + TICKET BLEED
    for cp in &mut sim.world.command_posts {
        cp.owner = Faction::Dominion;
    }
    {
        let s = &mut sim.world.starfighters[ship_idx];
        s.position = Vec3::new(0.0, 2100.0, 0.0);
        s.velocity = Vec3::new(0.0, -210.0, -100.0);
        s.reentry_intensity = 0.8;
        s.overheated = false;
        s.shield = s.max_shield;
        s.health = s.max_health;
    }
    let snap_re = build_snap(&sim);
    assert!(snap_re.hud.vanguard_ticket_bleed);
    assert!(!snap_re.hud.dominion_ticket_bleed);
    assert!(
        snap_re
            .hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "ATMOSPHERIC RE-ENTRY" && a.severity == AlertSeverity::Warning)
    );
    assert!(
        snap_re
            .hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "TICKET BLEED" && a.severity == AlertSeverity::Warning)
    );

    // 3. ORBIT ACHIEVED + HANGAR APPROACH - [E] LAND
    for cp in &mut sim.world.command_posts {
        cp.owner = Faction::Vanguard;
    }
    let hangar = sim.world.capital_ships[0].hangar_center_world();
    {
        let s = &mut sim.world.starfighters[ship_idx];
        s.position = hangar;
        s.velocity = Vec3::ZERO;
        s.speed = 5.0;
        s.reentry_intensity = 0.0;
    }
    sim.world.player_mut().position = hangar;
    step_idle(&mut sim, 1);
    let snap_orb = build_snap(&sim);
    assert!(snap_orb.hud.in_hangar);
    assert!(snap_orb.hud.dominion_ticket_bleed);
    assert!(!snap_orb.hud.vanguard_ticket_bleed);
    assert!(
        snap_orb
            .hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "HANGAR APPROACH - [E] LAND" && a.severity == AlertSeverity::Info)
    );
    assert!(
        snap_orb
            .hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "ORBIT ACHIEVED" && a.severity == AlertSeverity::Info)
    );
}

#[test]
fn capture_tour_showcases_dynamic_hud_contract_across_all_shots() {
    let mut sim = Simulation::new(42);
    let shots = sim.build_capture_tour(1280.0 / 720.0);
    assert_eq!(shots.len(), 7);

    // Verify all dynamic HUD text strings fit the ASCII 32..=95 bitmap font range
    for shot in &shots {
        let h = &shot.snapshot.hud;
        assert!(h.secondary_name.bytes().all(|b| (32..=95).contains(&b)));
        for a in &h.combat_alerts {
            assert!(
                a.text.bytes().all(|b| (32..=95).contains(&b)),
                "non-font char in {}",
                a.text
            );
        }
        for p in &h.score_popups {
            assert!(
                p.text.bytes().all(|b| (32..=95).contains(&b)),
                "non-font char in {}",
                p.text
            );
        }
        for m in &h.offscreen_markers {
            assert!(
                m.label.bytes().all(|b| (32..=95).contains(&b)),
                "non-font char in {}",
                m.label
            );
        }
        if let Some(ti) = h.target_info {
            assert!(
                ti.name.bytes().all(|b| (32..=95).contains(&b)),
                "non-font char in {}",
                ti.name
            );
        }
    }

    // Shot 2: Infantry combat -> active capture, flank damage indicator, +100 ELIMINATION, pad cue, THERMAL FRAG
    let h2 = &shots[1].snapshot.hud;
    let cap2 = h2
        .active_capture
        .expect("Shot 2 must showcase active capture of Central CP");
    assert_eq!(
        cap2.name,
        sim.world.command_posts[sim.world.map.center_cp_idx()]
            .spec
            .name
    );
    assert!((cap2.progress - 0.64).abs() < 0.05);
    assert!(cap2.contested);
    assert!(cap2.friendly_count >= 1 && cap2.enemy_count >= 1);
    assert!(
        !h2.damage_indicators.is_empty(),
        "Shot 2 needs live damage indicator"
    );
    assert!(
        h2.score_popups
            .iter()
            .any(|p| p.text == "ELIMINATION" && p.points == 100),
        "Shot 2 needs +100 ELIMINATION score popup"
    );
    assert!(
        h2.nearest_pad_dist.is_some(),
        "Shot 2 needs nearest starfighter pad distance"
    );
    assert_eq!(h2.secondary_name, "THERMAL FRAG");
    assert!(h2.cursor_locked);

    // Shot 3: Starfighter takeoff -> ~16 deg bank, ~10 deg pitch, prograde vector, DOMINION INTERCEPTOR, +58 m/s, LOW ATMO
    let h3 = &shots[2].snapshot.hud;
    assert_eq!(h3.regime, AltitudeRegime::LowAtmosphere);
    assert!(
        (0.22..=0.34).contains(&h3.ship_roll_rad.abs()),
        "Shot 3 bank should be ~16 deg, got {} rad",
        h3.ship_roll_rad
    );
    assert!(
        (0.12..=0.24).contains(&h3.camera_pitch_rad),
        "Shot 3 pitch should be ~10 deg, got {} rad",
        h3.camera_pitch_rad
    );
    assert!(
        h3.velocity_screen_pos.is_some(),
        "Shot 3 needs prograde velocity pip"
    );
    let ti3 = h3
        .target_info
        .expect("Shot 3 needs locked D-TIE INTERCEPTOR");
    assert_eq!(ti3.name, "D-TIE INTERCEPTOR");
    assert!(
        (45.0..=70.0).contains(&h3.vertical_speed),
        "Shot 3 vertical speed should be ~+58 m/s, got {}",
        h3.vertical_speed
    );
    assert!(h3.dominion_ticket_bleed);

    // Shot 4: Cloud deck ascent -> ~34 deg climb, ~+225 m/s, boosting, CLOUD DECK
    let h4 = &shots[3].snapshot.hud;
    assert_eq!(h4.regime, AltitudeRegime::CloudDeck);
    assert!(h4.is_boosting);
    assert!(
        (0.52..=0.68).contains(&h4.camera_pitch_rad),
        "Shot 4 climb pitch should be ~34 deg, got {} rad",
        h4.camera_pitch_rad
    );
    assert!(
        (205.0..=245.0).contains(&h4.vertical_speed),
        "Shot 4 vertical speed should be ~+225 m/s, got {}",
        h4.vertical_speed
    );

    // Shot 5: Orbital battle -> IDS SOVEREIGN SHIELD GEN target info, LOW ORBIT, off-screen fighter chevron
    let h5 = &shots[4].snapshot.hud;
    assert_eq!(h5.regime, AltitudeRegime::LowOrbit);
    let ti5 = h5
        .target_info
        .expect("Shot 5 needs IDS SOVEREIGN SHIELD GEN target info");
    assert_eq!(ti5.name, "IDS SOVEREIGN SHIELD GEN");
    assert!(ti5.is_subsystem);
    assert!(ti5.closing_speed > 0.0);
    assert!(
        h5.offscreen_markers
            .iter()
            .any(|m| m.kind == OffscreenMarkerKind::LockedTarget && m.faction == Faction::Dominion),
        "Shot 5 needs off-screen hostile fighter chevron, got {:?}",
        h5.offscreen_markers
    );

    // Shot 6: Re-entry dive -> ~-48 deg pitch, ~-265 m/s, ATMOSPHERIC RE-ENTRY alert
    let h6 = &shots[5].snapshot.hud;
    assert_eq!(h6.regime, AltitudeRegime::UpperAtmosphere);
    assert!(
        (-0.96..=-0.74).contains(&h6.camera_pitch_rad),
        "Shot 6 dive pitch should be ~-48 deg, got {} rad",
        h6.camera_pitch_rad
    );
    assert!(
        (-290.0..=-240.0).contains(&h6.vertical_speed),
        "Shot 6 vertical speed should be ~-265 m/s, got {}",
        h6.vertical_speed
    );
    assert!(
        h6.combat_alerts
            .iter()
            .any(|a| a.text == "ATMOSPHERIC RE-ENTRY" && a.severity == AlertSeverity::Warning),
        "Shot 6 needs ATMOSPHERIC RE-ENTRY warning alert"
    );

    // Shot 7: Telemetry + full strafing HUD
    let h7 = &shots[6].snapshot.hud;
    assert!(h7.show_telemetry);
    assert!(h7.in_ship);
    assert!(h7.velocity_screen_pos.is_some());
    assert_eq!(h7.target_info.map(|t| t.name), Some("D-9 IRONCLAD"));
    assert!(!h7.score_popups.is_empty());
}

#[test]
fn infantry_target_info_detects_both_friendly_allies_and_hostile_enemies() {
    let mut sim = make_sim(150);
    let base = sim.world.command_posts[2].position;
    let gy = sim.world.ground_support_y(base.x, base.z);
    let ppos = Vec3::new(base.x, gy, base.z);
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
    }
    for tank in &mut sim.world.hover_tanks {
        tank.alive = false;
    }
    for ship in &mut sim.world.starfighters {
        ship.alive = false;
    }
    {
        let p = sim.world.player_mut();
        p.alive = true;
        p.in_ship_id = None;
        p.position = ppos;
        p.yaw = 0.0;
        p.pitch = 0.0;
    }

    let cam_eye = ppos + Vec3::new(0.0, 1.55, 0.0);
    let cam_fwd = Vec3::NEG_Z;

    // 1. Aiming at a friendly Vanguard trooper -> returns friendly target info
    let ally_idx = sim
        .world
        .troopers
        .iter()
        .position(|t| !t.is_player && t.faction == Faction::Vanguard)
        .expect("ally trooper");
    sim.world.troopers[ally_idx].alive = true;
    sim.world.troopers[ally_idx].class = InfantryClass::Trooper;
    sim.world.troopers[ally_idx].position = ppos + Vec3::new(0.0, 0.0, -24.0);
    sim.world.troopers[ally_idx].health = 72.0;

    let ally_info = compute_infantry_target_info(&sim.world, cam_eye, cam_fwd, sim.world.player())
        .expect("aiming at ally trooper must populate target_info");
    assert_eq!(ally_info.faction, Faction::Vanguard);
    assert_eq!(ally_info.name, "VANGUARD TROOPER");

    // 2. Aiming at a hostile Dominion trooper -> returns hostile target info
    let foe_idx = sim
        .world
        .troopers
        .iter()
        .position(|t| t.faction == Faction::Dominion)
        .expect("enemy trooper");
    sim.world.troopers[ally_idx].alive = false;
    sim.world.troopers[foe_idx].alive = true;
    sim.world.troopers[foe_idx].class = InfantryClass::Heavy;
    sim.world.troopers[foe_idx].position = ppos + Vec3::new(0.0, 0.0, -26.0);

    let foe_info = compute_infantry_target_info(&sim.world, cam_eye, cam_fwd, sim.world.player())
        .expect("aiming at enemy trooper must populate target_info");
    assert_eq!(foe_info.faction, Faction::Dominion);
    assert_eq!(foe_info.name, "DOMINION HEAVY");

    // 3. When both overlap tightly along the aim ray, prefers enemy slightly
    sim.world.troopers[ally_idx].alive = true;
    let overlap_info =
        compute_infantry_target_info(&sim.world, cam_eye, cam_fwd, sim.world.player())
            .expect("overlapping targets must return target_info");
    assert_eq!(
        overlap_info.faction,
        Faction::Dominion,
        "overlapping ally & foe should prioritize hostile threat"
    );

    // 4. Aiming at a friendly Vanguard hover tank -> returns VANGUARD HOVER TANK
    sim.world.troopers[ally_idx].alive = false;
    sim.world.troopers[foe_idx].alive = false;
    let van_tank = sim
        .world
        .hover_tanks
        .iter_mut()
        .find(|t| t.faction == Faction::Vanguard)
        .expect("Vanguard hover tank");
    van_tank.alive = true;
    van_tank.position = ppos + Vec3::new(0.0, 0.0, -42.0);
    let tank_info = compute_infantry_target_info(&sim.world, cam_eye, cam_fwd, sim.world.player())
        .expect("aiming at friendly tank must populate target_info");
    assert_eq!(tank_info.faction, Faction::Vanguard);
    assert_eq!(tank_info.name, "M-4 VALKYRIE");
}

#[test]
fn iff_markers_populate_visible_allies_and_enemies_within_cap() {
    let mut sim = make_sim(151);
    let base = sim.world.command_posts[2].position;
    let ppos = Vec3::new(base.x, sim.world.ground_support_y(base.x, base.z), base.z);
    {
        let p = sim.world.player_mut();
        p.alive = true;
        p.in_ship_id = None;
        p.position = ppos;
        p.yaw = 0.0;
        p.pitch = 0.0;
    }
    // Stage 2 nearby Vanguard allies and 3 Dominion enemies directly in forward view cone
    let mut van_n = 0usize;
    let mut dom_n = 0usize;
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.in_ship_id = None;
        if t.faction == Faction::Vanguard && van_n < 2 {
            let x = ppos.x - 6.0 - (van_n as f32) * 4.0;
            let z = ppos.z - 22.0 - (van_n as f32) * 5.0;
            t.alive = true;
            t.position = Vec3::new(x, ppos.y, z);
            t.health = 60.0;
            van_n += 1;
        } else if t.faction == Faction::Dominion && dom_n < 3 {
            let x = ppos.x + (dom_n as f32 - 1.0) * 6.0;
            let z = ppos.z - 28.0 - (dom_n as f32) * 4.0;
            t.alive = true;
            t.position = Vec3::new(x, ppos.y, z);
            t.health = 50.0;
            dom_n += 1;
        } else {
            t.alive = false;
        }
    }
    let snap = build_snap(&sim);
    let markers = &snap.hud.iff_markers;
    assert!(
        markers.len() <= 12,
        "iff_markers must cap at 12, got {}",
        markers.len()
    );
    let allies = markers
        .iter()
        .filter(|m| m.faction == Faction::Vanguard)
        .count();
    let enemies = markers
        .iter()
        .filter(|m| m.faction == Faction::Dominion)
        .count();
    assert!(
        allies >= 2,
        "expected >= 2 visible ally markers, got {allies}"
    );
    assert!(
        enemies >= 3,
        "expected >= 3 visible enemy markers, got {enemies}"
    );
    for m in markers {
        assert!((0.0..=1.0).contains(&m.screen_pos.x));
        assert!((0.0..=1.0).contains(&m.screen_pos.y));
        assert!(m.health_frac > 0.0 && m.health_frac <= 1.0);
    }
}

#[test]
fn low_health_triggers_critical_alert_and_heartbeat_damage_flash() {
    let mut sim = make_sim(152);
    sim.damage_flash = 0.0;
    sim.time = 0.24; // sin(0.24 * 6.5) ~ 1.0 -> near peak heartbeat

    // Healthy player (85% HP): no CRITICAL HEALTH alert, no heartbeat flash
    {
        let p = sim.world.player_mut();
        p.alive = true;
        p.in_ship_id = None;
        p.health = 85.0;
        p.max_health = 100.0;
    }
    let snap_ok = build_snap(&sim);
    assert!(
        !snap_ok
            .hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "CRITICAL HEALTH")
    );
    assert_eq!(snap_ok.damage_flash, 0.0);

    // Critical player (18% HP): CRITICAL HEALTH critical alert + pulsing heartbeat flash floor
    sim.world.player_mut().health = 18.0;
    let snap_low = build_snap(&sim);
    assert!(
        snap_low
            .hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "CRITICAL HEALTH" && a.severity == AlertSeverity::Critical),
        "expected CRITICAL HEALTH alert, got {:?}",
        snap_low.hud.combat_alerts
    );
    assert!(
        snap_low.damage_flash >= 0.07 && snap_low.damage_flash <= 0.23,
        "expected pulsing low-HP damage_flash floor in [0.07, 0.23], got {}",
        snap_low.damage_flash
    );
}

#[test]
fn expanded_map_m_tab_esc_p_controls_and_live_gameplay() {
    use crate::terrain_math::IndoorLayoutKind;

    let mut sim = Simulation::new_with_overrides(77, indoor_ovr(IndoorLayoutKind::RingComplex));
    assert!(!sim.map_expanded);

    // On Title screen, [M] cycles outdoor terrain & exits Indoor, never opens expanded map
    press_key(&mut sim, Key::M);
    assert_eq!(sim.game_phase, GamePhase::Title);
    assert!(!sim.map_expanded);
    assert!(!sim.world.map.is_indoor());

    // Switch into Playing
    sim.game_phase = GamePhase::Playing;

    // [M] edge-toggles map_expanded on (holding does NOT flicker)
    let mut press_m = key_input(Key::M);
    sim.step(1.0 / 60.0, &press_m);
    assert!(sim.map_expanded, "[M] must open expanded map in Playing");
    press_m.begin_frame(); // held, not newly pressed
    sim.step(1.0 / 60.0, &press_m);
    assert!(sim.map_expanded, "holding [M] must not re-toggle");

    // Live gameplay continues advancing while map_expanded is true
    let t_before = sim.time;
    let p_before = sim.world.player().position;
    let mut walk_w = key_input(Key::W);
    step_hold(&mut sim, 12, &mut walk_w);
    assert!(sim.time > t_before + 0.15, "simulation must stay 100% live");
    assert!(
        sim.world.player().position.distance(p_before) > 0.25,
        "player must keep moving while expanded map is open"
    );
    assert!(sim.map_expanded);

    // [Esc] collapses expanded map first WITHOUT pausing!
    press_key(&mut sim, Key::Escape);
    assert!(!sim.map_expanded, "[Esc] must collapse expanded map first");
    assert_eq!(
        sim.game_phase,
        GamePhase::Playing,
        "[Esc] collapsing map must not trap or immediately pause"
    );

    // Second [Esc] pauses normally
    press_key(&mut sim, Key::Escape);
    assert_eq!(sim.game_phase, GamePhase::Paused);

    // Resume and test [Tab] toggle + immediate [P] pause reset
    sim.game_phase = GamePhase::Playing;
    press_key(&mut sim, Key::Tab);
    assert!(sim.map_expanded, "[Tab] must open expanded map in Playing");
    press_key(&mut sim, Key::Tab);
    assert!(!sim.map_expanded, "second [Tab] must collapse expanded map");

    // Re-open with [M], then [P] pauses immediately and resets map_expanded
    press_key(&mut sim, Key::M);
    assert!(sim.map_expanded);
    press_key(&mut sim, Key::P);
    assert_eq!(sim.game_phase, GamePhase::Paused);
    assert!(!sim.map_expanded, "[P] pause must collapse expanded map");

    // Death -> Respawn resets map_expanded; [Tab] in Respawn cycles spawn CP instead
    sim.game_phase = GamePhase::Playing;
    sim.map_expanded = true;
    sim.world.player_mut().alive = false;
    step_idle(&mut sim, 1);
    assert_eq!(sim.game_phase, GamePhase::Respawn);
    assert!(
        !sim.map_expanded,
        "Respawn transition must reset map_expanded"
    );

    press_key(&mut sim, Key::Tab);
    assert!(
        !sim.map_expanded,
        "[Tab] in Respawn must not set map_expanded"
    );

    // Rematch resets map_expanded
    sim.game_phase = GamePhase::Playing;
    sim.map_expanded = true;
    sim.reset_match();
    assert!(!sim.map_expanded, "reset_match must reset map_expanded");
}

#[test]
fn minimap_and_expanded_map_populate_floorplan_doors_cruiser_buildings_and_omit_cloaked_enemies() {
    use crate::terrain_math::{BuildingDensity, IndoorLayoutKind, MapArchetype};

    // 1. Indoor Base (7-CP RingComplex & 9-CP ResearchLabyrinth)
    for (layout, expected_cps) in [
        (IndoorLayoutKind::RingComplex, 7usize),
        (IndoorLayoutKind::ResearchLabyrinth, 9usize),
    ] {
        let mut sim = make_sim_ovr(
            42,
            MapOverrides {
                building_density: Some(BuildingDensity::Indoor),
                indoor_layout: Some(layout),
                cp_count: Some(expected_cps),
                ..MapOverrides::default()
            },
        );
        assert!(
            sim.world.arch.blast_doors.len() >= 3,
            "{layout:?} must have >= 3 blast doors"
        );
        sim.world.arch.blast_doors[0].state = BlastDoorState::Closed;
        sim.world.arch.blast_doors[0].open_frac = 0.0;
        sim.world.arch.blast_doors[1].state = BlastDoorState::Opening;
        sim.world.arch.blast_doors[1].open_frac = 0.45;
        sim.world.arch.blast_doors[2].state = BlastDoorState::Open;
        sim.world.arch.blast_doors[2].open_frac = 1.0;

        // Place a cloaked enemy Infiltrator close to player so stealth filtering is strictly verified
        let p_pos = sim.world.player().position;
        let enemy_idx = sim
            .world
            .troopers
            .iter()
            .position(|t| t.alive && t.faction == Faction::Dominion)
            .unwrap();
        let foe_pos = p_pos + Vec3::new(14.0, 0.0, 0.0);
        sim.world.troopers[enemy_idx].position = foe_pos;
        sim.world.troopers[enemy_idx].class = InfantryClass::Infiltrator;
        sim.world.troopers[enemy_idx].cloak_timer = 5.0;

        // Collapsed Playing snapshot: corner minimap populated, respawn_dots empty
        sim.map_expanded = false;
        let snap_min = build_snap(&sim);
        assert!(!snap_min.hud.map_expanded);
        assert!(
            (95.0..=120.0).contains(&snap_min.hud.radar_range),
            "indoor radar range must be 95..=120m, got {}",
            snap_min.hud.radar_range
        );
        assert!(!snap_min.hud.floorplan_rects.is_empty());
        assert_eq!(
            snap_min.hud.blast_doors.len(),
            sim.world.arch.blast_doors.len()
        );
        assert_eq!(snap_min.hud.blast_doors[0].status, 0);
        assert_eq!(snap_min.hud.blast_doors[1].status, 1);
        assert!((snap_min.hud.blast_doors[1].open_frac - 0.45).abs() < 1e-3);
        assert_eq!(snap_min.hud.blast_doors[2].status, 2);
        assert!(snap_min.hud.respawn_dots.is_empty());

        // Expanded Playing snapshot: full floorplan, hangar mouths, CPs, and stealth filtering
        sim.map_expanded = true;
        let snap_exp = build_snap(&sim);
        assert!(snap_exp.hud.map_expanded);
        assert_eq!(snap_exp.hud.respawn_cp_count, expected_cps);
        assert!(!snap_exp.hud.respawn_floorplan.is_empty());
        assert!(snap_exp.hud.hangar_mouths[0].is_some() && snap_exp.hud.hangar_mouths[1].is_some());
        let cloaked_map_pos =
            Simulation::project_world_to_map(foe_pos.x, foe_pos.z, snap_exp.hud.map_extent);
        let dom_before_uncloak = snap_exp
            .hud
            .respawn_dots
            .iter()
            .filter(|d| {
                d.faction == Faction::Dominion
                    && d.kind == RadarBlipKind::Infantry
                    && (d.map_pos - cloaked_map_pos).length() < 0.002
            })
            .count();
        assert_eq!(
            dom_before_uncloak, 0,
            "cloaked enemy Infiltrator must be omitted from expanded tactical map"
        );

        // Uncloak -> now appears on expanded map!
        sim.world.troopers[enemy_idx].cloak_timer = 0.0;
        let snap_vis = build_snap(&sim);
        let dom_after_uncloak = snap_vis
            .hud
            .respawn_dots
            .iter()
            .filter(|d| {
                d.faction == Faction::Dominion
                    && d.kind == RadarBlipKind::Infantry
                    && (d.map_pos - cloaked_map_pos).length() < 0.002
            })
            .count();
        assert!(
            dom_after_uncloak >= 1,
            "uncloaked enemy Infiltrator must appear on expanded tactical map"
        );
    }

    // 2. Capital Cruiser interior emits 7 deck rooms into minimap_boxes
    let mut cruiser_sim = make_sim(42);
    let h_pos = cruiser_sim.world.capital_ships[0].hangar_center_world();
    {
        let p = cruiser_sim.world.player_mut();
        p.position = h_pos;
        p.on_cruiser_hangar = Some(0);
    }
    let snap_cruiser = build_snap(&cruiser_sim);
    assert_eq!(snap_cruiser.hud.minimap_boxes.len(), 7);
    for mb in &snap_cruiser.hud.minimap_boxes {
        assert!(((mb.ux * mb.ux + mb.uy * mb.uy) - 1.0).abs() < 1e-3);
    }

    // 3. Outdoor/Mixed emits building footprints & landing pads on minimap + expanded map
    let mut out_sim = make_sim_ovr(
        42,
        MapOverrides {
            archetype: Some(MapArchetype::CanyonCitadel),
            building_density: Some(BuildingDensity::Mixed),
            ..MapOverrides::default()
        },
    );
    out_sim.map_expanded = true;
    let snap_out = build_snap(&out_sim);
    assert!(
        !snap_out.hud.floorplan_rects.is_empty(),
        "mixed corner minimap must show outpost compound floorplan rects"
    );
    assert!(
        !snap_out.hud.respawn_floorplan.is_empty(),
        "mixed expanded map must show outpost compound floorplan rects"
    );
    assert!(
        snap_out.hud.minimap_boxes.iter().any(|b| b.kind == 5),
        "outdoor corner minimap must include nearby building footprints"
    );
    assert!(
        !snap_out.hud.map_buildings.is_empty(),
        "outdoor expanded map must include all building footprints"
    );
    assert!(
        snap_out
            .hud
            .respawn_dots
            .iter()
            .any(|d| d.kind == RadarBlipKind::HoverTank)
            && snap_out
                .hud
                .respawn_dots
                .iter()
                .any(|d| d.kind == RadarBlipKind::Starfighter)
    );
}

#[test]
fn single_player_death_attribution_covers_all_combat_vehicle_and_hazard_paths_and_clears_cleanly() {
    use crate::terrain_math::{BiomeId, BuildingDensity, MapSize, WeatherKind};

    let make_quiet_sim = |ovr: MapOverrides| {
        let mut sim = make_quiet_sim_ovr(42, ovr);
        let p = sim.world.player_mut();
        p.spawn_invuln_timer = 0.0;
        p.shield = 0.0;
        p.health = 20.0;
        p.riot_shield_hp = 0.0;
        sim
    };

    // 1. Enemy Trooper primary weapon shot -> DOMINION TROOPER / PULSE RIFLE
    {
        let mut sim = make_quiet_sim(MapOverrides::default());
        let chest = sim.world.player().position + Vec3::new(0.0, 1.05, 0.0);
        sim.world.spawn_projectile(Projectile {
            source: ProjectileSource::InfantryTrooper,
            ..make_proj(
                chest + Vec3::new(0.0, 0.0, 1.0),
                Vec3::new(0.0, 0.0, -240.0),
                Faction::Dominion,
                weapon_shot(0, 0, 0, 0, 0),
                false,
                80.0,
                0.0,
                2.0,
            )
        });
        step_idle(&mut sim, 1);
        assert_eq!(sim.game_phase, GamePhase::Respawn);
        assert!(sim.death_info.active);
        assert_eq!(sim.death_info.killer_str(), "DOMINION TROOPER");
        assert_eq!(sim.death_info.cause_str(), "PULSE RIFLE");
        assert_eq!(sim.death_info.killer_faction, Faction::Dominion);
        assert!(!sim.death_info.is_human_player);
        assert!(!sim.death_info.headshot);

        // HudState carries exact death_info; deploying clears it back to inactive
        let snap = build_snap(&sim);
        assert_eq!(snap.hud.death_info, sim.death_info);

        sim.world.player_mut().respawn_timer = 0.0;
        press_key(&mut sim, Key::Enter);
        assert_eq!(sim.game_phase, GamePhase::Playing);
        assert!(!sim.death_info.active);
    }

    // 2. Enemy Marksman headshot -> DOMINION MARKSMAN / LONGSHOT RIFLE / headshot=true
    {
        let mut sim = make_quiet_sim(MapOverrides::default());
        let head = sim.world.player().position + Vec3::new(0.0, 1.62, 0.0);
        sim.world.spawn_projectile(Projectile {
            source: ProjectileSource::InfantryMarksman,
            ..make_proj(
                head + Vec3::new(0.0, 0.0, 1.0),
                Vec3::new(0.0, 0.0, -320.0),
                Faction::Dominion,
                ProjectileKind::SniperBolt,
                false,
                85.0,
                0.0,
                2.0,
            )
        });
        step_idle(&mut sim, 1);
        assert_eq!(sim.game_phase, GamePhase::Respawn);
        assert_eq!(sim.death_info.killer_str(), "DOMINION MARKSMAN");
        assert_eq!(sim.death_info.cause_str(), "LONGSHOT RIFLE");
        assert_eq!(sim.death_info.killer_faction, Faction::Dominion);
        assert!(sim.death_info.headshot);
        assert!(!sim.death_info.is_human_player);

        // reset_match clears death_info cleanly
        sim.reset_match();
        assert!(!sim.death_info.active);
    }

    // 3. Enemy Hover Tank shell killing player inside their own Hover Tank -> DOMINION HOVER TANK / MAIN CANNON
    {
        let mut sim = make_quiet_sim(MapOverrides::default());
        let tank_idx = board_parked_tank(&mut sim, Faction::Vanguard);
        let tpos = sim.world.hover_tanks[tank_idx].position;
        sim.world.hover_tanks[tank_idx].shield = 0.0;
        sim.world.hover_tanks[tank_idx].health = 20.0;
        sim.world.spawn_projectile(Projectile {
            source: ProjectileSource::HoverTank,
            ..make_proj(
                tpos + Vec3::new(0.0, 1.4, 2.0),
                Vec3::new(0.0, 0.0, -240.0),
                Faction::Dominion,
                ProjectileKind::TankShell,
                false,
                140.0,
                5.0,
                2.0,
            )
        });
        step_idle(&mut sim, 1);
        assert_eq!(sim.game_phase, GamePhase::Respawn);
        assert_eq!(sim.death_info.killer_str(), "DOMINION HOVER TANK");
        assert_eq!(sim.death_info.cause_str(), "MAIN CANNON");
        assert_eq!(sim.death_info.killer_faction, Faction::Dominion);

        // return_to_title clears death_info cleanly
        sim.return_to_title();
        assert!(!sim.death_info.active);
    }

    // 4 & 5. Enemy Starfighter laser & Cruiser Auto-Turret killing player piloting a Starfighter
    for (alt, source, kind, speed, splash, exp_killer, exp_cause) in [
        (
            2200.0f32,
            ProjectileSource::StarfighterStriker,
            ProjectileKind::FighterLaser,
            -400.0f32,
            0.0f32,
            "DOMINION STARFIGHTER",
            "LASER CANNONS",
        ),
        (
            2600.0,
            ProjectileSource::CruiserTurretHeavy,
            ProjectileKind::Turbolaser,
            -440.0,
            7.0,
            "IDS SOVEREIGN",
            "TURBOLASER TURRET",
        ),
    ] {
        let mut sim = make_quiet_sim(MapOverrides::default());
        let ship_idx = board_parked_ship(&mut sim, Faction::Vanguard, 0.0);
        let spos = Vec3::new(0.0, alt, 0.0);
        let s = &mut sim.world.starfighters[ship_idx];
        s.position = spos;
        s.velocity = Vec3::ZERO;
        s.shield = 0.0;
        s.health = 15.0;
        sim.world.spawn_projectile(Projectile {
            source,
            ..make_proj(
                spos + Vec3::new(0.0, 0.0, 3.0),
                Vec3::new(0.0, 0.0, speed),
                Faction::Dominion,
                kind,
                false,
                80.0,
                splash,
                2.0,
            )
        });
        step_idle(&mut sim, 1);
        assert_eq!(sim.game_phase, GamePhase::Respawn);
        assert_eq!(sim.death_info.killer_str(), exp_killer);
        assert_eq!(sim.death_info.cause_str(), exp_cause);
        assert_eq!(sim.death_info.killer_faction, Faction::Dominion);
    }

    // 6. Lethal Fall Impact -> HAZARD / FALL IMPACT / Neutral
    {
        let mut sim = make_quiet_sim(MapOverrides::default());
        let p_pos = sim.world.player().position;
        let gy = sim.world.ground_support_y(p_pos.x, p_pos.z);
        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(p_pos.x, gy + 0.10, p_pos.z);
            p.velocity = Vec3::new(0.0, -48.0, 0.0);
            p.grounded = false;
            p.shield = 0.0;
            p.health = 25.0;
        }
        step_idle(&mut sim, 1);
        assert_eq!(sim.game_phase, GamePhase::Respawn);
        assert_eq!(sim.death_info.killer_str(), "HAZARD");
        assert_eq!(sim.death_info.cause_str(), "FALL IMPACT");
        assert_eq!(sim.death_info.killer_faction, Faction::Neutral);
        assert!(!sim.death_info.is_human_player);
    }

    // 7. Molten Lava Pool -> HAZARD / LAVA POOL / Neutral
    {
        let ovr = MapOverrides {
            biome: Some(BiomeId::VolcanicAsh),
            building_density: Some(BuildingDensity::Mixed),
            map_size: Some(MapSize::Medium),
            weather: Some(WeatherKind::Clear),
            ..MapOverrides::default()
        };
        let mut sim = make_quiet_sim(ovr);
        let lava_y = sim.world.map.liquid_level.expect("volcanic lava level");
        let mut lava_xz = None;
        'scan: for xi in -16..=16 {
            for zi in -16..=16 {
                let x = xi as f32 * 18.0;
                let z = zi as f32 * 18.0;
                if sim.world.map.terrain_height(x, z) < lava_y - 1.0
                    && !sim.world.arch.overlaps_footprint(x, z, 2.0)
                {
                    lava_xz = Some((x, z));
                    break 'scan;
                }
            }
        }
        let (lx, lz) = lava_xz.expect("expected volcanic lava pool cell");
        let ly = sim.world.map.terrain_height(lx, lz);
        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(lx, ly, lz);
            p.velocity = Vec3::ZERO;
            p.shield = 0.0;
            p.health = 0.2;
        }
        step_idle(&mut sim, 1);
        assert_eq!(sim.game_phase, GamePhase::Respawn);
        assert_eq!(sim.death_info.killer_str(), "HAZARD");
        assert_eq!(sim.death_info.cause_str(), "LAVA POOL");
        assert_eq!(sim.death_info.killer_faction, Faction::Neutral);
        assert!(!sim.death_info.is_human_player);
    }
}
