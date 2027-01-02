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

    // 2. Campaign Entry -> click LAUNCH -> starts Medium Vanguard campaign on 2D Sector Map
    let el = menu_layout::CampaignEntryLayout::from_screen(1280.0, 720.0);
    input.mouse_pos = el.launch_btn.center_px(el.scale);
    input.set_mouse_left(true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);
    assert!(sim.campaign.active);
    assert!(!sim.campaign_ui.entry_open);
    assert!(sim.campaign_ui.map_open);
    assert!(sim.campaign.take_dirty());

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
    assert_eq!(sim.game_phase, GamePhase::Playing);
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

    // 6. Click LAUNCH TO ORBIT -> returns directly to GamePhase::Campaign
    let dl = menu_layout::CampaignDebriefLayout::from_screen(1280.0, 720.0);
    input.mouse_pos = dl.primary_btn.center_px(dl.scale);
    input.set_mouse_left(true);
    let _ = sim.step(1.0 / 60.0, &input);
    input.begin_frame();
    input.set_mouse_left(false);
    assert_eq!(sim.game_phase, GamePhase::Campaign);
    assert!(!sim.campaign_ui.entry_open && sim.campaign_ui.map_open);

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
