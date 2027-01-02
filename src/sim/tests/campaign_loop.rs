//! End-to-end Galactic Campaign loop, `cruiser_ops` spawn-patch verification,
//! Campaign Pause (`RETREAT TO ORBIT` / `SAVE & TITLE`), and persistence contract tests (PRD 069 Slice 2).

use crate::campaign::{
    CAMPAIGN_SAVE_BUF_SIZE, CampaignDiff, FleetOrders, PlanetOwner, SUB_ENGINES, SUB_SHIELD_GEN,
    SectorSize, apply_campaign_flagship_state, parse_campaign, serialize_campaign,
    serialize_campaign_into,
};
use crate::math::{Rng, Vec3};
use crate::platform::PendingHaptics;
use crate::sim::Simulation;
use crate::sim::combat::MatchState;
use crate::sim::cruiser_ops::step_capital_ship_dynamics;
use crate::types::{Faction, GamePhase, InputState, Key, WeaponVariant, menu_layout};

#[test]
fn cruiser_ops_spawn_patch_two_ticks_emits_zero_false_alerts_explosions_or_ticket_shock() {
    let mut sim = Simulation::new(42);
    sim.game_phase = GamePhase::Playing;
    assert_eq!(sim.world.capital_ships.len(), 2);

    // Apply offline_mask = 0b0101 (ShieldGen + Engines) at 65% hull to both flagships
    let scars = crate::campaign::FlagshipStatus {
        hull_frac: 0.65,
        offline_sub_mask: SUB_SHIELD_GEN | SUB_ENGINES, // 0b0101
    };
    for ship in &mut sim.world.capital_ships {
        apply_campaign_flagship_state(ship, scars);
        // Prevent scheduled engine spark smoke or broadside firing during the 2-tick spawn check
        ship.engine_smoke_timer = 10.0;
        ship.broadside_cooldown = 10.0;
        ship.scramble_cooldown = 10.0;
    }

    let start_van_tkts = sim.vanguard_tickets;
    let start_dom_tkts = sim.dominion_tickets;
    sim.world.explosions.clear();

    let mut sounds = Vec::new();
    let mut haptics = PendingHaptics::new();
    let mut rng = Rng::from_seed(7);

    for tick in 0..2 {
        let mut ms = MatchState {
            vanguard_tickets: &mut sim.vanguard_tickets,
            dominion_tickets: &mut sim.dominion_tickets,
            player_kills: &mut sim.player_kills,
            player_captures: &mut sim.player_captures,
            player_subsystems_destroyed: &mut sim.player_subsystems_destroyed,
            player_score: &mut sim.player_score,
            hit_marker: &mut sim.hit_marker,
            kill_marker: &mut sim.kill_marker,
            damage_flash: &mut sim.damage_flash,
            kill_feed: &mut sim.kill_feed,
            damage_sources: &mut sim.damage_sources,
            score_popups: &mut sim.score_popups,
            listener_pos: Vec3::ZERO,
            listener_right: Vec3::X,
            sounds: &mut sounds,
            pending_haptic: &mut haptics,
            death_info: &mut sim.death_info,
        };
        let alert = step_capital_ship_dynamics(
            1.0 / 60.0,
            (tick as f32) * (1.0 / 60.0),
            true, // apply_match_shock = true!
            &mut sim.world,
            &mut rng,
            &mut ms,
        );
        assert!(
            alert.is_none(),
            "tick {tick} emitted false cruiser alert: {alert:?}"
        );
    }

    assert!(
        sim.world.explosions.is_empty(),
        "must emit 0 false subsystem explosions on spawn, got {}",
        sim.world.explosions.len()
    );
    assert_eq!(sim.vanguard_tickets, start_van_tkts, "0 ticket shock");
    assert_eq!(sim.dominion_tickets, start_dom_tkts, "0 ticket shock");
    assert!(sim.kill_feed.is_empty(), "0 false cripple feed entries");
    for ship in &sim.world.capital_ships {
        assert_eq!(ship.shield, 0.0, "ShieldGen offline must hold shield at 0");
        assert!(
            ship.list_angle > 0.0,
            "Engines offline must begin 6-deg list"
        );
    }
}

#[test]
fn end_to_end_headless_campaign_loop_launch_win_debrief_save_reload_continue() {
    let mut sim = Simulation::new(42);
    let mut input = InputState {
        window_width: 1280,
        window_height: 720,
        ..InputState::default()
    };

    // 1. Title -> click TitleButton::Campaign -> enters Campaign Entry
    let tl = menu_layout::TitleLayout::from_screen(1280.0, 720.0);
    input.mouse_pos = tl.button_center_px(menu_layout::TitleButton::Campaign);
    input.set_mouse_left(true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);
    assert_eq!(sim.game_phase, GamePhase::Campaign);
    assert!(sim.campaign_ui.entry_open);

    // 2. Campaign Entry -> click LAUNCH -> starts Medium Vanguard campaign directly in 3D Sector Flight Hub!
    let el = menu_layout::CampaignEntryLayout::from_screen(1280.0, 720.0);
    input.mouse_pos = el.launch_btn.center_px(el.scale);
    input.set_mouse_left(true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);
    assert!(sim.campaign.active);
    assert!(!sim.campaign_ui.entry_open);
    assert!(
        !sim.campaign_ui.map_open,
        "campaign launch must default to 3D Sector Flight Hub"
    );
    assert!(sim.campaign.take_dirty());

    // Open 2D Tactical Map & Bay with [M] to buy MK II + Fleet Orders
    input.set_key(Key::M, true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_key(Key::M, false);
    assert!(sim.campaign_ui.map_open);

    // 3. Buy MK II floor (slot 0 = Trooper, 250 CR) and Fleet Order (Reinforcements, 150 CR)
    sim.campaign.credits = 500;
    let ml = menu_layout::CampaignMapLayout::from_screen(1280.0, 720.0);
    // Switch to Tab 1 (Unlocks & MK II)
    input.mouse_pos = ml.bay_tabs[1].center_px(ml.scale);
    input.set_mouse_left(true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);
    assert_eq!(sim.campaign_ui.bay_tab, 1);

    input.mouse_pos = ml.mk2_btns[0].center_px(ml.scale);
    input.set_mouse_left(true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);
    assert!(sim.campaign.has_mk2_mastery(0));
    assert_eq!(sim.campaign.credits, 250);

    // Switch to Tab 2 (Fleet Orders) & arm Reinforcements (150 CR)
    input.mouse_pos = ml.bay_tabs[2].center_px(ml.scale);
    input.set_mouse_left(true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);
    input.mouse_pos = ml.order_btns[0].center_px(ml.scale);
    input.set_mouse_left(true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);
    assert!(
        sim.campaign
            .pending_orders
            .contains(FleetOrders::REINFORCEMENTS)
    );
    assert_eq!(sim.campaign.credits, 100);

    // 4. Select a neutral single-site Frontier planet and click DROP IN
    let n = sim.campaign.galaxy.planet_count as usize;
    let target_node = (0..n)
        .find(|&i| {
            sim.campaign.owners[i] == PlanetOwner::Neutral
                && sim.campaign.galaxy.planets[i].site_count == 1
        })
        .or_else(|| (0..n).find(|&i| sim.campaign.is_planet_drop_ready(i)))
        .expect("must have drop-ready planet");
    sim.campaign_ui.selected_node = target_node as u8;
    sim.campaign_ui.selected_site = 0;

    input.mouse_pos = ml.drop_btn.center_px(ml.scale);
    input.set_mouse_left(true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);
    assert!(
        sim.campaign.warp.active,
        "DROP IN must engage 1.3 s warp-dive transition"
    );
    // Step through 1.3 s hyperspace warp-dive into battle
    for _ in 0..90 {
        let _ = sim.step(1.0 / 60.0, &input);
        input.begin_frame();
    }
    assert_eq!(sim.game_phase, GamePhase::Playing);
    assert!(!sim.campaign.warp.active && sim.campaign.warp.alpha == 0.0);
    assert_eq!(sim.class_mastery[0], 250, "MK II floor applied to battle");
    assert!(
        sim.vanguard_tickets > sim.dominion_tickets,
        "Reinforcements +30 tickets applied"
    );

    // Toggle a weapon variant mid-battle to verify loadout carryover
    sim.selected_weapon_variant[0] = WeaponVariant::PrimaryB;

    // 5. Win the battle -> triggers debrief once, awards CR, flips world, marks dirty
    sim.player_score = 400;
    sim.dominion_tickets = 0;
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    assert_eq!(sim.game_phase, GamePhase::Victory);
    let report = sim
        .campaign
        .last_report
        .expect("PostBattleReport must be populated");
    assert!(report.player_won && report.total_cr > 0);
    assert_eq!(sim.campaign.turn, 1);
    assert_eq!(sim.campaign.weapon_variants[0], WeaponVariant::PrimaryB);
    assert!(sim.campaign.dirty);

    // 6. Click LAUNCH TO ORBIT -> returns directly to 3D Sector Flight Hub outside that world
    let dl = menu_layout::CampaignDebriefLayout::from_screen(1280.0, 720.0);
    input.mouse_pos = dl.primary_btn.center_px(dl.scale);
    input.set_mouse_left(true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);
    assert_eq!(sim.game_phase, GamePhase::Campaign);
    assert!(!sim.campaign_ui.entry_open && !sim.campaign_ui.map_open);

    // 7. Save -> Reload into fresh Simulation -> Title shows CONTINUE -> Continue restores state
    let saved_text = serialize_campaign(&sim.campaign);
    let mut fresh = Simulation::new(42);
    assert!(!fresh.has_saved_campaign());
    let parsed = parse_campaign(&saved_text).expect("saved campaign must parse");
    fresh.load_saved_campaign(parsed);
    assert!(fresh.has_saved_campaign());
    assert!(
        !fresh.campaign.active,
        "Title skirmish stays clean until Continue"
    );
    assert!(fresh.continue_saved_campaign());
    assert!(fresh.campaign.active);
    assert_eq!(fresh.campaign.turn, 1);
    assert_eq!(fresh.campaign.credits, sim.campaign.credits);
    assert_eq!(fresh.campaign.mk2_mask, sim.campaign.mk2_mask);
    assert_eq!(fresh.campaign.weapon_variants[0], WeaponVariant::PrimaryB);
}

#[test]
fn campaign_pause_retreat_to_orbit_and_save_and_title_flows() {
    let mut sim = Simulation::new(42);
    let mut input = InputState {
        window_width: 1280,
        window_height: 720,
        ..InputState::default()
    };

    sim.start_new_campaign(
        0xDEAD_BEEF,
        SectorSize::Small,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let target = (0..sim.campaign.galaxy.planet_count as usize)
        .find(|&i| sim.campaign.is_planet_drop_ready(i))
        .expect("drop-ready planet");
    assert!(sim.launch_campaign_battle(target, 0));
    assert_eq!(sim.game_phase, GamePhase::Playing);
    let credits_before = sim.campaign.credits;

    // Pause -> click RETREAT TO ORBIT (PauseButton::Restart slot)
    input.set_key(Key::Escape, true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_key(Key::Escape, false);
    assert_eq!(sim.game_phase, GamePhase::Paused);

    let pl = menu_layout::PauseMenuLayout::from_screen(1280.0, 720.0);
    input.mouse_pos = pl.button_center_px(menu_layout::PauseButton::Restart);
    input.set_mouse_left(true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);
    assert_eq!(sim.game_phase, GamePhase::Campaign);
    assert_eq!(sim.campaign.turn, 1);
    assert!(
        sim.campaign.credits >= credits_before + 100,
        "tactical retreat must award >= 100 CR salvage"
    );
    assert!(sim.campaign.take_dirty());

    // Relaunch -> Pause -> click SAVE & TITLE (PauseButton::MainMenu slot)
    assert!(sim.launch_campaign_battle(target, 0));
    sim.game_phase = GamePhase::Paused;
    let turn_before_save = sim.campaign.turn;
    input.mouse_pos = pl.button_center_px(menu_layout::PauseButton::MainMenu);
    input.set_mouse_left(true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);

    assert_eq!(sim.game_phase, GamePhase::Title);
    assert!(!sim.campaign.active);
    assert!(
        sim.has_saved_campaign(),
        "SAVE & TITLE must keep saved campaign"
    );
    assert_eq!(
        sim.campaign_for_save().expect("saved snapshot").turn,
        turn_before_save
    );
}

#[test]
fn campaign_export_import_buffer_round_trip_contract() {
    let mut sim = Simulation::new(42);
    assert!(sim.campaign_for_save().is_none());

    sim.start_new_campaign(
        0x1122_3344,
        SectorSize::Small,
        CampaignDiff::Veteran,
        Faction::Dominion,
    );
    sim.campaign.credits = 888;
    let state = sim.campaign_for_save().expect("active campaign exportable");

    let mut buf = [0u8; CAMPAIGN_SAVE_BUF_SIZE];
    let len = serialize_campaign_into(state, &mut buf);
    assert!(len > 100 && len < CAMPAIGN_SAVE_BUF_SIZE);
    let text = core::str::from_utf8(&buf[..len]).expect("pure ASCII");

    let mut sim2 = Simulation::new(99);
    assert!(parse_campaign("CORRUPT_PAYLOAD").is_none());
    let imported = parse_campaign(text).expect("valid exported payload");
    sim2.load_saved_campaign(imported);
    assert!(sim2.has_saved_campaign());
    let re_exported = serialize_campaign(sim2.campaign_for_save().expect("saved"));
    assert_eq!(re_exported, text);
}

#[test]
fn warp_dive_holds_opaque_alpha_one_during_rebuild_map_and_fades_smoothly() {
    use crate::types::TelemetrySnapshot;

    let mut sim = Simulation::new(42);
    sim.start_new_campaign(
        0xCAFE_BEEF,
        SectorSize::Medium,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let target = (0..sim.campaign.galaxy.planet_count as usize)
        .find(|&i| sim.campaign.is_planet_drop_ready(i))
        .expect("drop-ready planet");

    let mut sounds = Vec::new();
    let rev_before = sim.map_generation_rev;
    assert!(sim.begin_campaign_warp_drop(target, 0, &mut sounds));
    assert!(sim.campaign.warp.active);
    assert!(!sounds.is_empty(), "warp trigger must emit thruster audio");
    let haptics = sim.take_haptics();
    assert!(haptics.trackpad.is_some() && haptics.rumble.is_some());

    let input = InputState {
        window_width: 1280,
        window_height: 720,
        ..InputState::default()
    };
    let tel = TelemetrySnapshot::default();
    let dt = 1.0 / 60.0;
    let mut saw_ramp_fov = false;
    let mut saw_opaque_swap = false;
    let mut saw_post_swap_hold = false;
    let mut saw_reentry_fade = false;

    for tick in 0..95 {
        let prev_rev = sim.map_generation_rev;
        let _ = sim.step(dt, &input);
        let snap = sim.build_snapshot(&tel, 16.0 / 9.0);
        let elapsed = (tick + 1) as f32 * dt;

        if elapsed > 0.25 && elapsed < 0.42 {
            assert_eq!(sim.game_phase, GamePhase::Campaign);
            assert!(snap.camera_fov_deg > 78.0 && snap.speed_factor > 0.45);
            saw_ramp_fov = true;
        }
        if sim.map_generation_rev > prev_rev {
            assert_eq!(sim.map_generation_rev, rev_before + 1);
            assert!(
                (sim.campaign.warp.alpha - 1.0).abs() < 1e-4,
                "warp.alpha must be 1.0 at exact rebuild_map tick, got {}",
                sim.campaign.warp.alpha
            );
            assert!(
                (snap.hud.warp_alpha - 1.0).abs() < 1e-4,
                "HUD warp_alpha must be 1.0 at rebuild_map tick"
            );
            assert_eq!(sim.game_phase, GamePhase::Playing);
            saw_opaque_swap = true;
        }
        if elapsed > 0.52 && elapsed < 0.72 {
            assert!((sim.campaign.warp.alpha - 1.0).abs() < 1e-4);
            saw_post_swap_hold = true;
        }
        if elapsed > 0.85 && elapsed < 1.15 {
            assert!(sim.campaign.warp.alpha > 0.05 && sim.campaign.warp.alpha < 0.95);
            assert!(snap.reentry_intensity > 0.05);
            saw_reentry_fade = true;
        }
    }

    assert!(saw_ramp_fov, "must ramp FOV & fx_params.z during 0..0.45 s");
    assert!(saw_opaque_swap, "must execute rebuild_map at alpha == 1.0");
    assert!(saw_post_swap_hold, "must hold alpha == 1.0 through 0.75 s");
    assert!(
        saw_reentry_fade,
        "must fade alpha & reentry_intensity during 0.75..1.30 s"
    );
    assert!(!sim.campaign.warp.active);
    assert_eq!(sim.campaign.warp.alpha, 0.0);
}

#[test]
fn mobile_touch_drag_to_orbit_and_tap_planet_autopilot_cruise() {
    use crate::math::Vec2;

    let mut sim = Simulation::new(42);
    sim.using_touch = true;
    sim.has_hardware_keyboard = false;
    sim.start_new_campaign(
        0x4455_6677,
        SectorSize::Medium,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    assert!(!sim.campaign_ui.map_open);

    let mut input = InputState {
        window_width: 2400,
        window_height: 1080,
        using_touch: true,
        has_hardware_keyboard: false,
        ..InputState::default()
    };

    // 1. Mobile touch Drag-to-Orbit across empty space
    let yaw_before = sim.campaign_ui.hub.ship_yaw;
    input.mouse_pos = Vec2::new(1200.0, 540.0);
    input.set_mouse_left(true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    for _ in 0..8 {
        input.mouse_pos.x += 22.0;
        input.mouse_pos.y -= 6.0;
        input.mouse_delta = Vec2::new(22.0, -6.0);
        let _ = sim.step(1.0 / 60.0, &input);
        input.begin_frame();
    }
    input.set_mouse_left(false);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();

    assert!(
        (sim.campaign_ui.hub.ship_yaw - yaw_before).abs() > 0.25,
        "touch drag on empty space must smoothly steer/orbit starfighter"
    );
    assert!(
        sim.campaign_ui.hub.autopilot_target.is_none(),
        "drag must not falsely trigger planet tap"
    );

    // 2. Tap any distant visible planet pin -> engages 3-5 s cinematic autopilot cruise!
    let n = sim.campaign.galaxy.planet_count as usize;
    let distant_pin = (0..n)
        .filter_map(|i| {
            let sp = sim.campaign_ui.hub.pin_screen[i]?;
            let p = &sim.campaign.galaxy.planets[i];
            let surf_d = (sim.campaign_ui.hub.ship_pos.distance(p.pos) - p.radius_m).max(0.0);
            if surf_d > 420.0 && sp.y > 0.12 && sp.y < 0.85 {
                Some((i as u8, sp))
            } else {
                None
            }
        })
        .next()
        .expect("must have at least one distant on-screen planet pin");

    let (target_idx, norm_sp) = distant_pin;
    let tap_px = Vec2::new(norm_sp.x * 2400.0, norm_sp.y * 1080.0);
    input.mouse_pos = tap_px;
    input.set_mouse_left(true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();

    assert_eq!(
        sim.campaign_ui.hub.autopilot_target,
        Some(target_idx),
        "tapping distant planet pin must engage autopilot cruise"
    );
    let dur = sim.campaign_ui.hub.autopilot_duration;
    assert!(
        (3.0..=5.0).contains(&dur),
        "autopilot duration must be 3-5 s, got {dur:.2}"
    );

    // Step through autopilot arrival (5.2 s)
    for _ in 0..315 {
        let _ = sim.step(1.0 / 60.0, &input);
        input.begin_frame();
    }
    let tp = &sim.campaign.galaxy.planets[target_idx as usize];
    let final_surf_dist = (sim.campaign_ui.hub.ship_pos.distance(tp.pos) - tp.radius_m).max(0.0);
    assert!(
        sim.campaign_ui.hub.autopilot_target.is_none(),
        "autopilot must complete within 5.2 s"
    );
    assert!(
        final_surf_dist < 320.0,
        "autopilot must deliver starfighter right into orbital Drop Ring, dist={final_surf_dist:.1}"
    );
    assert_eq!(sim.campaign_ui.hub.approached_node, Some(target_idx));
    assert_eq!(sim.campaign_ui.selected_node, target_idx);
}

#[test]
fn slice2_notes_retreat_defeat_shows_defeat_screen_and_finished_campaign_never_continues() {
    use crate::campaign::CampaignEndState;

    // 1. Retreat while defending Veteran Homeworld triggers CampaignEndState::Defeat -> GamePhase::Defeat!
    let mut sim = Simulation::new(42);
    sim.start_new_campaign(
        0xBAD0_1234,
        SectorSize::Small,
        CampaignDiff::Veteran,
        Faction::Vanguard,
    );
    let hw = sim.campaign.player_homeworld();
    sim.campaign.defense_node = Some(hw);
    assert!(sim.launch_campaign_battle(hw as usize, 0));
    assert_eq!(sim.game_phase, GamePhase::Playing);

    sim.retreat_campaign_battle_to_orbit();
    assert_eq!(sim.campaign.end_state, CampaignEndState::Defeat);
    assert_eq!(
        sim.game_phase,
        GamePhase::Defeat,
        "retreat triggering CampaignEndState::Defeat must transition to GamePhase::Defeat"
    );
    assert!(
        !sim.has_saved_campaign(),
        "defeated campaign must clear saved_campaign"
    );
    assert!(
        !sim.continue_saved_campaign(),
        "CONTINUE must never reopen a defeated campaign"
    );

    // 2. Victory clears saved_campaign and blocks CONTINUE (including via load_saved_campaign)
    let mut sim2 = Simulation::new(42);
    sim2.start_new_campaign(
        0xABCD_9876,
        SectorSize::Small,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let n = sim2.campaign.galaxy.planet_count as usize;
    let enemy_hw = sim2.campaign.enemy_homeworld() as usize;
    // Flip all worlds except one neutral single-site planet so winning it crosses >= 75% victory!
    let mut last_target = None;
    for i in 0..n {
        if i == enemy_hw {
            sim2.campaign.owners[i] = PlanetOwner::Dominion;
        } else if last_target.is_none() && sim2.campaign.galaxy.planets[i].site_count == 1 {
            sim2.campaign.owners[i] = PlanetOwner::Neutral;
            last_target = Some(i);
        } else {
            sim2.campaign.owners[i] = PlanetOwner::Vanguard;
        }
    }
    let t = last_target.expect("single-site planet");
    assert!(sim2.launch_campaign_battle(t, 0));
    let rep = sim2.finish_campaign_battle(true, false).expect("report");
    assert_eq!(rep.end_state, CampaignEndState::Victory);
    assert_eq!(sim2.campaign.end_state, CampaignEndState::Victory);
    assert!(sim2.saved_campaign.is_none());
    assert!(!sim2.has_saved_campaign());

    let finished_clone = sim2.campaign.clone();
    assert!(!sim2.continue_saved_campaign());
    sim2.load_saved_campaign(finished_clone);
    assert!(!sim2.has_saved_campaign());
    assert!(!sim2.continue_saved_campaign());
}

#[cfg(target_os = "macos")]
#[ignore = "headless Metal PNG capture for Slice 3 3D Sector Flight Hub visual QA"]
#[test]
fn render_slice3_hub_qa_pngs() {
    use crate::campaign::{SUB_BRIDGE, SUB_ENGINES};
    use crate::procgen;
    use crate::render::Renderer;
    use crate::types::TelemetrySnapshot;
    use std::path::PathBuf;

    let out_dir = PathBuf::from(
        std::env::var("ORBITAL_CAMPAIGN_QA_DIR").unwrap_or_else(|_| "/tmp/campaign_qa".to_string()),
    );
    std::fs::create_dir_all(&out_dir).expect("create QA dir");

    let mut sim = Simulation::new(42);
    let meshes = procgen::build_all_meshes(&sim.world.map);
    let mut renderer = Renderer::new(1280, 720, true).expect("headless Metal renderer");
    renderer.upload_meshes(&meshes);

    let tel = TelemetrySnapshot::default();
    let aspect = 1280.0 / 720.0;

    // 1. 3D Sector Flight Hub (Desktop 1280x720) with biome planets, rings, halos, slipstream lanes,
    // orbiting flagship cruiser, chase-cam starfighter, glowing Drop Ring, amber distress flare & pins!
    sim.start_new_campaign(
        0xCAFE_4242,
        SectorSize::Medium,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    // Pick a scenic ringed/drop-ready world to approach so Drop Ring + neighboring worlds shine!
    let n = sim.campaign.galaxy.planet_count as usize;
    let drop_node = (0..n)
        .find(|&i| sim.campaign.is_planet_drop_ready(i) && sim.campaign.galaxy.planets[i].has_ring)
        .or_else(|| (0..n).find(|&i| sim.campaign.is_planet_drop_ready(i)))
        .expect("drop-ready planet");
    let def_node = (0..n)
        .find(|&i| i != drop_node && sim.campaign.owners[i] == PlanetOwner::Vanguard)
        .unwrap_or(sim.campaign.player_homeworld() as usize);
    sim.campaign.player_node = drop_node as u8;
    sim.campaign.defense_node = Some(def_node as u8);
    sim.campaign.player_flagship = crate::campaign::FlagshipStatus {
        hull_frac: 0.72,
        offline_sub_mask: SUB_BRIDGE | SUB_ENGINES,
    };
    sim.campaign_ui.selected_node = drop_node as u8;
    sim.campaign_ui.map_open = false;
    sim.campaign_ui
        .hub
        .spawn_at_planet(&sim.campaign, drop_node as u8);
    sim.time = 3.2;
    let hub_snap = sim.build_snapshot(&tel, aspect);
    renderer
        .render_to_png(&hub_snap, &out_dir.join("hub_3d_sector_desktop.png"))
        .expect("render 3D hub desktop PNG");

    // 2. 3D Sector Flight Hub in Touch-Only Mode (wide phone aspect 2400x1080)
    let mut touch_renderer =
        Renderer::new(2400, 1080, true).expect("headless Metal touch renderer");
    touch_renderer.upload_meshes(&meshes);
    sim.using_touch = true;
    sim.using_gamepad = false;
    sim.has_hardware_keyboard = false;
    let touch_snap = sim.build_snapshot(&tel, 2400.0 / 1080.0);
    touch_renderer
        .render_to_png(&touch_snap, &out_dir.join("hub_3d_sector_touch.png"))
        .expect("render 3D hub touch PNG");
}

#[cfg(target_os = "macos")]
#[ignore = "headless Metal PNG capture for Slice 2 visual QA"]
#[test]
fn render_slice2_campaign_qa_pngs() {
    use crate::campaign::{SUB_BRIDGE, SUB_SHIELD_GEN};
    use crate::procgen;
    use crate::render::Renderer;
    use crate::types::TelemetrySnapshot;
    use std::path::PathBuf;

    let out_dir = PathBuf::from(
        std::env::var("ORBITAL_CAMPAIGN_QA_DIR").unwrap_or_else(|_| "/tmp/campaign_qa".to_string()),
    );
    std::fs::create_dir_all(&out_dir).expect("create QA dir");

    let mut sim = Simulation::new(42);
    let meshes = procgen::build_all_meshes(&sim.world.map);
    let mut renderer = Renderer::new(1280, 720, true).expect("headless Metal renderer");
    renderer.upload_meshes(&meshes);

    let tel = TelemetrySnapshot::default();
    let aspect = 1280.0 / 720.0;

    // 1. Title screen with CAMPAIGN button + XBOX PAD clearance
    sim.game_phase = GamePhase::Title;
    sim.gamepad_connected = true;
    let title_snap = sim.build_snapshot(&tel, aspect);
    renderer.update_grass(
        &sim.world,
        title_snap.camera_eye,
        title_snap.camera_altitude,
    );
    renderer
        .render_to_png(&title_snap, &out_dir.join("title_campaign_button.png"))
        .expect("render title PNG");

    // 2. Campaign 2D Tactical Sector Map with Distress Raid + Flagship Battle Scars
    sim.gamepad_connected = false;
    sim.start_new_campaign(
        0xCAFE_4242,
        SectorSize::Medium,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    sim.campaign.credits = 625;
    sim.campaign.player_flagship = crate::campaign::FlagshipStatus {
        hull_frac: 0.65,
        offline_sub_mask: SUB_SHIELD_GEN | SUB_BRIDGE,
    };
    sim.campaign.defense_node = Some(sim.campaign.player_homeworld());
    let map_snap = sim.build_snapshot(&tel, aspect);
    renderer
        .render_to_png(&map_snap, &out_dir.join("campaign_sector_map.png"))
        .expect("render campaign map PNG");
}

#[test]
fn campaign_city_mixed_battle_emits_skyline_applies_lighting_mood_and_ai_bonus_slots() {
    use crate::campaign::{LightingMood, PlanetTier};
    use crate::terrain_math::BuildingDensity;
    use crate::types::{InfantryClass, MeshId, TelemetrySnapshot};
    use crate::world::city::{SKYLINE_MIN_TOWERS, SKYLINE_SHADER_DID};

    let tel = TelemetrySnapshot::default();
    let aspect = 16.0 / 9.0;

    // 1. Default standalone skirmish emits 0 did == 17 skyline instances and no LightingMood override
    let default_sim = Simulation::new(42);
    let default_snap = default_sim.build_snapshot(&tel, aspect);
    let default_did17 = default_snap
        .opaque
        .iter()
        .filter(|i| i.mesh == MeshId::Cube && (i.material[3] - SKYLINE_SHADER_DID).abs() < 1e-3)
        .count();
    assert_eq!(
        default_did17, 0,
        "default standalone skirmish must emit 0 city skyline did==17 instances"
    );
    assert!(default_sim.world.map.lighting_mood.is_none());

    // 2. Campaign CityMixed battle emits >= 18 did==17 skyscraper instances + applies LightingMood!
    let mut sim = Simulation::new(42);
    sim.start_new_campaign(
        0xCAFE_4242,
        SectorSize::Medium,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let n = sim.campaign.galaxy.planet_count as usize;

    // Find a drop-ready planet with a CityMixed site (preferring Night/Dusk mood to also verify non-Day mood shift)
    let mut chosen: Option<(usize, usize, LightingMood)> = None;
    for i in 0..n {
        if !sim.campaign.is_planet_drop_ready(i) {
            continue;
        }
        let p = &sim.campaign.galaxy.planets[i];
        for (s, site) in p.sites.iter().enumerate().take(p.site_count as usize) {
            if site.city_skyline && site.density == BuildingDensity::Mixed {
                if chosen.is_none() || p.mood != LightingMood::Day {
                    chosen = Some((i, s, p.mood));
                }
                if p.mood != LightingMood::Day {
                    break;
                }
            }
        }
    }
    let (node_idx, site_idx, expected_mood) =
        chosen.expect("galaxy must contain drop-ready CityMixed site");
    assert!(sim.launch_campaign_battle(node_idx, site_idx));
    assert_eq!(sim.game_phase, GamePhase::Playing);
    assert!(sim.world.map.city_skyline);
    assert_eq!(sim.world.map.building_density, BuildingDensity::Mixed);
    assert_eq!(sim.world.map.lighting_mood, Some(expected_mood));

    let snap = sim.build_snapshot(&tel, aspect);
    let city_did17 = snap
        .opaque
        .iter()
        .filter(|i| i.mesh == MeshId::Cube && (i.material[3] - SKYLINE_SHADER_DID).abs() < 1e-3)
        .count();
    assert!(
        city_did17 >= SKYLINE_MIN_TOWERS,
        "campaign CityMixed snapshot must emit >= {SKYLINE_MIN_TOWERS} did==17 skyscraper instances, got {city_did17}"
    );
    assert!(
        city_did17 >= SKYLINE_MIN_TOWERS * 2,
        "each stepped skyline tower emits 2 did==17 tiers, got {city_did17}"
    );

    // Early tier-0 campaign battle should field 0 enemy bonus AI troopers (`setup.ai_bonus_slots == 0`)
    let ef = sim.campaign.player_faction.enemy();
    let tier0_bonus = sim
        .world
        .troopers
        .iter()
        .skip(1)
        .filter(|t| {
            t.faction == ef
                && t.cruiser_home.is_none()
                && matches!(
                    t.class,
                    InfantryClass::Jet | InfantryClass::Infiltrator | InfantryClass::Aegis
                )
        })
        .count();
    assert_eq!(
        tier0_bonus, 0,
        "tier-0 campaign battle must field 0 enemy bonus AI troopers"
    );

    // 3. Enemy Homeworld battle (`ai_tier == 3` -> `ai_bonus_slots == 3`) fields 3 enemy bonus AI troopers!
    let enemy_hw = sim.campaign.enemy_homeworld() as usize;
    // Mark an adjacent world friendly so enemy Homeworld is drop-ready
    for i in 0..n {
        if sim.campaign.galaxy.planets[enemy_hw].is_adjacent(i) {
            sim.campaign.owners[i] = PlanetOwner::Vanguard;
            break;
        }
    }
    assert_eq!(
        sim.campaign.galaxy.planets[enemy_hw].tier,
        PlanetTier::Homeworld
    );
    assert!(sim.launch_campaign_battle(enemy_hw, 0));
    let tier3_bonus = sim
        .world
        .troopers
        .iter()
        .skip(1)
        .filter(|t| {
            t.faction == ef
                && t.cruiser_home.is_none()
                && matches!(
                    t.class,
                    InfantryClass::Jet | InfantryClass::Infiltrator | InfantryClass::Aegis
                )
        })
        .count();
    assert_eq!(
        tier3_bonus, 3,
        "tier-3 enemy Homeworld campaign battle must field 3 enemy bonus AI troopers"
    );
}

#[cfg(target_os = "macos")]
#[ignore = "headless Metal PNG capture for PR #82 Campaign City Skyline Siege lookdev"]
#[test]
fn render_campaign_city_skyline_siege_png() {
    use crate::campaign::LightingMood;
    use crate::procgen;
    use crate::render::Renderer;
    use crate::sim::camera::CameraOverride;
    use crate::terrain_math::BuildingDensity;
    use crate::types::TelemetrySnapshot;
    use std::path::PathBuf;

    let out_dir = PathBuf::from(
        std::env::var("ORBITAL_CAMPAIGN_QA_DIR").unwrap_or_else(|_| "/tmp/campaign_qa".to_string()),
    );
    std::fs::create_dir_all(&out_dir).expect("create QA dir");

    let mut sim = Simulation::new(42);
    sim.start_new_campaign(
        0xCAFE_4242,
        SectorSize::Medium,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );

    // Pick a Night or Dusk CityMixed site from the generated galaxy (falling back to forcing Dusk/Night if needed)
    let n = sim.campaign.galaxy.planet_count as usize;
    let mut best_site: Option<(usize, usize)> = None;
    for &want_mood in &[LightingMood::Night, LightingMood::Dusk, LightingMood::Day] {
        if best_site.is_some() {
            break;
        }
        for i in 0..n {
            if !sim.campaign.is_planet_drop_ready(i) {
                continue;
            }
            let p = &sim.campaign.galaxy.planets[i];
            if p.mood != want_mood {
                continue;
            }
            for (s, site) in p.sites.iter().enumerate().take(p.site_count as usize) {
                if site.city_skyline && site.density == BuildingDensity::Mixed {
                    best_site = Some((i, s));
                    break;
                }
            }
            if best_site.is_some() {
                break;
            }
        }
    }
    let (node_idx, site_idx) = best_site.expect("drop-ready CityMixed site");
    // Ensure dramatic Dusk/Night lookdev if the rolled world happened to be Day
    if sim.campaign.galaxy.planets[node_idx].mood == LightingMood::Day {
        sim.campaign.galaxy.planets[node_idx].mood = LightingMood::Dusk;
    }
    assert!(sim.launch_campaign_battle(node_idx, site_idx));
    sim.time = 4.5;

    // Frame a dramatic hero shot looking past a glowing neon street gate across the paved city
    // CP plaza toward the lit did==17 perimeter skyline towers AND the intact Capital Cruiser!
    let cp_pos = sim.world.command_posts[0].position;
    let center_pos = sim
        .world
        .command_posts
        .get(sim.world.command_posts.len() / 2)
        .map_or(Vec3::ZERO, |c| c.position);
    let to_center =
        Vec3::new(center_pos.x - cp_pos.x, 0.0, center_pos.z - cp_pos.z).normalize_or_zero();
    let dir = if to_center.length_squared() > 0.1 {
        to_center
    } else {
        Vec3::Z
    };
    // Pick the neon gate around CP 0 that sits closest to the camera-to-center line of sight
    let neon_pos = sim
        .world
        .dressing
        .visuals
        .iter()
        .filter(|v| (v.material[2] - 2.5).abs() < 1e-3 && (v.material[3] - 3.0).abs() < 1e-3)
        .map(|v| v.model.w_axis.truncate())
        .filter(|p| p.distance_squared(cp_pos) < 55.0 * 55.0)
        .min_by(|a, b| {
            let da = (*a - cp_pos).dot(dir);
            let db = (*b - cp_pos).dot(dir);
            da.total_cmp(&db)
        });
    let anchor = neon_pos.unwrap_or(cp_pos);
    let cam_xy = anchor - dir * 34.0;
    let ground_y = sim.world.map.terrain_height(cam_xy.x, cam_xy.z);
    let eye = Vec3::new(cam_xy.x, ground_y + 18.0, cam_xy.z);
    let target = Vec3::new(
        cp_pos.x + dir.x * 260.0,
        ground_y + 68.0,
        cp_pos.z + dir.z * 260.0,
    );
    let cam_ovr = CameraOverride {
        eye,
        target,
        up: Vec3::Y,
        fov_deg: 68.0,
        reentry_intensity: 0.0,
        damage_flash: 0.0,
        speed_factor: 0.0,
    };

    let meshes = procgen::build_all_meshes(&sim.world.map);
    let mut renderer = Renderer::new(1280, 720, true).expect("headless Metal renderer");
    renderer.upload_meshes(&meshes);

    let tel = TelemetrySnapshot::default();
    let snap = sim.build_snapshot_with_override(&tel, 1280.0 / 720.0, Some(&cam_ovr));
    renderer.update_grass(&sim.world, snap.camera_eye, snap.camera_altitude);
    let out_path = out_dir.join("city_skyline_siege.png");
    renderer
        .render_to_png(&snap, &out_path)
        .expect("render City Skyline Siege PNG");
    eprintln!(
        "Rendered City Skyline Siege PNG -> {} (mood={:?}, biome={:?}, city_skyline_instances={})",
        out_path.display(),
        sim.world.map.lighting_mood,
        sim.world.map.biome,
        sim.world.city_skyline.len()
    );
}

fn board_first_friendly_starfighter_at_alt(sim: &mut Simulation, alt_y: f32) -> u32 {
    use crate::math::{Quat, QuatExt};
    use crate::world::PilotKind;

    let pf = sim.world.player().faction;
    let ship_idx = sim
        .world
        .starfighters
        .iter()
        .position(|s| s.alive && s.pilot == PilotKind::Parked && s.faction == pf)
        .expect("must have alive parked friendly starfighter");
    let ship_id = sim.world.starfighters[ship_idx].id;
    {
        let ship = &mut sim.world.starfighters[ship_idx];
        ship.pilot = PilotKind::Player;
        ship.position = Vec3::new(0.0, alt_y, 0.0);
        ship.pitch = 0.0;
        ship.yaw = 0.0;
        ship.roll = 0.0;
        ship.rotation = Quat::IDENTITY;
        ship.speed = 120.0;
        ship.throttle = 0.5;
        ship.velocity = ship.rotation.forward() * ship.speed;
    }
    let player = sim.world.player_mut();
    player.alive = true;
    player.in_ship_id = Some(ship_id);
    player.in_tank_id = None;
    player.on_cruiser_hangar = None;
    player.position = Vec3::new(0.0, alt_y, 0.0);
    ship_id
}

#[test]
fn orbital_breakout_altitude_bands_auto_charge_and_manual_jump_triggers() {
    use crate::campaign::WarpKind;
    use crate::math::{Quat, QuatExt};
    use crate::types::TelemetrySnapshot;

    let mut sim = Simulation::new(42);
    sim.start_new_campaign(
        0x7001_BEEF,
        SectorSize::Medium,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let target = (0..sim.campaign.galaxy.planet_count as usize)
        .find(|&i| sim.campaign.is_planet_drop_ready(i))
        .expect("drop-ready planet");
    assert!(sim.launch_campaign_battle(target, 0));
    let ship_id = board_first_friendly_starfighter_at_alt(&mut sim, 2_700.0);
    let dt = 1.0 / 60.0;
    let mut input = InputState {
        window_width: 1280,
        window_height: 720,
        ..InputState::default()
    };

    // 1. Flying at y = 2,700 m (cruiser dogfight band) must NOT charge orbital_escape_charge
    for _ in 0..90 {
        if let Some(s) = sim.world.fighter_by_id_mut(ship_id) {
            s.position = Vec3::new(0.0, 2_700.0, 0.0);
            s.velocity = Vec3::ZERO;
        }
        let _ = sim.step(dt, &input);
        input.begin_frame();
    }
    assert_eq!(
        sim.orbital_escape_charge, 0.0,
        "y = 2,700 m cruiser band must never charge orbital escape"
    );
    assert!(!sim.campaign.warp.active);

    // 2. Pressing Enter at y = 500 m must NOT trigger warp
    if let Some(s) = sim.world.fighter_by_id_mut(ship_id) {
        s.position = Vec3::new(0.0, 500.0, 0.0);
    }
    input.set_key(Key::Enter, true);
    let _ = sim.step(dt, &input);
    input.begin_frame();
    input.set_key(Key::Enter, false);
    assert!(
        !sim.campaign.warp.active,
        "Enter at y = 500 m must NOT trigger orbital warp-out"
    );

    // 3. Pressing Enter at y = 3,000 m immediately engages WarpKind::ToHub!
    if let Some(s) = sim.world.fighter_by_id_mut(ship_id) {
        s.position = Vec3::new(0.0, 3_000.0, 0.0);
    }
    input.set_key(Key::Enter, true);
    let _ = sim.step(dt, &input);
    input.begin_frame();
    input.set_key(Key::Enter, false);
    assert!(
        sim.campaign.warp.active,
        "Enter at y = 3,000 m must trigger immediate WarpKind::ToHub"
    );
    assert_eq!(
        sim.campaign.warp.kind,
        WarpKind::ToHub {
            from_node: target as u8,
            patrol: false,
        }
    );

    // Also verify GamepadButton::View triggers immediate WarpKind::ToHub without opening map
    use crate::platform::gamepad::GamepadSnapshot;
    sim.campaign.warp.reset();
    sim.map_expanded = false;
    if let Some(s) = sim.world.fighter_by_id_mut(ship_id) {
        s.position = Vec3::new(0.0, 3_000.0, 0.0);
    }
    input.apply_gamepad_snapshot(&GamepadSnapshot {
        connected: true,
        view: true,
        ..GamepadSnapshot::default()
    });
    let _ = sim.step(dt, &input);
    input.begin_frame();
    input.apply_gamepad_snapshot(&GamepadSnapshot {
        connected: true,
        ..GamepadSnapshot::default()
    });
    assert!(
        sim.campaign.warp.active && sim.campaign.warp.is_to_hub(),
        "Gamepad [VIEW] at y = 3,000 m must trigger WarpKind::ToHub"
    );
    assert!(
        !sim.map_expanded,
        "Gamepad [VIEW] in high orbit must jump instead of opening tactical map"
    );

    // 4. Climbing to y = 3,600 m for 2.0 s auto-triggers WarpKind::ToHub, reaches alpha == 1.0,
    //    and transitions cleanly to 3D Sector Hub outside from_node facing outward!
    sim.campaign.warp.reset();
    sim.orbital_escape_charge = 0.0;
    let credits_before = sim.campaign.credits;
    let tel = TelemetrySnapshot::default();
    for tick in 0..120 {
        if let Some(s) = sim.world.fighter_by_id_mut(ship_id) {
            s.position = Vec3::new(0.0, 3_600.0, 0.0);
            s.velocity = Vec3::ZERO;
        }
        let _ = sim.step(dt, &input);
        input.begin_frame();
        if tick == 60 {
            assert!(
                sim.orbital_escape_charge > 0.45 && sim.orbital_escape_charge < 0.60,
                "after ~1.0 s at 3,600 m charge should be ~50%, got {}",
                sim.orbital_escape_charge
            );
        }
    }
    assert!(
        sim.campaign.warp.active && sim.campaign.warp.is_to_hub(),
        "2.0 s at y = 3,600 m must auto-trigger WarpKind::ToHub"
    );

    let mut saw_ramp_fov = false;
    let mut saw_opaque_swap = false;
    let mut saw_hub_fade = false;
    for tick in 0..95 {
        let prev_phase = sim.game_phase;
        let _ = sim.step(dt, &input);
        input.begin_frame();
        let snap = sim.build_snapshot(&tel, 16.0 / 9.0);
        let elapsed = (tick + 1) as f32 * dt;
        if elapsed > 0.25 && elapsed < 0.42 {
            assert_eq!(sim.game_phase, GamePhase::Playing);
            assert!(snap.camera_fov_deg > 78.0 && snap.speed_factor > 0.45);
            saw_ramp_fov = true;
        }
        if prev_phase == GamePhase::Playing && sim.game_phase == GamePhase::Campaign {
            assert!(
                (sim.campaign.warp.alpha - 1.0).abs() < 1e-4,
                "ToHub swap must happen at alpha == 1.0, got {}",
                sim.campaign.warp.alpha
            );
            assert!(!sim.campaign_ui.map_open);
            // Verify ship spawned just outside `target` facing strictly outward at brisk cruise!
            let p = &sim.campaign.galaxy.planets[target];
            let radial = sim.campaign_ui.hub.ship_pos - p.pos;
            let dist = radial.length();
            assert!(
                dist > p.radius_m + 50.0 && dist < p.radius_m + 350.0,
                "hub breakout ship must spawn just outside from_node, dist={dist:.1}, r={:.1}",
                p.radius_m
            );
            let fwd = Quat::from_euler_yxz(
                sim.campaign_ui.hub.ship_yaw,
                sim.campaign_ui.hub.ship_pitch,
                0.0,
            )
            .forward();
            let outward_dot = fwd.dot(radial.normalize_or_zero());
            assert!(
                outward_dot > 0.85,
                "hub breakout ship must face outward away from planet, dot={outward_dot:.3}"
            );
            assert!(
                sim.campaign_ui.hub.ship_speed >= 200.0,
                "hub breakout ship must have brisk cruise velocity, got {}",
                sim.campaign_ui.hub.ship_speed
            );
            saw_opaque_swap = true;
        }
        if elapsed > 0.85 && elapsed < 1.15 && sim.game_phase == GamePhase::Campaign {
            assert!(sim.campaign.warp.alpha > 0.05 && sim.campaign.warp.alpha < 0.95);
            saw_hub_fade = true;
        }
    }
    assert!(saw_ramp_fov && saw_opaque_swap && saw_hub_fade);
    assert_eq!(sim.game_phase, GamePhase::Campaign);
    assert!(!sim.campaign_ui.map_open);
    assert!(!sim.campaign.warp.active && sim.campaign.warp.alpha == 0.0);
    assert!(
        sim.campaign.credits >= credits_before + 100,
        "mid-battle orbital breakout must award salvage CR"
    );
    assert!(sim.campaign.dirty);
    let snap_saved = sim
        .saved_campaign
        .as_ref()
        .expect("ongoing campaign must mirror save snapshot");
    assert!(
        !snap_saved.warp.active && snap_saved.warp.alpha == 0.0,
        "mirrored saved_campaign snapshot must never store active WarpState"
    );
}

#[test]
fn warp_out_race_guards_prevent_stuck_white_overlay_and_clobbered_victory_or_respawn() {
    use crate::campaign::CampaignEndState;
    use crate::types::TelemetrySnapshot;

    let dt = 1.0 / 60.0;
    let tel = TelemetrySnapshot::default();
    let mut input = InputState {
        window_width: 1280,
        window_height: 720,
        ..InputState::default()
    };

    // 1. BLOCKER 1 regression: Exiting Veteran Homeworld Defeat debrief DURING the 0.45..1.30 s
    //    opaque warp hold must reset warp_alpha to 0.0 (never freeze opaque white over Campaign Entry!)
    let mut sim = Simulation::new(42);
    sim.start_new_campaign(
        0xB10C_0001,
        SectorSize::Small,
        CampaignDiff::Veteran,
        Faction::Vanguard,
    );
    let hw = sim.campaign.player_homeworld();
    sim.campaign.defense_node = Some(hw);
    assert!(sim.launch_campaign_battle(hw as usize, 0));
    let _ = board_first_friendly_starfighter_at_alt(&mut sim, 3_000.0);

    input.set_key(Key::Enter, true);
    let _ = sim.step(dt, &input);
    input.begin_frame();
    input.set_key(Key::Enter, false);
    // Step right to the exact swap tick (`0.45 s` -> `GamePhase::Defeat` while `warp.alpha == 1.0`)
    for _ in 0..32 {
        let _ = sim.step(dt, &input);
        input.begin_frame();
        if sim.game_phase == GamePhase::Defeat {
            break;
        }
    }
    assert_eq!(sim.game_phase, GamePhase::Defeat);
    assert!(
        sim.campaign.warp.active && (sim.campaign.warp.alpha - 1.0).abs() < 1e-4,
        "Defeat debrief entered during opaque warp hold"
    );

    // Immediately double-tap Enter on Defeat debrief during the opaque hold!
    input.set_key(Key::Enter, true);
    let _ = sim.step(dt, &input);
    input.begin_frame();
    input.set_key(Key::Enter, false);
    assert_eq!(sim.game_phase, GamePhase::Campaign);
    assert!(sim.campaign_ui.entry_open);
    assert!(
        !sim.campaign.warp.active && sim.campaign.warp.alpha == 0.0,
        "exiting Defeat debrief must clear warp state immediately"
    );
    let entry_snap = sim.build_snapshot(&tel, 16.0 / 9.0);
    assert_eq!(
        entry_snap.hud.warp_alpha, 0.0,
        "Campaign Entry HUD must never have stuck white warp_alpha"
    );

    // 2. BLOCKER 2a regression: Winning a battle during the 0.00..0.45 s ToHub ramp cancels warp
    //    so Victory debrief is NEVER clobbered by a delayed retreat_campaign_battle_to_orbit!
    let mut sim2 = Simulation::new(42);
    sim2.start_new_campaign(
        0xB10C_0002,
        SectorSize::Small,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let target = (0..sim2.campaign.galaxy.planet_count as usize)
        .find(|&i| sim2.campaign.is_planet_drop_ready(i))
        .expect("drop-ready planet");
    assert!(sim2.launch_campaign_battle(target, 0));
    let _ = board_first_friendly_starfighter_at_alt(&mut sim2, 3_000.0);

    input.set_key(Key::Enter, true);
    let _ = sim2.step(dt, &input);
    input.begin_frame();
    input.set_key(Key::Enter, false);
    assert!(sim2.campaign.warp.active && !sim2.campaign.warp.swapped);

    // Step 10 ticks (~0.17 s) into ramp, then win battle!
    for _ in 0..10 {
        let _ = sim2.step(dt, &input);
        input.begin_frame();
    }
    sim2.dominion_tickets = 0;
    let _ = sim2.step(dt, &input);
    input.begin_frame();
    assert_eq!(sim2.game_phase, GamePhase::Victory);
    assert!(
        !sim2.campaign.warp.active,
        "Victory during ToHub ramp must cancel warp"
    );
    for _ in 0..60 {
        let _ = sim2.step(dt, &input);
        input.begin_frame();
    }
    assert_eq!(
        sim2.game_phase,
        GamePhase::Victory,
        "Victory debrief must stay active and never be overwritten by delayed retreat"
    );
    assert!(
        sim2.campaign
            .last_report
            .is_some_and(|r| r.player_won && !r.retreated),
        "PostBattleReport must reflect Victory, not retreat"
    );

    // 3. BLOCKER 2b regression: Player ship destroyed during 0.00..0.45 s ToHub ramp cancels warp
    //    and keeps Respawn cleanly intact!
    let mut sim3 = Simulation::new(42);
    sim3.start_new_campaign(
        0xB10C_0003,
        SectorSize::Small,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let t3 = (0..sim3.campaign.galaxy.planet_count as usize)
        .find(|&i| sim3.campaign.is_planet_drop_ready(i))
        .expect("drop-ready planet");
    assert!(sim3.launch_campaign_battle(t3, 0));
    let ship_id = board_first_friendly_starfighter_at_alt(&mut sim3, 3_000.0);

    input.set_key(Key::Enter, true);
    let _ = sim3.step(dt, &input);
    input.begin_frame();
    input.set_key(Key::Enter, false);
    for _ in 0..10 {
        let _ = sim3.step(dt, &input);
        input.begin_frame();
    }
    if let Some(s) = sim3.world.fighter_by_id_mut(ship_id) {
        s.alive = false;
        s.health = 0.0;
    }
    let _ = sim3.step(dt, &input);
    input.begin_frame();
    assert_eq!(sim3.game_phase, GamePhase::Respawn);
    assert!(
        !sim3.campaign.warp.active && sim3.campaign.warp.alpha == 0.0,
        "Respawn during ToHub ramp must cancel warp cleanly"
    );
    for _ in 0..60 {
        let _ = sim3.step(dt, &input);
        input.begin_frame();
    }
    assert_eq!(
        sim3.game_phase,
        GamePhase::Respawn,
        "Respawn must never be overwritten by a cancelled ToHub ramp"
    );
    assert_eq!(sim3.campaign.end_state, CampaignEndState::Ongoing);
}

#[test]
fn mid_battle_orbital_breakout_on_veteran_homeworld_enters_defeat() {
    use crate::campaign::CampaignEndState;

    let mut sim = Simulation::new(42);
    sim.start_new_campaign(
        0x7002_CAFE,
        SectorSize::Small,
        CampaignDiff::Veteran,
        Faction::Vanguard,
    );
    let hw = sim.campaign.player_homeworld();
    sim.campaign.defense_node = Some(hw);
    assert!(sim.launch_campaign_battle(hw as usize, 0));
    let _ = board_first_friendly_starfighter_at_alt(&mut sim, 3_000.0);

    let mut input = InputState {
        window_width: 1280,
        window_height: 720,
        ..InputState::default()
    };
    input.set_key(Key::Enter, true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_key(Key::Enter, false);
    assert!(sim.campaign.warp.active && sim.campaign.warp.is_to_hub());

    for _ in 0..95 {
        let _ = sim.step(1.0 / 60.0, &input);
        input.begin_frame();
    }
    assert_eq!(sim.campaign.end_state, CampaignEndState::Defeat);
    assert_eq!(
        sim.game_phase,
        GamePhase::Defeat,
        "orbital breakout abandoning Veteran Homeworld defense must enter GamePhase::Defeat"
    );
    assert!(!sim.campaign.warp.active);
    assert!(!sim.has_saved_campaign());
}

#[test]
fn friendly_world_land_patrol_spawns_boardable_ships_zero_enemies_and_zero_penalty_breakout() {
    use crate::world::PilotKind;

    let mut sim = Simulation::new(42);
    sim.start_new_campaign(
        0x7003_FACE,
        SectorSize::Medium,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let hw = sim.campaign.player_homeworld() as usize;
    assert!(sim.campaign.is_planet_patrol_ready(hw));
    assert!(!sim.campaign.is_planet_drop_ready(hw));
    assert!(sim.campaign.is_planet_landable(hw));

    let turn_before = sim.campaign.turn;
    let credits_before = sim.campaign.credits;
    let mut sounds = Vec::new();
    assert!(sim.begin_campaign_warp_drop(hw, 0, &mut sounds));
    let mut input = InputState {
        window_width: 1280,
        window_height: 720,
        ..InputState::default()
    };
    for _ in 0..95 {
        let _ = sim.step(1.0 / 60.0, &input);
        input.begin_frame();
    }
    assert_eq!(sim.game_phase, GamePhase::Playing);
    assert!(sim.campaign_patrol);

    // Verify >= 2 parked boardable friendly starfighters, 0 active enemies, 0 enemy tickets
    let pf = sim.campaign.player_faction;
    let ef = pf.enemy();
    let parked_friendly = sim
        .world
        .starfighters
        .iter()
        .filter(|s| s.alive && s.pilot == PilotKind::Parked && s.faction == pf)
        .count();
    assert!(
        parked_friendly >= 2,
        "friendly patrol must guarantee >= 2 parked boardable friendly starfighters, got {parked_friendly}"
    );
    let active_enemy_troopers = sim
        .world
        .troopers
        .iter()
        .filter(|t| t.alive && t.faction == ef)
        .count();
    let active_enemy_ships = sim
        .world
        .starfighters
        .iter()
        .filter(|s| s.alive && s.faction == ef)
        .count();
    let active_enemy_tanks = sim
        .world
        .hover_tanks
        .iter()
        .filter(|k| k.alive && k.faction == ef)
        .count();
    assert_eq!(active_enemy_troopers, 0, "0 active enemy troopers");
    assert_eq!(active_enemy_ships, 0, "0 active enemy starfighters");
    assert_eq!(active_enemy_tanks, 0, "0 active enemy hover tanks");
    assert_eq!(
        sim.dominion_tickets, 0,
        "0 enemy tickets in friendly patrol"
    );

    // Step 120 ticks on the ground -> zero premature Victory/Defeat & zero ticket drain!
    let my_tickets_start = sim.vanguard_tickets;
    for _ in 0..120 {
        let _ = sim.step(1.0 / 60.0, &input);
        input.begin_frame();
    }
    assert_eq!(sim.game_phase, GamePhase::Playing);
    assert_eq!(sim.vanguard_tickets, my_tickets_start);

    // Board a parked friendly starfighter and climb past 3,500 m -> returns to 3D Hub with 0 penalty!
    let ship_id = board_first_friendly_starfighter_at_alt(&mut sim, 3_600.0);
    for _ in 0..125 {
        if let Some(s) = sim.world.fighter_by_id_mut(ship_id) {
            s.position = Vec3::new(0.0, 3_600.0, 0.0);
            s.velocity = Vec3::ZERO;
        }
        let _ = sim.step(1.0 / 60.0, &input);
        input.begin_frame();
    }
    assert!(sim.campaign.warp.active && sim.campaign.warp.is_to_hub());
    for _ in 0..95 {
        let _ = sim.step(1.0 / 60.0, &input);
        input.begin_frame();
    }
    assert_eq!(sim.game_phase, GamePhase::Campaign);
    assert!(!sim.campaign_ui.map_open);
    assert!(!sim.campaign_patrol);
    assert_eq!(
        sim.campaign.turn, turn_before,
        "friendly patrol orbital breakout must NOT advance campaign turn"
    );
    assert_eq!(
        sim.campaign.credits, credits_before,
        "friendly patrol orbital breakout must have 0 credit penalty/payout"
    );
    assert_eq!(sim.campaign.player_node, hw as u8);

    // Pause -> RETURN TO ORBIT also exits Friendly Patrol with 0 penalty!
    assert!(sim.launch_campaign_battle(hw, 0));
    assert!(sim.campaign_patrol);
    sim.game_phase = GamePhase::Paused;
    let pl = menu_layout::PauseMenuLayout::from_screen(1280.0, 720.0);
    input.mouse_pos = pl.button_center_px(menu_layout::PauseButton::Restart);
    input.set_mouse_left(true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);
    assert_eq!(sim.game_phase, GamePhase::Campaign);
    assert!(!sim.campaign_patrol);
    assert_eq!(sim.campaign.turn, turn_before);
    assert_eq!(sim.campaign.credits, credits_before);
}

#[cfg(target_os = "macos")]
#[ignore = "headless Metal PNG capture for PRD 070 high-orbit breakout gauge visual QA"]
#[test]
fn render_prd070_orbital_breakout_qa_png() {
    use crate::math::{Quat, QuatExt};
    use crate::procgen;
    use crate::render::Renderer;
    use crate::types::TelemetrySnapshot;
    use std::path::PathBuf;

    let out_dir = PathBuf::from(
        std::env::var("ORBITAL_CAMPAIGN_QA_DIR").unwrap_or_else(|_| "/tmp/campaign_qa".to_string()),
    );
    std::fs::create_dir_all(&out_dir).expect("create QA dir");

    let mut sim = Simulation::new(42);
    sim.start_new_campaign(
        0xCAFE_7070,
        SectorSize::Medium,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let target = (0..sim.campaign.galaxy.planet_count as usize)
        .find(|&i| sim.campaign.is_planet_drop_ready(i))
        .expect("drop-ready planet");
    assert!(sim.launch_campaign_battle(target, 0));

    let ship_id = board_first_friendly_starfighter_at_alt(&mut sim, 3_600.0);
    if let Some(ship) = sim.world.fighter_by_id_mut(ship_id) {
        // Pitch nose gently up into deep space with curved planet horizon visible below!
        ship.position = Vec3::new(-180.0, 3_600.0, 240.0);
        ship.yaw = -0.35;
        ship.pitch = 0.28;
        ship.roll = -0.14;
        ship.visual_bank = -0.18;
        ship.rotation = Quat::from_euler_yxz(ship.yaw, ship.pitch, ship.roll);
        ship.speed = 315.0;
        ship.throttle = 1.0;
        ship.boosting = true;
        ship.velocity = Vec3::new(0.0, 145.0, -280.0);
    }
    sim.world.player_mut().position = Vec3::new(-180.0, 3_600.0, 240.0);
    sim.orbital_escape_charge = 0.68;
    sim.cursor_locked = true;
    sim.time = 6.2;

    let meshes = procgen::build_all_meshes(&sim.world.map);
    let mut renderer = Renderer::new(1280, 720, true).expect("headless Metal renderer");
    renderer.upload_meshes(&meshes);

    let tel = TelemetrySnapshot::default();
    let snap = sim.build_snapshot(&tel, 1280.0 / 720.0);
    let out_path = out_dir.join("orbital_breakout_high_orbit.png");
    renderer
        .render_to_png(&snap, &out_path)
        .expect("render PRD 070 high-orbit breakout PNG");
    eprintln!(
        "Rendered PRD 070 High-Orbit Breakout PNG -> {} (alt={:.0}m, charge={:.0}%)",
        out_path.display(),
        snap.hud.altitude,
        snap.hud.orbital_escape_charge * 100.0
    );
}
