use super::helpers::*;

#[test]
fn boarding_flight_ascent_reentry_and_disembarking_work_continuously() {
    let mut sim = make_sim(7);

    // Move player right next to Vanguard Pad Alpha's parked starfighter
    let pad_ship_pos = sim
        .world
        .starfighters
        .iter()
        .find(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
        .expect("parked Vanguard ship")
        .position;
    sim.world.player_mut().position = pad_ship_pos + Vec3::new(6.0, 0.0, 0.0);

    // Press E -> seamlessly board starfighter
    let (events, _) = press_key(&mut sim, Key::E);
    assert!(sim.world.player().in_ship_id.is_some());
    assert!(events.iter().any(|c| c.event == SoundEvent::ShipBoard));

    // Pitch steeply up (+75 deg) and hold W + Shift afterburner boost -> climb from ground to Low Orbit!
    let ship_id = sim.world.player().in_ship_id.unwrap();
    sim.world.fighter_by_id_mut(ship_id).unwrap().pitch = 1.28;
    let mut climb_input = key_input(Key::W);
    climb_input.set_key(Key::Shift, true);
    let mut saw_cloud_deck = false;
    for _ in 0..840 {
        // 14 seconds at 60 Hz
        sim.step(1.0 / 60.0, &climb_input);
        let y = sim.world.fighter_by_id(ship_id).unwrap().position.y;
        if AltitudeRegime::from_altitude(y) == AltitudeRegime::CloudDeck {
            saw_cloud_deck = true;
        }
    }
    let peak_y = sim.world.fighter_by_id(ship_id).unwrap().position.y;
    assert!(saw_cloud_deck, "must fly continuously through CloudDeck");
    assert!(
        peak_y > 3000.0,
        "expected continuous boost climb to reach Low Orbit (>3000m) in <=14s, got {peak_y}m"
    );

    // Dive fast straight down through Upper Atmosphere -> triggers reentry_intensity & ReentryWhoosh!
    {
        let s = sim.world.fighter_by_id_mut(ship_id).unwrap();
        s.position = Vec3::new(0.0, 2600.0, 0.0);
        s.pitch = -1.25;
        s.speed = 320.0;
        s.velocity = Vec3::new(0.0, -240.0, 0.0);
    }
    let mut max_reentry = 0.0f32;
    let mut heard_reentry = false;
    for _ in 0..90 {
        let (ev, audio) = sim.step(1.0 / 60.0, &climb_input);
        max_reentry = max_reentry.max(audio.reentry_intensity);
        if ev.iter().any(|c| c.event == SoundEvent::ReentryWhoosh) {
            heard_reentry = true;
        }
    }
    assert!(
        max_reentry > 0.4,
        "expected reentry plasma glow > 0.4, got {max_reentry}"
    );
    assert!(heard_reentry, "expected ReentryWhoosh sound event");

    // Fly into VCS RESOLUTE's open hangar bay slowly and disembark via E!
    let hangar_pos = sim.world.capital_ships[0].hangar_center_world();
    {
        let s = sim.world.fighter_by_id_mut(ship_id).unwrap();
        s.position = hangar_pos;
        s.speed = 12.0;
        s.velocity = Vec3::ZERO;
        s.throttle = 0.0;
    }
    let (ev, _) = press_key(&mut sim, Key::E);
    assert!(ev.iter().any(|c| c.event == SoundEvent::ShipBoard));
    assert!(sim.world.player().in_ship_id.is_none());
    assert_eq!(sim.world.player().on_cruiser_hangar, Some(0));
}

#[test]
fn starfighter_boost_auto_spools_from_zero_and_low_hover_auto_levels() {
    let mut sim = make_sim(204);
    let pad_idx = parked_ship_idx(&sim, Faction::Vanguard);
    let ship_id = sim.world.starfighters[pad_idx].id;
    let gy = sim.world.ground_support_y(0.0, 0.0);
    sim.world.player_mut().in_ship_id = Some(ship_id);
    {
        let s = &mut sim.world.starfighters[pad_idx];
        s.pilot = PilotKind::Player;
        s.alive = true;
        s.position = Vec3::new(0.0, gy + 12.0, 0.0);
        s.throttle = 0.0;
        s.speed = 0.0;
        s.pitch = 0.45;
        s.velocity = Vec3::new(0.0, -8.0, 0.0);
    }

    // Low-altitude hover with no pitch input gently auto-levels pitch toward 0 and damps vy
    step_idle(&mut sim, 30);
    assert!(
        sim.world.starfighters[pad_idx].pitch.abs() < 0.18,
        "low-altitude hover should auto-level pitch, got {}",
        sim.world.starfighters[pad_idx].pitch
    );

    // Holding Shift from throttle == 0.0 immediately spools throttle >= 0.75 & activates boost
    sim.world.starfighters[pad_idx].throttle = 0.0;
    sim.world.starfighters[pad_idx].speed = 0.0;
    press_key(&mut sim, Key::Shift);
    let s = &sim.world.starfighters[pad_idx];
    assert!(s.boosting, "Shift should engage boost from parked/hover");
    assert!(
        s.throttle >= 0.75,
        "Shift should auto-spool throttle >= 0.75 from 0, got {}",
        s.throttle
    );
}

#[test]
fn boarding_covers_parked_friendly_enemy_hijack_allied_ai_transfer_and_rejects_enemy_ai() {
    let make_board_sim = |seed: u64| {
        let mut sim = make_sim(seed);
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        disable_tanks(&mut sim);
        sim.world.player_mut().spawn_invuln_timer = 10.0;
        sim
    };

    // 1. Parked friendly ship within 22 m -> "[E] BOARD STRIKER", Vanguard chassis
    {
        let mut sim = make_board_sim(601);
        let van_pad_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| {
                s.faction == Faction::Vanguard
                    && s.pilot == PilotKind::Parked
                    && s.home_pad.is_some()
            })
            .unwrap();
        let ship_id = sim.world.starfighters[van_pad_idx].id;
        let ship_pos = sim.world.starfighters[van_pad_idx].position;
        sim.world.player_mut().position = ship_pos + Vec3::new(19.5, 0.0, 0.0);
        step_idle(&mut sim, 1);
        assert_eq!(sim.interact_prompt.as_deref(), Some("[E] BOARD STRIKER"));
        press_key(&mut sim, Key::E);
        assert_eq!(sim.world.player().in_ship_id, Some(ship_id));
        assert_eq!(
            sim.world.starfighters[van_pad_idx].mesh_id(),
            MeshId::VanguardFighter
        );
    }

    // 2a. Hijack empty enemy ship on Dominion ground pad -> preserves DominionFighter chassis, flips faction, awards +75 SHIP HIJACKED & kill feed
    {
        let mut sim = make_board_sim(602);
        let dom_pad_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| {
                s.faction == Faction::Dominion
                    && s.pilot == PilotKind::Parked
                    && s.home_pad.is_some()
            })
            .unwrap();
        let ship_id = sim.world.starfighters[dom_pad_idx].id;
        let ship_pos = sim.world.starfighters[dom_pad_idx].position;
        sim.world.player_mut().position = ship_pos + Vec3::new(10.0, 0.0, 0.0);
        step_idle(&mut sim, 1);
        assert_eq!(
            sim.interact_prompt.as_deref(),
            Some("[E] HIJACK ENEMY STRIKER")
        );
        press_key(&mut sim, Key::E);
        assert_eq!(sim.world.player().in_ship_id, Some(ship_id));
        let ship = &sim.world.starfighters[dom_pad_idx];
        assert_eq!(ship.pilot, PilotKind::Player);
        assert_eq!(ship.faction, Faction::Vanguard);
        assert_eq!(ship.chassis_faction, Faction::Dominion);
        assert_eq!(ship.mesh_id(), MeshId::DominionFighter);
        assert!(
            sim.score_popups
                .iter()
                .any(|p| p.text == "SHIP HIJACKED" && p.points == 75)
        );
        assert!(
            sim.kill_feed
                .iter()
                .any(|e| e.text.contains("HIJACKED") && e.text.contains("DOMINION"))
        );
        sim.first_person = false;
        let snap = build_snap(&sim);
        assert!(
            snap.opaque
                .iter()
                .any(|inst| inst.mesh == MeshId::DominionFighter)
        );
    }

    // 2b. Hijack empty enemy ship parked inside IDS SOVEREIGN's open orbital hangar bay (Dominion Interceptor!)
    {
        let mut sim = make_board_sim(603);
        let dom_hangar_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| {
                s.faction == Faction::Dominion
                    && s.pilot == PilotKind::Parked
                    && s.home_cruiser == Some(1)
            })
            .unwrap();
        let ship_id = sim.world.starfighters[dom_hangar_idx].id;
        let deck_pos = sim.world.starfighters[dom_hangar_idx].position;
        sim.world.player_mut().position = deck_pos + Vec3::new(6.0, -2.0, 0.0);
        sim.world.player_mut().on_cruiser_hangar = Some(1);
        step_idle(&mut sim, 1);
        assert_eq!(
            sim.interact_prompt.as_deref(),
            Some("[E] HIJACK ENEMY INTERCEPTOR")
        );
        press_key(&mut sim, Key::E);
        assert_eq!(sim.world.player().in_ship_id, Some(ship_id));
        assert_eq!(
            sim.world.starfighters[dom_hangar_idx].faction,
            Faction::Vanguard
        );
        assert_eq!(
            sim.world.starfighters[dom_hangar_idx].mesh_id(),
            MeshId::DominionFighter
        );
    }

    // 3. Take command of nearby allied AI-piloted ship (<= 35 m AND aimed <= 75 m) preserving live momentum!
    for (dist, aim_at_ship) in [(28.0f32, false), (62.0f32, true)] {
        let mut sim = make_board_sim(604);
        disable_ships(&mut sim, true);
        let ally_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Ai)
            .unwrap();
        let ship_id = sim.world.starfighters[ally_idx].id;
        let base = Vec3::new(0.0, sim.world.map.terrain_height(0.0, 0.0), 0.0);
        place_player(&mut sim, base, 0.0, 0.0);
        let ally_pos = if aim_at_ship {
            base + Vec3::new(0.0, 1.62, -dist)
        } else {
            base + Vec3::new(dist, 4.0, 0.0)
        };
        {
            let s = &mut sim.world.starfighters[ally_idx];
            s.position = ally_pos;
            s.speed = 140.0;
            s.rotation = Quat::from_rotation_y(0.4);
            s.velocity = s.rotation.forward() * 140.0;
            s.visual_bank = 0.32;
        }
        let expected_cmd =
            BoardingKind::CommandAlliedAi.fighter_prompt(sim.world.starfighters[ally_idx].class);
        step_idle(&mut sim, 1);
        assert_eq!(sim.interact_prompt.as_deref(), Some(expected_cmd));
        {
            let s = &mut sim.world.starfighters[ally_idx];
            s.position = ally_pos;
            s.speed = 140.0;
            s.velocity = s.rotation.forward() * 140.0;
        }
        press_key(&mut sim, Key::E);
        assert_eq!(sim.world.player().in_ship_id, Some(ship_id));
        let s = &sim.world.starfighters[ally_idx];
        assert_eq!(s.pilot, PilotKind::Player);
        assert!(s.speed >= 120.0 && s.velocity.length() >= 120.0 && s.throttle >= 0.80);
    }

    // 4. Empty friendly Landing Pad AND empty friendly Cruiser Hangar -> remote transfer to nearest allied AI ship!
    for in_hangar in [false, true] {
        let mut sim = make_board_sim(605);
        disable_ships(&mut sim, true);
        if in_hangar {
            let h_pos = sim.world.capital_ships[0].hangar_center_world();
            sim.world.player_mut().position = h_pos;
            sim.world.player_mut().on_cruiser_hangar = Some(0);
        } else {
            sim.world.player_mut().position =
                sim.world.landing_pads[0].position + Vec3::new(4.0, 0.8, 0.0);
        }
        for s in &mut sim.world.starfighters {
            if s.pilot == PilotKind::Ai && s.faction == Faction::Vanguard {
                s.position = Vec3::new(400.0, 1800.0, 400.0);
                s.speed = 150.0;
                s.velocity = s.rotation.forward() * 150.0;
            }
        }
        step_idle(&mut sim, 1);
        assert!(
            sim.interact_prompt
                .as_deref()
                .is_some_and(|p| p.starts_with("[E] TRANSFER TO "))
        );
        press_key(&mut sim, Key::E);
        let boarded_id = sim
            .world
            .player()
            .in_ship_id
            .expect("transfer into allied AI ship");
        let s = sim.world.fighter_by_id(boarded_id).unwrap();
        assert_eq!(s.pilot, PilotKind::Player);
        assert_eq!(s.faction, Faction::Vanguard);
        assert!(s.speed >= 120.0 && s.throttle >= 0.8);

        let ship_idx = sim
            .world
            .starfighters
            .iter()
            .position(|f| f.id == boarded_id)
            .unwrap();
        if !in_hangar {
            sim.world.player_mut().in_ship_id = None;
            sim.world.starfighters[ship_idx].pilot = PilotKind::Parked;
        }
        sim.world.starfighters[ship_idx].alive = false;
        sim.world.starfighters[ship_idx].respawn_timer = 0.0;
        step_idle(&mut sim, 1);
        assert_eq!(sim.world.starfighters[ship_idx].pilot, PilotKind::Ai);
        if in_hangar {
            assert!(sim.world.starfighters[ship_idx].alive);
        }
    }

    // 5. Hard safety rule: NEVER board an occupied enemy AI starfighter, even at 5 m directly in front!
    {
        let mut sim = make_board_sim(606);
        for s in &mut sim.world.starfighters {
            if s.pilot == PilotKind::Parked || s.faction == Faction::Vanguard {
                s.alive = false;
                s.respawn_timer = 999.0;
            }
        }
        let dom_ai_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.faction == Faction::Dominion && s.pilot == PilotKind::Ai)
            .unwrap();
        let base = Vec3::new(0.0, sim.world.map.terrain_height(0.0, 0.0), 0.0);
        place_player(&mut sim, base, 0.0, 0.0);
        sim.world.starfighters[dom_ai_idx].position = base + Vec3::new(0.0, 1.62, -5.0);
        assert!(
            sim.world
                .find_boarding_candidate(
                    sim.world.player().position,
                    sim.world.player().aim_dir(),
                    Faction::Vanguard
                )
                .is_none()
        );
        press_key(&mut sim, Key::E);
        assert!(sim.interact_prompt.is_none());
        assert!(sim.world.player().in_ship_id.is_none());
        assert_eq!(sim.world.starfighters[dom_ai_idx].pilot, PilotKind::Ai);
        assert_eq!(
            sim.world.starfighters[dom_ai_idx].faction,
            Faction::Dominion
        );
    }
}

#[test]
fn distant_tank_firing_emits_zero_full_volume_explosions_and_nearby_shells_spatialize() {
    let make_isolated_sim = |seed: u64| -> Simulation {
        let mut sim = make_sim(seed);
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        disable_ships(&mut sim, false);
        sim.world.projectiles.clear();
        sim.world.explosions.clear();
        sim
    };

    let idle = InputState::default();

    // 1. Live AI Hover Tank firing ~450 m away from player emits ZERO explosion cues!
    {
        let mut sim = make_isolated_sim(701);
        let p_y = sim.world.map.terrain_height(0.0, -450.0);
        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(0.0, p_y, -450.0);
            p.yaw = 0.0;
            p.pitch = 0.0;
        }
        // Place both Hover Tanks in clear open view of each other ~450 m away from the player
        let t0_y = sim.world.map.terrain_height(-30.0, 0.0) + 1.45;
        let t1_y = sim.world.map.terrain_height(30.0, 0.0) + 1.45;
        sim.world.hover_tanks[0].position = Vec3::new(-30.0, t0_y, 0.0);
        sim.world.hover_tanks[0].fire_cooldown = 0.0;
        sim.world.hover_tanks[1].position = Vec3::new(30.0, t1_y, 0.0);
        sim.world.hover_tanks[1].fire_cooldown = 0.0;
        // Also seed a direct ground-impacting AI TankShell 450 m away
        let g0 = sim.world.map.terrain_height(0.0, 0.0);
        sim.world.spawn_projectile(Projectile {
            origin: Vec3::new(0.0, g0 + 10.0, 0.0),
            ..make_proj(
                Vec3::new(0.0, g0 + 2.0, 0.0),
                Vec3::new(0.0, -260.0, 0.0),
                Faction::Dominion,
                ProjectileKind::TankShell,
                false,
                65.0,
                6.5,
                2.0,
            )
        });

        let mut tank_fired = false;
        let mut saw_visual_explosion = false;
        let mut full_vol_explosions = 0usize;
        let mut any_explosions = 0usize;
        for _ in 0..120 {
            let (cues, _) = sim.step(1.0 / 60.0, &idle);
            if sim
                .world
                .projectiles
                .iter()
                .any(|p| p.kind == ProjectileKind::TankShell)
            {
                tank_fired = true;
            }
            if !sim.world.explosions.is_empty() {
                saw_visual_explosion = true;
            }
            for c in cues {
                if c.event == SoundEvent::Explosion {
                    any_explosions += 1;
                    if c.gain >= 0.5 {
                        full_vol_explosions += 1;
                    }
                }
            }
        }
        assert!(
            tank_fired && saw_visual_explosion,
            "expected distant Hover Tanks to fire shells and detonate visually"
        );
        assert_eq!(
            full_vol_explosions, 0,
            "distant Hover Tank fire 450 m away must emit ZERO full-volume explosions"
        );
        assert_eq!(
            any_explosions, 0,
            "distant Hover Tank fire 450 m away must be completely silent"
        );
    }

    // 2. Ground TankShell impact while player is in Low Orbit (3600 m) is completely silent!
    {
        let mut sim = make_isolated_sim(702);
        disable_tanks(&mut sim);
        sim.world.player_mut().position = Vec3::new(0.0, 3600.0, 0.0);
        let g0 = sim.world.map.terrain_height(0.0, 0.0);
        sim.world.spawn_projectile(Projectile {
            origin: Vec3::new(0.0, g0 + 10.0, 0.0),
            ..make_proj(
                Vec3::new(0.0, g0 + 2.0, 0.0),
                Vec3::new(0.0, -260.0, 0.0),
                Faction::Dominion,
                ProjectileKind::TankShell,
                false,
                65.0,
                6.5,
                2.0,
            )
        });
        let (cues, _) = sim.step(1.0 / 60.0, &idle);
        assert!(
            !cues.iter().any(|c| c.event == SoundEvent::Explosion),
            "ground tank shell impact must be silent from Low Orbit"
        );
    }

    // 3. Nearby & mid-range TankShell impacts attenuate & stereo-pan accurately!
    {
        let mut sim = make_isolated_sim(703);
        disable_tanks(&mut sim);
        let p_y = sim.world.map.terrain_height(0.0, 0.0);
        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(0.0, p_y, 0.0);
            p.yaw = 0.0; // Facing North (-Z), right is +X
            p.pitch = 0.0;
        }

        // Mid-range 120 m right -> subtle attenuated right-panned cue
        let r_y = sim.world.map.terrain_height(120.0, 0.0);
        sim.world.spawn_projectile(Projectile {
            origin: Vec3::new(120.0, r_y + 10.0, 0.0),
            ..make_proj(
                Vec3::new(120.0, r_y + 1.5, 0.0),
                Vec3::new(0.0, -260.0, 0.0),
                Faction::Dominion,
                ProjectileKind::TankShell,
                false,
                65.0,
                6.5,
                2.0,
            )
        });
        let (cues_mid, _) = sim.step(1.0 / 60.0, &idle);
        let mid_exp = cues_mid
            .iter()
            .find(|c| c.event == SoundEvent::Explosion)
            .expect("120 m tank shell must produce attenuated rumble");
        assert!(
            mid_exp.gain > 0.015 && mid_exp.gain < 0.25,
            "120 m shell gain expected in (0.015, 0.25), got {}",
            mid_exp.gain
        );
        assert!(
            mid_exp.pan > 0.7,
            "120 m right shell expected pan > 0.7, got {}",
            mid_exp.pan
        );

        // Close 20 m left -> full gain (1.0) and strong left pan (< -0.7)
        let l_y = sim.world.map.terrain_height(-20.0, 0.0);
        sim.world.spawn_projectile(Projectile {
            origin: Vec3::new(-20.0, l_y + 10.0, 0.0),
            ..make_proj(
                Vec3::new(-20.0, l_y + 1.5, 0.0),
                Vec3::new(0.0, -260.0, 0.0),
                Faction::Dominion,
                ProjectileKind::TankShell,
                false,
                65.0,
                6.5,
                2.0,
            )
        });
        let (cues_near, _) = sim.step(1.0 / 60.0, &idle);
        let near_exp = cues_near
            .iter()
            .find(|c| c.event == SoundEvent::Explosion)
            .expect("20 m tank shell must produce full-gain left-panned explosion");
        assert_eq!(near_exp.gain, 1.0);
        assert!(
            near_exp.pan < -0.7,
            "20 m left shell expected pan < -0.7, got {}",
            near_exp.pan
        );
    }
}

#[test]
fn hover_tank_staging_boarding_hijack_allied_ai_and_enemy_ai_rejection() {
    // 1. World stages MapSize-scaled Hover Tanks clear of structures & pads across seeds
    for seed in [42u64, 101, 202, 303, 404, 505] {
        let world = World::new(seed);
        let roster = crate::world::roster_for_size(world.map.map_size, world.arch.is_indoor_base);
        assert_eq!(
            world.hover_tanks.len(),
            roster.hover_tanks_per_side() * 2,
            "seed {seed}: expected scaled tank count"
        );
        let parked: Vec<_> = world
            .hover_tanks
            .iter()
            .filter(|t| t.pilot == PilotKind::Parked)
            .collect();
        let ai: Vec<_> = world
            .hover_tanks
            .iter()
            .filter(|t| t.pilot == PilotKind::Ai)
            .collect();
        assert_eq!(
            parked.len(),
            roster.parked_tanks_per_side * 2,
            "seed {seed}: expected scaled parked tanks"
        );
        assert_eq!(
            ai.len(),
            roster.ai_tanks_per_side * 2,
            "seed {seed}: expected scaled AI tanks"
        );
        for t in parked {
            let g = Vec3::new(
                t.position.x,
                world.ground_support_y(t.position.x, t.position.z),
                t.position.z,
            );
            assert!(
                !world.overlaps_any_structure(g, 3.6, 3.2),
                "seed {seed}: parked tank at {:?} overlaps structure",
                t.position
            );
            for pad in &world.landing_pads {
                let d = Vec2::new(t.position.x - pad.position.x, t.position.z - pad.position.z)
                    .length();
                assert!(
                    d >= pad.spec.radius + 5.0,
                    "seed {seed}: parked tank too close to landing pad (d={d})"
                );
            }
        }
    }

    let make_tank_sim = |seed: u64| {
        let mut sim = make_sim(seed);
        for t in sim.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        sim.world.player_mut().spawn_invuln_timer = 10.0;
        sim
    };

    // 2. Board parked friendly Hover Tank (<= 14 m) -> "[E] BOARD HOVER TANK"
    {
        let mut sim = make_tank_sim(801);
        let parked_idx = parked_tank_idx(&sim, Faction::Vanguard);
        let tank_id = sim.world.hover_tanks[parked_idx].id;
        sim.world.player_mut().position =
            sim.world.hover_tanks[parked_idx].position + Vec3::new(11.5, 0.0, 0.0);
        step_idle(&mut sim, 1);
        assert_eq!(sim.interact_prompt.as_deref(), Some("[E] BOARD HOVER TANK"));

        let (ev, _) = press_key(&mut sim, Key::E);
        assert_eq!(sim.world.player().in_tank_id, Some(tank_id));
        assert!(sim.world.player().in_ship_id.is_none());
        assert_eq!(sim.world.hover_tanks[parked_idx].pilot, PilotKind::Player);
        assert!(ev.iter().any(|c| c.event == SoundEvent::ShipBoard));
    }

    // 3. Hijack empty Dominion Hover Tank (<= 14 m) -> flips faction, preserves Dominion chassis_faction, +75 popup & kill feed!
    {
        let mut sim = make_tank_sim(802);
        let dom_parked_idx = parked_tank_idx(&sim, Faction::Dominion);
        let tank_id = sim.world.hover_tanks[dom_parked_idx].id;
        sim.world.player_mut().position =
            sim.world.hover_tanks[dom_parked_idx].position + Vec3::new(10.0, 0.0, 0.0);
        step_idle(&mut sim, 1);
        assert_eq!(
            sim.interact_prompt.as_deref(),
            Some("[E] HIJACK ENEMY HOVER TANK")
        );

        press_key(&mut sim, Key::E);
        assert_eq!(sim.world.player().in_tank_id, Some(tank_id));
        let tank = &sim.world.hover_tanks[dom_parked_idx];
        assert_eq!(
            (tank.pilot, tank.faction, tank.chassis_faction),
            (PilotKind::Player, Faction::Vanguard, Faction::Dominion)
        );
        assert!(
            sim.score_popups
                .iter()
                .any(|p| p.text == "TANK HIJACKED" && p.points == 75)
        );
        assert!(
            sim.kill_feed
                .iter()
                .any(|k| k.text.contains("HIJACKED DOMINION HOVER TANK"))
        );
    }

    // 4. Take command of allied AI Hover Tank (<= 18 m)
    {
        let mut sim = make_tank_sim(803);
        let ally_ai_idx = sim
            .world
            .hover_tanks
            .iter()
            .position(|t| t.faction == Faction::Vanguard && t.pilot == PilotKind::Ai)
            .unwrap();
        let tank_id = sim.world.hover_tanks[ally_ai_idx].id;
        sim.world.player_mut().position =
            sim.world.hover_tanks[ally_ai_idx].position + Vec3::new(15.5, 0.0, 0.0);
        step_idle(&mut sim, 1);
        assert_eq!(
            sim.interact_prompt.as_deref(),
            Some("[E] TAKE COMMAND OF HOVER TANK")
        );
        press_key(&mut sim, Key::E);
        assert_eq!(sim.world.player().in_tank_id, Some(tank_id));
        assert_eq!(sim.world.hover_tanks[ally_ai_idx].pilot, PilotKind::Player);
    }

    // 5. Strictly REJECT occupied enemy AI Hover Tank even at 5 m!
    {
        let mut sim = make_tank_sim(804);
        let enemy_ai_idx = sim
            .world
            .hover_tanks
            .iter()
            .position(|t| t.faction == Faction::Dominion && t.pilot == PilotKind::Ai)
            .unwrap();
        sim.world.player_mut().position =
            sim.world.hover_tanks[enemy_ai_idx].position + Vec3::new(5.0, 0.0, 0.0);
        for s in &mut sim.world.starfighters {
            s.position += Vec3::new(0.0, 900.0, 0.0);
        }
        step_idle(&mut sim, 1);
        assert!(sim.interact_prompt.is_none());
        press_key(&mut sim, Key::E);
        assert!(sim.world.player().in_tank_id.is_none());
        assert_eq!(sim.world.hover_tanks[enemy_ai_idx].pilot, PilotKind::Ai);
    }

    // 6. Closest-vehicle arbitration: closer Hover Tank beats Starfighter and vice versa
    {
        let mut sim = make_tank_sim(805);
        let ship_idx = parked_ship_idx(&sim, Faction::Vanguard);
        let tank_idx = parked_tank_idx(&sim, Faction::Vanguard);
        let anchor = Vec3::new(0.0, sim.world.ground_support_y(0.0, 0.0), 0.0);
        sim.world.starfighters[ship_idx].position = anchor + Vec3::new(12.0, 2.4, 0.0);
        sim.world.hover_tanks[tank_idx].position = anchor + Vec3::new(-7.0, 1.45, 0.0);
        sim.world.player_mut().position = anchor;
        step_idle(&mut sim, 1);
        assert_eq!(sim.interact_prompt.as_deref(), Some("[E] BOARD HOVER TANK"));

        sim.world.player_mut().position = anchor + Vec3::new(9.0, 0.0, 0.0);
        step_idle(&mut sim, 1);
        let exp_prompt =
            BoardingKind::BoardParked.fighter_prompt(sim.world.starfighters[ship_idx].class);
        assert_eq!(sim.interact_prompt.as_deref(), Some(exp_prompt));
    }
}

#[test]
fn hover_tank_driving_weapons_engineer_repair_capture_disembark_and_respawn_lifecycle() {
    let press_e = key_input(Key::E);

    let mut sim = make_sim_ovr(
        812,
        MapOverrides {
            biome: Some(crate::terrain_math::BiomeId::RedCanyon),
            archetype: Some(crate::terrain_math::MapArchetype::CanyonCitadel),
            ..MapOverrides::default()
        },
    );
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
        t.respawn_timer = 999.0;
    }
    // Keep AI tanks far/inactive unless explicitly tested
    for t in &mut sim.world.hover_tanks {
        t.fire_cooldown = 99.0;
    }

    // Board Vanguard parked tank and place on open central area
    let tank_idx = parked_tank_idx(&sim, Faction::Vanguard);
    let tank_id = sim.world.hover_tanks[tank_idx].id;
    let open_pos = sim.world.command_posts[2].position + Vec3::new(0.0, 1.45, 0.0);
    sim.world.hover_tanks[tank_idx].position = open_pos;
    sim.world.hover_tanks[tank_idx].yaw = 0.0;
    sim.world.hover_tanks[tank_idx].turret_yaw = 0.0;
    sim.world.hover_tanks[tank_idx].turret_pitch = 0.0;
    sim.world.player_mut().position = open_pos + Vec3::new(4.0, 0.0, 0.0);
    sim.step(1.0 / 60.0, &press_e);
    assert_eq!(sim.world.player().in_tank_id, Some(tank_id));

    // 1. WASD + Shift hover drive & independent turret yaw/pitch + terrain height tracking
    let start_pos = sim.world.hover_tanks[tank_idx].position;
    let mut drive_in = key_input(Key::W);
    drive_in.set_key(Key::Shift, true);
    drive_in.mouse_delta = Vec2::new(6.0, -3.0);
    step_n(&mut sim, 30, &drive_in);
    let tank = &sim.world.hover_tanks[tank_idx];
    assert!(
        tank.position.distance(start_pos) > 8.0,
        "WASD + Shift must glide Hover Tank smoothly across terrain"
    );
    assert!(
        tank.boost < 0.95,
        "Shift repulsor boost must drain boost gauge"
    );
    assert!(
        tank.turret_pitch >= -0.22 && tank.turret_pitch <= 0.48 && tank.turret_pitch.abs() > 0.01,
        "turret pitch must respond and stay clamped in [-0.22..0.48]"
    );
    let expected_y = sim.world.ground_support_y(tank.position.x, tank.position.z) + 1.45;
    assert!(
        (tank.position.y - expected_y).abs() < 0.7,
        "hover tank must hug terrain height + 1.45 m"
    );

    // 2. Structure collision sliding: drive straight into a solid bunker -> never penetrates AABB!
    let bunker_idx = sim
        .world
        .structures
        .iter()
        .position(|s| s.mesh == MeshId::Bunker && s.blocks_movement)
        .expect("bunker structure");
    let b_aabb = sim.world.structures[bunker_idx].aabb;
    let b_center = (b_aabb.min + b_aabb.max) * 0.5;
    let approach = Vec3::new(
        b_center.x,
        sim.world.ground_support_y(b_center.x, b_aabb.max.z + 4.5) + 1.45,
        b_aabb.max.z + 4.5,
    );
    {
        let t = &mut sim.world.hover_tanks[tank_idx];
        t.position = approach;
        t.velocity = Vec3::ZERO;
        t.yaw = 0.0;
        t.turret_yaw = 0.0;
        t.turret_pitch = 0.0;
    }
    let fwd_in = key_input(Key::W);
    step_n(&mut sim, 40, &fwd_in);
    let after_pos = sim.world.hover_tanks[tank_idx].position;
    let bunker_obb = crate::physics::structure_obb(&sim.world.structures[bunker_idx]);
    assert!(
        bunker_obb
            .sphere_contact(after_pos + Vec3::new(0.0, 1.35, 0.0), 2.95)
            .is_none()
            && after_pos.z > b_center.z + 4.0,
        "hover tank must slide cleanly outside rotated bunker OBB (pos={after_pos:?}, center={b_center:?})"
    );

    // 3. Dual weapons: Primary Heavy Plasma Cannon (1.5x vs enemy Hover Tank) + Twin Coax Blasters
    let dom_tank_idx = parked_tank_idx(&sim, Faction::Dominion);
    let duel_base = sim.world.command_posts[2].position;
    let p_pos = Vec3::new(
        duel_base.x,
        sim.world.ground_support_y(duel_base.x, duel_base.z) + 1.45,
        duel_base.z,
    );
    let e_pos = Vec3::new(
        duel_base.x,
        sim.world.ground_support_y(duel_base.x, duel_base.z - 26.0) + 1.45,
        duel_base.z - 26.0,
    );
    {
        let t = &mut sim.world.hover_tanks[tank_idx];
        t.position = p_pos;
        t.velocity = Vec3::ZERO;
        t.yaw = 0.0;
        t.turret_yaw = 0.0;
        t.turret_pitch = 0.0;
        t.fire_cooldown = 0.0;
        t.coax_cooldown = 0.0;
        t.weapon_heat = 0.0;
        t.overheated = false;
    }
    {
        let dtank = &mut sim.world.hover_tanks[dom_tank_idx];
        dtank.alive = true;
        dtank.position = e_pos;
        dtank.health = dtank.max_health;
        dtank.shield = dtank.max_shield;
    }
    sim.world.projectiles.clear();
    let (ev_c, _) = press_key(&mut sim, Key::F);
    assert!(ev_c.iter().any(|c| c.event == SoundEvent::HeavyFire));
    assert!(sim.world.hover_tanks[tank_idx].fire_cooldown > 0.95);
    assert!(sim.world.hover_tanks[tank_idx].muzzle_flash_timer > 0.0);
    assert!(sim.world.hover_tanks[tank_idx].recoil_timer > 0.0);
    assert!(
        sim.world
            .projectiles
            .iter()
            .any(|p| p.kind == ProjectileKind::TankShell && p.owner_is_player),
        "Precision Cannon must spawn player TankShell"
    );
    let dom_ehp_before = sim.world.hover_tanks[dom_tank_idx].max_health
        + sim.world.hover_tanks[dom_tank_idx].max_shield;
    // Advance until TankShell strikes enemy D-9 IRONCLAD -> deals 85 * 1.5 = 127.5 dmg!
    step_idle(&mut sim, 15);
    let dom_ehp_after =
        sim.world.hover_tanks[dom_tank_idx].health + sim.world.hover_tanks[dom_tank_idx].shield;
    let dmg_dealt = dom_ehp_before - dom_ehp_after;
    assert!(
        (dmg_dealt - 127.5).abs() < 4.0,
        "M-4 Valkyrie Precision Cannon must apply 1.5x anti-armor dmg (127.5), got {dmg_dealt}"
    );

    // Fire Twin Rapid Coaxial Blasters via Q -> 2 bolts per burst + weapon_heat rises + BlasterFire!
    sim.world.projectiles.clear();
    let (ev_q, _) = press_key(&mut sim, Key::Q);
    assert!(ev_q.iter().any(|c| c.event == SoundEvent::BlasterFire));
    let coax_bolts = sim
        .world
        .projectiles
        .iter()
        .filter(|p| p.kind == ProjectileKind::InfantryBlaster && p.owner_is_player)
        .count();
    assert_eq!(coax_bolts, 2, "Twin Coaxial Blasters must fire 2 bolts");
    assert!(sim.world.hover_tanks[tank_idx].weapon_heat > 0.05);

    // 4. Engineer passive +12 HP/s auto-repair while driving Hover Tank (vs Trooper: 0)
    sim.world.hover_tanks[tank_idx].health = 240.0;
    sim.selected_class = InfantryClass::Trooper;
    step_idle(&mut sim, 60);
    assert!(
        (sim.world.hover_tanks[tank_idx].health - 240.0).abs() < 0.05,
        "Trooper must NOT passively repair Hover Tank hull"
    );
    sim.selected_class = InfantryClass::Engineer;
    step_idle(&mut sim, 60);
    assert!(
        (sim.world.hover_tanks[tank_idx].health - 252.0).abs() < 0.25,
        "Engineer must passively repair +12 HP/s while driving Hover Tank, got {}",
        sim.world.hover_tanks[tank_idx].health
    );

    // 5. Command Post capture from inside Hover Tank + HUD snapshot verifies in_tank & active_capture!
    let cp2_pos = sim.world.command_posts[2].position;
    sim.world.command_posts[2].owner = Faction::Neutral;
    sim.world.command_posts[2].capture_progress = 0.0;
    sim.world.hover_tanks[tank_idx].position = cp2_pos + Vec3::new(3.0, 1.45, 0.0);
    sim.world.hover_tanks[tank_idx].velocity = Vec3::ZERO;
    step_idle(&mut sim, 60);
    assert!(
        sim.world.command_posts[2].capture_progress > 0.1,
        "driving Hover Tank inside CP radius must advance capture_progress"
    );
    let snap = build_snap(&sim);
    assert!(snap.hud.in_tank);
    assert!(!snap.hud.in_ship);
    assert!(snap.hud.active_capture.is_some());

    // 6. Player Tank damage feedback (damage_flash + directional indicator)
    sim.damage_flash = 0.0;
    sim.damage_sources.clear();
    let tp = sim.world.hover_tanks[tank_idx].position;
    sim.world.spawn_projectile(Projectile {
        origin: tp + Vec3::new(0.0, 1.4, -20.0),
        ..make_proj(
            tp + Vec3::new(0.0, 1.4, -3.0),
            Vec3::new(0.0, 0.0, 220.0),
            Faction::Dominion,
            ProjectileKind::TankShell,
            false,
            40.0,
            0.0,
            1.0,
        )
    });
    step_idle(&mut sim, 1);
    assert!(
        sim.damage_flash > 0.2,
        "hit on player tank must trigger damage_flash"
    );
    assert!(
        !sim.damage_sources.is_empty(),
        "hit on player tank must push directional indicator"
    );

    // 7. Disembark anytime with E -> safe beside tank, parks tank cleanly
    let pre_exit_pos = sim.world.hover_tanks[tank_idx].position;
    sim.step(1.0 / 60.0, &press_e);
    assert!(sim.world.player().in_tank_id.is_none());
    assert_eq!(sim.world.hover_tanks[tank_idx].pilot, PilotKind::Parked);
    let exit_dist = (sim.world.player().position.xz() - pre_exit_pos.xz()).length();
    assert!(
        (3.4..=8.0).contains(&exit_dist),
        "disembark must place player safely beside tank (dist={exit_dist})"
    );

    // 8. Respawn lifecycle: destroyed former-AI tank returns to PilotKind::Ai; destroyed home-parked tank respawns parked restoring faction!
    let ai_idx = sim
        .world
        .hover_tanks
        .iter()
        .position(|t| t.home_cp.is_none() && t.faction == Faction::Vanguard)
        .unwrap();
    // Simulate player taking command, disembarking (so pilot == Parked, home_cp == None), then tank destroyed!
    sim.world.hover_tanks[ai_idx].pilot = PilotKind::Parked;
    sim.world.hover_tanks[ai_idx].alive = false;
    sim.world.hover_tanks[ai_idx].respawn_timer = 0.05;
    step_idle(&mut sim, 10);
    assert_eq!(
        sim.world.hover_tanks[ai_idx].pilot,
        PilotKind::Ai,
        "destroyed former-AI tank must return to PilotKind::Ai"
    );
    assert!(
        sim.world.hover_tanks[ai_idx].alive,
        "former-AI tank must respawn alive on its patrol lane"
    );

    // Home-parked hijacked Dominion tank destroyed -> respawns parked at CP4 with faction == Dominion!
    sim.world.hover_tanks[dom_tank_idx].faction = Faction::Vanguard;
    sim.world.hover_tanks[dom_tank_idx].pilot = PilotKind::Parked;
    sim.world.hover_tanks[dom_tank_idx].alive = false;
    sim.world.hover_tanks[dom_tank_idx].respawn_timer = 0.05;
    step_idle(&mut sim, 10);
    assert!(sim.world.hover_tanks[dom_tank_idx].alive);
    assert_eq!(sim.world.hover_tanks[dom_tank_idx].pilot, PilotKind::Parked);
    assert_eq!(
        sim.world.hover_tanks[dom_tank_idx].faction,
        Faction::Dominion
    );
    assert_eq!(
        sim.world.hover_tanks[dom_tank_idx].chassis_faction,
        Faction::Dominion
    );

    // 9. Tank destroyed while player inside -> kills player cleanly into GamePhase::Respawn!
    let tpos_kill = sim.world.hover_tanks[tank_idx].position;
    sim.world.player_mut().position = tpos_kill + Vec3::new(3.0, 0.0, 0.0);
    sim.step(1.0 / 60.0, &press_e);
    assert_eq!(sim.world.player().in_tank_id, Some(tank_id));
    sim.world.hover_tanks[tank_idx].health = 10.0;
    sim.world.hover_tanks[tank_idx].shield = 0.0;
    let kill_pos = sim.world.hover_tanks[tank_idx].position;
    sim.world.spawn_projectile(Projectile {
        origin: kill_pos + Vec3::new(0.0, 1.4, -15.0),
        ..make_proj(
            kill_pos + Vec3::new(0.0, 1.4, -2.5),
            Vec3::new(0.0, 0.0, 260.0),
            Faction::Dominion,
            ProjectileKind::TankShell,
            false,
            95.0,
            0.0,
            1.0,
        )
    });
    step_idle(&mut sim, 1);
    assert_eq!(
        sim.game_phase,
        GamePhase::Respawn,
        "destroying player-driven Hover Tank must transition cleanly to GamePhase::Respawn"
    );
    assert!(!sim.world.player().alive);
    assert!(sim.world.player().in_tank_id.is_none());
}

/// Stages a stationary player starfighter facing -Z at `origin` for deterministic lock-on tests.
fn stage_lock_ship(sim: &mut Simulation, p_idx: usize, origin: Vec3) {
    let ship_id = sim.world.starfighters[p_idx].id;
    sim.world.player_mut().in_ship_id = Some(ship_id);
    let s = &mut sim.world.starfighters[p_idx];
    s.pilot = PilotKind::Player;
    s.position = origin;
    s.velocity = Vec3::ZERO;
    s.speed = 0.0;
    s.throttle = 0.0;
    s.yaw = 0.0;
    s.pitch = 0.0;
    s.yaw_rate = 0.0;
    s.pitch_rate = 0.0;
    s.rotation = Quat::IDENTITY;
    s.locked_target = None;
    s.missile_lock = 0.0;
    s.missile_cooldown = 0.0;
    s.fire_cooldown = 0.0;
}

/// Stages a player Vanguard hover tank and a parked Dominion target tank `dist` m ahead (-Z).
fn stage_lock_tank_pair(sim: &mut Simulation, dist: f32) -> (usize, usize, u32) {
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
        t.respawn_timer = 999.0;
    }
    let vt_idx = parked_tank_idx(sim, Faction::Vanguard);
    let dt_idx = sim
        .world
        .hover_tanks
        .iter()
        .position(|t| t.faction == Faction::Dominion)
        .unwrap();
    let vt_id = sim.world.hover_tanks[vt_idx].id;
    let dt_id = sim.world.hover_tanks[dt_idx].id;
    let cp = sim.world.command_posts[2].position;
    let py = sim.world.ground_support_y(cp.x, cp.z) + 1.45;
    let ey = sim.world.ground_support_y(cp.x, cp.z - dist) + 1.45;
    sim.world.player_mut().in_tank_id = Some(vt_id);
    {
        let vt = &mut sim.world.hover_tanks[vt_idx];
        vt.pilot = PilotKind::Player;
        vt.position = Vec3::new(cp.x, py, cp.z);
        vt.yaw = 0.0;
        vt.turret_yaw = 0.0;
        vt.turret_pitch = 0.0;
        vt.fire_cooldown = 0.0;
        vt.coax_cooldown = 0.0;
        vt.missile_cooldown = 0.0;
    }
    {
        let dt = &mut sim.world.hover_tanks[dt_idx];
        dt.alive = true;
        dt.pilot = PilotKind::Parked;
        dt.position = Vec3::new(cp.x, ey, cp.z - dist);
    }
    (vt_idx, dt_idx, dt_id)
}

#[test]
fn prd032_no_passive_auto_lock_and_dumb_fire_across_fighter_tank_and_infantry() {
    // 1. Starfighter: 2 seconds facing enemy fighter directly ahead WITHOUT [X] -> zero passive lock + dumb-fire missile + zero off-axis laser snap
    let mut sim = make_sim(3201);
    let p_idx = parked_ship_idx(&sim, Faction::Vanguard);
    let e_idx = sim
        .world
        .starfighters
        .iter()
        .position(|s| s.faction == Faction::Dominion && s.alive)
        .unwrap();
    stage_lock_ship(&mut sim, p_idx, Vec3::new(0.0, 900.0, 0.0));
    for _ in 0..120 {
        let cur_p = sim.world.starfighters[p_idx].position;
        let e = &mut sim.world.starfighters[e_idx];
        e.alive = true;
        e.position = cur_p + Vec3::new(0.0, 0.0, -320.0);
        e.velocity = Vec3::ZERO;
        step_idle(&mut sim, 1);
    }
    assert_eq!(sim.active_locked_target(), None);
    assert_eq!(sim.active_lock_progress(), 0.0);
    assert!(sim.world.starfighters[p_idx].locked_target.is_none());
    assert_eq!(sim.world.starfighters[p_idx].missile_lock, 0.0);

    // Fire [Q] missile without lock -> MUST launch dumb-fire (homing_target == None)
    sim.world.projectiles.clear();
    press_key(&mut sim, Key::Q);
    let msl = sim
        .world
        .projectiles
        .iter()
        .find(|p| p.kind == ProjectileKind::Missile && p.owner_is_player)
        .expect("Starfighter [Q] should fire concussion missile");
    assert_eq!(msl.homing_target, None);

    // Verify twin lasers fire along boresight ray with zero off-axis snap toward an enemy 10 deg off-axis
    sim.world.projectiles.clear();
    let cur_p = sim.world.starfighters[p_idx].position;
    stage_lock_ship(&mut sim, p_idx, cur_p);
    sim.world.starfighters[e_idx].position =
        sim.world.starfighters[p_idx].position + Vec3::new(55.0, 0.0, -300.0);
    press_key(&mut sim, Key::F);
    let lasers: Vec<&Projectile> = sim
        .world
        .projectiles
        .iter()
        .filter(|p| p.kind == ProjectileKind::FighterLaser && p.owner_is_player)
        .collect();
    assert_eq!(lasers.len(), 2);
    let avg_dir = (lasers[0].velocity.normalize_or_zero() + lasers[1].velocity.normalize_or_zero())
        .normalize_or_zero();
    assert!(avg_dir.dot(sim.world.starfighters[p_idx].rotation.forward()) > 0.9995);

    // 2. Hover Tank: 2 seconds facing enemy Hover Tank WITHOUT [X] -> zero passive lock & dumb-fire [Q]
    let mut sim_t = make_sim(3202);
    stage_lock_tank_pair(&mut sim_t, 55.0);
    step_idle(&mut sim_t, 120);
    assert_eq!(sim_t.active_locked_target(), None);
    assert_eq!(sim_t.active_lock_progress(), 0.0);
    sim_t.world.projectiles.clear();
    press_key(&mut sim_t, Key::Q);
    assert!(
        sim_t
            .world
            .projectiles
            .iter()
            .filter(|p| p.owner_is_player)
            .all(|p| p.homing_target.is_none())
    );

    // 3. Infantry (Heavy & Jet): 2 seconds facing enemy tank WITHOUT [X] -> zero passive lock & dumb-fire rockets
    for cls in [InfantryClass::Heavy, InfantryClass::Jet] {
        let mut sim_i = make_sim(3203);
        sim_i.unlocked_jet = true;
        sim_i.selected_class = cls;
        for t in sim_i.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        let cp = sim_i.world.command_posts[2].position;
        let py = sim_i.world.ground_support_y(cp.x, cp.z);
        let ey = sim_i.world.ground_support_y(cp.x, cp.z - 42.0) + 1.45;
        place_player(&mut sim_i, Vec3::new(cp.x, py, cp.z), 0.0, 0.0);
        sim_i.world.player_mut().apply_class(cls);
        sim_i.world.player_mut().secondary_cooldown = 0.0;
        let dti = sim_i
            .world
            .hover_tanks
            .iter()
            .position(|t| t.faction == Faction::Dominion)
            .unwrap();
        sim_i.world.hover_tanks[dti].alive = true;
        sim_i.world.hover_tanks[dti].pilot = PilotKind::Parked;
        sim_i.world.hover_tanks[dti].position = Vec3::new(cp.x, ey, cp.z - 42.0);
        step_idle(&mut sim_i, 120);
        assert_eq!(sim_i.active_locked_target(), None);
        assert_eq!(sim_i.active_lock_progress(), 0.0);
        sim_i.world.projectiles.clear();
        press_key(&mut sim_i, Key::Q);
        let rocket = sim_i
            .world
            .projectiles
            .iter()
            .find(|p| {
                p.owner_is_player
                    && matches!(p.kind, ProjectileKind::Rocket | ProjectileKind::EmpRocket)
            })
            .expect("Heavy/Jet [Q] should fire rocket");
        assert_eq!(rocket.homing_target, None);
    }
}

#[test]
fn prd032_manual_x_designation_cycling_clearing_and_infiltrator_stealth() {
    // 1. Starfighter: closest-to-crosshair selection, cycling to second hostile, and clearing on empty sky
    let mut sim = make_sim(3204);
    let p_idx = parked_ship_idx(&sim, Faction::Vanguard);
    let dom_ships: Vec<usize> = sim
        .world
        .starfighters
        .iter()
        .enumerate()
        .filter(|(_, s)| s.faction == Faction::Dominion)
        .map(|(i, _)| i)
        .collect();
    assert!(dom_ships.len() >= 2);
    let (a_idx, b_idx) = (dom_ships[0], dom_ships[1]);
    let (a_id, b_id) = (
        sim.world.starfighters[a_idx].id,
        sim.world.starfighters[b_idx].id,
    );
    for (i, s) in sim.world.starfighters.iter_mut().enumerate() {
        if i != p_idx && i != a_idx && i != b_idx {
            s.alive = false;
            s.respawn_timer = 999.0;
        }
    }
    disable_tanks(&mut sim);
    let origin = Vec3::new(0.0, 1200.0, 0.0);
    stage_lock_ship(&mut sim, p_idx, origin);
    for (idx, dx) in [(a_idx, 10.0), (b_idx, 60.0)] {
        let s = &mut sim.world.starfighters[idx];
        s.alive = true;
        s.position = origin + Vec3::new(dx, 0.0, -300.0);
        s.velocity = Vec3::ZERO;
    }

    // First [X]: designates closest-to-crosshair hostile A + plays designation ping
    let (ev1, _) = press_key(&mut sim, Key::X);
    assert_eq!(
        sim.active_locked_target(),
        Some(LockTarget::Starfighter(a_id))
    );
    assert!(
        ev1.iter()
            .any(|c| c.event == SoundEvent::CaptureTick && (c.pitch_mul - 1.18).abs() < 0.05)
    );

    // Second [X]: cycles to second hostile B in the cone
    let cur = sim.world.starfighters[p_idx].position;
    sim.world.starfighters[a_idx].position = cur + Vec3::new(10.0, 0.0, -300.0);
    sim.world.starfighters[b_idx].position = cur + Vec3::new(60.0, 0.0, -300.0);
    press_key(&mut sim, Key::X);
    assert_eq!(
        sim.active_locked_target(),
        Some(LockTarget::Starfighter(b_id))
    );

    // Turn to face empty sky (yaw = PI, facing +Z) and press [X] -> clears lock cleanly!
    sim.world.starfighters[p_idx].yaw = PI;
    sim.world.starfighters[p_idx].rotation = Quat::from_euler_yxz(PI, 0.0, 0.0);
    press_key(&mut sim, Key::X);
    assert_eq!(sim.active_locked_target(), None);
    assert_eq!(sim.active_lock_progress(), 0.0);

    // 2. Infantry: cloaked enemy Infiltrator (> 8 m) cannot be locked via [X] and drops lock upon cloaking
    let mut sim_i = make_sim(3205);
    let cp = sim_i.world.command_posts[2].position;
    let py = sim_i.world.ground_support_y(cp.x, cp.z);
    let ey = sim_i.world.ground_support_y(cp.x, cp.z - 28.0);
    place_player(&mut sim_i, Vec3::new(cp.x, py, cp.z), 0.0, 0.0);
    let enemy_idx = ai_trooper_idx(&sim_i, Faction::Dominion);
    let enemy_id = sim_i.world.troopers[enemy_idx].id;
    for (i, t) in sim_i.world.troopers.iter_mut().enumerate() {
        if i != 0 && i != enemy_idx {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
    }
    disable_tanks(&mut sim_i);
    {
        let e = &mut sim_i.world.troopers[enemy_idx];
        e.alive = true;
        e.apply_class(InfantryClass::Infiltrator);
        e.position = Vec3::new(cp.x, ey, cp.z - 28.0);
        e.cloak_timer = 5.0;
    }
    press_key(&mut sim_i, Key::X);
    assert_eq!(sim_i.active_locked_target(), None);

    sim_i.world.troopers[enemy_idx].cloak_timer = 0.0;
    sim_i.world.troopers[enemy_idx].position = Vec3::new(cp.x, ey, cp.z - 28.0);
    press_key(&mut sim_i, Key::X);
    assert_eq!(
        sim_i.active_locked_target(),
        Some(LockTarget::Trooper(enemy_id))
    );

    sim_i.world.troopers[enemy_idx].cloak_timer = 5.0;
    step_idle(&mut sim_i, 1);
    assert_eq!(sim_i.active_locked_target(), None);
}

#[test]
fn prd032_gradual_lock_progression_decay_auto_drop_and_calibrated_homing() {
    let idle = InputState::default();

    // 1. Starfighter gradual ~0.75s acquisition, dumb-fire at 0.3s, full homing at 0.85s, calibrated turn rate, decay & drops
    let mut sim = make_sim(3206);
    let p_idx = parked_ship_idx(&sim, Faction::Vanguard);
    let e_idx = sim
        .world
        .starfighters
        .iter()
        .position(|s| s.faction == Faction::Dominion)
        .unwrap();
    let e_id = sim.world.starfighters[e_idx].id;
    for (i, s) in sim.world.starfighters.iter_mut().enumerate() {
        if i != p_idx && i != e_idx {
            s.alive = false;
            s.respawn_timer = 999.0;
        }
    }
    disable_tanks(&mut sim);
    let origin = Vec3::new(0.0, 1200.0, 0.0);
    stage_lock_ship(&mut sim, p_idx, origin);
    sim.world.starfighters[e_idx].alive = true;
    sim.world.starfighters[e_idx].position = origin + Vec3::new(0.0, 0.0, -340.0);
    sim.world.starfighters[e_idx].velocity = Vec3::ZERO;

    press_key(&mut sim, Key::X);
    assert_eq!(
        sim.active_locked_target(),
        Some(LockTarget::Starfighter(e_id))
    );

    // Advance to 0.30s (17 more frames): progress must be < 1.0 and [Q] fires dumb-fire
    for _ in 0..17 {
        sim.world.starfighters[e_idx].position =
            sim.world.starfighters[p_idx].position + Vec3::new(0.0, 0.0, -340.0);
        step_idle(&mut sim, 1);
    }
    assert!((0.25..0.70).contains(&sim.active_lock_progress()));
    sim.world.projectiles.clear();
    sim.world.starfighters[p_idx].missile_cooldown = 0.0;
    press_key(&mut sim, Key::Q);
    let early_msl = sim
        .world
        .projectiles
        .iter()
        .find(|p| p.kind == ProjectileKind::Missile && p.owner_is_player)
        .expect("missile at 0.3s");
    assert_eq!(early_msl.homing_target, None);

    // Advance to ~0.85s total: reaches 1.0 and plays one-shot lock-ready tone exactly once
    let mut lock_ready_tones = 0usize;
    for _ in 0..34 {
        sim.world.starfighters[e_idx].position =
            sim.world.starfighters[p_idx].position + Vec3::new(0.0, 0.0, -340.0);
        let (ev, _) = sim.step(DT, &idle);
        lock_ready_tones += ev
            .iter()
            .filter(|c| c.event == SoundEvent::CaptureTick && c.pitch_mul > 1.5)
            .count();
    }
    assert!(sim.active_lock_progress() >= 1.0);
    assert_eq!(lock_ready_tones, 1);

    // Fire [Q] at full lock -> attaches homing_target and turns smoothly with clamped rad/s rate
    sim.world.projectiles.clear();
    sim.world.starfighters[p_idx].missile_cooldown = 0.0;
    press_key(&mut sim, Key::Q);
    let m_idx = sim
        .world
        .projectiles
        .iter()
        .position(|p| p.kind == ProjectileKind::Missile && p.owner_is_player)
        .expect("locked missile");
    assert_eq!(
        sim.world.projectiles[m_idx].homing_target,
        Some(LockTarget::Starfighter(e_id))
    );

    let m_pos = sim.world.projectiles[m_idx].position;
    let pre_dir = sim.world.projectiles[m_idx].velocity.normalize_or_zero();
    sim.world.starfighters[e_idx].position = m_pos + Vec3::new(140.0, 0.0, -140.0);
    step_idle(&mut sim, 1);
    let post_dir = sim
        .world
        .projectiles
        .iter()
        .find(|p| p.kind == ProjectileKind::Missile && p.owner_is_player)
        .unwrap()
        .velocity
        .normalize_or_zero();
    let turn_rad = clamp(pre_dir.dot(post_dir), -1.0, 1.0).acos();
    assert!(turn_rad > 0.005 && turn_rad <= 1.45 / 60.0 + 0.002);

    // Hard break behind seeker FOV (> 80 deg) -> missile breaks lock!
    let m_pos2 = sim
        .world
        .projectiles
        .iter()
        .find(|p| p.kind == ProjectileKind::Missile && p.owner_is_player)
        .unwrap()
        .position;
    sim.world.starfighters[e_idx].position = m_pos2 + Vec3::new(0.0, 0.0, 150.0);
    step_idle(&mut sim, 1);
    let m_after = sim
        .world
        .projectiles
        .iter()
        .find(|p| p.kind == ProjectileKind::Missile && p.owner_is_player)
        .unwrap();
    assert_eq!(m_after.homing_target, None);

    // Turn away > 25 deg (outside 18 deg acquire cone, within 48 deg drop cone) -> lock_progress decays smoothly
    let cur_p = sim.world.starfighters[p_idx].position;
    stage_lock_ship(&mut sim, p_idx, cur_p);
    sim.world.starfighters[p_idx].missile_lock = 1.0;
    sim.world.starfighters[p_idx].locked_target = Some(LockTarget::Starfighter(e_id));
    for _ in 0..30 {
        sim.world.starfighters[e_idx].position =
            sim.world.starfighters[p_idx].position + Vec3::new(173.0, 0.0, -300.0);
        step_idle(&mut sim, 1);
    }
    assert_eq!(
        sim.active_locked_target(),
        Some(LockTarget::Starfighter(e_id))
    );
    assert!(sim.active_lock_progress() < 0.65);

    // Kill locked target -> lock drops immediately!
    sim.world.starfighters[e_idx].alive = false;
    step_idle(&mut sim, 1);
    assert_eq!(sim.active_locked_target(), None);
    assert_eq!(sim.active_lock_progress(), 0.0);

    // 2. Hover Tank & Heavy/Jet Infantry full [X] lock -> guided homing missile/rocket!
    let mut sim_gt = make_sim(3207);
    let (_, _, dt_id) = stage_lock_tank_pair(&mut sim_gt, 50.0);
    press_key(&mut sim_gt, Key::X);
    assert_eq!(
        sim_gt.active_locked_target(),
        Some(LockTarget::HoverTank(dt_id))
    );
    step_idle(&mut sim_gt, 50);
    assert!(sim_gt.active_lock_progress() >= 1.0);
    sim_gt.world.projectiles.clear();
    let (ev_tm, _) = press_key(&mut sim_gt, Key::Q);
    assert!(ev_tm.iter().any(|c| c.event == SoundEvent::MissileLaunch));
    let t_msl = sim_gt
        .world
        .projectiles
        .iter()
        .find(|p| p.kind == ProjectileKind::Missile && p.owner_is_player)
        .expect("Locked Hover Tank [Q] should fire Guided Missile");
    assert_eq!(t_msl.homing_target, Some(LockTarget::HoverTank(dt_id)));

    // Heavy AV Rocket & Jet EMP Micro-Rocket full [X] lock -> guided homing!
    for (cls, expected_kind) in [
        (InfantryClass::Heavy, ProjectileKind::Rocket),
        (InfantryClass::Jet, ProjectileKind::EmpRocket),
    ] {
        let mut sim_inf = make_sim(3208);
        sim_inf.unlocked_jet = true;
        sim_inf.selected_class = cls;
        for t in sim_inf.world.troopers.iter_mut().skip(1) {
            t.alive = false;
            t.respawn_timer = 999.0;
        }
        let cp = sim_inf.world.command_posts[2].position;
        let py = sim_inf.world.ground_support_y(cp.x, cp.z);
        let p_eye = Vec3::new(cp.x, py + 1.5, cp.z);
        let (tank_pos, aim_yaw, aim_pitch) = (0..24)
            .find_map(|k| {
                let a = (k as f32) * (TAU / 24.0);
                let (tx, tz) = (cp.x - a.sin() * 42.0, cp.z - a.cos() * 42.0);
                let ty = sim_inf.world.ground_support_y(tx, tz) + 1.45;
                let cand = Vec3::new(tx, ty, tz);
                if (ty - py).abs() < 8.0
                    && !sim_inf.world.arch.overlaps_solid(cand, 3.8, 3.0)
                    && sim_inf.world.has_line_of_sight(p_eye, cand + Vec3::Y * 1.4)
                {
                    Some((
                        cand,
                        a,
                        ((cand.y + 1.4 - p_eye.y) / 42.0).atan().clamp(-0.5, 0.5),
                    ))
                } else {
                    None
                }
            })
            .unwrap_or_else(|| {
                let ey = sim_inf.world.ground_support_y(cp.x, cp.z - 42.0) + 1.45;
                (Vec3::new(cp.x, ey, cp.z - 42.0), 0.0, 0.0)
            });
        place_player(&mut sim_inf, Vec3::new(cp.x, py, cp.z), aim_yaw, aim_pitch);
        sim_inf.world.player_mut().apply_class(cls);
        let dti = sim_inf
            .world
            .hover_tanks
            .iter()
            .position(|t| t.faction == Faction::Dominion)
            .unwrap();
        let d_id = sim_inf.world.hover_tanks[dti].id;
        sim_inf.world.hover_tanks[dti].alive = true;
        sim_inf.world.hover_tanks[dti].pilot = PilotKind::Parked;
        sim_inf.world.hover_tanks[dti].position = tank_pos;
        press_key(&mut sim_inf, Key::X);
        assert_eq!(
            sim_inf.active_locked_target(),
            Some(LockTarget::HoverTank(d_id))
        );
        step_idle(&mut sim_inf, 50);
        assert!(sim_inf.active_lock_progress() >= 1.0);
        sim_inf.world.projectiles.clear();
        press_key(&mut sim_inf, Key::Q);
        let rkt = sim_inf
            .world
            .projectiles
            .iter()
            .find(|p| p.kind == expected_kind && p.owner_is_player)
            .expect("Locked Heavy/Jet [Q] should fire guided rocket");
        assert_eq!(rkt.homing_target, Some(LockTarget::HoverTank(d_id)));
    }
}
