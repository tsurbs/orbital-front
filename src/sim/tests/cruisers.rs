use super::helpers::*;

#[test]
fn capital_ship_subsystem_destruction_drops_shields_and_penalizes_tickets() {
    let mut sim = make_sim(19);

    let start_dom_tickets = sim.dominion_tickets;
    let target_pos = sim.world.capital_ships[1].subsystem_world_pos(0);
    // Position player in Low Orbit within cruiser combat range so the orbital explosion is audible
    sim.world.player_mut().position = target_pos + Vec3::new(180.0, 40.0, -220.0);
    // Fire high-damage player missile directly into IDS SOVEREIGN's Shield Generator
    for _ in 0..4 {
        spawn_proj(
            &mut sim.world,
            target_pos + Vec3::new(0.0, 0.0, -6.0),
            Vec3::new(0.0, 0.0, 360.0),
            Faction::Vanguard,
            ProjectileKind::Missile,
            true,
            140.0,
            10.0,
            1.0,
        );
    }

    let idle = InputState::default();
    let mut exploded = false;
    for _ in 0..15 {
        let (ev, _) = sim.step(1.0 / 60.0, &idle);
        if ev.iter().any(|c| c.event == SoundEvent::Explosion) {
            exploded = true;
        }
    }

    assert!(exploded);
    assert!(sim.world.capital_ships[1].subsystems[0].destroyed);
    assert_eq!(sim.world.capital_ships[1].shield, 0.0);
    assert!(sim.dominion_tickets <= start_dom_tickets - 25);
    assert_eq!(sim.player_subsystems_destroyed, 1);
}

#[test]
fn cruiser_subsystems_hp_missile_bonus_and_live_gameplay_impacts_work() {
    let mut sim = make_sim(502);

    // 1. Asymmetric Flagship Subsystem HP contract (PRD 041)
    let van = &sim.world.capital_ships[0];
    assert_eq!(van.subsystems[0].max_health, 840.0); // ShieldGenerator (Shield Bastion)
    let dom = &sim.world.capital_ships[1];
    assert_eq!(dom.subsystems[0].max_health, 700.0); // ShieldGenerator
    assert_eq!(dom.subsystems[1].max_health, 900.0); // Bridge (fortified Dreadnought)
    assert_eq!(dom.subsystems[2].max_health, 860.0); // Engines (fortified Dreadnought)
    assert_eq!(dom.subsystems[3].max_health, 650.0); // Turrets

    // 2. Concussion Missile 1.35x bonus damage vs Cruiser Subsystems (180 * 1.35 = 243 dmg)
    //    and faster lock-on vs large cruiser subsystems (0.65s) than vs fighters (0.85s)
    let sub_pos = sim.world.capital_ships[1].subsystem_world_pos(0);
    spawn_proj(
        &mut sim.world,
        sub_pos + Vec3::new(0.0, 0.0, -4.0),
        Vec3::new(0.0, 0.0, 320.0),
        Faction::Vanguard,
        ProjectileKind::Missile,
        true,
        180.0,
        16.0,
        1.0,
    );
    step_idle(&mut sim, 1);
    let sub0_dmg = 700.0 - sim.world.capital_ships[1].subsystems[0].health;
    assert!(
        (sub0_dmg - 243.0).abs() < 0.5,
        "Concussion Missile should deal 1.35x (243) dmg to cruiser subsystem, got {sub0_dmg}"
    );
    // Verify NO passive auto-lock without [X], and manual [X] subsystem lock reaches 100% within ~0.80s
    let pad_idx = parked_ship_idx(&sim, Faction::Vanguard);
    let ship_id = sim.world.starfighters[pad_idx].id;
    sim.world.player_mut().in_ship_id = Some(ship_id);
    let to_sub = (sub_pos - (sub_pos + Vec3::new(0.0, 0.0, -420.0))).normalize_or_zero();
    {
        let s = &mut sim.world.starfighters[pad_idx];
        s.pilot = PilotKind::Player;
        s.position = sub_pos + Vec3::new(0.0, 0.0, -420.0);
        s.yaw = (-to_sub.x).atan2(-to_sub.z);
        s.pitch = 0.0;
        s.rotation = Quat::from_euler_yxz(s.yaw, 0.0, 0.0);
        s.locked_target = None;
        s.missile_lock = 0.0;
    }
    step_idle(&mut sim, 30);
    assert!(
        sim.world.starfighters[pad_idx].locked_target.is_none()
            && sim.world.starfighters[pad_idx].missile_lock == 0.0,
        "Starfighter must NOT passively auto-lock subsystem without pressing [X]"
    );
    press_key(&mut sim, Key::X);
    assert!(
        sim.world.starfighters[pad_idx].locked_target.is_some(),
        "Pressing [X] must manually designate cruiser subsystem"
    );
    for _ in 0..48 {
        // 0.80s > 0.74s calibrated acquisition time
        step_idle(&mut sim, 1);
    }
    assert!(
        sim.world.starfighters[pad_idx].missile_lock >= 0.99,
        "Manual [X] cruiser subsystem lock must reach 100% within 0.80s, got {}",
        sim.world.starfighters[pad_idx].missile_lock
    );
    sim.world.player_mut().in_ship_id = None;
    sim.world.starfighters[pad_idx].pilot = PilotKind::Parked;

    // 3. ShieldGenerator destroyed -> cruiser shields drop to 0 and stay at 0
    sim.world.capital_ships[1].subsystems[0].destroyed = true;
    sim.world.capital_ships[1].shield = 200.0;
    sim.world.capital_ships[1].shield_regen_delay = 0.0;
    step_idle(&mut sim, 60);
    assert_eq!(sim.world.capital_ships[1].shield, 0.0);

    // 4. Turrets destroyed -> broadside & flak cooldown multiplied by 4.0x (-75% fire rate)
    let mut sim_t_alive = Simulation::new(503);
    let mut sim_t_dead = Simulation::new(503);
    sim_t_alive.game_phase = GamePhase::Playing;
    sim_t_dead.game_phase = GamePhase::Playing;
    sim_t_dead.world.capital_ships[1].subsystems[3].destroyed = true;
    // Place a Vanguard fighter within flak range of IDS Sovereign in both sims
    let dom_pos = sim_t_alive.world.capital_ships[1].position;
    for s in [&mut sim_t_alive, &mut sim_t_dead] {
        let vf = s
            .world
            .starfighters
            .iter_mut()
            .find(|f| f.faction == Faction::Vanguard && f.pilot == PilotKind::Ai)
            .unwrap();
        vf.position = dom_pos + Vec3::new(0.0, 40.0, 260.0);
        s.world.capital_ships[1].broadside_cooldown = 0.0;
        s.world.capital_ships[1].flak_cooldown = 0.0;
        s.world.projectiles.clear();
    }
    step_idle(&mut sim_t_alive, 1);
    step_idle(&mut sim_t_dead, 1);
    assert!(
        sim_t_dead.world.capital_ships[1].broadside_cooldown
            > sim_t_alive.world.capital_ships[1].broadside_cooldown * 3.5,
        "destroyed Turrets must multiply broadside cooldown by ~4.0x ({} vs {})",
        sim_t_dead.world.capital_ships[1].broadside_cooldown,
        sim_t_alive.world.capital_ships[1].broadside_cooldown
    );
    assert!(
        sim_t_dead.world.capital_ships[1].flak_cooldown
            > sim_t_alive.world.capital_ships[1].flak_cooldown * 3.5,
        "destroyed Turrets must multiply flak cooldown by ~4.0x ({} vs {})",
        sim_t_dead.world.capital_ships[1].flak_cooldown,
        sim_t_alive.world.capital_ships[1].flak_cooldown
    );

    // 5. Engines destroyed -> opposing faction's AI Starfighter respawn timer is 1.5x slower!
    let mut sim_e_alive = Simulation::new(504);
    let mut sim_e_dead = Simulation::new(504);
    sim_e_alive.game_phase = GamePhase::Playing;
    sim_e_dead.game_phase = GamePhase::Playing;
    sim_e_dead.world.capital_ships[1].subsystems[2].destroyed = true;
    let dom_ai_idx = sim_e_alive
        .world
        .starfighters
        .iter()
        .position(|f| f.faction == Faction::Dominion && f.pilot == PilotKind::Ai)
        .unwrap();
    for s in [&mut sim_e_alive, &mut sim_e_dead] {
        s.world.capital_ships[1].scramble_cooldown = 999.0;
        s.world.starfighters[dom_ai_idx].alive = false;
        s.world.starfighters[dom_ai_idx].respawn_timer = 8.0;
    }
    // Step 9.0 seconds: intact-Engines fighter respawns at 8.0s; destroyed-Engines fighter waits until 12.0s
    for _ in 0..540 {
        step_idle(&mut sim_e_alive, 1);
        step_idle(&mut sim_e_dead, 1);
    }
    assert!(
        sim_e_alive.world.starfighters[dom_ai_idx].alive,
        "intact Engines fighter must respawn within 9s"
    );
    assert!(
        !sim_e_dead.world.starfighters[dom_ai_idx].alive,
        "destroyed Engines fighter must still be respawning at 9s (needs 12s)"
    );
    for _ in 0..210 {
        // +3.5s -> 12.5s total
        step_idle(&mut sim_e_dead, 1);
    }
    assert!(
        sim_e_dead.world.starfighters[dom_ai_idx].alive,
        "destroyed Engines fighter should complete 1.5x (12s) respawn by 12.5s"
    );

    // 6. Bridge destroyed -> accelerates enemy ticket bleed (+25% faster Conquest bleed + pressure)
    let mut sim_b_alive = Simulation::new(505);
    let mut sim_b_dead = Simulation::new(505);
    for s in [&mut sim_b_alive, &mut sim_b_dead] {
        s.game_phase = GamePhase::Playing;
        for t in &mut s.world.troopers {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        disable_ships(s, false);
        // Vanguard holds 3 CPs (0,1,2), Dominion holds 2 CPs (3,4)
        s.world.command_posts[0].owner = Faction::Vanguard;
        s.world.command_posts[1].owner = Faction::Vanguard;
        s.world.command_posts[2].owner = Faction::Vanguard;
        s.world.command_posts[3].owner = Faction::Dominion;
        s.world.command_posts[4].owner = Faction::Dominion;
        s.vanguard_tickets = 150;
        s.dominion_tickets = 150;
    }
    sim_b_dead.world.capital_ships[1].subsystems[1].destroyed = true;
    for _ in 0..1080 {
        // 18 seconds -> base bleed = 6 tickets; +25% Bridge bonus = 7 tickets (7.5)
        step_idle(&mut sim_b_alive, 1);
        step_idle(&mut sim_b_dead, 1);
    }
    let loss_alive = 150 - sim_b_alive.dominion_tickets;
    let loss_dead = 150 - sim_b_dead.dominion_tickets;
    assert!(
        loss_dead > loss_alive,
        "destroyed Dominion Bridge must accelerate enemy ticket bleed (dead={loss_dead} vs alive={loss_alive})"
    );
}

#[test]
fn cruiser_internal_core_damage_bypasses_shields_honors_multipliers_and_scores() {
    let mut sim = make_sim(42);
    // Disable other AI interference for deterministic combat verification
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
        t.respawn_timer = 999.0;
    }
    sim.world.projectiles.clear();

    let ship = sim.world.capital_ships[1].clone();
    assert!(
        (sim.world.capital_ships[1].shield - sim.world.capital_ships[1].max_shield).abs() < 1.0,
        "enemy cruiser starts at 100% external shield"
    );

    // 1. Place player on foot inside IDS SOVEREIGN hangar -> one-shot boarding alert fires!
    {
        let p = sim.world.player_mut();
        p.position = ship.local_to_world(Vec3::new(0.0, ship.hangar_deck_local_y, 10.0));
        p.velocity = Vec3::ZERO;
        p.grounded = true;
        p.on_cruiser_hangar = Some(1);
    }
    let idle = InputState::default();
    step_idle(&mut sim, 1);
    assert_eq!(
        sim.control_alert_text, "BOARDED IDS SOVEREIGN // SABOTAGE CORES",
        "boarding enemy cruiser must trigger one-shot sabotage CombatAlert"
    );

    // 2. Fire Trooper blaster inside Port Chamber at Internal Shield Core while external shield == 100%
    let shield_core = ship.internal_subsystem_world_pos_idx(0);
    let from_inside = ship.local_to_world(Vec3::new(-16.0, -12.0, -55.0));
    let dir_to_core = (shield_core - from_inside).normalize_or_zero();
    let hp_before = sim.world.capital_ships[1].subsystems[0].health;
    let shield_before = sim.world.capital_ships[1].shield;
    let score_before = sim.player_score;
    sim.world.projectiles.push(Projectile {
        scale: Vec3::splat(0.5),
        ..make_proj(
            from_inside,
            dir_to_core * 265.0,
            Faction::Vanguard,
            ProjectileKind::InfantryBlaster,
            true,
            40.0,
            0.0,
            1.0,
        )
    });
    let (cues1, _) = sim.step(1.0 / 60.0, &idle);
    let hp_after_blaster = sim.world.capital_ships[1].subsystems[0].health;
    assert!(
        (sim.world.capital_ships[1].shield - shield_before).abs() < 0.01,
        "internal core hit must 100% bypass external cruiser shields!"
    );
    assert!(
        (hp_before - hp_after_blaster - 40.0).abs() < 0.5,
        "internal core must take full 40 dmg directly (before={hp_before}, after={hp_after_blaster})"
    );
    assert_eq!(sim.player_score, score_before + 25);
    assert!(
        cues1.iter().any(|c| c.event == SoundEvent::HitConfirm),
        "internal core hit must emit rising HitConfirm cue"
    );

    // 3. Shot from outside dividing wall (z = -32 -> Shield Core at z = -55) is blocked by bulkhead!
    let behind_wall = ship.local_to_world(Vec3::new(-23.0, -12.0, -35.0));
    let dir_wall = (shield_core - behind_wall).normalize_or_zero();
    sim.world.projectiles.push(Projectile {
        scale: Vec3::splat(0.5),
        ..make_proj(
            behind_wall,
            dir_wall * 180.0,
            Faction::Vanguard,
            ProjectileKind::InfantryBlaster,
            true,
            100.0,
            0.0,
            1.0,
        )
    });
    step_idle(&mut sim, 8);
    assert!(
        (sim.world.capital_ships[1].subsystems[0].health - hp_after_blaster).abs() < 0.1,
        "solid cruiser interior bulkheads must block shots through walls!"
    );

    // 4. Infiltrator Saboteur (+35% vs subsystems) applies cleanly on internal cores
    sim.world
        .player_mut()
        .apply_class(InfantryClass::Infiltrator);
    sim.world.projectiles.push(Projectile {
        scale: Vec3::splat(0.5),
        ..make_proj(
            from_inside,
            dir_to_core * 290.0,
            Faction::Vanguard,
            ProjectileKind::SuppressedBolt,
            true,
            100.0,
            0.0,
            1.0,
        )
    });
    step_idle(&mut sim, 1);
    let hp_after_inf = sim.world.capital_ships[1].subsystems[0].health;
    assert!(
        (hp_after_blaster - hp_after_inf - 135.0).abs() < 0.5,
        "Infiltrator Saboteur must deal 1.35x (135 dmg) to internal core, dealt {}",
        hp_after_blaster - hp_after_inf
    );

    // 5. Jet EMP Micro-Rocket (1.5x vs shields/subsystems) applies cleanly on internal cores
    sim.world.player_mut().apply_class(InfantryClass::Jet);
    sim.world.projectiles.push(Projectile {
        scale: Vec3::splat(0.5),
        ..make_proj(
            from_inside,
            dir_to_core * 235.0,
            Faction::Vanguard,
            ProjectileKind::EmpRocket,
            true,
            100.0,
            0.0,
            1.0,
        )
    });
    step_idle(&mut sim, 1);
    let hp_after_emp = sim.world.capital_ships[1].subsystems[0].health;
    assert!(
        (hp_after_inf - hp_after_emp - 150.0).abs() < 0.5,
        "EMP Micro-Rocket must deal 1.5x (150 dmg) to internal core, dealt {}",
        hp_after_inf - hp_after_emp
    );

    // 6. Destroy Shield Generator Core from inside -> drops external shield to 0, awards +250 & 1.75x pitch!
    sim.world.capital_ships[1].subsystems[0].health = 30.0;
    let score_pre_kill = sim.player_score;
    sim.world.projectiles.push(Projectile {
        scale: Vec3::splat(0.5),
        ..make_proj(
            from_inside,
            dir_to_core * 265.0,
            Faction::Vanguard,
            ProjectileKind::InfantryBlaster,
            true,
            50.0,
            0.0,
            1.0,
        )
    });
    let (cues_kill, _) = sim.step(1.0 / 60.0, &idle);
    assert!(sim.world.capital_ships[1].subsystems[0].destroyed);
    assert_eq!(sim.world.capital_ships[1].shield, 0.0);
    assert_eq!(sim.player_subsystems_destroyed, 1);
    assert_eq!(sim.player_score, score_pre_kill + 250);
    assert!(
        cues_kill
            .iter()
            .any(|c| c.event == SoundEvent::HitConfirm && (c.pitch_mul - 1.75).abs() < 1e-4),
        "destroying internal core must emit 1.75x finishing HitConfirm pitch: {cues_kill:?}"
    );
}

#[test]
fn engineer_repair_burst_restores_and_revives_friendly_cruiser_cores() {
    let mut sim = make_sim(42);
    sim.selected_class = InfantryClass::Engineer;
    sim.world.player_mut().apply_class(InfantryClass::Engineer);

    let ship = sim.world.capital_ships[0].clone();
    // Damage VCS RESOLUTE Shield Core to 300 HP
    sim.world.capital_ships[0].subsystems[0].health = 300.0;
    {
        let p = sim.world.player_mut();
        p.position = ship.local_to_world(Vec3::new(-16.0, ship.hangar_deck_local_y, -55.0));
        p.velocity = Vec3::ZERO;
        p.grounded = true;
        p.on_cruiser_hangar = Some(0);
        p.secondary_cooldown = 0.0;
        p.ammo = 4;
    }
    let mut repair_in = InputState::default();
    repair_in.keys_pressed[Key::Q as usize] = true;
    let score_before = sim.player_score;
    sim.step(1.0 / 60.0, &repair_in);
    assert!(
        (sim.world.capital_ships[0].subsystems[0].health - 520.0).abs() < 0.5,
        "Engineer Repair Burst must restore +220 HP to damaged friendly core (got {})",
        sim.world.capital_ships[0].subsystems[0].health
    );
    assert_eq!(sim.player_score, score_before + 50);
    assert!(
        sim.score_popups.iter().any(|p| p.text == "CORE REPAIRED"),
        "Engineer core repair must emit CORE REPAIRED popup"
    );

    // Destroy Bridge Core and revive it to 35% max HP via Engineer Repair Burst!
    let max_bridge = sim.world.capital_ships[0].subsystems[1].max_health;
    sim.world.capital_ships[0].subsystems[1].destroyed = true;
    sim.world.capital_ships[0].subsystems[1].health = 0.0;
    {
        let p = sim.world.player_mut();
        p.position = ship.local_to_world(Vec3::new(0.0, ship.hangar_deck_local_y, -92.0));
        p.velocity = Vec3::ZERO;
        p.on_cruiser_hangar = Some(0);
        p.secondary_cooldown = 0.0;
    }
    sim.step(1.0 / 60.0, &repair_in);
    assert!(
        !sim.world.capital_ships[0].subsystems[1].destroyed,
        "Engineer Repair Burst must revive destroyed friendly core"
    );
    assert!(
        (sim.world.capital_ships[0].subsystems[1].health - max_bridge * 0.35).abs() < 0.5,
        "revived core must restore to 35% max HP"
    );
}

#[test]
fn cruiser_marine_defenders_patrol_engage_respect_optical_camo_and_respawn() {
    let mut sim = make_sim(42);

    let van_marines = sim
        .world
        .troopers
        .iter()
        .filter(|t| t.cruiser_home == Some(0) && t.faction == Faction::Vanguard)
        .count();
    let dom_marines = sim
        .world
        .troopers
        .iter()
        .filter(|t| t.cruiser_home == Some(1) && t.faction == Faction::Dominion)
        .count();
    let exp_marines =
        crate::world::roster_for_size(sim.world.map.map_size, sim.world.arch.is_indoor_base)
            .cruiser_marines_per_ship;
    assert_eq!(
        van_marines, exp_marines,
        "VCS RESOLUTE must spawn {exp_marines} Marine Defenders"
    );
    assert_eq!(
        dom_marines, exp_marines,
        "IDS SOVEREIGN must spawn {exp_marines} Marine Defenders"
    );

    // Isolate the Fore Corridor Dominion Marine Defender on IDS SOVEREIGN
    let marine_idx = sim
        .world
        .troopers
        .iter()
        .position(|t| t.cruiser_home == Some(1) && t.target_cp == 1)
        .expect("Dominion Fore Corridor Marine Defender");
    let ship = sim.world.capital_ships[1].clone();
    let marine_pos = ship.local_to_world(Vec3::new(0.0, ship.hangar_deck_local_y, -55.0));
    {
        let m = &mut sim.world.troopers[marine_idx];
        m.position = marine_pos;
        m.velocity = Vec3::ZERO;
        m.fire_cooldown = 0.0;
        m.on_cruiser_hangar = Some(1);
    }

    // 1. Cloaked Infiltrator at 16m (> 8m detect range) inside Fore Corridor -> Marine holds fire!
    let far_pos = ship.local_to_world(Vec3::new(0.0, ship.hangar_deck_local_y, -39.0));
    {
        let p = sim.world.player_mut();
        p.apply_class(InfantryClass::Infiltrator);
        p.position = far_pos;
        p.velocity = Vec3::ZERO;
        p.grounded = true;
        p.on_cruiser_hangar = Some(1);
        p.cloak_timer = 6.0;
    }
    sim.world.projectiles.clear();
    let is_marine_bolt = |pr: &Projectile| {
        pr.faction == Faction::Dominion
            && matches!(
                pr.kind,
                ProjectileKind::InfantryBlaster | ProjectileKind::HeavyBolt
            )
            && ship.is_in_interior(pr.position)
    };
    let mut fired_cloaked = false;
    for _ in 0..10 {
        step_idle(&mut sim, 1);
        fired_cloaked |= sim.world.projectiles.iter().any(is_marine_bolt);
    }
    assert!(
        !fired_cloaked,
        "Marine Defenders must respect Infiltrator Optical Camo at > 8m!"
    );

    // 2. Uncloak player at 16m in clear corridor LOS -> Marine Defender engages and fires!
    sim.world.player_mut().cloak_timer = 0.0;
    sim.world.troopers[marine_idx].position = marine_pos;
    sim.world.troopers[marine_idx].fire_cooldown = 0.0;
    sim.world.projectiles.clear();
    let mut fired_visible = false;
    for _ in 0..8 {
        step_idle(&mut sim, 1);
        fired_visible |= sim.world.projectiles.iter().any(is_marine_bolt);
    }
    assert!(
        fired_visible,
        "Marine Defender must fire on visible enemy boarder in corridor!"
    );

    // 3. Cloaked Infiltrator closing to 5.5m (<= 8m) is detected and engaged!
    let close_pos = ship.local_to_world(Vec3::new(0.0, ship.hangar_deck_local_y, -49.5));
    sim.world.troopers[marine_idx].position = marine_pos;
    sim.world.troopers[marine_idx].fire_cooldown = 0.0;
    {
        let p = sim.world.player_mut();
        p.position = close_pos;
        p.cloak_timer = 6.0;
        p.on_cruiser_hangar = Some(1);
    }
    sim.world.projectiles.clear();
    let mut fired_close = false;
    for _ in 0..6 {
        step_idle(&mut sim, 1);
        fired_close |= sim.world.projectiles.iter().any(is_marine_bolt);
    }
    assert!(
        fired_close,
        "Marine Defender must detect cloaked intruder at <= 8m!"
    );

    // 4. Eliminated Marine respawns back on IDS SOVEREIGN deck while ship hull > 0
    {
        let m = &mut sim.world.troopers[marine_idx];
        m.alive = false;
        m.respawn_timer = 0.01;
    }
    step_idle(&mut sim, 1);
    let m = &sim.world.troopers[marine_idx];
    assert!(m.alive && m.on_cruiser_hangar == Some(1));
    assert!(ship.is_in_interior(m.position));
}

#[test]
fn cruiser_interior_rendering_distance_gating_budget_and_hud_waypoints() {
    let mut sim = make_sim(42);

    // 1. On ground (> 3000m from cruisers) and in orbit outside 320m: interior instances are gated off
    let snap_ground = build_snap(&sim);
    let ship = sim.world.capital_ships[1].clone();
    let near_ship = |snap: &crate::types::SceneSnapshot| -> usize {
        snap.opaque
            .iter()
            .chain(snap.additive.iter())
            .filter(|inst| {
                inst.model.w_axis.truncate().distance_squared(ship.position) < 160.0 * 160.0
            })
            .count()
    };
    let ground_near_ship = near_ship(&snap_ground);

    // 2. On foot inside IDS SOVEREIGN Fore Corridor looking toward Bridge Core
    {
        let p = sim.world.player_mut();
        p.position = ship.local_to_world(Vec3::new(0.0, ship.hangar_deck_local_y, -52.0));
        p.velocity = Vec3::ZERO;
        p.grounded = true;
        p.on_cruiser_hangar = Some(1);
        let to_bridge =
            (ship.internal_subsystem_world_pos_idx(1) - p.eye_pos()).normalize_or_zero();
        p.yaw = (-to_bridge.x).atan2(-to_bridge.z);
        p.pitch = 0.0;
    }
    sim.cam_rig = CameraRig::default();
    let snap_inside = build_snap(&sim);
    let inside_total = snap_inside.opaque.len() + snap_inside.additive.len();
    let inside_near_ship = near_ship(&snap_inside);
    assert!(
        inside_near_ship > ground_near_ship + 40 && inside_total < 1850,
        "interior instances must emit when boarded & stay well within GPU budget (ground_near={ground_near_ship}, inside_near={inside_near_ship}, inside_total={inside_total})"
    );
    // Verify HUD subsystem waypoints anchor to internal cores!
    for (si, sub_hud) in snap_inside
        .hud
        .dominion_cruiser
        .subsystems
        .iter()
        .enumerate()
    {
        let expected = ship.internal_subsystem_world_pos_idx(si);
        assert!(
            sub_hud.world_pos.distance(expected) < 0.01,
            "in-ship HUD subsystem {si} must anchor to internal core pos"
        );
        assert!(
            sub_hud
                .kind
                .core_label()
                .bytes()
                .all(|b| (32..=95).contains(&b)),
            "core HUD label must be pure uppercase ASCII"
        );
    }
    // Verify HUD builds cleanly at both 1280x720 and 1920x1080
    let mut quads = Vec::new();
    for &(w, h) in &[(1280.0f32, 720.0f32), (1920.0, 1080.0)] {
        crate::render::hud::build_hud_quads(
            &snap_inside.hud,
            snap_inside.camera_eye,
            w,
            h,
            sim.time,
            &mut quads,
        );
        assert!(
            !quads.is_empty(),
            "in-ship HUD must emit quads cleanly at {w}x{h}"
        );
    }
}

#[test]
fn prd037_exterior_turrets_placement_specs_and_hangar_clearance() {
    let sim = make_sim(42);
    assert_eq!(sim.world.capital_ships.len(), 2);

    for ship in &sim.world.capital_ships {
        assert_eq!(ship.turrets.len(), EXTERIOR_TURRET_COUNT);
        assert!(ship.turrets_powered());
        assert_eq!(ship.living_turret_count(), EXTERIOR_TURRET_COUNT);

        let mut heavy_n = 0usize;
        let mut pd_n = 0usize;
        for (ti, t) in ship.turrets.iter().enumerate() {
            assert!(t.local_pos.is_finite());
            assert!(t.local_normal.is_finite());
            assert!(
                (t.local_normal.length() - 1.0).abs() < 1e-4,
                "turret {ti} local_normal must be unit length"
            );
            assert!(
                (t.aim_dir.length() - 1.0).abs() < 1e-4,
                "turret {ti} aim_dir must be unit length"
            );
            assert!(!t.destroyed);
            match t.kind {
                ExteriorTurretKind::HeavyTurbolaser => {
                    heavy_n += 1;
                    assert_eq!(t.max_health, 240.0);
                    assert_eq!(t.kind.range(), 980.0);
                    assert_eq!(t.kind.bolt_speed(), 440.0);
                }
                ExteriorTurretKind::PointDefense => {
                    pd_n += 1;
                    assert_eq!(t.max_health, 180.0);
                    assert_eq!(t.kind.range(), 560.0);
                    assert_eq!(t.kind.bolt_speed(), 560.0);
                }
            }
            // Strict zero-obstruction of the open Hangar Bay launch corridor
            let lp = t.local_pos;
            let blocks_hangar_corridor = lp.x >= -43.0
                && lp.x <= 43.0
                && lp.y >= -15.5
                && lp.y <= 8.0
                && lp.z >= -15.0
                && lp.z <= 59.0;
            assert!(
                !blocks_hangar_corridor,
                "{} turret {ti} at {lp:?} obstructs open Hangar Bay launch corridor",
                ship.name
            );
            let wp = ship.turret_world_pos(ti);
            assert!(
                !ship.is_in_hangar(wp),
                "{} turret {ti} must not sit inside hangar bay volume",
                ship.name
            );
        }
        let (exp_heavy, exp_pd) = if ship.faction == Faction::Vanguard {
            (4, 6)
        } else {
            (7, 3)
        };
        assert_eq!(
            heavy_n, exp_heavy,
            "{} must have {exp_heavy} Heavy Turbolasers",
            ship.name
        );
        assert_eq!(
            pd_n, exp_pd,
            "{} must have {exp_pd} Point-Defense turrets",
            ship.name
        );
    }

    // Verify distance-gated 3D turret rendering (< 1800m emits instances, > 1800m culls)
    let sov = sim.world.capital_ships[1].clone();
    let near_eye = sov.local_to_world(Vec3::new(0.0, 120.0, -40.0));
    let far_eye = sov.position + Vec3::new(0.0, 2200.0, 0.0);
    let (mut opq, mut add, mut lts, mut sc) = (Vec::new(), Vec::new(), Vec::new(), [0.0f32; 32]);
    emit_cruiser_turret_instances(&sov, 1.0, &near_eye, &mut opq, &mut add, &mut lts, &mut sc);
    // 10 turrets x (1 pedestal + 1 housing + 2 barrels + 2 barrel tips) = 60 opaque instances
    assert_eq!(
        opq.len(),
        60,
        "expected 60 opaque turret instances near ship"
    );

    opq.clear();
    emit_cruiser_turret_instances(&sov, 1.0, &far_eye, &mut opq, &mut add, &mut lts, &mut sc);
    assert!(opq.is_empty(), "turrets must cull beyond 1800m");
}

#[test]
fn prd037_hovering_starfighter_takes_heavy_damage_from_exterior_turrets() {
    let mut sim = make_sim(701);

    // Isolate player Starfighter hovering 250m above IDS SOVEREIGN dorsal hull
    disable_ships(&mut sim, false);
    silence_cruisers(&mut sim);
    let ship_idx = 0usize;
    let sov = sim.world.capital_ships[1].clone();
    let hover_pos = sov.local_to_world(Vec3::new(0.0, 250.0, 10.0));
    {
        let s = &mut sim.world.starfighters[ship_idx];
        s.alive = true;
        s.faction = Faction::Vanguard;
        s.pilot = PilotKind::Player;
        s.position = hover_pos;
        s.velocity = Vec3::ZERO;
        s.speed = 0.0;
        s.throttle = 0.0;
        s.health = s.max_health;
        s.shield = s.max_shield;
        sim.world.player_mut().in_ship_id = Some(s.id);
    }
    sim.world.projectiles.clear();
    for t in &mut sim.world.capital_ships[1].turrets {
        t.cooldown = 0.05;
    }

    let start_vit =
        sim.world.starfighters[ship_idx].health + sim.world.starfighters[ship_idx].shield;
    let idle = InputState::default();
    let mut total_turret_shots = 0usize;
    let mut saw_flash = false;
    let mut saw_turret_audio = false;

    for _ in 0..240 {
        // Keep fighter strictly hovering at 250m dorsal
        if sim.world.starfighters[ship_idx].alive {
            let s = &mut sim.world.starfighters[ship_idx];
            s.position = hover_pos;
            s.velocity = Vec3::ZERO;
            s.speed = 0.0;
            s.throttle = 0.0;
        }
        let prev_p = sim.world.projectiles.len();
        let (cues, _) = sim.step(1.0 / 60.0, &idle);
        if sim.world.projectiles.len() > prev_p {
            total_turret_shots += sim.world.projectiles.len() - prev_p;
        }
        if sim.world.capital_ships[1]
            .turrets
            .iter()
            .any(|t| t.muzzle_flash > 0.0)
        {
            saw_flash = true;
        }
        if cues
            .iter()
            .any(|c| matches!(c.event, SoundEvent::HeavyFire | SoundEvent::BlasterFire))
        {
            saw_turret_audio = true;
        }
    }

    let end_vit = if sim.world.starfighters[ship_idx].alive {
        sim.world.starfighters[ship_idx].health + sim.world.starfighters[ship_idx].shield
    } else {
        0.0
    };
    let damage_taken = start_vit - end_vit;
    assert!(
        total_turret_shots >= 8,
        "expected sustained exterior turret salvos, got {total_turret_shots}"
    );
    assert!(
        saw_flash,
        "firing exterior turrets must trigger muzzle_flash"
    );
    assert!(
        saw_turret_audio,
        "firing exterior turrets must emit spatial audio"
    );
    assert!(
        damage_taken >= 100.0,
        "hovering 250m off IDS SOVEREIGN dorsal hull for 4s must deal heavy damage, got {damage_taken:.1}"
    );

    // Verify Hangar Bay safety: fighter tucked inside hangar is NEVER fired on by exterior turrets
    let mut sim_h = make_cruiser_sim(702);
    let h_pos = sim_h.world.capital_ships[1].hangar_center_world();
    {
        let s = &mut sim_h.world.starfighters[0];
        s.alive = true;
        s.faction = Faction::Vanguard;
        s.pilot = PilotKind::Player;
        s.position = h_pos;
        s.velocity = Vec3::ZERO;
        s.speed = 0.0;
        sim_h.world.player_mut().in_ship_id = Some(s.id);
    }
    for t in &mut sim_h.world.capital_ships[1].turrets {
        t.cooldown = 0.0;
    }
    sim_h.world.projectiles.clear();
    for _ in 0..90 {
        sim_h.world.starfighters[0].position = h_pos;
        sim_h.world.starfighters[0].velocity = Vec3::ZERO;
        step_idle(&mut sim_h, 1);
    }
    assert!(
        sim_h.world.projectiles.is_empty(),
        "exterior turrets must NEVER fire at fighters sheltered inside hangar bay"
    );
}

#[test]
fn prd037_evasive_barrel_rolling_starfighter_dodges_turret_salvos() {
    // 1. Analytical spread scaling: hovering << high-speed lateral / boosting / barrel-rolling
    let hover_h = combat::turret_spread_rad(
        ExteriorTurretKind::HeavyTurbolaser,
        40.0,
        0.05,
        false,
        false,
    );
    let boost_h = combat::turret_spread_rad(
        ExteriorTurretKind::HeavyTurbolaser,
        340.0,
        0.60,
        false,
        true,
    );
    let roll_h =
        combat::turret_spread_rad(ExteriorTurretKind::HeavyTurbolaser, 240.0, 0.45, true, true);
    assert!(hover_h <= 0.016, "hover spread must be tight ({hover_h})");
    assert!(
        (0.055..=0.085).contains(&boost_h),
        "boost evade spread must widen ({boost_h})"
    );
    assert!(
        (0.075..=0.090).contains(&roll_h) && roll_h > hover_h * 4.5,
        "barrel-roll spread must be >4.5x hover spread ({roll_h} vs {hover_h})"
    );

    // 2. Paired live simulation: hovering fighter vs fast evasive barrel-rolling fighter
    let run_trial = |evasive: bool| -> f32 {
        let mut sim = make_cruiser_sim(709);
        let sov = sim.world.capital_ships[1].clone();
        {
            let s = &mut sim.world.starfighters[0];
            s.alive = true;
            s.faction = Faction::Vanguard;
            s.pilot = PilotKind::Player;
            s.max_health = 2000.0;
            s.health = 2000.0;
            s.max_shield = 500.0;
            s.shield = 500.0;
            sim.world.player_mut().in_ship_id = Some(s.id);
        }
        for t in &mut sim.world.capital_ships[1].turrets {
            t.cooldown = 0.05;
        }
        sim.world.projectiles.clear();
        let mut total_dmg = 0.0f32;
        for step in 0..240 {
            let t_sec = (step as f32) / 60.0;
            let (pos, vel, spd) = if evasive {
                // High-speed evasive barrel-rolling corkscrew weave at ~260m dorsal
                let angle = t_sec * 1.35;
                let radius = 190.0;
                let lx = radius * angle.cos();
                let lz = 10.0 + radius * angle.sin();
                let ly = 215.0 + 38.0 * (t_sec * 4.8).sin();
                let vx = -radius * 1.35 * angle.sin();
                let vz = radius * 1.35 * angle.cos();
                let vy = 38.0 * 4.8 * (t_sec * 4.8).cos();
                (
                    sov.local_to_world(Vec3::new(lx, ly, lz)),
                    sov.rotation.mul_vec3(Vec3::new(vx, vy, vz)),
                    310.0,
                )
            } else {
                (
                    sov.local_to_world(Vec3::new(0.0, 250.0, 10.0)),
                    Vec3::ZERO,
                    0.0,
                )
            };
            {
                let s = &mut sim.world.starfighters[0];
                s.position = pos;
                s.velocity = vel;
                s.speed = spd;
                s.boosting = evasive;
                s.dodge_roll_timer = if evasive { 0.45 } else { 0.0 };
                s.shield_regen_delay = 99.0;
            }
            let vit_before = sim.world.starfighters[0].health + sim.world.starfighters[0].shield;
            step_idle(&mut sim, 1);
            let vit_after = sim.world.starfighters[0].health + sim.world.starfighters[0].shield;
            total_dmg += (vit_before - vit_after).max(0.0);
        }
        total_dmg
    };

    let hover_dmg = run_trial(false);
    let evade_dmg = run_trial(true);
    assert!(
        hover_dmg >= 120.0,
        "hovering fighter must suffer heavy damage ({hover_dmg:.1})"
    );
    assert!(
        evade_dmg < hover_dmg * 0.55,
        "fast barrel-rolling fighter ({evade_dmg:.1}) must take much less damage than hovering fighter ({hover_dmg:.1})"
    );
}

#[test]
fn prd037_manual_x_lock_auto_turret_destruction_and_scoring() {
    let mut sim = make_cruiser_sim(715);
    // Position player fighter directly facing IDS SOVEREIGN Dorsal Fore Battery (turret 0)
    let ti = 0usize;
    let t_pos = sim.world.capital_ships[1].turret_world_pos(ti)
        + sim.world.capital_ships[1].turret_world_normal(ti) * 1.6;
    let ship_pos = t_pos + Vec3::new(0.0, 95.0, -140.0);
    let aim_dir = (t_pos - ship_pos).normalize();
    let yaw = (-aim_dir.x).atan2(-aim_dir.z);
    let pitch = aim_dir.y.asin();
    {
        let s = &mut sim.world.starfighters[0];
        s.alive = true;
        s.faction = Faction::Vanguard;
        s.pilot = PilotKind::Player;
        s.position = ship_pos;
        s.velocity = Vec3::ZERO;
        s.speed = 0.0;
        s.yaw = yaw;
        s.pitch = pitch;
        s.roll = 0.0;
        s.rotation = Quat::from_euler_yxz(yaw, pitch, 0.0);
        sim.world.player_mut().in_ship_id = Some(s.id);
    }
    // Keep cruiser turrets from firing during lock verification
    for t in &mut sim.world.capital_ships[1].turrets {
        t.cooldown = 99.0;
    }

    // 1. Press [X] -> acquires LockTarget::CruiserTurret(1, 0)
    press_key(&mut sim, Key::X);
    assert_eq!(
        sim.active_locked_target(),
        Some(LockTarget::CruiserTurret(1, ti)),
        "pressing [X] aimed at dorsal exterior turret must lock CruiserTurret(1, 0)"
    );

    // 2. Hold boresight to build full lock -> HUD telemetry shows AUTO-TURRET & missile homes!
    for _ in 0..60 {
        let s = &mut sim.world.starfighters[0];
        s.position = ship_pos;
        s.velocity = Vec3::ZERO;
        s.yaw = yaw;
        s.pitch = pitch;
        s.rotation = Quat::from_euler_yxz(yaw, pitch, 0.0);
        step_idle(&mut sim, 1);
    }
    assert!(sim.active_lock_progress() >= 1.0);
    let snap = build_snap(&sim);
    let t_info = snap
        .hud
        .target_info
        .expect("locked turret must populate target_info");
    assert_eq!(t_info.name, "AUTO-TURRET");
    assert_eq!(t_info.faction, Faction::Dominion);
    assert!(t_info.is_subsystem);

    // Fire locked missile [Q] -> homing_target must be CruiserTurret(1, 0)!
    sim.world.projectiles.clear();
    press_key(&mut sim, Key::Q);
    let msl = sim
        .world
        .projectiles
        .iter()
        .find(|p| p.kind == ProjectileKind::Missile)
        .expect("missile should spawn");
    assert_eq!(msl.homing_target, Some(LockTarget::CruiserTurret(1, ti)));

    // 3. Direct damage strips turret even while IDS SOVEREIGN shields are full!
    sim.world.capital_ships[1].shield = sim.world.capital_ships[1].max_shield;
    sim.world.projectiles.clear();
    let score_before = sim.player_score;
    for _ in 0..8 {
        if sim.world.capital_ships[1].turrets[ti].destroyed {
            break;
        }
        sim.world.projectiles.push(Projectile {
            origin: ship_pos,
            ..make_proj(
                t_pos - aim_dir * 4.0,
                aim_dir * 640.0,
                Faction::Vanguard,
                ProjectileKind::FighterLaser,
                true,
                34.0,
                0.0,
                1.0,
            )
        });
        step_idle(&mut sim, 1);
    }
    assert!(
        sim.world.capital_ships[1].turrets[ti].destroyed,
        "sustained player laser hits must destroy exterior turret directly"
    );
    assert_eq!(
        sim.player_score - score_before,
        75,
        "destroying an exterior auto-turret must award +75 score"
    );
    assert!(
        sim.score_popups
            .iter()
            .any(|p| p.text == "AUTO-TURRET DESTROYED" && p.points == 75),
        "must emit +75 AUTO-TURRET DESTROYED popup"
    );

    // 4. Destroyed turret NEVER fires again even with a target hovering directly overhead!
    for (i, t) in sim.world.capital_ships[1].turrets.iter_mut().enumerate() {
        if i != ti {
            t.destroyed = true;
        }
        t.cooldown = 0.0;
    }
    assert!(sim.world.capital_ships[1].turrets[ti].destroyed);
    sim.world.projectiles.clear();
    for _ in 0..90 {
        sim.world.starfighters[0].position = t_pos + Vec3::new(0.0, 180.0, 0.0);
        sim.world.starfighters[0].velocity = Vec3::ZERO;
        step_idle(&mut sim, 1);
        assert!(
            !sim.world
                .projectiles
                .iter()
                .any(|p| p.faction == Faction::Dominion && p.position.distance(t_pos) < 120.0),
            "destroyed exterior turret must never fire again"
        );
    }
    assert!(
        !sim.world
            .projectiles
            .iter()
            .any(|p| p.position.y > 2800.0 && p.faction == Faction::Dominion),
        "destroyed exterior turret must never fire again"
    );
}

#[test]
fn prd037_turret_mainframe_sabotage_powers_down_and_engineer_repair_restores() {
    // Part A: Internal TURRET CORE sabotage on IDS SOVEREIGN powers down ALL 10 exterior turrets
    let mut sim = make_cruiser_sim(721);
    // Drop IDS SOVEREIGN TURRET CORE (subsystems[3]) HP low, then destroy via internal boarding shot
    sim.world.capital_ships[1].subsystems[3].health = 25.0;
    let core_pos = sim.world.capital_ships[1].internal_subsystem_world_pos_idx(3);
    let shooter_pos = sim.world.capital_ships[1].local_to_world(Vec3::new(16.0, -14.2, -55.0));
    {
        let p = sim.world.player_mut();
        p.position = shooter_pos;
        p.on_cruiser_hangar = Some(1);
    }
    let shot_dir = (core_pos - (shooter_pos + Vec3::new(0.0, 1.3, 0.0))).normalize();
    sim.world.projectiles.clear();
    sim.world.projectiles.push(Projectile {
        origin: shooter_pos,
        scale: Vec3::splat(0.3),
        ..make_proj(
            core_pos - shot_dir * 3.0,
            shot_dir * 180.0,
            Faction::Vanguard,
            ProjectileKind::InfantryBlaster,
            true,
            40.0,
            0.0,
            1.0,
        )
    });
    step_idle(&mut sim, 1);

    assert!(sim.world.capital_ships[1].subsystems[3].destroyed);
    assert!(!sim.world.capital_ships[1].turrets_powered());
    assert_eq!(sim.control_alert_text, "IDS SOVEREIGN TURRETS OFFLINE");
    let snap = build_snap(&sim);
    assert!(
        snap.hud
            .combat_alerts
            .iter()
            .any(|a| a.text == "IDS SOVEREIGN TURRETS OFFLINE"),
        "CombatAlert must display IDS SOVEREIGN TURRETS OFFLINE"
    );

    // Hover enemy Vanguard fighter 220m off IDS SOVEREIGN dorsal hull -> ZERO turret shots!
    let hover_pos = sim.world.capital_ships[1].local_to_world(Vec3::new(0.0, 220.0, 10.0));
    {
        let s = &mut sim.world.starfighters[0];
        s.alive = true;
        s.faction = Faction::Vanguard;
        s.pilot = PilotKind::Ai;
        s.position = hover_pos;
        s.velocity = Vec3::ZERO;
        s.speed = 0.0;
    }
    for t in &mut sim.world.capital_ships[1].turrets {
        t.cooldown = 0.0;
    }
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
        t.respawn_timer = 999.0;
    }
    disable_tanks(&mut sim);
    sim.world.projectiles.clear();
    for _ in 0..120 {
        sim.world.starfighters[0].position = hover_pos;
        sim.world.starfighters[0].velocity = Vec3::ZERO;
        sim.world.starfighters[0].fire_cooldown = 99.0;
        step_idle(&mut sim, 1);
    }
    assert!(
        sim.world.projectiles.is_empty(),
        "destroying TURRET CORE must power down ALL 10 exterior turrets (zero shots fired!)"
    );

    // Part B: Friendly Engineer repair on VCS RESOLUTE TURRET CORE revives surviving turrets!
    let mut sim_r = make_cruiser_sim(722);
    // Knock out VCS RESOLUTE TURRET CORE + individually destroy 2 exterior turrets
    sim_r.world.capital_ships[0].subsystems[3].destroyed = true;
    sim_r.world.capital_ships[0].subsystems[3].health = 0.0;
    sim_r.world.capital_ships[0].turrets[0].destroyed = true;
    sim_r.world.capital_ships[0].turrets[1].destroyed = true;
    assert!(!sim_r.world.capital_ships[0].turrets_powered());

    // Position friendly Engineer next to VCS RESOLUTE TURRET CORE and trigger Repair Burst [Q]
    sim_r.try_select_class(InfantryClass::Engineer, true);
    let res_core_near = sim_r.world.capital_ships[0].local_to_world(Vec3::new(19.0, -15.5, -55.0));
    {
        let p = sim_r.world.player_mut();
        p.position = res_core_near;
        p.on_cruiser_hangar = Some(0);
        p.secondary_cooldown = 0.0;
        p.ammo = MAX_SECONDARY_AMMO;
    }
    press_key(&mut sim_r, Key::Q);

    assert!(
        sim_r.world.capital_ships[0].turrets_powered(),
        "Engineer repair on TURRET CORE must bring VCS RESOLUTE exterior turrets back online"
    );
    assert!(
        sim_r.world.capital_ships[0].turrets[0].destroyed
            && sim_r.world.capital_ships[0].turrets[1].destroyed,
        "individually destroyed turrets stay wrecked while surviving turrets resume defense"
    );

    // Place hostile Dominion fighter 220m off VCS RESOLUTE dorsal hull -> surviving turrets fire!
    let dom_hover = sim_r.world.capital_ships[0].local_to_world(Vec3::new(0.0, 220.0, 40.0));
    let dom_fi = sim_r
        .world
        .starfighters
        .iter()
        .position(|f| f.faction == Faction::Dominion)
        .expect("expected Dominion starfighter");
    {
        let f = &mut sim_r.world.starfighters[dom_fi];
        f.alive = true;
        f.pilot = PilotKind::Ai;
        f.position = dom_hover;
        f.velocity = Vec3::ZERO;
        f.speed = 0.0;
    }
    for t in &mut sim_r.world.capital_ships[0].turrets {
        t.cooldown = 0.05;
    }
    sim_r.world.projectiles.clear();
    let mut resumed_shots = 0usize;
    for _ in 0..90 {
        let f = &mut sim_r.world.starfighters[dom_fi];
        f.position = dom_hover;
        f.velocity = Vec3::ZERO;
        f.fire_cooldown = 99.0;
        let prev = sim_r.world.projectiles.len();
        step_idle(&mut sim_r, 1);
        if sim_r.world.projectiles.len() > prev {
            resumed_shots += sim_r.world.projectiles.len() - prev;
        }
    }
    assert!(
        resumed_shots >= 2,
        "surviving exterior turrets must immediately resume firing after TURRET CORE repair, got {resumed_shots}"
    );
}

#[test]
fn prd041_asymmetric_flagship_profiles_and_shield_regen() {
    let mut sim = make_sim(42);
    silence_cruisers(&mut sim);
    let res = &sim.world.capital_ships[0];
    let sov = &sim.world.capital_ships[1];

    // VCS RESOLUTE: Vanguard Shield Bastion
    assert_eq!(res.name, "VCS RESOLUTE");
    assert_eq!(res.max_shield, 1100.0);
    assert_eq!(res.shield_regen_rate, 52.0);
    assert_eq!(res.max_hull, 1850.0);
    assert_eq!(res.subsystems[0].max_health, 840.0);
    assert_eq!(
        res.turrets
            .iter()
            .filter(|t| t.kind == ExteriorTurretKind::PointDefense)
            .count(),
        6
    );
    assert_eq!(
        res.turrets
            .iter()
            .filter(|t| t.kind == ExteriorTurretKind::HeavyTurbolaser)
            .count(),
        4
    );

    // IDS SOVEREIGN: Dominion Broadside Dreadnought
    assert_eq!(sov.name, "IDS SOVEREIGN");
    assert_eq!(sov.max_shield, 650.0);
    assert_eq!(sov.shield_regen_rate, 28.0);
    assert_eq!(sov.max_hull, 2450.0);
    assert_eq!(sov.subsystems[1].max_health, 900.0);
    assert_eq!(sov.subsystems[2].max_health, 860.0);
    assert_eq!(
        sov.turrets
            .iter()
            .filter(|t| t.kind == ExteriorTurretKind::HeavyTurbolaser)
            .count(),
        7
    );
    assert_eq!(
        sov.turrets
            .iter()
            .filter(|t| t.kind == ExteriorTurretKind::PointDefense)
            .count(),
        3
    );

    // Verify live asymmetric shield regeneration rates (52/s vs 28/s)
    disable_ships(&mut sim, false);
    for c in &mut sim.world.capital_ships {
        c.shield = 100.0;
        c.shield_regen_delay = 0.0;
    }
    step_idle(&mut sim, 60);
    let res_gain = sim.world.capital_ships[0].shield - 100.0;
    let sov_gain = sim.world.capital_ships[1].shield - 100.0;
    assert!(
        (res_gain - 52.0).abs() < 1.5,
        "VCS RESOLUTE must regen ~52 SHD/s, got {res_gain:.2}"
    );
    assert!(
        (sov_gain - 28.0).abs() < 1.5,
        "IDS SOVEREIGN must regen ~28 SHD/s, got {sov_gain:.2}"
    );
}

#[test]
fn prd041_broadside_duels_hit_shields_hull_and_halt_on_cripple() {
    let mut sim = make_sim(42);
    disable_ships(&mut sim, false);
    sim.world.projectiles.clear();
    // Position player in orbit so attenuated spatial heavy-turbolaser rumble fires
    let mid = (sim.world.capital_ships[0].position + sim.world.capital_ships[1].position) * 0.5;
    sim.world.player_mut().position = mid;
    sim.world.capital_ships[0].broadside_cooldown = 0.0;
    sim.world.capital_ships[1].broadside_cooldown = 0.0;
    sim.world.capital_ships[0].shield = sim.world.capital_ships[0].max_shield;
    sim.world.capital_ships[1].shield = sim.world.capital_ships[1].max_shield;

    let idle = InputState::default();
    let (cues, _) = sim.step(1.0 / 60.0, &idle);
    let van_bolts = sim
        .world
        .projectiles
        .iter()
        .filter(|p| p.kind == ProjectileKind::Turbolaser && p.faction == Faction::Vanguard)
        .count();
    let dom_bolts = sim
        .world
        .projectiles
        .iter()
        .filter(|p| p.kind == ProjectileKind::Turbolaser && p.faction == Faction::Dominion)
        .count();
    assert_eq!(
        van_bolts, 2,
        "VCS RESOLUTE fires 2 heavy broadside turbolasers"
    );
    assert_eq!(
        dom_bolts, 3,
        "IDS SOVEREIGN fires 3 heavy broadside turbolasers"
    );
    assert!(
        (sim.world.capital_ships[0].broadside_cooldown - 4.8).abs() < 0.05,
        "Vanguard broadside cooldown must be 4.8s"
    );
    assert!(
        (sim.world.capital_ships[1].broadside_cooldown - 3.8).abs() < 0.05,
        "Dominion broadside cooldown must be 3.8s"
    );
    assert!(
        cues.iter().any(|c| c.event == SoundEvent::HeavyFire),
        "orbital broadside duel must emit spatial HeavyFire rumble"
    );

    // Verify bolts travel across space and impact shields (ripple flash + damage)
    let van_start_sh = sim.world.capital_ships[0].shield;
    let dom_start_sh = sim.world.capital_ships[1].shield;
    sim.world.capital_ships[0].shield_regen_delay = 10.0;
    sim.world.capital_ships[1].shield_regen_delay = 10.0;
    step_idle(&mut sim, 180);
    assert!(
        sim.world.capital_ships[0].shield < van_start_sh
            || sim.world.capital_ships[1].shield < dom_start_sh,
        "cross-space broadside bolts must hit opposing shields"
    );

    // Drop Vanguard ShieldGen & verify Dominion broadsides chip real hull HP
    sim.world.capital_ships[0].subsystems[0].destroyed = true;
    sim.world.capital_ships[0].shield = 0.0;
    sim.world.capital_ships[0].broadside_cooldown = 999.0;
    sim.world.capital_ships[1].broadside_cooldown = 0.0;
    let hull_before = sim.world.capital_ships[0].hull;
    step_idle(&mut sim, 240);
    assert!(
        sim.world.capital_ships[0].hull < hull_before,
        "broadsides must chip real hull HP once ShieldGenerator is down"
    );

    // Crippling either cruiser halts broadsides permanently
    sim.world.capital_ships[1].hull = 0.0;
    sim.world.projectiles.clear();
    sim.world.capital_ships[0].broadside_cooldown = 0.0;
    sim.world.capital_ships[1].broadside_cooldown = 0.0;
    step_idle(&mut sim, 1);
    assert!(
        sim.world.projectiles.is_empty(),
        "broadside duels must halt permanently when a cruiser is crippled"
    );
}

#[test]
fn prd041_engines_tilt_dim_plumes_and_tilted_interior_stays_airtight() {
    let mut sim = make_cruiser_sim(42);
    // Alive engines show glowing plumes & 0 list angle
    assert!(cruiser_ops::engine_plume_intensity(&sim.world.capital_ships[1], 1.0) > 0.5);
    assert_eq!(sim.world.capital_ships[1].list_angle, 0.0);

    // Destroy Engines subsystem -> surge alert, dimmed plumes, smooth ~0.105 rad list tilt
    sim.world.capital_ships[1].subsystems[2].destroyed = true;
    step_idle(&mut sim, 240);
    let sov = sim.world.capital_ships[1].clone();
    assert!(
        (sov.list_angle - cruiser_ops::DAMAGED_LIST_ANGLE_RAD).abs() < 0.005,
        "destroyed Engines must roll cruiser smoothly to ~0.105 rad, got {}",
        sov.list_angle
    );
    assert_eq!(cruiser_ops::engine_plume_intensity(&sov, 1.0), 0.0);

    // Confirm shutter caps replace blazing plumes when Engines are destroyed
    let rear_eye = sov.local_to_world(Vec3::new(0.0, 20.0, 320.0));
    let (mut opq, mut add, mut lts, mut sc) = (Vec::new(), Vec::new(), Vec::new(), [0.0f32; 32]);
    emit_cruiser_engine_plumes(&sov, 1.0, &rear_eye, &mut opq, &mut add, &mut lts, &mut sc);
    assert_eq!(opq.len(), 5, "5 dark engine shutter caps must dim bells");

    // Walk player across the tilted damaged cruiser deck (hangar -> Fore vault -> Aft bay)
    let mut p_pos = sov.local_to_world(Vec3::new(0.0, sov.hangar_deck_local_y, 12.0));
    let mut p_vel = Vec3::ZERO;
    let forward_dir = sov.rotation.mul_vec3(Vec3::NEG_Z);
    let fwd_flat = Vec3::new(forward_dir.x, 0.0, forward_dir.z).normalize_or_zero();
    // Walk forward from z=12 through doorway (z=-22) down Fore corridor to Command Vault (z=-92)
    for _ in 0..480 {
        let mv = crate::physics::move_and_slide_infantry(
            &sim.world,
            p_pos,
            Vec3::new(fwd_flat.x * 16.0, p_vel.y - 24.0 / 60.0, fwd_flat.z * 16.0),
            1.0 / 60.0,
            0.62,
            1.85,
            true,
            1150.0,
        );
        p_pos = mv.position;
        p_vel = mv.velocity;
        let loc = sov.world_to_local(p_pos);
        assert!(
            mv.grounded,
            "walker must remain grounded on tilted deck at {loc:?}"
        );
        assert!(
            (loc.y - sov.hangar_deck_local_y).abs() < 0.35,
            "tilted deck height drifted at {loc:?}"
        );
    }
    let end_loc = sov.world_to_local(p_pos);
    assert!(
        end_loc.z < -70.0,
        "walker must traverse tilted Fore doorway cleanly into Command Vault (z={})",
        end_loc.z
    );
    // Lateral check: deck plane Y at x=+22 (Shield/Turret side chamber) matches exact tilted plane
    let side_pt = sov.local_to_world(Vec3::new(22.0, -12.0, -55.0));
    let expected_y = sov
        .local_to_world(Vec3::new(22.0, sov.hangar_deck_local_y, -55.0))
        .y;
    let actual_y = sov
        .interior_deck_world_y(side_pt)
        .expect("interior_deck_world_y must support side chamber");
    assert!(
        (actual_y - expected_y).abs() < 0.08,
        "tilted side chamber deck Y mismatch: {actual_y} vs {expected_y}"
    );
    let ceil_y = sov
        .interior_ceiling_world_y(side_pt)
        .expect("interior_ceiling_world_y must exist");
    let exp_ceil = sov.local_to_world(Vec3::new(22.0, -7.5, -55.0)).y;
    assert!(
        (ceil_y - exp_ceil).abs() < 0.08,
        "tilted ceiling Y mismatch: {ceil_y} vs {exp_ceil}"
    );
}

#[test]
fn prd041_bridge_destroyed_spread_red_alert_and_shield_collapse() {
    let mut sim = make_sim(42);
    silence_cruisers(&mut sim);

    // Intact Bridge baseline
    assert_eq!(cruiser_ops::fcs_spread_multiplier(true), 1.0);
    let sp_intact = cruiser_ops::broadside_target_spread(true);
    let (_, _, red_before) = cruiser_ops::interior_light_state(&sim.world.capital_ships[1], 1.0);
    assert!(!red_before);

    // Destroy Bridge -> +40% FCS spread, flickering red emergency lighting, uppercase ASCII alert
    sim.world.capital_ships[1].subsystems[1].destroyed = true;
    step_idle(&mut sim, 1);
    assert_eq!(
        sim.control_alert_text,
        "IDS SOVEREIGN BRIDGE DESTROYED // FCS DEGRADED"
    );
    assert!(
        sim.control_alert_text
            .bytes()
            .all(|b| (32..=95).contains(&b))
    );
    assert!((cruiser_ops::fcs_spread_multiplier(false) - 1.40).abs() < 1e-5);
    let sp_degraded = cruiser_ops::broadside_target_spread(false);
    assert!(
        ((sp_degraded.x / sp_intact.x) - 1.40).abs() < 1e-4,
        "Bridge destruction must add +40% broadside spread"
    );
    let (col_a, int_a, red_a) =
        cruiser_ops::interior_light_state(&sim.world.capital_ships[1], 0.25);
    let (_, int_b, red_b) = cruiser_ops::interior_light_state(&sim.world.capital_ships[1], 0.8);
    assert!(red_a && red_b, "Bridge down must activate red alert mode");
    assert!(
        col_a[0] > 0.9 && col_a[1] < 0.2 && col_a[2] < 0.2,
        "red alert color must be vivid red, got {col_a:?}"
    );
    assert!(
        (int_a - int_b).abs() > 0.05,
        "red alert lighting must flicker/pulse over time"
    );

    // Confirm interior renderer emits red point lights when Bridge is destroyed
    let sov = &sim.world.capital_ships[1];
    let eye = sov.local_to_world(Vec3::new(0.0, -13.0, -55.0));
    let (mut opq, mut add, mut lts, mut sc) = (Vec::new(), Vec::new(), Vec::new(), [0.0f32; 32]);
    emit_cruiser_interior_instances(sov, 0.25, &eye, &mut opq, &mut add, &mut lts, &mut sc);
    assert!(
        lts.iter()
            .any(|l| l.color_intensity[0] > 0.9 && l.color_intensity[1] < 0.2),
        "damaged Bridge interior must emit emergency red PointLights"
    );

    // ShieldGenerator destruction triggers immediate surge collapse flash & zeroed shield
    sim.world.capital_ships[1].subsystems[0].destroyed = true;
    sim.world.capital_ships[1].shield = 500.0;
    step_idle(&mut sim, 1);
    assert_eq!(sim.world.capital_ships[1].shield, 0.0);
    assert!(sim.world.capital_ships[1].shield_flash > 0.5);
    assert_eq!(sim.control_alert_text, "IDS SOVEREIGN SHIELDS COLLAPSED");
}

#[test]
fn prd041_hangar_scramble_launches_two_interceptors_out_open_bay() {
    // 1. Starfighter approaching < 520m triggers 2 AI interceptors flying straight out +X bay
    let mut sim = make_sim(42);
    silence_cruisers(&mut sim);
    sim.world.capital_ships[1].scramble_cooldown = 0.0;
    let sov = sim.world.capital_ships[1].clone();
    let dom_before = sim
        .world
        .starfighters
        .iter()
        .filter(|f| f.alive && f.pilot == PilotKind::Ai && f.faction == Faction::Dominion)
        .count();
    {
        let p_ship = &mut sim.world.starfighters[0];
        p_ship.alive = true;
        p_ship.faction = Faction::Vanguard;
        p_ship.pilot = PilotKind::Player;
        p_ship.position = sov.position + Vec3::new(0.0, 40.0, -350.0);
        sim.world.player_mut().in_ship_id = Some(p_ship.id);
    }
    let prev_len = sim.world.starfighters.len();
    step_idle(&mut sim, 1);
    let dom_after = sim
        .world
        .starfighters
        .iter()
        .filter(|f| f.alive && f.pilot == PilotKind::Ai && f.faction == Faction::Dominion)
        .count();
    assert_eq!(
        dom_after,
        dom_before + 2,
        "approaching < 520m must scramble exactly 2 defending AI interceptors"
    );
    assert!(
        sim.world.capital_ships[1].scramble_cooldown > 27.0,
        "scramble must trigger 28s cooldown"
    );
    assert_eq!(sim.control_alert_text, "ENEMY INTERCEPTORS SCRAMBLED");

    let exit_dir = sov.rotation.right().normalize_or_zero();
    for f in &sim.world.starfighters[prev_len..] {
        assert_eq!(f.faction, Faction::Dominion);
        let vdir = f.velocity.normalize_or_zero();
        assert!(
            vdir.dot(exit_dir) > 0.99,
            "scrambled interceptor must fly straight out +X hangar mouth"
        );
        let loc = sov.world_to_local(f.position);
        assert!(
            loc.x > 25.0 && loc.z > -15.0 && loc.z < 59.0,
            "scrambled interceptor must spawn unobstructed in +X bay mouth ({loc:?})"
        );
    }

    // 2. Enemy trooper boarding interior also triggers scramble wave
    let mut sim_b = make_sim(43);
    for c in &mut sim_b.world.capital_ships {
        c.broadside_cooldown = 999.0;
        c.flak_cooldown = 999.0;
        c.scramble_cooldown = 0.0;
    }
    let dom_b_before = sim_b
        .world
        .starfighters
        .iter()
        .filter(|f| f.alive && f.pilot == PilotKind::Ai && f.faction == Faction::Dominion)
        .count();
    let sov_b = sim_b.world.capital_ships[1].clone();
    {
        let p = sim_b.world.player_mut();
        p.in_ship_id = None;
        p.on_cruiser_hangar = Some(1);
        p.position = sov_b.hangar_center_world();
    }
    step_idle(&mut sim_b, 1);
    let dom_b_after = sim_b
        .world
        .starfighters
        .iter()
        .filter(|f| f.alive && f.pilot == PilotKind::Ai && f.faction == Faction::Dominion)
        .count();
    assert_eq!(
        dom_b_after,
        dom_b_before + 2,
        "boarding enemy cruiser must scramble 2 defending AI interceptors"
    );
    assert_eq!(sim_b.control_alert_text, "ENEMY INTERCEPTORS SCRAMBLED");
}

#[test]
fn prd041_cripple_triggers_45_ticket_shock_once_breakup_and_halts_ops() {
    let mut sim = make_sim(42);
    sim.dominion_tickets = 120;
    sim.player_score = 0;
    silence_cruisers(&mut sim);
    sim.world.capital_ships[1].player_contributed = true;
    sim.world.capital_ships[1].hull = 0.0;
    sim.world.explosions.clear();
    step_idle(&mut sim, 1);
    assert_eq!(
        sim.dominion_tickets, 75,
        "crippling IDS SOVEREIGN must deduct exactly 45 Dominion tickets (120 -> 75)"
    );
    assert!(sim.world.capital_ships[1].destroyed_notified);
    assert!(sim.world.capital_ships[1].hull_breakup_timer > 5.0);
    assert_eq!(
        sim.control_alert_text,
        "IDS SOVEREIGN CRIPPLED // -45 TICKETS"
    );
    assert!(
        sim.player_score >= 500,
        "contributing player must receive +500 score on cruiser cripple"
    );
    assert!(
        !sim.world.capital_ships[1].turrets_powered(),
        "crippled cruiser turrets must stay offline"
    );

    // Verify breakup chain explosions fire and ticket shock NEVER double-triggers
    let exp_init = sim.world.explosions.len();
    sim.world.capital_ships[1].broadside_cooldown = 0.0;
    sim.world.capital_ships[1].scramble_cooldown = 0.0;
    disable_ships(&mut sim, false);
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
        t.respawn_timer = 999.0;
    }
    disable_tanks(&mut sim);
    sim.world.projectiles.clear();
    step_idle(&mut sim, 90);
    assert_eq!(
        sim.dominion_tickets, 75,
        "ticket shock must fire exactly once"
    );
    assert!(
        sim.world.explosions.len() > exp_init,
        "multi-stage breakup chain explosions must spawn along crippled hull"
    );
    assert!(
        sim.world.projectiles.is_empty(),
        "crippled cruiser must not fire broadsides or turret salvos"
    );
    assert!(
        sim.world
            .starfighters
            .iter()
            .all(|f| !f.alive || f.faction != Faction::Dominion),
        "crippled cruiser must not scramble interceptors"
    );

    // Verify clamping >= 0 tips match cleanly to Victory when < 45 tickets remain
    let mut sim_v = make_sim(44);
    sim_v.dominion_tickets = 30;
    sim_v.world.capital_ships[1].hull = 0.0;
    step_idle(&mut sim_v, 1);
    assert_eq!(sim_v.dominion_tickets, 0);
    assert_eq!(sim_v.game_phase, GamePhase::Victory);
}
