use super::helpers::*;

#[test]
fn infantry_classes_abilities_and_phase_transitions_work() {
    let mut sim = Simulation::new(99);
    assert_eq!(sim.game_phase, GamePhase::Title);

    // Enter transitions Title -> Playing
    press_key(&mut sim, Key::Enter);
    assert_eq!(sim.game_phase, GamePhase::Playing);

    // Switch through all 4 infantry classes and fire primary + secondary
    for (key, expected_class) in [
        (Key::Num1, InfantryClass::Trooper),
        (Key::Num2, InfantryClass::Heavy),
        (Key::Num3, InfantryClass::Marksman),
        (Key::Num4, InfantryClass::Engineer),
    ] {
        sim.world.player_mut().secondary_cooldown = 0.0;
        let mut k = InputState::default();
        k.set_key(key, true);
        k.set_mouse_left(true);
        k.set_key(Key::Q, true);
        let (ev, _) = sim.step(1.0 / 60.0, &k);
        assert_eq!(sim.world.player().class, expected_class);
        assert!(
            ev.len() >= 2,
            "expected primary + secondary sounds for {expected_class:?}, got {ev:?}"
        );
    }

    // Trigger Victory when Dominion tickets hit 0, then restart via R
    sim.dominion_tickets = 0;
    let idle = InputState::default();
    let (ev, _) = sim.step(1.0 / 60.0, &idle);
    assert_eq!(sim.game_phase, GamePhase::Victory);
    assert!(ev.iter().any(|c| c.event == SoundEvent::Victory));

    let restart = key_input(Key::R);
    sim.step(1.0 / 60.0, &restart);
    assert_eq!(sim.game_phase, GamePhase::Playing);
    assert_eq!(sim.dominion_tickets, sim.starting_tickets);
}

#[test]
fn infantry_stamina_ads_bloom_active_capture_and_nearest_pad_work() {
    let mut sim = make_sim(104);

    // Place player on Central Citadel with 1 friendly and 1 enemy inside 28m
    let citadel = sim.world.command_posts[2].position;
    sim.world.command_posts[2].owner = Faction::Neutral;
    sim.world.command_posts[2].capture_progress = 0.55;
    sim.world.player_mut().position = citadel + Vec3::new(4.0, 0.0, 4.0);
    if let Some(enemy) = sim
        .world
        .troopers
        .iter_mut()
        .find(|t| t.faction == Faction::Dominion)
    {
        enemy.alive = true;
        enemy.position = citadel + Vec3::new(-5.0, 0.0, 3.0);
    }

    // Fire primary -> fire_bloom spikes, ADS (RMB) -> ads_factor rises
    let mut fire_ads = InputState::default();
    fire_ads.set_mouse_left(true);
    fire_ads.set_mouse_right(true);
    fire_ads.cursor_locked = true;
    step_n(&mut sim, 12, &fire_ads);
    let snap = build_snap(&sim);
    assert!(snap.hud.fire_bloom > 0.1, "expected fire_bloom spike");
    assert!(snap.hud.ads_factor > 0.5, "expected smooth ADS ramp");
    assert!(snap.hud.cursor_locked);
    assert_eq!(snap.hud.secondary_name, "THERMAL FRAG");
    assert!(
        snap.hud.nearest_pad_dist.is_some(),
        "infantry on ground should see nearest starfighter pad distance"
    );
    let cap = snap
        .hud
        .active_capture
        .expect("player inside Central Citadel must populate active_capture");
    assert_eq!(cap.cp_id, 2);
    assert_eq!(cap.name, sim.world.command_posts[2].spec.name);
    assert!(cap.friendly_count >= 1);
    assert!(cap.enemy_count >= 1);
    assert!(cap.contested);
    assert!(
        !snap.hud.can_switch_class,
        "Neutral CP should not allow switch hint"
    );

    // Sprint + dodge roll drains stamina, then idle regens it (keep player alive from nearby AI fire)
    sim.world.player_mut().spawn_invuln_timer = 4.0;
    let mut sprint = key_input(Key::W);
    sprint.set_key(Key::Shift, true);
    sprint.set_key(Key::C, true);
    sim.step(1.0 / 60.0, &sprint);
    sprint.begin_frame();
    step_n(&mut sim, 45, &sprint);
    assert!(sim.stamina < 0.65, "sprinting/dodging must drain stamina");
    let low_stamina = sim.stamina;
    step_idle(&mut sim, 60);
    assert!(sim.stamina > low_stamina, "resting must regenerate stamina");

    // Stand at friendly Vanguard CP 0 -> can_switch_class becomes true
    let van_cp = sim.world.command_posts[0].position;
    {
        let p = sim.world.player_mut();
        p.alive = true;
        p.health = p.max_health;
        p.position = van_cp + Vec3::new(3.0, 0.0, 3.0);
    }
    let snap_friendly = build_snap(&sim);
    assert!(snap_friendly.hud.can_switch_class);
}

#[test]
fn infantry_coyote_time_and_jump_buffer_work() {
    let mut sim = make_sim(201);
    // Disable AI so nothing interferes with jump kinematics
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
    }
    // 1. Coyote time: just stepped off a ledge (ungrounded, coyote_timer = 0.12)
    let base_y = sim.world.ground_support_y(0.0, 0.0);
    {
        let p = sim.world.player_mut();
        p.position = Vec3::new(0.0, base_y + 2.0, 0.0);
        p.velocity = Vec3::new(0.0, -0.5, 0.0);
        p.grounded = false;
        p.coyote_timer = 0.12;
        p.jump_buffer = 0.0;
    }
    let mut input = InputState::default();
    // Wait 0.06s (< 0.12s coyote window), then press Space
    sim.step(0.06, &input);
    assert!(sim.world.player().coyote_timer > 0.0);
    input.set_key(Key::Space, true);
    sim.step(1.0 / 60.0, &input);
    assert!(
        sim.world.player().velocity.y > 9.0,
        "coyote jump should launch upward, got vy={}",
        sim.world.player().velocity.y
    );

    // 2. Jump buffer: press Space 0.05s before touching down from a fall
    let mut input2 = InputState::default();
    {
        let p = sim.world.player_mut();
        p.position = Vec3::new(0.0, base_y + 0.5, 0.0);
        p.velocity = Vec3::new(0.0, -10.0, 0.0);
        p.grounded = false;
        p.coyote_timer = 0.0;
        p.jump_buffer = 0.0;
        p.jet_fuel = 0.0; // ensure jump buffer triggers ground jump, not jetpack
    }
    tap_key(&mut sim, &mut input2, Key::Space);
    // Step a few ticks to land and execute buffered jump immediately on touchdown
    let mut launched = false;
    for _ in 0..8 {
        sim.step(1.0 / 60.0, &input2);
        if sim.world.player().velocity.y > 8.5 {
            launched = true;
            break;
        }
    }
    assert!(launched, "buffered Space press should jump on touchdown");
}

#[test]
fn infantry_downhill_slope_sticking_prevents_bounce() {
    let mut sim = make_sim(202);
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
    }
    // Find a steep dry unobstructed slope point and orient player downhill
    let mut start = (120.0f32, 0.0f32);
    let mut downhill_yaw = 0.0f32;
    let min_y = sim
        .world
        .map
        .liquid_level
        .map_or(f32::NEG_INFINITY, |ly| ly + 8.0);
    'find_slope: for ix in -8..=8 {
        for iz in -8..=8 {
            let x = (ix as f32) * 35.0;
            let z = (iz as f32) * 35.0;
            let h0 = sim.world.map.terrain_height(x, z);
            if h0 < min_y {
                continue;
            }
            let hx = sim.world.map.terrain_height(x + 4.0, z);
            let hz = sim.world.map.terrain_height(x, z + 4.0);
            let grad = Vec2::new(hx - h0, hz - h0);
            if grad.length() > 0.65 && grad.length() < 2.2 {
                let down = -grad.normalize_or_zero();
                let clear = (0..=6).all(|step| {
                    let d = (step as f32) * 2.0;
                    let px = x + down.x * d;
                    let pz = z + down.y * d;
                    let th = sim.world.map.terrain_height(px, pz);
                    let supp = sim.world.ground_support_y(px, pz);
                    th >= min_y
                        && (supp - th).abs() < 0.05
                        && !crate::physics::overlaps_any_solid_capsule(
                            &sim.world,
                            Vec3::new(px, supp, pz),
                            1.85,
                            0.65,
                            None,
                            None,
                        )
                });
                if clear {
                    start = (x, z);
                    downhill_yaw = (-down.x).atan2(-down.y);
                    break 'find_slope;
                }
            }
        }
    }
    let y0 = sim.world.ground_support_y(start.0, start.1);
    {
        let p = sim.world.player_mut();
        p.position = Vec3::new(start.0, y0, start.1);
        p.velocity = Vec3::ZERO;
        p.yaw = downhill_yaw;
        p.legs_yaw = downhill_yaw;
        p.grounded = true;
    }
    let mut input = key_input(Key::W);
    input.set_key(Key::Shift, true);
    for tick in 0..45 {
        sim.step(1.0 / 60.0, &input);
        let p = sim.world.player();
        let supp = sim.world.ground_support_y(p.position.x, p.position.z);
        assert!(
            p.grounded && (p.position.y - supp).abs() < 0.05,
            "tick {tick}: player bounced off downhill slope (grounded={}, y={}, supp={})",
            p.grounded,
            p.position.y,
            supp
        );
    }
}

#[test]
fn procedural_animations_emit_yaw_split_dodge_roll_muzzle_flash_jetpack_and_vehicle_motion() {
    let mut sim = make_sim(205);
    sim.first_person = false;

    // 1. Strafing separates legs_yaw smoothly from upper-body aim yaw
    {
        let p = sim.world.player_mut();
        p.yaw = 0.0;
        p.legs_yaw = 0.0;
        p.velocity = Vec3::new(10.0, 0.0, 0.0);
        update_trooper_legs_yaw(p, 0.15);
        assert!(
            (p.legs_yaw - p.yaw).abs() > 0.25,
            "strafing should yaw hips toward travel direction, legs_yaw={}",
            p.legs_yaw
        );
    }

    // 2. Muzzle flash & jetpack plumes emit additive instances
    let mut opaque = Vec::new();
    let mut additive = Vec::new();
    {
        let p = sim.world.player_mut();
        p.dodge_timer = 0.0;
        p.recoil_timer = 0.10;
        p.muzzle_flash_timer = 0.045;
        p.jet_active = true;
        emit_trooper_instances(p, 1.5, &mut opaque, &mut additive);
    }
    assert_eq!(opaque.len(), 7, "trooper rig emits 7 opaque meshes");
    assert!(
        additive.iter().any(|i| i.mesh == MeshId::ExplosionSphere),
        "firing trooper should emit additive muzzle flash"
    );
    let jet_plumes = additive.iter().filter(|i| i.mesh == MeshId::Cone).count();
    assert_eq!(
        jet_plumes, 2,
        "jetpack_active trooper should emit twin additive inverted-cone jet plumes"
    );

    // 3. 360-deg dodge roll rotates all parts cohesively (head stays ~0.66m from torso)
    opaque.clear();
    additive.clear();
    {
        let p = sim.world.player_mut();
        p.dodge_timer = 0.21; // mid-roll (180 deg inverted!)
        p.dodge_dir = Vec3::NEG_Z;
        emit_trooper_instances(p, 1.5, &mut opaque, &mut additive);
    }
    let body = opaque
        .iter()
        .find(|i| i.mesh == MeshId::TrooperBody)
        .unwrap();
    let head = opaque
        .iter()
        .find(|i| i.mesh == MeshId::TrooperHead)
        .unwrap();
    let body_pos = body.model.w_axis.truncate();
    let head_pos = head.model.w_axis.truncate();
    let neck_dist = body_pos.distance(head_pos);
    assert!(
        (neck_dist - 0.66).abs() < 0.02,
        "dodge-roll head must stay rigidly attached to torso collar (dist={neck_dist})"
    );
    assert!(
        head_pos.y < body_pos.y,
        "at mid-roll (180 deg) trooper head should be inverted below torso!"
    );

    // 4. Starfighter wingtip muzzle flash emits additive spheres in snapshot
    let ship_idx = sim
        .world
        .starfighters
        .iter()
        .position(|s| s.pilot == PilotKind::Ai)
        .unwrap();
    sim.world.starfighters[ship_idx].alive = true;
    sim.world.starfighters[ship_idx].muzzle_flash_timer = 0.04;
    let snap = build_snap(&sim);
    assert!(
        snap.additive
            .iter()
            .any(|i| i.mesh == MeshId::ExplosionSphere),
        "firing starfighter should emit additive wingtip muzzle flashes"
    );
}

#[test]
fn weapon_ttk_headshots_falloff_anti_armor_and_engineer_perks_work() {
    let mut sim = make_quiet_sim(501);
    disable_tanks(&mut sim);

    // 1. Class agility hierarchy: Infiltrator > Engineer > Jet > Marksman > Trooper > Heavy
    let mut speeds = [0.0f32; 6];
    for (i, cls) in InfantryClass::ALL.into_iter().enumerate() {
        sim.world.player_mut().apply_class(cls);
        sim.world.player_mut().recoil_timer = 0.0;
        speeds[i] = sim.world.player().move_speed();
    }
    assert!(
        speeds[InfantryClass::Infiltrator as usize] > speeds[InfantryClass::Engineer as usize]
            && speeds[InfantryClass::Engineer as usize] > speeds[InfantryClass::Jet as usize]
            && speeds[InfantryClass::Jet as usize] > speeds[InfantryClass::Marksman as usize]
            && speeds[InfantryClass::Marksman as usize] > speeds[InfantryClass::Trooper as usize]
            && speeds[InfantryClass::Trooper as usize] > speeds[InfantryClass::Heavy as usize],
        "expected Infiltrator > Engineer > Jet > Marksman > Trooper > Heavy agility, got {speeds:?}"
    );
    sim.world.player_mut().apply_class(InfantryClass::Heavy);
    let heavy_walk = sim.world.player().move_speed();
    sim.world.player_mut().recoil_timer = 0.10;
    let heavy_firing = sim.world.player().move_speed();
    assert!(
        ((heavy_firing / heavy_walk) - 0.75).abs() < 1e-3,
        "Heavy Rotary Chaingun should move at 0.75x speed while spooled/firing"
    );

    // 2. Engineer 7-pellet Arc Scattergun conical pattern & smooth range falloff (<=26m vs >=56m)
    sim.selected_class = InfantryClass::Engineer;
    sim.world.player_mut().apply_class(InfantryClass::Engineer);
    sim.world.projectiles.clear();
    press_key(&mut sim, Key::F);
    let pellets: Vec<&Projectile> = sim
        .world
        .projectiles
        .iter()
        .filter(|p| matches!(p.kind, ProjectileKind::WeaponShot { weapon_id: 6, .. }))
        .collect();
    assert_eq!(
        pellets.len(),
        7,
        "Engineer Arc Scattergun must fire 7 pellets"
    );
    let close_dmg = pellets[0].effective_damage(pellets[0].origin + Vec3::new(0.0, 0.0, 12.0));
    let mid_dmg = pellets[0].effective_damage(pellets[0].origin + Vec3::new(0.0, 0.0, 41.0));
    let far_dmg = pellets[0].effective_damage(pellets[0].origin + Vec3::new(0.0, 0.0, 70.0));
    assert!((close_dmg - 16.5).abs() < 1e-3);
    assert!(mid_dmg < close_dmg && mid_dmg > far_dmg);
    assert!(
        (far_dmg - 16.5 * 0.30).abs() < 1e-3,
        "expected 0.30x far falloff, got {far_dmg}"
    );

    // 3. Marksman 1.6x headshot (>= 135 dmg) & +125 HEADSHOT kill popup vs Trooper 1.4x headshot
    let target_base = Vec3::new(0.0, sim.world.map.terrain_height(0.0, 0.0), 0.0);
    let start_ehp = {
        let enemy = &mut sim.world.troopers[15];
        enemy.alive = true;
        enemy.faction = Faction::Dominion;
        enemy.apply_class(InfantryClass::Heavy);
        enemy.riot_shield_hp = 0.0; // lowered to verify raw sniper headshot damage
        enemy.riot_shield_regen_delay = 10.0;
        enemy.spawn_invuln_timer = 0.0;
        enemy.position = target_base;
        enemy.max_health + enemy.max_shield
    };
    sim.world.projectiles.clear();
    let hs_pos = target_base + Vec3::new(0.0, 1.62, -2.0);
    spawn_proj(
        &mut sim.world,
        hs_pos,
        Vec3::new(0.0, 0.0, 520.0),
        Faction::Vanguard,
        ProjectileKind::SniperBolt,
        true,
        85.0,
        0.0,
        1.0,
    );
    step_idle(&mut sim, 1);
    let heavy_rem = sim.world.troopers[15].health + sim.world.troopers[15].shield;
    let sniper_hs_dmg = start_ehp - heavy_rem;
    assert!(
        sniper_hs_dmg >= 135.5 && (sniper_hs_dmg - 136.0).abs() < 0.2,
        "Marksman 1.6x headshot should deal 136 dmg (>=135), got {sniper_hs_dmg}"
    );

    // Fatal Marksman headshot on Dominion Marksman (120 EHP) emits +125 HEADSHOT score popup
    sim.world.troopers[15].alive = false;
    sim.score_popups.clear();
    sim.kill_marker = 0.0;
    let p16 = Vec3::new(
        target_base.x + 6.0,
        sim.world
            .ground_support_y(target_base.x + 6.0, target_base.z),
        target_base.z,
    );
    {
        let enemy = &mut sim.world.troopers[16];
        enemy.alive = true;
        enemy.faction = Faction::Dominion;
        enemy.apply_class(InfantryClass::Marksman); // 85 + 35 = 120 EHP
        enemy.spawn_invuln_timer = 0.0;
        enemy.position = p16;
    }
    let hs_kill_pos = p16 + Vec3::new(0.0, 1.62, -2.0);
    spawn_proj(
        &mut sim.world,
        hs_kill_pos,
        Vec3::new(0.0, 0.0, 520.0),
        Faction::Vanguard,
        ProjectileKind::SniperBolt,
        true,
        85.0,
        0.0,
        1.0,
    );
    step_idle(&mut sim, 1);
    assert!(
        !sim.world.troopers[16].alive,
        "136 dmg headshot must one-shot 120 EHP Marksman"
    );
    assert!(
        sim.score_popups
            .iter()
            .any(|p| p.text == "HEADSHOT" && p.points == 125),
        "headshot kill must emit +125 HEADSHOT popup, got {:?}",
        sim.score_popups
    );
    assert!(
        sim.kill_marker >= 0.5,
        "headshot kill must trigger stronger kill marker"
    );

    // Trooper 1.4x direct headshot (28 * 1.4 = 39.2 dmg)
    let p17 = Vec3::new(
        target_base.x - 6.0,
        sim.world
            .ground_support_y(target_base.x - 6.0, target_base.z),
        target_base.z,
    );
    let trooper_start_ehp = {
        let enemy = &mut sim.world.troopers[17];
        enemy.alive = true;
        enemy.faction = Faction::Dominion;
        enemy.apply_class(InfantryClass::Trooper);
        enemy.spawn_invuln_timer = 0.0;
        enemy.position = p17;
        enemy.max_health + enemy.max_shield
    };
    let t_hs = p17 + Vec3::new(0.0, 1.62, -2.0);
    spawn_proj(
        &mut sim.world,
        t_hs,
        Vec3::new(0.0, 0.0, 265.0),
        Faction::Vanguard,
        ProjectileKind::InfantryBlaster,
        true,
        28.0,
        0.0,
        1.0,
    );
    step_idle(&mut sim, 1);
    let trooper_hs_dmg =
        trooper_start_ehp - (sim.world.troopers[17].health + sim.world.troopers[17].shield);
    assert!(
        (trooper_hs_dmg - 39.2).abs() < 0.2,
        "Trooper 1.4x headshot should deal 39.2 dmg, got {trooper_hs_dmg}"
    );

    // 4. Heavy AT Rocket deals 2.0x anti-armor damage (330 dmg) to Hover Tank & Starfighter
    let dom_tank_idx = sim
        .world
        .hover_tanks
        .iter()
        .position(|t| t.faction == Faction::Dominion)
        .unwrap();
    let tank_x = target_base.x + 6.0;
    let tank_pos = Vec3::new(
        tank_x,
        sim.world.map.terrain_height(tank_x, target_base.z) + 1.45,
        target_base.z,
    );
    {
        let tank = &mut sim.world.hover_tanks[dom_tank_idx];
        tank.alive = true;
        tank.position = tank_pos;
        tank.health = tank.max_health; // 480
        tank.shield = tank.max_shield; // 180 -> 660 EHP
    }
    let dom_ehp_before = sim.world.hover_tanks[dom_tank_idx].max_health
        + sim.world.hover_tanks[dom_tank_idx].max_shield;
    let r_origin = tank_pos + Vec3::new(0.0, 1.4, -3.0);
    spawn_proj(
        &mut sim.world,
        r_origin,
        Vec3::new(0.0, 0.0, 195.0),
        Faction::Vanguard,
        ProjectileKind::Rocket,
        true,
        165.0,
        11.0,
        1.0,
    );
    step_idle(&mut sim, 1);
    let tank_after = &sim.world.hover_tanks[dom_tank_idx];
    let tank_dmg_taken = dom_ehp_before - (tank_after.health + tank_after.shield);
    assert!(
        (tank_dmg_taken - 330.0).abs() < 1.0,
        "Heavy AT Rocket must deal 2.0x (330) anti-armor dmg to Hover Tank, got {tank_dmg_taken}"
    );

    let dom_ship_idx = parked_ship_idx(&sim, Faction::Dominion);
    let ship_pos = Vec3::new(0.0, 420.0, 0.0);
    {
        let ds = &mut sim.world.starfighters[dom_ship_idx];
        ds.alive = true;
        ds.position = ship_pos;
        ds.health = 240.0;
        ds.shield = 120.0; // 360 EHP test bed so exact 2.0x (330) delta is observable
    }
    let rs_origin = ship_pos + Vec3::new(0.0, 0.0, -3.0);
    spawn_proj(
        &mut sim.world,
        rs_origin,
        Vec3::new(0.0, 0.0, 195.0),
        Faction::Vanguard,
        ProjectileKind::Rocket,
        true,
        165.0,
        11.0,
        1.0,
    );
    step_idle(&mut sim, 1);
    let ds_after = &sim.world.starfighters[dom_ship_idx];
    let ship_dmg_taken = 360.0 - (ds_after.health + ds_after.shield);
    assert!(
        (ship_dmg_taken - 330.0).abs() < 1.0,
        "Heavy AT Rocket must deal 2.0x (330) anti-armor dmg to Starfighter, got {ship_dmg_taken}"
    );

    // 5. Engineer Field Repair Burst heals self/allies (+55 HP, full shield) + Tanks & Ships (+130 HP)
    let van_tank_idx = sim
        .world
        .hover_tanks
        .iter()
        .position(|t| t.faction == Faction::Vanguard)
        .unwrap();
    let van_ship_idx = parked_ship_idx(&sim, Faction::Vanguard);
    let repair_spot = target_base + Vec3::new(-80.0, 0.0, 0.0);
    {
        let p = sim.world.player_mut();
        p.apply_class(InfantryClass::Engineer);
        p.position = repair_spot;
        p.health = 40.0;
        p.shield = 0.0;
        p.secondary_cooldown = 0.0;
        p.ammo = 4;
    }
    {
        let ally = &mut sim.world.troopers[1];
        ally.alive = true;
        ally.faction = Faction::Vanguard;
        ally.position = repair_spot + Vec3::new(6.0, 0.0, 0.0);
        ally.health = 30.0;
        ally.shield = 0.0;
    }
    {
        let vt = &mut sim.world.hover_tanks[van_tank_idx];
        vt.alive = true;
        vt.position = repair_spot + Vec3::new(12.0, 1.4, 0.0);
        vt.health = 200.0;
        vt.shield = 0.0;
    }
    {
        let vs = &mut sim.world.starfighters[van_ship_idx];
        vs.alive = true;
        vs.position = repair_spot + Vec3::new(-12.0, 2.4, 0.0);
        vs.health = 60.0;
        vs.shield = 0.0;
    }
    press_key(&mut sim, Key::Q);
    assert!((sim.world.player().health - 95.0).abs() < 0.5);
    assert!((sim.world.troopers[1].health - 85.0).abs() < 0.5);
    assert!((sim.world.troopers[1].shield - sim.world.troopers[1].max_shield).abs() < 0.5);
    assert!((sim.world.hover_tanks[van_tank_idx].health - 330.0).abs() < 0.5);
    assert!((sim.world.starfighters[van_ship_idx].health - 190.0).abs() < 0.5);

    // 6. Battlefront II Engineer Pilot Perk: +10 HP/s passive starfighter hull auto-repair
    let ship_id = sim.world.starfighters[van_ship_idx].id;
    sim.world.player_mut().in_ship_id = Some(ship_id);
    {
        let s = &mut sim.world.starfighters[van_ship_idx];
        s.pilot = PilotKind::Player;
        s.position = Vec3::new(0.0, 600.0, 0.0);
        s.health = 100.0;
        s.shield = 120.0;
        s.throttle = 0.5;
        s.speed = 90.0;
    }
    sim.selected_class = InfantryClass::Trooper;
    step_idle(&mut sim, 60);
    assert!(
        (sim.world.starfighters[van_ship_idx].health - 100.0).abs() < 0.05,
        "Trooper pilot must NOT auto-repair starfighter hull"
    );
    sim.selected_class = InfantryClass::Engineer;
    for _ in 0..120 {
        // 2.0s -> +20 HP hull
        step_idle(&mut sim, 1);
    }
    assert!(
        (sim.world.starfighters[van_ship_idx].health - 120.0).abs() < 0.5,
        "Engineer pilot must passively auto-repair +10 HP/s hull, got {}",
        sim.world.starfighters[van_ship_idx].health
    );
}

#[test]
fn jetpack_exhaust_cones_stay_strictly_below_and_behind_torso_without_clipping() {
    let mut sim = Simulation::new(153);
    for &(vel, label) in &[
        (Vec3::new(0.0, 6.0, 0.0), "vertical hover"),
        (Vec3::new(0.0, 4.0, -14.0), "full forward thrust"),
        (Vec3::new(10.0, 3.0, -9.0), "forward-right strafe"),
    ] {
        let mut opaque = Vec::new();
        let mut additive = Vec::new();
        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(0.0, 40.0, 0.0);
            p.velocity = vel;
            p.yaw = 0.0;
            p.legs_yaw = 0.0;
            p.pitch = 0.0;
            p.grounded = false;
            p.dodge_timer = 0.0;
            p.muzzle_flash_timer = 0.0;
            p.jet_active = true;
            emit_trooper_instances(p, 1.25, &mut opaque, &mut additive);
        }

        let body = opaque
            .iter()
            .find(|i| i.mesh == MeshId::TrooperBody)
            .expect("TrooperBody");
        let torso_pos = body.model.w_axis.truncate();
        let torso_fwd = (-body.model.z_axis.truncate()).normalize_or_zero();
        let torso_up = body.model.y_axis.truncate().normalize_or_zero();

        let cones: Vec<_> = additive.iter().filter(|i| i.mesh == MeshId::Cone).collect();
        assert_eq!(cones.len(), 2, "{label}: expected 2 exhaust cones");
        assert_eq!(
            additive
                .iter()
                .filter(|i| i.mesh == MeshId::ExplosionSphere)
                .count(),
            2,
            "{label}: expected 2 nozzle core glows"
        );
        assert!(
            !additive.iter().any(|i| i.mesh == MeshId::BlasterBolt),
            "{label}: jetpack must never emit BlasterBolt spears"
        );

        for cone in cones {
            let c_center = cone.model.w_axis.truncate();
            // Cone center strictly below torso origin
            assert!(
                c_center.y < torso_pos.y,
                "{label}: cone center y={} must be < torso_y={}",
                c_center.y,
                torso_pos.y
            );
            // Transform key cone sample points (wide base ring & sharp apex) into torso frame
            // and verify ZERO geometry pierces torso (z in [-0.19..0.16]) or backpack (y >= 0.24, z <= 0.30)
            let sample_pts = [
                Vec3::new(0.0, 0.5, 0.0),   // sharp apex tip
                Vec3::new(0.0, 0.0, 0.0),   // center
                Vec3::new(0.0, -0.5, 0.0),  // base center
                Vec3::new(0.5, -0.5, 0.0),  // base +X rim
                Vec3::new(-0.5, -0.5, 0.0), // base -X rim
                Vec3::new(0.0, -0.5, 0.5),  // base +Z rim
                Vec3::new(0.0, -0.5, -0.5), // base -Z rim
            ];
            let mut tip_y = 0.0f32;
            let mut base_y = 0.0f32;
            for (si, &lp) in sample_pts.iter().enumerate() {
                let wp = cone.model.transform_point3(lp);
                if si == 0 {
                    tip_y = wp.y;
                } else if si == 2 {
                    base_y = wp.y;
                }
                let rel = wp - torso_pos;
                let local_z = -rel.dot(torso_fwd); // +Z is behind trooper
                let local_y = rel.dot(torso_up);
                assert!(
                    local_z > 0.20,
                    "{label}: cone point (local_z={local_z}, local_y={local_y}) pierced torso/chest"
                );
                assert!(
                    !(local_y > 0.22 && local_z < 0.31),
                    "{label}: cone point (local_z={local_z}, local_y={local_y}) pierced backpack/shoulders"
                );
            }
            assert!(
                tip_y < base_y - 0.45,
                "{label}: inverted cone apex (y={tip_y}) must taper strictly downward below base (y={base_y})"
            );
        }
    }
}

#[test]
fn swept_projectiles_prevent_wall_tunneling_block_air_strikes_and_bank_grenades() {
    let mut sim = make_sim(42);
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
        t.respawn_timer = 999.0;
    }
    disable_ships(&mut sim, false);
    disable_tanks(&mut sim);
    sim.world.projectiles.clear();

    // Pick a roofed building (CornerBastion / WalkInBunker) with solid walls and ceiling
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
                    .ceiling_limit_y(b.origin + Vec3::new(0.0, 0.2, 0.0), 0.5)
                    .is_some()
        })
        .expect("map must contain roofed walk-in buildings")
        .clone();
    let floor_y = sim.world.ground_support_y(b.origin.x, b.origin.z);
    let inside = Vec3::new(b.origin.x, floor_y, b.origin.z);
    let ceil_y = sim
        .world
        .ceiling_limit_y(inside, 0.5)
        .expect("building center must be under roof");

    // 1. Place a Dominion trooper inside beneath the roof & fire a high-explosive aerial rocket onto the roof!
    let victim_idx = sim
        .world
        .troopers
        .iter()
        .position(|t| t.faction == Faction::Dominion)
        .unwrap();
    {
        let v = &mut sim.world.troopers[victim_idx];
        v.alive = true;
        v.position = inside;
        v.health = 100.0;
        v.shield = 50.0;
        v.spawn_invuln_timer = 0.0;
    }
    sim.world.spawn_projectile(Projectile {
        origin: Vec3::new(inside.x, ceil_y + 40.0, inside.z),
        ..make_proj(
            Vec3::new(inside.x, ceil_y + 2.0, inside.z),
            Vec3::new(0.0, -240.0, 0.0),
            Faction::Vanguard,
            ProjectileKind::Rocket,
            true,
            120.0,
            9.0,
            2.0,
        )
    });
    step_idle(&mut sim, 1);
    assert!(
        sim.world.projectiles.is_empty(),
        "overhead rocket must detonate against the roof slab"
    );
    assert_eq!(
        sim.world.troopers[victim_idx].health, 100.0,
        "roofed interior must shelter trooper from aerial rocket direct hit and blast splash"
    );
    assert_eq!(sim.world.troopers[victim_idx].shield, 50.0);

    // 2. Find an exterior SolidWall box of the building and test fast-bolt non-tunneling + grenade bounce
    let start = b.box_start as usize;
    let end = start + b.box_len as usize;
    let wall_box = sim.world.arch.boxes[start..end]
        .iter()
        .find(|bx| {
            bx.kind == crate::world::ArchBoxKind::SolidWall
                && bx.min.y <= 0.1
                && bx.max.y >= 3.5
                && (bx.max.x - bx.min.x).min(bx.max.z - bx.min.z) <= 1.2
        })
        .expect("building must have a thin solid wall");
    let w_center_local = (wall_box.min + wall_box.max) * 0.5;
    let normal_local = if (wall_box.max.x - wall_box.min.x) < (wall_box.max.z - wall_box.min.z) {
        Vec3::X
    } else {
        Vec3::Z
    };
    let w_center = b.origin
        + b.rot
            .mul_vec3(Vec3::new(w_center_local.x, 1.4, w_center_local.z));
    let n_world = b.rot.mul_vec3(normal_local).normalize_or_zero();

    // Fast 240 m/s blaster bolt crossing the wall toward a trooper standing just behind it
    let behind_pt = w_center - n_world * 1.4;
    let behind_y = sim.world.ground_support_y(behind_pt.x, behind_pt.z);
    {
        let v = &mut sim.world.troopers[victim_idx];
        v.position = Vec3::new(behind_pt.x, behind_y, behind_pt.z);
        v.health = 100.0;
        v.shield = 50.0;
    }
    sim.world.spawn_projectile(Projectile {
        origin: w_center + n_world * 10.0,
        ..make_proj(
            w_center + n_world * 1.8,
            -n_world * 240.0,
            Faction::Vanguard,
            ProjectileKind::InfantryBlaster,
            true,
            40.0,
            0.0,
            1.0,
        )
    });
    step_idle(&mut sim, 1);
    assert_eq!(
        sim.world.troopers[victim_idx].shield, 50.0,
        "fast blaster bolt must not tunnel through a thin interior wall"
    );

    // 3. Thermal grenade thrown obliquely into the wall must bank/reflect instead of vanishing!
    let tangent = Vec3::new(-n_world.z, 0.0, n_world.x);
    let init_vel = -n_world * 24.0 + tangent * 12.0 + Vec3::new(0.0, 2.0, 0.0);
    sim.world.spawn_projectile(Projectile {
        origin: w_center + n_world * 4.0,
        ..make_proj(
            w_center + n_world * 0.8,
            init_vel,
            Faction::Vanguard,
            ProjectileKind::Grenade,
            true,
            90.0,
            8.0,
            1.4,
        )
    });
    step_idle(&mut sim, 3);
    assert_eq!(
        sim.world.projectiles.len(),
        1,
        "thermal grenade must survive wall impact by banking off the corner"
    );
    assert!(
        sim.world.projectiles[0].velocity.dot(n_world) > 0.0,
        "bounced grenade velocity must reflect outward along the wall normal"
    );
}

#[test]
fn bonus_class_score_economy_unlock_boundaries_gating_and_rematch_reset() {
    let mut sim = make_sim(42);
    // Isolate AI so background combat does not interfere with exact score checks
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
    assert_eq!(sim.player_score, 0);
    assert!(!sim.unlocked_jet && !sim.unlocked_infiltrator);
    assert!(!sim.is_class_unlocked(InfantryClass::Jet));
    assert!(!sim.is_class_unlocked(InfantryClass::Infiltrator));

    // 1. Pressing [5] and [6] while locked rejects switch & fires brief lock CombatAlert
    let key5 = key_input(Key::Num5);
    sim.step(1.0 / 60.0, &key5);
    assert_eq!(sim.selected_class, InfantryClass::Trooper);
    assert_eq!(sim.world.player().class, InfantryClass::Trooper);
    let snap_l5 = build_snap(&sim);
    assert!(
        snap_l5
            .hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "JET COMMANDO LOCKED // 400 PTS"),
        "expected JET COMMANDO LOCKED alert, got {:?}",
        snap_l5.hud.combat_alerts
    );

    let key6 = key_input(Key::Num6);
    sim.step(1.0 / 60.0, &key6);
    assert_eq!(sim.selected_class, InfantryClass::Trooper);
    let snap_l6 = build_snap(&sim);
    assert!(
        snap_l6
            .hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "AEGIS WARDEN LOCKED // 750 PTS"),
        "expected AEGIS WARDEN LOCKED alert, got {:?}",
        snap_l6.hud.combat_alerts
    );

    // 2. Two-finger scroll-cycling at friendly CP skips locked Jet & Infiltrator
    let cp0 = sim.world.command_posts[0].position;
    sim.world.player_mut().position = cp0 + Vec3::new(3.0, 0.0, 0.0);
    let mut seen = Vec::new();
    for _ in 0..6 {
        let scroll = InputState {
            scroll_delta: 1.5,
            ..InputState::default()
        };
        sim.step(1.0 / 60.0, &scroll);
        seen.push(sim.selected_class);
    }
    assert!(
        !seen.contains(&InfantryClass::Jet) && !seen.contains(&InfantryClass::Infiltrator),
        "locked bonus classes must be skipped when scroll-cycling: {seen:?}"
    );

    // 3. Score accumulates from kills (+100), headshots (+125), hijacks (+75), CP capture (+150),
    //    and subsystem destruction (+250)
    // Kill (+100) + Headshot (+125)
    let target_base = cp0 + Vec3::new(0.0, 0.0, -20.0);
    let gy = sim.world.ground_support_y(target_base.x, target_base.z);
    let tpos = Vec3::new(target_base.x, gy, target_base.z);
    let idle = InputState::default();
    {
        let e = &mut sim.world.troopers[15];
        e.alive = true;
        e.faction = Faction::Dominion;
        e.position = tpos;
        e.spawn_invuln_timer = 0.0;
        e.shield = 0.0;
        e.health = 20.0;
    }
    sim.world.projectiles.clear();
    spawn_proj(
        &mut sim.world,
        tpos + Vec3::new(0.0, 1.05, 1.0),
        Vec3::new(0.0, 0.0, -260.0),
        Faction::Vanguard,
        ProjectileKind::InfantryBlaster,
        true,
        50.0,
        0.0,
        1.0,
    );
    step_idle(&mut sim, 1);
    assert_eq!(sim.player_score, 100);

    {
        let e = &mut sim.world.troopers[16];
        e.alive = true;
        e.faction = Faction::Dominion;
        e.position = tpos;
        e.spawn_invuln_timer = 0.0;
        e.shield = 0.0;
        e.health = 20.0;
    }
    spawn_proj(
        &mut sim.world,
        tpos + Vec3::new(0.0, 1.62, 1.0),
        Vec3::new(0.0, 0.0, -260.0),
        Faction::Vanguard,
        ProjectileKind::SniperBolt,
        true,
        100.0,
        0.0,
        1.0,
    );
    step_idle(&mut sim, 1);
    assert_eq!(sim.player_score, 225);

    // Hijack (+75 -> 300)
    sim.record_vehicle_hijack(Faction::Vanguard, Faction::Dominion, false);
    assert_eq!(sim.player_score, 300);

    // 4. Exact boundary transition 399 -> 400 fires one-shot JET UNLOCKED [5] + audio cue
    sim.player_score = 399;
    let (cues_399, _) = sim.step(1.0 / 60.0, &idle);
    assert!(!sim.unlocked_jet);
    assert!(
        !cues_399
            .iter()
            .any(|c| c.event == SoundEvent::CaptureComplete)
    );

    sim.player_score = 400;
    let (cues_400, _) = sim.step(1.0 / 60.0, &idle);
    assert!(sim.unlocked_jet);
    assert!(!sim.unlocked_infiltrator);
    assert!(
        cues_400
            .iter()
            .any(|c| c.event == SoundEvent::CaptureComplete)
    );
    let snap_u5 = build_snap(&sim);
    assert!(
        snap_u5
            .hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "JET COMMANDO UNLOCKED [5]")
    );
    // Must be strictly one-shot (no repeat audio on next tick)
    let (cues_401, _) = sim.step(1.0 / 60.0, &idle);
    assert!(
        !cues_401
            .iter()
            .any(|c| c.event == SoundEvent::CaptureComplete)
    );

    // Pressing [5] now succeeds!
    sim.step(1.0 / 60.0, &key5);
    assert_eq!(sim.selected_class, InfantryClass::Jet);
    assert_eq!(sim.world.player().class, InfantryClass::Jet);

    // 5. Exact boundary transition 749 -> 750 fires one-shot AEGIS WARDEN UNLOCKED [6]
    sim.player_score = 749;
    step_idle(&mut sim, 1);
    assert!(!sim.unlocked_infiltrator);

    sim.player_score = 750;
    let (cues_750, _) = sim.step(1.0 / 60.0, &idle);
    assert!(sim.unlocked_infiltrator);
    assert!(
        cues_750
            .iter()
            .any(|c| c.event == SoundEvent::CaptureComplete)
    );
    let snap_u6 = build_snap(&sim);
    assert!(
        snap_u6
            .hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "AEGIS WARDEN UNLOCKED [6]")
    );
    sim.step(1.0 / 60.0, &key6);
    assert_eq!(sim.selected_class, InfantryClass::Aegis);
    assert_eq!(sim.world.player().class, InfantryClass::Aegis);

    // 6. Respawn click gating: locked card rejected, unlocked card selected
    sim.reset_match();
    assert_eq!(sim.player_score, 0);
    assert!(!sim.unlocked_jet && !sim.unlocked_infiltrator);
    assert_eq!(sim.selected_class, InfantryClass::Trooper);

    sim.game_phase = GamePhase::Respawn;
    sim.world.player_mut().alive = false;
    let layout = respawn_layout::RespawnLayout::from_screen(1280.0, 720.0);
    let mut click_jet = InputState {
        window_width: 1280,
        window_height: 720,
        mouse_pos: layout.class_cards[4].center() * layout.scale,
        ..InputState::default()
    };
    click_jet.set_mouse_left(true);
    sim.step(1.0 / 60.0, &click_jet);
    assert_eq!(
        sim.selected_class,
        InfantryClass::Trooper,
        "clicking locked Jet card in Respawn must be rejected"
    );

    sim.player_score = 400;
    sim.step(1.0 / 60.0, &click_jet);
    assert_eq!(
        sim.selected_class,
        InfantryClass::Jet,
        "clicking unlocked Jet card in Respawn must select Jet"
    );
}

#[test]
fn jet_specialist_extended_flight_midair_dash_physics_and_emp_rocket_bonus() {
    let measure_flight_secs = |class: InfantryClass| -> f32 {
        let mut sim = make_sim(42);
        sim.player_score = 800;
        sim.unlocked_jet = true;
        sim.selected_class = class;
        sim.world.player_mut().apply_class(class);
        let p0 = sim.world.command_posts[0].position + Vec3::new(0.0, 0.0, 0.0);
        let gy = sim.world.ground_support_y(p0.x, p0.z);
        sim.world.player_mut().position = Vec3::new(p0.x, gy, p0.z);
        sim.world.player_mut().grounded = true;
        sim.world.player_mut().jet_fuel = 1.0;

        let mut hold_space = key_input(Key::Space);
        sim.step(1.0 / 60.0, &hold_space);
        hold_space.begin_frame(); // keep Space held down

        let mut active_ticks = 0u32;
        for _ in 0..300 {
            sim.step(1.0 / 60.0, &hold_space);
            if sim.world.player().jet_active {
                active_ticks += 1;
            } else if active_ticks > 0 && sim.world.player().jet_fuel <= 0.06 {
                break;
            }
        }
        active_ticks as f32 / 60.0
    };

    // 1. Jet Specialist delivers >= 2.5x sustained flight time over base Trooper
    let base_secs = measure_flight_secs(InfantryClass::Trooper);
    let jet_secs = measure_flight_secs(InfantryClass::Jet);
    assert!(
        jet_secs >= base_secs * 2.5,
        "Jet flight time ({jet_secs:.2}s) must be >= 2.5x base Trooper ({base_secs:.2}s)"
    );

    // 2. Mid-Air Jet-Dash (C) bursts cleanly & respects thin architectural walls via CCD!
    let mut sim = make_sim(42);
    sim.player_score = 800;
    sim.unlocked_jet = true;
    sim.selected_class = InfantryClass::Jet;
    sim.world.player_mut().apply_class(InfantryClass::Jet);
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
        t.respawn_timer = 999.0;
    }
    // Open-air dash along facing forward
    let cp0 = sim.world.command_posts[0].position;
    let gy = sim.world.ground_support_y(cp0.x, cp0.z);
    {
        let p = sim.world.player_mut();
        p.position = Vec3::new(cp0.x, gy + 6.0, cp0.z);
        p.grounded = false;
        p.yaw = 0.0;
        p.velocity = Vec3::ZERO;
        p.jet_fuel = 1.0;
    }
    let fuel_before = sim.world.player().jet_fuel;
    let z_before = sim.world.player().position.z;
    let (cues, _) = press_key(&mut sim, Key::C);
    assert!(cues.iter().any(|c| c.event == SoundEvent::MissileLaunch));
    assert!(sim.world.player().jet_fuel < fuel_before - 0.15);
    assert!(sim.world.player().jet_active);
    // Verify Jet visuals emit dorsal pods + wider exhaust cones while flying/dashing
    let jet_snap = build_snap(&sim);
    assert!(
        jet_snap
            .opaque
            .iter()
            .filter(|i| i.mesh == MeshId::Cylinder)
            .count()
            >= 2,
        "Jet must emit dorsal thruster cylinder pods"
    );
    assert!(
        jet_snap
            .additive
            .iter()
            .filter(|i| i.mesh == MeshId::Cone)
            .count()
            >= 2,
        "Jet must emit twin inverted Cone exhaust plumes"
    );
    step_idle(&mut sim, 16);
    assert!(
        z_before - sim.world.player().position.z > 4.0,
        "mid-air Jet-Dash must propel forward cleanly"
    );

    // Physics wall test: dash straight into a thin ArchBox SolidWall -> must NOT tunnel through!
    let (b, wall) = sim
        .world
        .arch
        .buildings
        .iter()
        .find_map(|b| {
            let s = b.box_start as usize;
            let e = s + b.box_len as usize;
            sim.world.arch.boxes[s..e]
                .iter()
                .find(|bx| {
                    bx.kind == crate::world::ArchBoxKind::SolidWall
                        && bx.min.y <= 0.1
                        && bx.max.y >= 4.0
                        && (bx.max.x - bx.min.x) <= 1.2
                        && (bx.max.z - bx.min.z) >= 2.0
                })
                .map(|w| (b.clone(), *w))
        })
        .expect("expected thin architectural wall");
    let mid_z = 0.5 * (wall.min.z + wall.max.z);
    let wall_mid_x = 0.5 * (wall.min.x + wall.max.x);
    let start_side = if wall_mid_x > 0.0 { 1.0f32 } else { -1.0 };
    let start_lx = if start_side > 0.0 {
        wall.max.x + 1.35
    } else {
        wall.min.x - 1.35
    };
    let start_pos = b.origin + b.rot.mul_vec3(Vec3::new(start_lx, 1.4, mid_z));
    let into_wall = b
        .rot
        .mul_vec3(Vec3::new(-start_side, 0.0, 0.0))
        .normalize_or_zero();
    let dash_yaw = (-into_wall.x).atan2(-into_wall.z);
    {
        let p = sim.world.player_mut();
        p.position = start_pos;
        p.grounded = false;
        p.dodge_timer = 0.0;
        p.velocity = Vec3::ZERO;
        p.yaw = dash_yaw;
        p.jet_fuel = 1.0;
    }
    sim.stamina = 1.0;
    press_key(&mut sim, Key::C);
    step_idle(&mut sim, 18);
    let local_after = b.inv_rot.mul_vec3(sim.world.player().position - b.origin);
    let stayed_outside = if start_side > 0.0 {
        local_after.x >= wall.max.x + 0.45
    } else {
        local_after.x <= wall.min.x - 0.45
    };
    assert!(
        stayed_outside,
        "mid-air Jet-Dash must NEVER tunnel through a solid wall (local.x={:.2}, wall=[{:.2}..{:.2}])",
        local_after.x, wall.min.x, wall.max.x
    );

    // 3. EMP Micro-Rocket 1.5x bonus vs shields, Hover Tanks, and Starfighters
    let emp = make_proj(
        Vec3::ZERO,
        Vec3::new(0.0, 0.0, -235.0),
        Faction::Vanguard,
        ProjectileKind::EmpRocket,
        true,
        125.0,
        8.5,
        3.0,
    );
    assert!((emp.shield_multiplier() - 1.5).abs() < 1e-5);
    assert!((emp.armor_multiplier_tank() - 1.5).abs() < 1e-5);
    assert!((emp.armor_multiplier_ship() - 1.5).abs() < 1e-5);

    // Shielded infantry takes 1.5x damage against shields (100 dmg * 1.5 = 150 shield drained)
    let mut shielded = Trooper::new(
        99,
        false,
        Faction::Dominion,
        InfantryClass::Heavy,
        Vec3::ZERO,
    );
    shielded.shield = 200.0;
    shielded.max_shield = 200.0;
    shielded.health = 100.0;
    shielded.take_damage_with_shield_mul(100.0, emp.shield_multiplier());
    assert!(
        (shielded.shield - 50.0).abs() < 1e-3 && (shielded.health - 100.0).abs() < 1e-3,
        "EMP 1.5x shield bonus must drain 150 shield from 100 base dmg, got sh={} hp={}",
        shielded.shield,
        shielded.health
    );
}

#[test]
fn infiltrator_cloak_evasion_ambush_saboteur_and_additive_shimmer_rendering() {
    let mut sim = make_sim(42);
    sim.player_score = 800;
    sim.unlocked_jet = true;
    sim.unlocked_infiltrator = true;
    sim.selected_class = InfantryClass::Infiltrator;
    sim.world
        .player_mut()
        .apply_class(InfantryClass::Infiltrator);

    quiet_ai(&mut sim);
    disable_tanks(&mut sim);

    let base = sim.world.command_posts[0].position;
    let gy = sim.world.ground_support_y(base.x, base.z);
    place_player(&mut sim, Vec3::new(base.x, gy, base.z), 0.0, 0.0);

    // 1. Activate Optical Camo via Q -> cloak_timer == 6.0 & shimmering additive render (no shadow)
    press_key(&mut sim, Key::Q);
    assert!(sim.world.player().cloak_timer > 5.8);

    let is_trooper_mesh = |m: MeshId| {
        matches!(
            m,
            MeshId::TrooperBody | MeshId::TrooperHead | MeshId::TrooperLimb | MeshId::TrooperRifle
        )
    };
    let snap_cloaked = build_snap(&sim);
    assert!(snap_cloaked.hud.cloak_frac > 0.95);
    assert_eq!(
        snap_cloaked
            .opaque
            .iter()
            .filter(|i| is_trooper_mesh(i.mesh))
            .count(),
        0
    );
    let additive_trooper_parts: Vec<&RenderInstance> = snap_cloaked
        .additive
        .iter()
        .filter(|i| is_trooper_mesh(i.mesh))
        .collect();
    assert_eq!(additive_trooper_parts.len(), 7);
    for inst in &additive_trooper_parts {
        assert!(!inst.cast_shadow && (0.13..=0.23).contains(&inst.color[3]));
    }

    // 2. AI infantry & Hover Tank ignore cloaked player at > 8m, but reveal at <= 8m
    let foe_idx = 15usize;
    let far_pos = Vec3::new(
        base.x,
        sim.world.ground_support_y(base.x, base.z - 22.0),
        base.z - 22.0,
    );
    {
        let e = &mut sim.world.troopers[foe_idx];
        e.alive = true;
        e.faction = Faction::Dominion;
        e.apply_class(InfantryClass::Trooper);
        e.position = far_pos;
        e.yaw = PI;
        e.fire_cooldown = 0.0;
        e.burst_pause = 0.0;
    }
    let tank_idx = sim
        .world
        .hover_tanks
        .iter()
        .position(|k| k.faction == Faction::Dominion && k.pilot == PilotKind::Ai)
        .expect("AI Dominion tank");
    {
        let k = &mut sim.world.hover_tanks[tank_idx];
        k.alive = true;
        k.position = Vec3::new(base.x + 28.0, gy + 1.45, base.z - 12.0);
        k.fire_cooldown = 0.0;
    }
    sim.world.projectiles.clear();
    for _ in 0..10 {
        sim.world.player_mut().cloak_timer = 5.0;
        step_idle(&mut sim, 1);
    }
    assert!(
        sim.world.projectiles.is_empty(),
        "enemy AI infantry & tank must ignore cloaked player at > 8m, fired {:?}",
        sim.world.projectiles.len()
    );

    // Cloaked enemy trooper > 8m is omitted from player IFF and radar blips
    sim.world.troopers[foe_idx].cloak_timer = 5.0;
    let snap_hidden_foe = build_snap(&sim);
    assert!(
        !snap_hidden_foe
            .hud
            .radar_blips
            .iter()
            .any(|b| b.kind == RadarBlipKind::Infantry && b.faction == Faction::Dominion),
        "cloaked enemy beyond 8m must be omitted from radar"
    );
    assert!(
        !snap_hidden_foe
            .hud
            .iff_markers
            .iter()
            .any(|m| m.faction == Faction::Dominion && !m.is_vehicle),
        "cloaked enemy beyond 8m must be omitted from IFF"
    );
    sim.world.troopers[foe_idx].cloak_timer = 0.0;

    // Move enemy infantry within <= 8m (5.5m) on a clear LOS radial -> detects and fires at cloaked player!
    let player_eye = Vec3::new(base.x, gy + 1.4, base.z);
    let (close_pos, foe_yaw) = (0..16)
        .find_map(|k| {
            let a = (k as f32) * (TAU / 16.0);
            let cx = base.x + a.sin() * 5.5;
            let cz = base.z + a.cos() * 5.5;
            let cy = sim.world.ground_support_y(cx, cz);
            let cand = Vec3::new(cx, cy, cz);
            let eye = Vec3::new(cx, cy + 1.4, cz);
            if !crate::physics::overlaps_any_solid_capsule(&sim.world, cand, 1.85, 0.6, None, None)
                && sim.world.has_line_of_sight(eye, player_eye)
            {
                let to_player = (Vec3::new(base.x, gy, base.z) - cand).normalize_or_zero();
                Some((cand, (-to_player.x).atan2(-to_player.z)))
            } else {
                None
            }
        })
        .unwrap_or_else(|| {
            (
                Vec3::new(
                    base.x,
                    sim.world.ground_support_y(base.x, base.z - 5.5),
                    base.z - 5.5,
                ),
                PI,
            )
        });
    sim.world.troopers[foe_idx].position = close_pos;
    sim.world.troopers[foe_idx].yaw = foe_yaw;
    sim.world.troopers[foe_idx].fire_cooldown = 0.0;
    sim.world.hover_tanks[tank_idx].alive = false;
    let mut detected_shot = false;
    for _ in 0..20 {
        sim.world.player_mut().cloak_timer = 5.0;
        step_idle(&mut sim, 1);
        if !sim.world.projectiles.is_empty() {
            detected_shot = true;
            break;
        }
    }
    assert!(
        detected_shot,
        "enemy AI must reveal and fire on cloaked Infiltrator at dist <= 8m"
    );

    // 3. Firing while cloaked breaks cloak & grants 1.35x ambush multiplier on opening shot
    sim.world.troopers[foe_idx].alive = false;
    sim.world.projectiles.clear();
    sim.world.player_mut().cloak_timer = 4.0;
    sim.world.player_mut().fire_cooldown = 0.0;
    let fire_in = key_input(Key::F);
    sim.step(1.0 / 60.0, &fire_in);
    assert_eq!(
        sim.world.player().cloak_timer,
        0.0,
        "firing must immediately break Optical Camo"
    );
    let ambush_dmg = sim
        .world
        .projectiles
        .iter()
        .find(|p| p.is_suppressed())
        .expect("expected Suppressed SMG shot")
        .damage;
    assert!(
        (ambush_dmg - 21.0 * 1.35).abs() < 1e-3,
        "opening ambush shot must deal 1.35x (28.35), got {ambush_dmg}"
    );

    // Follow-up uncloaked shot deals normal 21.0 dmg
    sim.world.projectiles.clear();
    sim.world.player_mut().fire_cooldown = 0.0;
    sim.step(1.0 / 60.0, &fire_in);
    let normal_dmg = sim
        .world
        .projectiles
        .iter()
        .find(|p| p.is_suppressed())
        .expect("expected follow-up Suppressed SMG shot")
        .damage;
    assert!((normal_dmg - 21.0).abs() < 1e-3);

    // 4. Taking damage breaks cloak immediately
    sim.world.player_mut().cloak_timer = 4.0;
    sim.world.player_mut().spawn_invuln_timer = 0.0;
    sim.world.player_mut().take_damage(5.0);
    assert_eq!(sim.world.player().cloak_timer, 0.0);

    // 5. Saboteur passive: 1.5x hijack range on parked enemy ship (28m) & tank (18m),
    //    and boarding breaks cloak
    let enemy_ship_idx = sim
        .world
        .starfighters
        .iter()
        .position(|s| s.pilot == PilotKind::Parked && s.faction == Faction::Dominion)
        .expect("parked enemy ship");
    let ship_pos = sim.world.starfighters[enemy_ship_idx].position;
    let p_pos_28m = ship_pos + Vec3::new(28.0, 0.0, 0.0);
    sim.world.player_mut().class = InfantryClass::Trooper;
    assert!(
        sim.world
            .find_boarding_candidate(p_pos_28m, -Vec3::X, Faction::Vanguard)
            .is_none(),
        "Trooper must NOT hijack parked enemy ship at 28m (> 22m)"
    );
    sim.world.player_mut().class = InfantryClass::Infiltrator;
    let cand_ship = sim
        .world
        .find_boarding_candidate(p_pos_28m, -Vec3::X, Faction::Vanguard)
        .expect("Infiltrator must hijack parked enemy ship at 28m (<= 33m)");
    assert_eq!(cand_ship.kind, BoardingKind::HijackEnemy);

    let enemy_tank_idx = sim
        .world
        .hover_tanks
        .iter()
        .position(|k| k.pilot == PilotKind::Parked && k.faction == Faction::Dominion)
        .expect("parked enemy tank");
    sim.world.hover_tanks[enemy_tank_idx].alive = true;
    let tank_pos = sim.world.hover_tanks[enemy_tank_idx].position;
    let p_pos_18m = tank_pos + Vec3::new(18.0, 0.0, 0.0);
    sim.world.player_mut().class = InfantryClass::Trooper;
    assert!(
        sim.world
            .find_tank_boarding_candidate(p_pos_18m, Faction::Vanguard)
            .is_none(),
        "Trooper must NOT hijack parked enemy tank at 18m (> 14m)"
    );
    sim.world.player_mut().class = InfantryClass::Infiltrator;
    let cand_tank = sim
        .world
        .find_tank_boarding_candidate(p_pos_18m, Faction::Vanguard)
        .expect("Infiltrator must hijack parked enemy tank at 18m (<= 21m)");
    assert_eq!(cand_tank.kind, BoardingKind::HijackEnemy);

    // Boarding breaks cloak immediately
    sim.world.player_mut().cloak_timer = 5.0;
    let mut sfx = Vec::new();
    assert!(try_board_hover_tank(&mut sim.world, cand_tank, &mut sfx));
    assert_eq!(
        sim.world.player().cloak_timer,
        0.0,
        "boarding a vehicle must immediately end Optical Camo"
    );

    // 6. Saboteur passive: +35% weapon damage vs Hover Tanks & Capital Cruiser Subsystems
    let sb = make_proj(
        Vec3::ZERO,
        Vec3::new(0.0, 0.0, -290.0),
        Faction::Vanguard,
        ProjectileKind::SuppressedBolt,
        true,
        21.0,
        0.0,
        1.5,
    );
    assert!((sb.headshot_multiplier() - 1.5).abs() < 1e-5);
    assert!((sb.armor_multiplier_tank() - 1.35).abs() < 1e-5);
    assert!((sb.subsystem_multiplier() - 1.35).abs() < 1e-5);
}

#[test]
fn ai_symmetric_mid_match_escalation_fields_capped_bonus_classes() {
    let mut sim = make_sim(42);

    // Initial AI roster uses strictly the 4 base classes
    let initial_bonus = sim
        .world
        .troopers
        .iter()
        .skip(1)
        .filter(|t| matches!(t.class, InfantryClass::Jet | InfantryClass::Infiltrator))
        .count();
    assert_eq!(
        initial_bonus, 0,
        "initial AI roster must contain only the 4 base classes"
    );

    // Drop both sides below 115 tickets and cycle AI respawns -> each side fields 1..=2 bonus units
    // (Vanguard: Jet + Aegis Warden, Dominion: Jet + Shadow Infiltrator).
    sim.vanguard_tickets = 100;
    sim.dominion_tickets = 100;
    for _ in 0..6 {
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 0.0;
        }
        step_idle(&mut sim, 1);
    }
    let van_bonus = sim
        .world
        .troopers
        .iter()
        .skip(1)
        .filter(|t| {
            t.faction == Faction::Vanguard
                && matches!(t.class, InfantryClass::Jet | InfantryClass::Aegis)
        })
        .count();
    let dom_bonus = sim
        .world
        .troopers
        .iter()
        .skip(1)
        .filter(|t| {
            t.faction == Faction::Dominion
                && matches!(t.class, InfantryClass::Jet | InfantryClass::Infiltrator)
        })
        .count();
    assert!(
        (1..=crate::world::MAX_BONUS_AI_PER_SIDE).contains(&van_bonus)
            && (1..=crate::world::MAX_BONUS_AI_PER_SIDE).contains(&dom_bonus),
        "escalated AI must field 1..={} bonus classes per side, got van={van_bonus} dom={dom_bonus}",
        crate::world::MAX_BONUS_AI_PER_SIDE
    );
}

#[test]
fn prd033_multi_dimensional_weapons_mechanics_and_mk3_perks_work() {
    let mut sim = make_sim(42);
    sim.player_score = 800;
    sim.unlocked_jet = true;
    sim.unlocked_infiltrator = true;
    // Neutralize ambient AI so ballistic assertions are deterministic
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
        t.respawn_timer = 999.0;
    }

    // 1. Heavy Rotary Chaingun: 0.42s spool-up + WeaponSpool cue + 0.75x slow
    sim.try_select_class(InfantryClass::Heavy, true);
    sim.set_class_weapon(InfantryClass::Heavy, WeaponVariant::PrimaryA);
    sim.world.projectiles.clear();
    let fire_hold = key_input(Key::F);
    let mut saw_spool_cue = false;
    for _ in 0..18 {
        let (cues, _) = sim.step(1.0 / 60.0, &fire_hold);
        if cues.iter().any(|c| c.event == SoundEvent::WeaponSpool) {
            saw_spool_cue = true;
        }
    }
    assert!(saw_spool_cue, "Rotary Chaingun must emit WeaponSpool cue");
    assert!(
        !sim.world.projectiles.iter().any(|p| p.owner_is_player),
        "Rotary Chaingun must NOT fire before 0.42s spool completes"
    );
    let snap_spool = build_snap(&sim);
    assert!(snap_spool.hud.weapon_charge_is_spool && snap_spool.hud.weapon_charge > 0.5);
    step_n(&mut sim, 15, &fire_hold);
    assert!(
        sim.world.projectiles.iter().any(|p| p.owner_is_player),
        "Rotary Chaingun must fire rapid stream after spool completes"
    );

    // 2. Heavy Plasma Mortar: gravity arc (16 m/s^2) + single bounce + splash (4.5m -> 5.8m MK III)
    sim.set_class_weapon(InfantryClass::Heavy, WeaponVariant::PrimaryB);
    sim.world.player_mut().fire_cooldown = 0.0;
    sim.world.player_mut().weapon_heat = 0.0;
    sim.world.projectiles.clear();
    let fire_tap = key_input(Key::F);
    sim.step(1.0 / 60.0, &fire_tap);
    let mortar = sim
        .world
        .projectiles
        .iter()
        .find(|p| p.is_arc_mortar())
        .expect("Plasma Mortar must spawn arcing mortar shell");
    assert!((mortar.gravity() - 16.0).abs() < 1e-3);
    assert!((mortar.splash_radius - 4.5).abs() < 1e-3);
    // Bounce test off ground
    let ppos = sim.world.player().position;
    let gy = sim.world.map.terrain_height(ppos.x, ppos.z);
    sim.world.projectiles.clear();
    sim.world.spawn_projectile(Projectile {
        max_ttl: 3.4,
        ..make_proj(
            Vec3::new(ppos.x, gy + 0.4, ppos.z),
            Vec3::new(18.0, -30.0, 0.0),
            Faction::Vanguard,
            weapon_shot(3, 0, 1, 0, 0),
            true,
            68.0,
            4.5,
            2.0,
        )
    });
    step_idle(&mut sim, 1);
    let bounced = sim
        .world
        .projectiles
        .iter()
        .find(|p| p.is_arc_mortar())
        .expect("Plasma Mortar must survive first ground/wall bounce");
    assert!(
        bounced.velocity.y > 0.0,
        "bounced mortar must rebound upward"
    );
    assert!(matches!(
        bounced.kind,
        ProjectileKind::WeaponShot {
            bounces_left: 0,
            ..
        }
    ));

    // 3. Marksman Charge Rail Rifle: ADS charge 0->1.0s + 3-enemy corridor pierce
    sim.try_select_class(InfantryClass::Marksman, true);
    sim.set_class_weapon(InfantryClass::Marksman, WeaponVariant::PrimaryA);
    let ads_in = key_input(Key::Z);
    step_n(&mut sim, 64, &ads_in);
    assert!(
        sim.world.player().charge_frac >= 0.99,
        "holding ADS 1.0s must charge Rail Rifle to 100%"
    );
    // Place 3 aligned Dominion troopers in front of a charged Rail Beam
    let base = Vec3::new(ppos.x, gy, ppos.z);
    for k in 0..3usize {
        let t = &mut sim.world.troopers[1 + k];
        t.alive = true;
        t.faction = Faction::Dominion;
        t.apply_class(InfantryClass::Marksman);
        t.spawn_invuln_timer = 0.0;
        t.shield = 0.0;
        t.health = 50.0;
        t.position = base + Vec3::new(0.0, 0.0, -4.0 - (k as f32) * 2.5);
        t.velocity = Vec3::ZERO;
    }
    sim.world.projectiles.clear();
    sim.world.spawn_projectile(Projectile {
        max_ttl: 2.4,
        ..make_proj(
            base + Vec3::new(0.0, 1.05, -1.0),
            Vec3::new(0.0, 0.0, -680.0),
            Faction::Vanguard,
            weapon_shot(4, 2, 0, 3, weapons::FLAG_CHARGED),
            true,
            110.0,
            0.0,
            2.0,
        )
    });
    step_idle(&mut sim, 1);
    assert!(
        !sim.world.troopers[1].alive
            && !sim.world.troopers[2].alive
            && !sim.world.troopers[3].alive,
        "Charged Rail Beam must pierce through all 3 aligned enemies in one corridor!"
    );

    // 4. Engineer Arc Scattergun MK III: 7 pellets + ScatterFire cue + Ricochet Flechettes
    sim.class_mastery[InfantryClass::Engineer as usize] = AwardTier::MK3_THRESHOLD;
    sim.try_select_class(InfantryClass::Engineer, true);
    sim.set_class_weapon(InfantryClass::Engineer, WeaponVariant::PrimaryA);
    sim.world.projectiles.clear();
    let (sc_cues, _) = sim.step(1.0 / 60.0, &fire_tap);
    assert!(
        sc_cues.iter().any(|c| c.event == SoundEvent::ScatterFire),
        "Arc Scattergun must emit ScatterFire synth cue"
    );
    let mk3_pellets: Vec<&Projectile> = sim
        .world
        .projectiles
        .iter()
        .filter(|p| {
            matches!(
                p.kind,
                ProjectileKind::WeaponShot {
                    weapon_id: 6,
                    tier: 2,
                    bounces_left: 1,
                    ..
                }
            )
        })
        .collect();
    assert_eq!(
        mk3_pellets.len(),
        7,
        "MK III Arc Scattergun must emit 7 ricochet-capable flechettes"
    );

    // 5. Ion Disruptor SMG MK III: +45% shield damage + 2.5s EMP shield-regen stall
    let emp_t = &mut sim.world.troopers[4];
    emp_t.alive = true;
    emp_t.faction = Faction::Dominion;
    emp_t.apply_class(InfantryClass::Heavy);
    emp_t.riot_shield_hp = 0.0; // lowered to verify raw Ion Disruptor shield drain & EMP stall
    emp_t.riot_shield_regen_delay = 10.0;
    emp_t.spawn_invuln_timer = 0.0;
    emp_t.position = base + Vec3::new(0.0, 0.0, -5.0);
    emp_t.shield = 65.0;
    emp_t.shield_regen_delay = 0.0;
    sim.world.projectiles.clear();
    spawn_proj(
        &mut sim.world,
        base + Vec3::new(0.0, 1.05, -2.0),
        Vec3::new(0.0, 0.0, -265.0),
        Faction::Vanguard,
        weapon_shot(7, 2, 0, 0, 0),
        true,
        20.0,
        0.0,
        1.5,
    );
    step_idle(&mut sim, 1);
    assert!(
        (sim.world.troopers[4].shield - (65.0 - 20.0 * 1.45)).abs() < 1e-2,
        "Ion Disruptor SMG must deal +45% vs shields (sh={})",
        sim.world.troopers[4].shield
    );
    assert!(
        sim.world.troopers[4].shield_regen_delay >= 5.5,
        "MK III Ion Disruptor SMG must stall shield regen by +2.5s (delay={})",
        sim.world.troopers[4].shield_regen_delay
    );
    sim.world.troopers[4].alive = false;
    sim.world.troopers[4].respawn_timer = 999.0;

    // 6. MK III Kill Perks: Breacher Rapid Vent (-35% heat), Jet Aerial Surge (+35% jet_fuel),
    //    Infiltrator Phantom Reset (-50% cloak CD), Disruptor Pistol Ambush HS Shield Bypass
    let spawn_kill_shot = |sim: &mut Simulation, wid: u8, flags: u8, head: bool| {
        let tx = base.x;
        let tz = base.z - 5.0;
        let ty = sim.world.ground_support_y(tx, tz);
        let tpos = Vec3::new(tx, ty, tz);
        {
            let t = &mut sim.world.troopers[5];
            t.alive = true;
            t.faction = Faction::Dominion;
            t.apply_class(InfantryClass::Trooper);
            t.spawn_invuln_timer = 0.0;
            t.position = tpos;
            t.velocity = Vec3::ZERO;
            t.shield = if head { 40.0 } else { 0.0 };
            t.health = if head { 60.0 } else { 15.0 };
        }
        let y_off = if head { 1.62 } else { 1.05 };
        sim.world.projectiles.clear();
        spawn_proj(
            &mut sim.world,
            tpos + Vec3::new(0.0, y_off, 1.5),
            Vec3::new(0.0, 0.0, -340.0),
            Faction::Vanguard,
            ProjectileKind::WeaponShot {
                weapon_id: wid,
                tier: 2,
                bounces_left: 0,
                pierce_left: 0,
                flags,
                last_hit_id: u8::MAX,
            },
            true,
            50.0,
            0.0,
            1.5,
        );
        step_idle(sim, 1);
    };

    // 6a. Breacher Carbine MK III: vents 35% weapon heat on kill
    sim.world.player_mut().weapon_heat = 0.70;
    spawn_kill_shot(&mut sim, 1, weapons::FLAG_MK3_RAPID_VENT, false);
    assert!(
        sim.world.player().weapon_heat <= 0.36,
        "MK III Breacher kill must vent 35% weapon heat (got {})",
        sim.world.player().weapon_heat
    );

    // 6b. Jet Twin Pulse Blasters MK III: restores +35% jet_fuel on kill
    sim.try_select_class(InfantryClass::Jet, true);
    sim.world.player_mut().jet_fuel = 0.25;
    spawn_kill_shot(&mut sim, 8, weapons::FLAG_MK3_AERIAL_SURGE, false);
    assert!(
        sim.world.player().jet_fuel >= 0.59,
        "MK III Jet Twin Pulse kill must restore +35% jet_fuel (got {})",
        sim.world.player().jet_fuel
    );

    // 6c. Infiltrator Suppressed SMG MK III: ambush kill refunds 50% cloak CD & stays stealthy
    sim.try_select_class(InfantryClass::Infiltrator, true);
    sim.world.player_mut().last_loud_fire_timer = 0.0;
    sim.world.player_mut().fire_cooldown = 0.0;
    sim.step(1.0 / 60.0, &fire_tap);
    assert_eq!(
        sim.world.player().last_loud_fire_timer,
        0.0,
        "Suppressed SMG must NOT trigger loud gunfire alert timer"
    );
    sim.world.player_mut().secondary_cooldown = 8.0;
    spawn_kill_shot(
        &mut sim,
        10,
        weapons::FLAG_AMBUSH | weapons::FLAG_MK3_PHANTOM_RESET,
        false,
    );
    assert!(
        sim.world.player().secondary_cooldown <= 4.1,
        "MK III Suppressed SMG ambush kill must refund 50% cloak CD (got {})",
        sim.world.player().secondary_cooldown
    );

    // 6d. Disruptor Pistol MK III: ambush headshot bypasses personal shield directly to HP
    spawn_kill_shot(
        &mut sim,
        11,
        weapons::FLAG_AMBUSH | weapons::FLAG_SHIELD_BYPASS_HS,
        true,
    );
    assert!(
        !sim.world.troopers[5].alive && (sim.world.troopers[5].shield - 40.0).abs() < 1e-3,
        "MK III Disruptor Pistol ambush headshot must bypass shield directly to HP (alive={}, sh={})",
        sim.world.troopers[5].alive,
        sim.world.troopers[5].shield
    );
}

#[test]
fn prd033_mastery_upgrade_progression_redeploy_toggle_and_ai_variety_work() {
    let mut sim = make_sim(42);

    // AI troopers spawn with a mix of Primary A and Primary B variants
    let has_ai_a = sim
        .world
        .troopers
        .iter()
        .skip(1)
        .any(|t| t.weapon_variant == WeaponVariant::PrimaryA);
    let has_ai_b = sim
        .world
        .troopers
        .iter()
        .skip(1)
        .any(|t| t.weapon_variant == WeaponVariant::PrimaryB);
    assert!(
        has_ai_a && has_ai_b,
        "AI must field both Primary A and Primary B"
    );

    // Mastery progression: 249 -> 250 (MK II) and 599 -> 600 (MK III) emit one-shot golden alerts
    sim.try_select_class(InfantryClass::Heavy, true);
    sim.set_class_weapon(InfantryClass::Heavy, WeaponVariant::PrimaryA);
    sim.class_mastery[InfantryClass::Heavy as usize] = 249;
    sim.player_score = 249;
    let mut sounds = Vec::new();
    sim.player_score = 250;
    sim.sync_class_mastery(249, &mut sounds);
    assert_eq!(sim.active_weapon_tier(InfantryClass::Heavy), AwardTier::Mk2);
    assert_eq!(
        sim.upgrade_alert_text,
        "WEAPON UPGRADED // MK II ROTARY CHAINGUN"
    );
    assert!(
        sounds
            .iter()
            .any(|c| c.event == SoundEvent::CaptureComplete && c.pitch_mul > 1.2),
        "crossing MK II must emit celebratory chime"
    );

    sounds.clear();
    sim.class_mastery[InfantryClass::Heavy as usize] = 599;
    sim.player_score = 600;
    sim.sync_class_mastery(599, &mut sounds);
    assert_eq!(sim.active_weapon_tier(InfantryClass::Heavy), AwardTier::Mk3);
    assert_eq!(
        sim.upgrade_alert_text,
        "ELITE AWARD // MK III ROTARY CHAINGUN"
    );
    let snap = build_snap(&sim);
    assert!(snap.hud.combat_alerts.iter().any(|a| {
        a.severity == AlertSeverity::Award && a.text == "ELITE AWARD // MK III ROTARY CHAINGUN"
    }));

    // Mastery persists across death & respawn
    sim.game_phase = GamePhase::Respawn;
    sim.world.player_mut().alive = false;
    sim.world.player_mut().respawn_timer = 0.0;

    // Redeployment [R] hotkey and click hit-testing toggle Primary A/B cleanly
    let press_r = key_input(Key::R);
    sim.step(1.0 / 60.0, &press_r);
    assert_eq!(
        sim.active_weapon_variant(InfantryClass::Heavy),
        WeaponVariant::PrimaryB
    );

    let layout = respawn_layout::RespawnLayout::from_screen(1920.0, 1080.0);
    click_px_at(
        &mut sim,
        1920,
        1080,
        layout.weapon_btn_a.center() * layout.scale,
    );
    assert_eq!(
        sim.active_weapon_variant(InfantryClass::Heavy),
        WeaponVariant::PrimaryA
    );

    sim.respawn_player();
    assert_eq!(sim.active_weapon_tier(InfantryClass::Heavy), AwardTier::Mk3);
    assert_eq!(sim.world.player().weapon_variant, WeaponVariant::PrimaryA);

    // Live [R] swap at friendly Command Post when weapon heat is cool
    let cp0 = sim.world.command_posts[0].position;
    sim.world.command_posts[0].owner = Faction::Vanguard;
    sim.world.player_mut().position = cp0;
    sim.world.player_mut().weapon_heat = 0.0;
    sim.step(1.0 / 60.0, &press_r);
    assert_eq!(
        sim.active_weapon_variant(InfantryClass::Heavy),
        WeaponVariant::PrimaryB
    );

    // Rematch resets mastery cleanly to MK I
    sim.reset_match();
    assert_eq!(sim.class_mastery, [0; 6]);
    assert_eq!(sim.active_weapon_tier(InfantryClass::Heavy), AwardTier::Mk1);
}

#[test]
fn prd039_ai_aegis_deploys_dome_on_contested_cp_and_captures_showcase() {
    use crate::terrain_math::{BuildingDensity, MapOverrides};
    let out_dir = std::env::var("ORBITAL_CAPTURE_DIR").ok();

    // 1. Verify AI Aegis Warden deploys a Dome Shield on a contested Command Post
    let mut sim = make_sim_ovr(
        42,
        MapOverrides {
            building_density: Some(BuildingDensity::Indoor),
            ..MapOverrides::default()
        },
    );
    let cp_idx = sim.world.map.center_cp_idx();
    let cp_pos = sim.world.command_posts[cp_idx].position;
    sim.world.command_posts[cp_idx].contested = true;
    sim.world.dome_shields.clear();
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
        t.respawn_timer = 999.0;
    }
    {
        let ai_t = &mut sim.world.troopers[1];
        ai_t.faction = Faction::Vanguard;
        ai_t.apply_class(InfantryClass::Aegis);
        ai_t.alive = true;
        ai_t.grounded = true;
        ai_t.position = cp_pos + Vec3::new(1.5, 0.0, 0.0);
        ai_t.secondary_cooldown = 0.0;
    }
    step_idle(&mut sim, 1);
    assert!(
        !sim.world.dome_shields.is_empty(),
        "AI Aegis Warden must deploy a Dome Shield when contesting a Command Post"
    );
    assert!(sim.world.troopers[1].secondary_cooldown > 0.0);

    // 2. Verify hotkey [6] maps to Aegis Warden for Vanguard & Infiltrator for Dominion
    sim.player_score = 800;
    sim.unlocked_jet = true;
    sim.unlocked_infiltrator = true;
    let k6 = key_input(Key::Num6);
    sim.step(1.0 / 60.0, &k6);
    assert_eq!(sim.selected_class, InfantryClass::Aegis);
    assert_eq!(sim.world.player().class, InfantryClass::Aegis);
    assert_eq!(
        sim.world.player().riot_shield_max_hp,
        shields::RIOT_SHIELD_HP_AEGIS
    );
    assert_eq!(
        read_class_hotkey(&k6, Faction::Dominion),
        Some(InfantryClass::Infiltrator)
    );
    assert_eq!(
        read_class_hotkey(&k6, Faction::Vanguard),
        Some(InfantryClass::Aegis)
    );

    if out_dir.is_none() {
        return;
    }

    // --- Shot 1: riot_shield_breach.png (Indoor corridor breach!) ---
    {
        let mut s1 = make_sim_ovr(
            42,
            MapOverrides {
                building_density: Some(BuildingDensity::Indoor),
                ..MapOverrides::default()
            },
        );
        s1.player_score = 820;
        s1.unlocked_jet = true;
        s1.unlocked_infiltrator = true;
        s1.selected_class = InfantryClass::Aegis;
        s1.world.dome_shields.clear();
        for t in s1.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        let c_idx = s1.world.map.center_cp_idx();
        let atrium = s1.world.command_posts[c_idx].position;
        let floor_y = atrium.y;
        // Frame cleanly down an unobstructed side lane beside the central CP beacon
        let lane_x = atrium.x + 8.5;
        let p_pos = Vec3::new(lane_x, floor_y, atrium.z + 5.2);
        {
            let p = s1.world.player_mut();
            p.alive = true;
            p.faction = Faction::Vanguard;
            p.apply_class(InfantryClass::Aegis);
            p.position = p_pos;
            p.yaw = 0.0; // faces -Z toward Dominion Heavy
            p.legs_yaw = 0.0;
            p.pitch = 0.0;
            p.aiming = true;
            p.riot_shield_hp = 192.0;
            p.riot_shield_flash = 0.72;
        }
        let e_pos = Vec3::new(lane_x, floor_y, atrium.z - 2.6);
        {
            let e = &mut s1.world.troopers[1];
            e.alive = true;
            e.faction = Faction::Dominion;
            e.apply_class(InfantryClass::Heavy);
            e.position = e_pos;
            e.yaw = PI; // faces +Z toward player
            e.legs_yaw = PI;
            e.pitch = 0.0;
            e.aiming = true;
            e.riot_shield_hp = 152.0;
            e.riot_shield_flash = 0.45;
        }
        // Incoming red blaster bolts & shield spark impact right in front of the Vanguard shield
        for k in 0..3 {
            let z = atrium.z - 0.6 + (k as f32) * 1.9;
            s1.world.projectiles.push(Projectile {
                origin: e_pos + Vec3::new(0.0, 1.22, 0.0),
                scale: Vec3::new(0.55, 0.55, 1.65),
                ..make_proj(
                    Vec3::new(lane_x + (k as f32 - 1.0) * 0.22, floor_y + 1.22, z),
                    Vec3::new(0.0, 0.0, 240.0),
                    Faction::Dominion,
                    ProjectileKind::InfantryBlaster,
                    false,
                    20.0,
                    0.0,
                    1.0,
                )
            });
        }
        s1.world.spawn_explosion(
            p_pos + Vec3::new(-0.14, 1.20, -0.68),
            0.85,
            [0.48, 0.94, 1.0, 1.0],
            0.28,
        );
        let tel = TelemetrySnapshot {
            fps: 120.0,
            frame_ms: 8.3,
            altitude_m: floor_y,
            regime: AltitudeRegime::Ground,
            player_pos: p_pos,
            ..TelemetrySnapshot::default()
        };
        let cam_ov = cam_ov(
            p_pos + Vec3::new(3.6, 1.95, 1.8),
            Vec3::new(lane_x, floor_y + 1.15, atrium.z + 1.1),
            62.0,
        );
        let snap = s1.build_snapshot_with_override(&tel, 16.0 / 9.0, Some(&cam_ov));
        render_same_map_if_env(
            "ORBITAL_CAPTURE_DIR",
            &s1,
            &[("riot_shield_breach.png", &snap)],
        );
    }

    // --- Shot 2: dome_shield_cp.png (Outdoor Command Post dome firefight!) ---
    {
        let mut s2 = make_sim(42);
        s2.player_score = 820;
        s2.unlocked_jet = true;
        s2.unlocked_infiltrator = true;
        s2.selected_class = InfantryClass::Aegis;
        let c_idx = s2.world.map.center_cp_idx();
        let cp_pos = s2.world.command_posts[c_idx].position;
        let dome_x = cp_pos.x + 8.5;
        let dome_z = cp_pos.z + 4.5;
        let gy = s2.world.map.terrain_height(dome_x, dome_z);
        let dome_center = Vec3::new(dome_x, gy + 0.05, dome_z);
        s2.world.command_posts[c_idx].contested = true;
        s2.world.dome_shields.clear();
        let pid = s2.world.player().id;
        shields::deploy_dome_shield(&mut s2.world, pid, Faction::Vanguard, dome_center, true);
        if let Some(d) = s2.world.dome_shields.first_mut() {
            d.health = 290.0;
            d.ttl = 8.4;
            d.hit_flash = 0.08;
        }
        for t in s2.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        {
            let p = s2.world.player_mut();
            p.alive = true;
            p.faction = Faction::Vanguard;
            p.apply_class(InfantryClass::Aegis);
            p.position = Vec3::new(dome_x - 1.3, gy, dome_z + 1.2);
            p.yaw = -0.35;
            p.legs_yaw = -0.35;
            p.aiming = true;
            p.riot_shield_hp = 225.0;
        }
        for (idx, off) in [
            (1, Vec3::new(1.4, 0.0, 0.6)),
            (2, Vec3::new(10.5, 0.0, -4.2)),
            (3, Vec3::new(-9.8, 0.0, -4.6)),
        ] {
            let wx = dome_x + off.x;
            let wz = dome_z + off.z;
            let wy = s2.world.map.terrain_height(wx, wz);
            let t = &mut s2.world.troopers[idx];
            t.alive = true;
            if idx == 1 {
                t.faction = Faction::Vanguard;
                t.apply_class(InfantryClass::Trooper);
                t.yaw = 0.25;
            } else {
                t.faction = Faction::Dominion;
                t.apply_class(InfantryClass::Heavy);
                t.yaw = (-(dome_x - wx)).atan2(-(dome_z - wz));
            }
            t.legs_yaw = t.yaw;
            t.position = Vec3::new(wx, wy, wz);
        }
        // Enemy red bolts streaking toward & sparking off the crisp cyan geodesic dome shell!
        for (from_x, from_z, frac) in [
            (10.5f32, -4.2f32, 0.36f32),
            (-9.8, -4.6, 0.42),
            (10.5, -4.2, 0.56),
        ] {
            let src = Vec3::new(dome_x + from_x, gy + 1.3, dome_z + from_z);
            let to_d = (dome_center + Vec3::new(0.0, 1.4, 0.0) - src).normalize_or_zero();
            let bp = src + to_d * (src.distance(dome_center) * frac);
            s2.world.projectiles.push(Projectile {
                origin: src,
                scale: Vec3::new(0.75, 0.75, 2.0),
                ..make_proj(
                    bp,
                    to_d * 235.0,
                    Faction::Dominion,
                    ProjectileKind::InfantryBlaster,
                    false,
                    28.0,
                    0.0,
                    1.0,
                )
            });
        }
        s2.world.spawn_explosion(
            dome_center + Vec3::new(4.7, 1.5, -1.9),
            1.4,
            [1.0, 0.56, 0.22, 1.0],
            0.32,
        );
        let tel = TelemetrySnapshot {
            fps: 120.0,
            frame_ms: 8.3,
            altitude_m: gy + 12.0,
            regime: AltitudeRegime::Ground,
            player_pos: s2.world.player().position,
            ..TelemetrySnapshot::default()
        };
        let cam_ov = cam_ov(
            dome_center + Vec3::new(2.0, 3.8, 12.4),
            dome_center + Vec3::new(0.0, 1.6, 0.0),
            60.0,
        );
        let snap = s2.build_snapshot_with_override(&tel, 16.0 / 9.0, Some(&cam_ov));
        render_same_map_if_env("ORBITAL_CAPTURE_DIR", &s2, &[("dome_shield_cp.png", &snap)]);
    }
}

#[test]
fn prd054_marksman_telescopic_scope_fov_sensitivity_eye_hide_ballistics_and_rangefinder() {
    use crate::terrain_math::{BiomeId, BuildingDensity, MapSize, WeatherKind};

    let mut sim = make_sim_ovr(
        42,
        MapOverrides {
            biome: Some(BiomeId::VerdantHigh),
            building_density: Some(BuildingDensity::Outdoor),
            map_size: Some(MapSize::Medium),
            weather: Some(WeatherKind::Clear),
            ..MapOverrides::default()
        },
    );
    sim.first_person = false;
    sim.try_select_class(InfantryClass::Marksman, true);
    sim.set_class_weapon(InfantryClass::Marksman, WeaponVariant::PrimaryB);

    // Pick an open elevated vantage & clear ~95 m line of sight to an enemy Dominion trooper
    let cp = sim.world.command_posts[sim.world.map.center_cp_idx()].position;
    let mut pair = None;
    for k in 0..36 {
        let ang = (k as f32) * (TAU / 36.0);
        let (sa, ca) = ang.sin_cos();
        let px = cp.x + ca * 28.0;
        let pz = cp.z + sa * 28.0;
        let py = sim.world.ground_support_y(px, pz);
        let ex = px + ca * 95.0;
        let ez = pz + sa * 95.0;
        let ey = sim.world.ground_support_y(ex, ez);
        let p_cand = Vec3::new(px, py, pz);
        let e_cand = Vec3::new(ex, ey, ez);
        if sim
            .world
            .has_line_of_sight(p_cand + Vec3::Y * 1.62, e_cand + Vec3::Y * 1.1)
        {
            pair = Some((p_cand, e_cand));
            break;
        }
    }
    let (ppos, epos) = pair.expect("clear 95m sniper sightline on outdoor map");
    let aim_delta = (epos + Vec3::Y * 1.1) - (ppos + Vec3::Y * 1.62);
    let aim_dir = aim_delta.normalize();
    let target_yaw = (-aim_dir.x).atan2(-aim_dir.z);
    let target_pitch = aim_dir.y.asin();

    for t in &mut sim.world.troopers {
        if !t.is_player {
            t.alive = false;
        }
    }
    place_player(&mut sim, ppos, target_yaw, target_pitch);
    sim.world.player_mut().spawn_invuln_timer = 10.0;
    let foe_idx = ai_trooper_idx(&sim, Faction::Dominion);
    {
        let e = &mut sim.world.troopers[foe_idx];
        e.apply_class(InfantryClass::Trooper);
        e.grounded = true;
    }
    stage_ai_trooper(&mut sim, foe_idx, epos, 100.0, 50.0);

    step_idle(&mut sim, 10);
    // Reset exact aim after settle and measure hipfire snapshot & look sensitivity
    place_player(&mut sim, ppos, target_yaw, target_pitch);
    let hip_snap = build_snap(&sim);
    assert!(hip_snap.camera_fov_deg > 60.0);
    assert_eq!(hip_snap.hud.scope_range_m, 0.0);
    let count_player_bodies = |snap: &SceneSnapshot, at: Vec3| {
        snap.opaque
            .iter()
            .filter(|i| {
                i.mesh == MeshId::TrooperBody && (i.model.w_axis.truncate() - at).length() < 2.5
            })
            .count()
    };
    assert_eq!(count_player_bodies(&hip_snap, ppos), 1);

    let yaw_before_hip = sim.world.player().yaw;
    let mut mouse_turn = InputState {
        mouse_delta: Vec2::new(24.0, 0.0),
        ..InputState::default()
    };
    sim.step(DT, &mouse_turn);
    let hip_yaw_step = (sim.world.player().yaw - yaw_before_hip).abs();
    assert!(hip_yaw_step > 1e-4);

    // Hold Zoom (Key::Z) to engage Marksman 3.0x telescopic scope
    place_player(&mut sim, ppos, target_yaw, target_pitch);
    sim.world.troopers[foe_idx].position = epos;
    sim.world.troopers[foe_idx].velocity = Vec3::ZERO;
    let zoom_in = key_input(Key::Z);
    for _ in 0..55 {
        sim.step(DT, &zoom_in);
        sim.world.troopers[foe_idx].position = epos;
        sim.world.troopers[foe_idx].velocity = Vec3::ZERO;
    }
    assert!(sim.ads_factor > 0.95);

    let scoped_snap = build_snap(&sim);
    assert!((20.0..28.0).contains(&scoped_snap.camera_fov_deg));
    assert!((scoped_snap.camera_eye - sim.world.player().eye_pos()).length() < 0.25);
    assert_eq!(
        count_player_bodies(&scoped_snap, sim.world.player().position),
        0
    );
    assert!(
        scoped_snap.hud.scope_range_m.is_finite()
            && scoped_snap.hud.scope_range_m > 1.0
            && scoped_snap.hud.scope_range_m <= 105.0
    );

    // Verify mouse sensitivity scales smoothly down (< 0.5x) at full scope zoom
    sim.smooth_mouse_delta = Vec2::ZERO;
    let yaw_before_scope = sim.world.player().yaw;
    mouse_turn.set_key(Key::Z, true);
    sim.step(DT, &mouse_turn);
    let ratio = (sim.world.player().yaw - yaw_before_scope).abs() / hip_yaw_step.max(1e-6);
    assert!((0.20..0.50).contains(&ratio));

    // Verify scoped shot originates cleanly along eye optical ray with pinpoint spread
    sim.world.projectiles.clear();
    {
        let p = sim.world.player_mut();
        p.yaw = target_yaw;
        p.pitch = target_pitch;
        p.fire_cooldown = 0.0;
        p.weapon_heat = 0.0;
        sim.cam_rig.recoil_pitch = 0.0;
    }
    let mut fire_scoped = key_input(Key::Z);
    fire_scoped.set_mouse_left(true);
    sim.step(DT, &fire_scoped);
    let proj = sim
        .world
        .projectiles
        .iter()
        .find(|pr| pr.owner_is_player)
        .expect("scoped primary shot");
    let expected_origin = sim.world.player().eye_pos() + aim_dir * 0.7;
    assert!((proj.origin - expected_origin).length() < 0.12);
    assert!(proj.velocity.normalize_or_zero().dot(aim_dir) > 0.99999);

    // Verify Recon Overcharge flag activates when pressing secondary [Q]
    let mut overcharge_in = key_input(Key::Z);
    overcharge_in.set_key(Key::Q, true);
    sim.step(DT, &overcharge_in);
    assert!(build_snap(&sim).hud.recon_overcharge_active);

    // Verify aiming straight up into empty sky clears rangefinder to 0.0
    sim.world.player_mut().pitch = 1.28;
    sim.step(DT, &zoom_in);
    assert_eq!(build_snap(&sim).hud.scope_range_m, 0.0);
}

#[test]
fn prd054_non_marksman_and_vehicles_do_not_engage_sniper_scope() {
    let mut sim = make_sim(42);
    sim.first_person = false;
    sim.player_score = 1000;
    sim.unlocked_jet = true;
    sim.unlocked_infiltrator = true;

    let mut zoom_in = key_input(Key::Z);
    zoom_in.set_mouse_right(true);

    // 1. Every non-Marksman class keeps normal ADS FOV (> 42 deg), visible 3P body, rangefinder 0.0
    for cls in [
        InfantryClass::Trooper,
        InfantryClass::Heavy,
        InfantryClass::Engineer,
        InfantryClass::Jet,
        InfantryClass::Infiltrator,
        InfantryClass::Aegis,
    ] {
        sim.world.player_mut().faction = if cls == InfantryClass::Infiltrator {
            Faction::Dominion
        } else {
            Faction::Vanguard
        };
        sim.try_select_class(cls, true);
        sim.world.player_mut().alive = true;
        sim.world.player_mut().spawn_invuln_timer = 10.0;
        step_n(&mut sim, 45, &zoom_in);
        let snap = build_snap(&sim);
        assert!(
            snap.camera_fov_deg > 42.0,
            "{cls:?} must NOT narrow FOV to sniper scope (<28 deg), got {}",
            snap.camera_fov_deg
        );
        assert_eq!(
            snap.hud.scope_range_m, 0.0,
            "{cls:?} must NOT enable sniper rangefinder"
        );
    }

    // 2. Marksman inside Starfighter & HoverTank must NOT engage sniper scope
    sim.world.player_mut().faction = Faction::Vanguard;
    sim.try_select_class(InfantryClass::Marksman, true);
    let ship_id = sim.world.starfighters[0].id;
    sim.world.starfighters[0].alive = true;
    sim.world.starfighters[0].pilot = PilotKind::Player;
    sim.world.player_mut().in_ship_id = Some(ship_id);
    step_n(&mut sim, 30, &zoom_in);
    let ship_snap = build_snap(&sim);
    assert!(ship_snap.camera_fov_deg > 50.0);
    assert_eq!(ship_snap.hud.scope_range_m, 0.0);

    sim.world.starfighters[0].pilot = PilotKind::Parked;
    sim.world.player_mut().in_ship_id = None;
    let tank_id = sim.world.hover_tanks[0].id;
    sim.world.hover_tanks[0].alive = true;
    sim.world.hover_tanks[0].pilot = PilotKind::Player;
    sim.world.player_mut().in_tank_id = Some(tank_id);
    step_n(&mut sim, 30, &zoom_in);
    let tank_snap = build_snap(&sim);
    assert!(tank_snap.camera_fov_deg > 50.0);
    assert_eq!(tank_snap.hud.scope_range_m, 0.0);
}
