use super::widgets::{HudBuilder, StrBuf, altitude_to_ribbon_t, fmt_fixed_bytes};
use super::*;
use crate::controls::{ControlBindings, GameAction};
use crate::math::{FRAC_PI_2, PI, Vec2, Vec3, clamp};
use crate::net::protocol::encode_ascii_fixed;
use crate::terrain_math::{MAX_CORRIDORS, MAX_CPS};
use crate::types::{
    ActiveCaptureHud, AlertSeverity, AltitudeRegime, AwardTier, BlastDoorHud, CombatAlert,
    CommandPostHud, DamageIndicator, DeathAttribution, Faction, FloorplanRect, GamePhase, HudState,
    IffMarker, InfantryClass, KillFeedEntry, LobbyHudState, LobbyRoomRow, MinimapBox, MpRoomConfig,
    MpRosterRow, ORBITAL_SPAWN_ID, OffscreenMarker, OffscreenMarkerKind, RadarBlip, RadarBlipKind,
    RemoteNametag, RespawnMapDot, ScorePopup, SubsystemHud, SubsystemKind, TargetInfoHud,
    WeaponVariant, menu_layout, respawn_layout,
};

const STD_RES: [(f32, f32); 2] = [(1280.0, 720.0), (1920.0, 1080.0)];
const ALL_RES: [(f32, f32); 4] = [
    (1280.0, 720.0),
    (1920.0, 1080.0),
    (2560.0, 1440.0),
    (3024.0, 1964.0),
];

fn fp_rect(min_x: f32, min_z: f32, max_x: f32, max_z: f32, kind: u8) -> FloorplanRect {
    FloorplanRect {
        min_x,
        min_z,
        max_x,
        max_z,
        kind,
    }
}

fn bdoor(x: f32, z: f32, half_w: f32, axis_x: bool, status: u8, open_frac: f32) -> BlastDoorHud {
    BlastDoorHud {
        x,
        z,
        half_w,
        axis_x,
        status,
        open_frac,
    }
}

fn mbox(rel_x: f32, rel_z: f32, hx: f32, hz: f32, ux: f32, uy: f32, kind: u8) -> MinimapBox {
    MinimapBox {
        rel_x,
        rel_z,
        half_x: hx,
        half_z: hz,
        ux,
        uy,
        kind,
    }
}

fn map_dot(x: f32, y: f32, faction: Faction, kind: RadarBlipKind) -> RespawnMapDot {
    RespawnMapDot {
        map_pos: Vec2::new(x, y),
        faction,
        kind,
    }
}

fn tgt_info(
    name: &'static str,
    faction: Faction,
    hp: f32,
    sh: f32,
    dist: f32,
    spd: f32,
) -> TargetInfoHud {
    TargetInfoHud {
        name,
        faction,
        health_frac: hp,
        shield_frac: sh,
        distance_m: dist,
        closing_speed: spd,
        is_subsystem: false,
    }
}

fn roster_row(
    name: &str,
    faction: u8,
    kills: u16,
    deaths: u16,
    ping_ms: u16,
    is_local: bool,
) -> MpRosterRow {
    MpRosterRow {
        callsign: encode_ascii_fixed(name),
        faction,
        kills,
        deaths,
        ping_ms,
        is_local,
    }
}

fn assert_quads_finite(quads: &[HudQuad]) {
    for q in quads {
        assert!(q.rect.iter().all(|v| v.is_finite()) && q.uv_rect.iter().all(|v| v.is_finite()));
        assert!(q.color.iter().all(|v| v.is_finite()) && q.params.iter().all(|v| v.is_finite()));
    }
}

fn build_at(hud: &HudState, w: f32, h: f32, t: f32) -> Vec<HudQuad> {
    let mut quads = Vec::new();
    build_hud_quads(hud, Vec3::ZERO, w, h, t, &mut quads);
    assert_quads_finite(&quads);
    quads
}

fn count_glyphs_in(quads: &[HudQuad], r: menu_layout::UiRect, s: f32, tol: f32) -> usize {
    let (x0, y0, x1, y1) = (r.x * s, r.y * s, (r.x + r.w) * s, (r.y + r.h) * s);
    quads
        .iter()
        .filter(|q| {
            q.params[0] == HUD_MODE_GLYPH
                && q.rect[0] >= x0 - tol * s
                && q.rect[0] + q.rect[2] <= x1 + tol * s
                && q.rect[1] >= y0 - tol * s
                && q.rect[1] + q.rect[3] <= y1 + tol * s
        })
        .count()
}

fn assert_modal_glyphs_fit(
    quads: &[HudQuad],
    modal: menu_layout::UiRect,
    s: f32,
    mx_pad: f32,
    my_pad: f32,
    ctx: &str,
) -> usize {
    let (x0, y0, x1, y1) = (
        modal.x * s,
        modal.y * s,
        (modal.x + modal.w) * s,
        (modal.y + modal.h) * s,
    );
    let mut count = 0usize;
    for q in quads {
        if q.params[0] == HUD_MODE_GLYPH && q.rect[1] >= y0 - 1.0 {
            count += 1;
            assert!(
                q.rect[0] >= x0 + mx_pad * s && q.rect[0] + q.rect[2] <= x1 - mx_pad * s,
                "{ctx}: glyph X {:?} overflowed [{x0}..{x1}]",
                q.rect
            );
            assert!(
                q.rect[1] + q.rect[3] <= y1 - my_pad * s,
                "{ctx}: glyph Y {:?} overflowed bottom {y1}",
                q.rect
            );
        }
    }
    count
}

fn assert_no_overlaps(rects: &[menu_layout::UiRect]) {
    for (i, &a) in rects.iter().enumerate() {
        for &b in rects.iter().skip(i + 1) {
            assert!(!a.overlaps(b));
        }
    }
}

fn make_cp_set(
    cp_n: usize,
    name: &'static str,
    with_screen: bool,
) -> ([Vec2; MAX_CPS], Vec<CommandPostHud>) {
    let mut cp_pos = [Vec2::ZERO; MAX_CPS];
    let mut cps = Vec::with_capacity(cp_n);
    for (i, slot) in cp_pos.iter_mut().enumerate().take(cp_n) {
        let frac = (i as f32) / ((cp_n.saturating_sub(1).max(1)) as f32);
        *slot = Vec2::new(0.18 + (i % 3) as f32 * 0.30, 0.16 + frac * 0.68);
        let owner = if i == 0 {
            Faction::Vanguard
        } else if i == cp_n - 1 {
            Faction::Dominion
        } else {
            Faction::Neutral
        };
        cps.push(CommandPostHud {
            id: i,
            name,
            world_pos: Vec3::new((i as f32 - 3.5) * 32.0, 24.0, 0.0),
            screen_pos: with_screen.then_some(Vec3::new(0.15 + frac * 0.70, 0.45, 0.5)),
            owner,
            capture_progress: 0.0,
            contested: i == cp_n / 2,
        });
    }
    (cp_pos, cps)
}

fn make_single_cp() -> CommandPostHud {
    CommandPostHud {
        id: 0,
        name: "VANGUARD FORWARD BASE",
        world_pos: Vec3::ZERO,
        screen_pos: None,
        owner: Faction::Vanguard,
        capture_progress: 1.0,
        contested: false,
    }
}

fn sample_mp_roster() -> Vec<MpRosterRow> {
    vec![
        roster_row("ORBITAL_ACE", 0, 11, 3, 42, true),
        roster_row("IRON_VEX", 1, 8, 5, 68, false),
        roster_row("RED_BARON", 1, 7, 4, 74, false),
    ]
}

fn rich_playing_hud() -> HudState {
    let mut hud = HudState {
        game_phase: GamePhase::Playing,
        vanguard_tickets: 132,
        dominion_tickets: 118,
        in_ship: true,
        speed: 245.0,
        altitude: 1420.0,
        vertical_speed: 185.0,
        throttle: 0.92,
        is_boosting: true,
        camera_yaw_rad: 0.72,
        camera_pitch_rad: 0.34,
        ship_roll_rad: -0.25,
        regime: AltitudeRegime::CloudDeck,
        boost: 0.72,
        weapon_heat: 0.45,
        missile_lock: 0.98,
        hit_marker: 0.8,
        dominion_ticket_bleed: true,
        velocity_screen_pos: Some(Vec2::new(0.48, 0.53)),
        target_screen_pos: Some(Vec2::new(0.54, 0.46)),
        lead_pip_screen_pos: Some(Vec2::new(0.57, 0.44)),
        target_info: Some(tgt_info(
            "DOMINION INTERCEPTOR",
            Faction::Dominion,
            0.72,
            0.40,
            318.0,
            142.0,
        )),
        interact_prompt: Some("[E] LAND IN HANGAR".to_string()),
        show_telemetry: true,
        radar_range: 1800.0,
        secondary_name: "CONCUSSION MISSILE",
        cursor_locked: true,
        command_posts: vec![CommandPostHud {
            id: 2,
            name: "CENTRAL CITADEL",
            world_pos: Vec3::new(120.0, 58.0, -180.0),
            screen_pos: Some(Vec3::new(0.5, 0.65, 0.3)),
            owner: Faction::Vanguard,
            capture_progress: 0.6,
            contested: true,
        }],
        radar_blips: vec![RadarBlip {
            rel_x: 120.0,
            rel_z: -240.0,
            rel_y: 180.0,
            faction: Faction::Dominion,
            kind: RadarBlipKind::Starfighter,
        }],
        damage_indicators: vec![DamageIndicator {
            rel_angle_rad: FRAC_PI_2,
            intensity: 0.85,
        }],
        offscreen_markers: vec![OffscreenMarker {
            angle_rad: 1.2,
            faction: Faction::Dominion,
            kind: OffscreenMarkerKind::LockedTarget,
            label: "HOSTILE FIGHTER",
            distance_m: 410.0,
        }],
        combat_alerts: vec![CombatAlert {
            text: "ATMOSPHERIC RE-ENTRY",
            severity: AlertSeverity::Warning,
            pulse: 0.8,
        }],
        score_popups: vec![ScorePopup {
            text: "ELIMINATION",
            points: 100,
            age_sec: 0.4,
            faction: Faction::Vanguard,
        }],
        kill_feed: vec![KillFeedEntry {
            text: "VANGUARD PILOT DESTROYED IDS TURRETS".to_string(),
            faction: Faction::Vanguard,
            age_sec: 1.2,
        }],
        ..HudState::default()
    };
    hud.dominion_cruiser.subsystems.push(SubsystemHud {
        kind: SubsystemKind::ShieldGenerator,
        faction: Faction::Dominion,
        world_pos: Vec3::new(400.0, 3650.0, 500.0),
        screen_pos: Some(Vec3::new(0.62, 0.35, 0.1)),
        health: 220.0,
        max_health: 300.0,
        destroyed: false,
    });
    hud
}

#[test]
fn hud_generates_quads_for_all_game_phases() {
    for phase in [
        GamePhase::Title,
        GamePhase::Campaign,
        GamePhase::Playing,
        GamePhase::Paused,
        GamePhase::Respawn,
        GamePhase::Victory,
        GamePhase::Defeat,
    ] {
        let mut hud = rich_playing_hud();
        hud.game_phase = phase;
        let quads = build_at(&hud, 1280.0, 720.0, 2.5);
        assert!(quads.len() > 20 && quads.len() < 1800);
    }
}

#[test]
fn hud_includes_telemetry_when_enabled() {
    let mut hud = HudState {
        game_phase: GamePhase::Playing,
        ..HudState::default()
    };
    let q_off = build_at(&hud, 1280.0, 720.0, 1.0);
    hud.show_telemetry = true;
    assert!(build_at(&hud, 1280.0, 720.0, 1.0).len() > q_off.len() + 30);
}

#[test]
fn dynamic_starfighter_elements_emit_arcs_horizon_and_target_card() {
    let quads = build_at(&rich_playing_hud(), 1280.0, 720.0, 2.5);
    assert!(
        quads
            .iter()
            .filter(|q| q.params[0] == HUD_MODE_CIRCLE
                && q.params[2] > 0.002
                && q.params[3].abs() > 0.01)
            .count()
            >= 8
    );
    assert!(
        quads
            .iter()
            .filter(|q| q.params[0] == HUD_MODE_LINE)
            .count()
            >= 50
    );
}

#[test]
fn infantry_capture_widget_pad_cue_and_damage_arcs_emit_cleanly() {
    let hud = HudState {
        game_phase: GamePhase::Playing,
        player_health: 82.0,
        player_shield: 24.0,
        weapon_heat: 0.48,
        stamina: 0.72,
        ads_factor: 0.4,
        fire_bloom: 0.35,
        can_switch_class: true,
        nearest_pad_dist: Some(84.0),
        nearest_pad_angle_rad: -0.75,
        active_capture: Some(ActiveCaptureHud {
            cp_id: 2,
            name: "CENTRAL CITADEL",
            owner: Faction::Neutral,
            progress: 0.64,
            contested: true,
            friendly_count: 3,
            enemy_count: 2,
        }),
        target_info: Some(tgt_info(
            "DOMINION HEAVY",
            Faction::Dominion,
            0.65,
            0.30,
            44.0,
            6.0,
        )),
        damage_indicators: vec![DamageIndicator {
            rel_angle_rad: 1.1,
            intensity: 0.9,
        }],
        score_popups: vec![ScorePopup {
            text: "ELIMINATION",
            points: 100,
            age_sec: 0.3,
            faction: Faction::Vanguard,
        }],
        ..HudState::default()
    };
    let mut base = HudState {
        game_phase: GamePhase::Playing,
        ..HudState::default()
    };
    let q_base = build_at(&base, 1280.0, 720.0, 1.5);
    let q_rich = build_at(&hud, 1280.0, 720.0, 1.5);
    assert!(q_rich.len() > q_base.len() + 60 && q_rich.len() < 1800);
    for w in [0.0, 160.0, 900.0, 1700.0, 3000.0, 4200.0].windows(2) {
        assert!(altitude_to_ribbon_t(w[1]) > altitude_to_ribbon_t(w[0]));
    }
    base.dominion_ticket_bleed = true;
    assert!(build_at(&base, 1280.0, 720.0, 1.5).len() > q_base.len());
}

#[test]
fn offscreen_top_marker_avoids_overlapping_active_combat_alert() {
    let hud = HudState {
        game_phase: GamePhase::Playing,
        in_ship: true,
        combat_alerts: vec![CombatAlert {
            text: "ATMOSPHERIC RE-ENTRY",
            severity: AlertSeverity::Warning,
            pulse: 0.8,
        }],
        offscreen_markers: vec![OffscreenMarker {
            angle_rad: 0.0,
            faction: Faction::Dominion,
            kind: OffscreenMarkerKind::CapitalCruiser,
            label: "IDS SOVEREIGN",
            distance_m: 2700.0,
        }],
        ..HudState::default()
    };
    let quads = build_at(&hud, 1280.0, 720.0, 1.0);
    let alert_bottom = quads
        .iter()
        .find(|q| {
            q.params[0] == HUD_MODE_RECT && (q.rect[1] - 108.0).abs() < 1.0 && q.rect[3] > 18.0
        })
        .map(|q| q.rect[1] + q.rect[3])
        .expect("combat alert banner");
    let marker_top = quads
        .iter()
        .find(|q| {
            q.params[0] == HUD_MODE_RECT
                && q.params[2] == 0.0
                && q.rect[2] > 40.0
                && (q.rect[3] - 13.0).abs() < 0.5
        })
        .map(|q| q.rect[1])
        .expect("offscreen marker label box");
    assert!(marker_top >= alert_bottom + 8.0);
}

#[test]
fn title_cta_box_contains_all_glyphs_without_overflow() {
    let quads = build_at(
        &HudState {
            game_phase: GamePhase::Title,
            ..HudState::default()
        },
        1280.0,
        720.0,
        1.0,
    );
    let cta = quads
        .iter()
        .find(|q| {
            q.params[0] == HUD_MODE_RECT
                && q.params[2] >= 1.5
                && q.rect[1] > 550.0
                && q.rect[3] >= 35.0
        })
        .expect("title CTA button outline");
    let mut inside = 0usize;
    for q in &quads {
        if q.params[0] == HUD_MODE_GLYPH
            && q.rect[1] >= cta.rect[1]
            && q.rect[1] + q.rect[3] <= cta.rect[1] + cta.rect[3]
        {
            inside += 1;
            assert!(
                q.rect[0] >= cta.rect[0] + 8.0
                    && q.rect[0] + q.rect[2] <= cta.rect[0] + cta.rect[2] - 8.0
            );
        }
    }
    assert!(inside >= 20);
}

#[test]
fn pause_overlay_emits_valid_centered_card_without_overflow() {
    for &(w, h) in &STD_RES {
        let layout = menu_layout::PauseMenuLayout::from_screen(w, h);
        let quads = build_at(
            &HudState {
                game_phase: GamePhase::Paused,
                ..HudState::default()
            },
            w,
            h,
            3.0,
        );
        assert!(quads.len() > 80 && quads.len() < 800);
        assert!(
            assert_modal_glyphs_fit(&quads, layout.card, layout.scale, 8.0, 8.0, "pause") >= 105
        );
    }
}

#[test]
fn pause_overlay_haptics_toggle_is_pure_ascii_and_fits_cleanly() {
    for label in [
        "[H] HAPTICS: ON",
        "[H] HAPTICS: OFF",
        "[LB] HAPTICS: ON",
        "[LB] HAPTICS: OFF",
    ] {
        assert!(label.bytes().all(|b| (32..=95).contains(&b)));
    }
    for &(w, h) in &STD_RES {
        let layout = menu_layout::PauseMenuLayout::from_screen(w, h);
        let q_on = build_at(
            &HudState {
                game_phase: GamePhase::Paused,
                haptics_enabled: true,
                hovered_menu_btn: Some(menu_layout::PauseButton::Haptics as u8),
                ..HudState::default()
            },
            w,
            h,
            1.0,
        );
        let q_off = build_at(
            &HudState {
                game_phase: GamePhase::Paused,
                haptics_enabled: false,
                ..HudState::default()
            },
            w,
            h,
            1.0,
        );
        let g_on = count_glyphs_in(&q_on, layout.haptics_btn, layout.scale, 0.0);
        assert!(
            g_on >= 12
                && count_glyphs_in(&q_off, layout.haptics_btn, layout.scale, 0.0) == g_on + 1
        );
    }
}

#[test]
fn endgame_overlay_renders_side_by_side_buttons_and_hover_cleanly() {
    for phase in [GamePhase::Victory, GamePhase::Defeat] {
        for hovered in [None, Some(0), Some(1)] {
            for &(w, h) in &[(1280.0f32, 720.0f32), (2560.0, 1440.0)] {
                let hud = HudState {
                    game_phase: phase,
                    vanguard_tickets: if phase == GamePhase::Victory { 84 } else { 0 },
                    dominion_tickets: if phase == GamePhase::Victory { 0 } else { 61 },
                    player_kills: 14,
                    player_captures: 3,
                    player_subsystems_destroyed: 2,
                    hovered_menu_btn: hovered,
                    ..HudState::default()
                };
                let quads = build_at(&hud, w, h, 4.0);
                assert!(quads.len() > 80 && quads.len() < 1000);
                let layout = menu_layout::EndgameLayout::from_screen(w, h);
                let s = layout.scale;
                let (by, bh) = (layout.banner.y * s, layout.banner.h * s);
                for q in &quads {
                    if q.params[0] == HUD_MODE_GLYPH && q.rect[1] >= by - 1.0 {
                        assert!(q.rect[1] + q.rect[3] <= by + bh - 4.0 * s);
                    }
                }
                assert!(count_glyphs_in(&quads, layout.rematch_btn, s, 0.0) >= 14);
                assert!(count_glyphs_in(&quads, layout.main_menu_btn, s, 0.0) >= 14);
            }
        }
    }
}

#[test]
fn fmt_fixed_bytes_formats_floats_and_integers_accurately() {
    let fmt = |v: f32, d: u8, w: usize, plus: bool, zpad: bool| {
        let mut b = StrBuf::new();
        fmt_fixed_bytes(&mut b, v, d, w, plus, zpad);
        core::str::from_utf8(b.as_bytes()).unwrap().to_string()
    };
    for (args, exp) in [
        ((451.4, 1, 5, false, false), "451.4"),
        ((2.202, 2, 5, false, false), " 2.20"),
        ((0.05, 2, 4, false, false), "0.05"),
        ((128.0, 0, 5, false, false), "  128"),
        ((-42.4, 0, 0, false, false), "-42"),
        ((f32::NAN, 1, 4, false, false), " 0.0"),
        ((45.0, 0, 3, false, true), "045"),
        ((142.0, 0, 0, true, false), "+142"),
        ((-265.0, 0, 0, true, false), "-265"),
        ((0.0, 0, 0, true, false), "0"),
    ] {
        assert_eq!(fmt(args.0, args.1, args.2, args.3, args.4), exp);
    }

    let mut quads = Vec::new();
    let mut hb = HudBuilder::new(&mut quads, 1280.0, 720.0, 0.0);
    hb.fmt_buf("DRAWS ~30    INST ~50", &[22.0, 530.0], "");
    assert_eq!(
        core::str::from_utf8(hb.buf.as_bytes()).unwrap(),
        "DRAWS  22    INST   530"
    );
    hb.fmt_buf("~z", &[45.0], "");
    assert_eq!(core::str::from_utf8(hb.buf.as_bytes()).unwrap(), "045");
}

#[test]
fn iff_crosshair_shifts_hostile_red_and_ally_teal_with_overhead_chevrons() {
    let is_center_crosshair = |q: &HudQuad| {
        q.params[0] == HUD_MODE_LINE
            && (q.rect[0] - 640.0).abs() < 30.0
            && (q.rect[1] - 360.0).abs() < 30.0
            && (q.rect[2] - 640.0).abs() < 30.0
            && (q.rect[3] - 360.0).abs() < 30.0
    };
    let foe_hud = HudState {
        game_phase: GamePhase::Playing,
        target_info: Some(tgt_info(
            "DOMINION TROOPER",
            Faction::Dominion,
            0.65,
            0.25,
            38.0,
            2.0,
        )),
        iff_markers: vec![
            IffMarker {
                screen_pos: Vec2::new(0.42, 0.44),
                faction: Faction::Dominion,
                health_frac: 0.55,
                distance_m: 35.0,
                is_vehicle: false,
                is_aimed: false,
            },
            IffMarker {
                screen_pos: Vec2::new(0.32, 0.48),
                faction: Faction::Vanguard,
                health_frac: 0.90,
                distance_m: 24.0,
                is_vehicle: false,
                is_aimed: false,
            },
        ],
        ..HudState::default()
    };
    let q_foe = build_at(&foe_hud, 1280.0, 720.0, 1.0);
    assert!(
        q_foe
            .iter()
            .filter(|q| is_center_crosshair(q)
                && q.color[0] > 0.95
                && q.color[1] < 0.30
                && q.color[2] < 0.30)
            .count()
            >= 4
    );
    assert!(q_foe.iter().any(|q| q.params[0] == HUD_MODE_LINE
        && (q.rect[2] - 0.42 * 1280.0).abs() < 3.0
        && (q.rect[3] - 0.44 * 720.0).abs() < 3.0
        && q.color[0] > 0.95
        && q.color[1] < 0.30));
    assert!(q_foe.iter().any(|q| q.params[0] == HUD_MODE_LINE
        && (q.rect[2] - 0.32 * 1280.0).abs() < 3.0
        && (q.rect[3] - (0.48 * 720.0 - 5.0)).abs() < 3.0
        && q.color[2] > 0.90));

    let ally_hud = HudState {
        game_phase: GamePhase::Playing,
        target_info: Some(tgt_info(
            "VANGUARD TROOPER",
            Faction::Vanguard,
            0.90,
            1.0,
            22.0,
            0.0,
        )),
        ..HudState::default()
    };
    let q_ally = build_at(&ally_hud, 1280.0, 720.0, 1.0);
    assert!(
        q_ally
            .iter()
            .filter(|q| is_center_crosshair(q)
                && q.color[0] < 0.35
                && q.color[1] > 0.90
                && q.color[2] > 0.60)
            .count()
            >= 4
    );
    assert!(q_ally.iter().any(|q| q.params[0] == HUD_MODE_DIAMOND
        && (q.rect[0] + q.rect[2] * 0.5 - 640.0).abs() < 1.0
        && (q.rect[1] + q.rect[3] * 0.5 - 360.0).abs() < 1.0
        && q.color[1] > 0.90));
}

#[test]
fn vitality_arcs_shift_green_amber_crimson_and_emit_low_hp_badge() {
    let find_hp_arc = |quads: &[HudQuad], r: f32| {
        quads
            .iter()
            .rfind(|q| {
                q.params[0] == HUD_MODE_CIRCLE
                    && (q.rect[2] - r * 2.0).abs() < 1.0
                    && q.params[2] > 0.01
                    && q.params[3] > 3.0
                    && (q.color[0] > 0.15 || q.color[1] > 0.15)
            })
            .copied()
    };

    let mut hud = HudState {
        game_phase: GamePhase::Playing,
        player_health: 85.0,
        player_shield: 0.0,
        ..HudState::default()
    };
    let q_green = build_at(&hud, 1280.0, 720.0, 0.25);
    let arc_g = find_hp_arc(&q_green, 60.0).expect("emerald HP arc");
    assert!(arc_g.color[1] > 0.85 && arc_g.color[0] < 0.35);
    assert!(q_green.iter().any(|q| q.params[0] == HUD_MODE_GLYPH
        && q.rect[0] > 1100.0
        && q.rect[1] > 580.0
        && q.rect[3] >= 13.5
        && q.color[1] > 0.85));

    hud.player_health = 45.0;
    let arc_a = find_hp_arc(&build_at(&hud, 1280.0, 720.0, 0.25), 60.0).expect("amber HP arc");
    assert!(arc_a.color[0] > 0.90 && arc_a.color[1] > 0.65 && arc_a.color[2] < 0.35);

    hud.player_health = 20.0;
    let q_red = build_at(&hud, 1280.0, 720.0, 0.25);
    let arc_r = find_hp_arc(&q_red, 60.0).expect("crimson HP arc");
    assert!(
        arc_r.color[0] > 0.95
            && arc_r.color[1] < 0.30
            && arc_r.color[2] < 0.30
            && q_red.len() > q_green.len() + 4
    );

    hud.in_ship = true;
    hud.player_health = 40.0;
    hud.player_max_health = 200.0;
    let arc_ship =
        find_hp_arc(&build_at(&hud, 1280.0, 720.0, 0.25), 69.5).expect("ship hull HP arc");
    assert!(arc_ship.color[0] > 0.95 && arc_ship.color[1] < 0.30);
}

#[test]
fn hover_tank_hud_emits_armor_reticle_cannon_arc_and_status_card() {
    let mut hud = HudState {
        game_phase: GamePhase::Playing,
        in_tank: true,
        player_health: 360.0,
        player_max_health: 480.0,
        player_shield: 140.0,
        player_max_shield: 180.0,
        weapon_heat: 0.44,
        boost: 0.72,
        is_boosting: true,
        secondary_cooldown: 0.45,
        secondary_name: "CANNON",
        target_info: Some(tgt_info(
            "DOMINION HOVER TANK",
            Faction::Dominion,
            0.62,
            0.20,
            64.0,
            8.0,
        )),
        ..HudState::default()
    };
    let q_rel = build_at(&hud, 1280.0, 720.0, 1.5);
    assert!(q_rel.len() > 140 && q_rel.len() < 1800);
    assert!(
        q_rel
            .iter()
            .filter(|q| q.params[0] == HUD_MODE_LINE
                && (q.rect[0] - 640.0).abs() < 42.0
                && (q.rect[1] - 360.0).abs() < 24.0
                && q.color[0] > 0.95
                && q.color[1] < 0.30)
            .count()
            >= 8
    );
    assert!(q_rel.iter().any(|q| q.params[0] == HUD_MODE_CIRCLE
        && (q.rect[2] - 136.0).abs() < 1.0
        && q.params[2] > 0.01
        && q.params[3] < 2.5));
    hud.secondary_cooldown = 0.0;
    let q_ready = build_at(&hud, 1280.0, 720.0, 1.5);
    assert!(q_ready.len() > 140 && q_ready.len() < 1800);
}

#[test]
fn respawn_tactical_map_overlay_renders_cleanly_for_ground_and_orbital_selection() {
    let mut cp_pos = [Vec2::ZERO; MAX_CPS];
    cp_pos[..5].copy_from_slice(&[
        Vec2::new(0.50, 0.18),
        Vec2::new(0.22, 0.42),
        Vec2::new(0.50, 0.50),
        Vec2::new(0.78, 0.58),
        Vec2::new(0.50, 0.82),
    ]);
    let mut corrs = [(Vec2::ZERO, Vec2::ZERO); MAX_CORRIDORS];
    corrs[..6].copy_from_slice(&[
        (cp_pos[0], cp_pos[2]),
        (cp_pos[2], cp_pos[4]),
        (cp_pos[0], cp_pos[1]),
        (cp_pos[1], cp_pos[2]),
        (cp_pos[4], cp_pos[3]),
        (cp_pos[3], cp_pos[2]),
    ]);
    let owners = [
        Faction::Vanguard,
        Faction::Vanguard,
        Faction::Vanguard,
        Faction::Dominion,
        Faction::Dominion,
    ];
    let hud = HudState {
        game_phase: GamePhase::Respawn,
        selected_spawn_cp: 2,
        hovered_spawn_id: Some(1),
        orbital_spawn_available: true,
        respawn_timer: 1.6,
        respawn_cp_map_pos: cp_pos,
        respawn_cp_count: 5,
        respawn_corridors: corrs,
        respawn_corridor_count: 6,
        command_posts: owners
            .into_iter()
            .enumerate()
            .map(|(i, owner)| CommandPostHud {
                id: i,
                name: "CENTRAL CITADEL",
                world_pos: Vec3::ZERO,
                screen_pos: None,
                owner,
                capture_progress: 0.0,
                contested: i == 2,
            })
            .collect(),
        respawn_dots: vec![
            map_dot(0.46, 0.48, Faction::Vanguard, RadarBlipKind::Infantry),
            map_dot(0.54, 0.52, Faction::Dominion, RadarBlipKind::HoverTank),
            map_dot(0.42, 0.15, Faction::Vanguard, RadarBlipKind::Starfighter),
        ],
        ..HudState::default()
    };

    for &(w, h) in &STD_RES {
        let layout = respawn_layout::RespawnLayout::from_screen(w, h);
        let q_ground = build_at(&hud, w, h, 2.0);
        assert!(q_ground.len() > 260 && q_ground.len() < 1800);
        assert!(
            assert_modal_glyphs_fit(&q_ground, layout.modal, layout.scale, 4.0, 4.0, "respawn")
                >= 180
        );

        let mut hud_orb = HudState {
            selected_spawn_cp: ORBITAL_SPAWN_ID,
            hovered_spawn_id: Some(ORBITAL_SPAWN_ID),
            respawn_timer: 0.0,
            ..hud.clone()
        };
        assert!(build_at(&hud_orb, w, h, 2.5).len() > 260);
        hud_orb.orbital_spawn_available = false;
        hud_orb.selected_spawn_cp = 0;
        assert!(build_at(&hud_orb, w, h, 2.5).len() > 240);
    }
}

#[test]
fn bonus_class_hud_redeployment_six_cards_and_playing_score_cloak_jet_indicators() {
    for &(score, u_jet, u_inf, cls) in &[
        (200u32, false, false, InfantryClass::Trooper),
        (450u32, true, false, InfantryClass::Jet),
        (820u32, true, true, InfantryClass::Infiltrator),
    ] {
        let hud = HudState {
            game_phase: GamePhase::Respawn,
            player_class: cls,
            player_score: score,
            unlocked_jet: u_jet,
            unlocked_infiltrator: u_inf,
            orbital_spawn_available: true,
            command_posts: vec![make_single_cp()],
            ..HudState::default()
        };
        for &(w, h) in &STD_RES {
            let layout = respawn_layout::RespawnLayout::from_screen(w, h);
            let quads = build_at(&hud, w, h, 1.5);
            assert!(quads.len() > 260 && quads.len() < 2000);
            assert_modal_glyphs_fit(
                &quads,
                layout.modal,
                layout.scale,
                4.0,
                4.0,
                "6-card respawn",
            );
        }
    }

    let base_hud = HudState {
        game_phase: GamePhase::Playing,
        player_score: 320,
        can_switch_class: true,
        ..HudState::default()
    };
    let q_base = build_at(&base_hud, 1280.0, 720.0, 1.0);
    let has_right_r68 = |qs: &[HudQuad]| {
        qs.iter().any(|q| {
            q.params[0] == HUD_MODE_CIRCLE
                && (q.rect[2] - 136.0).abs() < 1.0
                && q.params[2] > 0.01
                && q.params[3] < 2.5
        })
    };
    let q_cloak = build_at(
        &HudState {
            player_class: InfantryClass::Infiltrator,
            player_score: 800,
            unlocked_jet: true,
            unlocked_infiltrator: true,
            cloak_frac: 0.72,
            ..base_hud.clone()
        },
        1280.0,
        720.0,
        1.0,
    );
    assert!(q_cloak.len() > q_base.len() + 6 && has_right_r68(&q_cloak));
    let q_jet = build_at(
        &HudState {
            player_class: InfantryClass::Jet,
            player_score: 520,
            unlocked_jet: true,
            jet_fuel: 0.65,
            ..base_hud
        },
        1280.0,
        720.0,
        1.0,
    );
    assert!(has_right_r68(&q_jet));
}

#[test]
fn hud_and_respawn_scale_cleanly_for_3_6_and_9_command_posts_without_overlap() {
    for cp_n in [3usize, 6, 9] {
        let (cp_pos, cps) = make_cp_set(cp_n, "NORTH VAULT", true);
        for phase in [GamePhase::Title, GamePhase::Playing, GamePhase::Respawn] {
            let hud = HudState {
                game_phase: phase,
                command_posts: cps.clone(),
                respawn_cp_map_pos: cp_pos,
                respawn_cp_count: cp_n,
                is_indoor_base: true,
                archetype_label: "INDOOR BASE",
                layout_label: "RING COMPLEX",
                orbital_spawn_available: true,
                ..HudState::default()
            };
            for &(w, h) in &STD_RES {
                let quads = build_at(&hud, w, h, 1.5);
                assert!(!quads.is_empty());
                if phase != GamePhase::Title {
                    let s = clamp(h / 720.0, 0.75, 2.5);
                    let cx = w * 0.5;
                    for q in &quads {
                        if q.params[0] == HUD_MODE_DIAMOND
                            && (q.rect[1] + q.rect[3] * 0.5 - 56.0 * s).abs() < 4.0 * s
                            && q.params[1] < 0.01
                        {
                            assert!(
                                q.rect[0] >= cx - 94.0 * s
                                    && q.rect[0] + q.rect[2] <= cx + 94.0 * s
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn corner_minimap_strictly_clips_floorplan_buildings_and_doors_across_all_rotations() {
    let mut indoor_hud = HudState {
        game_phase: GamePhase::Playing,
        is_indoor_base: true,
        radar_range: 110.0,
        radar_player_pos: Vec2::new(12.0, -8.0),
        floorplan_rects: vec![
            fp_rect(-18.0, -18.0, 18.0, 18.0, 1),
            fp_rect(-140.0, -6.0, 140.0, 6.0, 0),
            fp_rect(-6.0, -150.0, 6.0, 150.0, 0),
            fp_rect(60.0, 40.0, 135.0, 115.0, 3),
        ],
        blast_doors: vec![
            bdoor(18.0, 0.0, 4.0, false, 0, 0.0),
            bdoor(12.0, 96.0, 8.0, true, 1, 0.5),
            bdoor(-95.0, -8.0, 8.0, false, 2, 1.0),
        ],
        ..HudState::default()
    };
    let mut outdoor_hud = HudState {
        game_phase: GamePhase::Playing,
        radar_range: 360.0,
        minimap_boxes: vec![
            mbox(240.0, -240.0, 60.0, 45.0, 0.8, 0.6, 5),
            mbox(
                10.0,
                -340.0,
                40.0,
                40.0,
                core::f32::consts::FRAC_1_SQRT_2,
                -core::f32::consts::FRAC_1_SQRT_2,
                5,
            ),
            mbox(40.0, -60.0, 10.0, 10.0, 1.0, 0.0, 6),
        ],
        ..HudState::default()
    };

    for &(w, h) in &STD_RES {
        let s = clamp(h / 720.0, 0.75, 2.5);
        let (rcx, rcy, rr) = (92.0 * s, (h / s - 98.0) * s, 72.0 * s);
        for yaw in [0.0f32, 0.41, 1.13, PI * 0.5, 2.35, PI, PI * 1.5, 5.89] {
            indoor_hud.camera_yaw_rad = yaw;
            outdoor_hud.camera_yaw_rad = yaw;
            for hud_ref in [&indoor_hud, &outdoor_hud] {
                let quads = build_at(hud_ref, w, h, 1.0);
                let mut radar_lines = 0usize;
                for q in &quads {
                    if q.params[0] != HUD_MODE_LINE {
                        continue;
                    }
                    let (x0, y0, x1, y1) = (q.rect[0], q.rect[1], q.rect[2], q.rect[3]);
                    if (x0 + x1) * 0.5 < 185.0 * s && (y0 + y1) * 0.5 > h - 190.0 * s {
                        radar_lines += 1;
                        let hw = q.params[1];
                        assert!(
                            ((x0 - rcx).powi(2) + (y0 - rcy).powi(2)).sqrt() + hw <= rr + 0.5 * s
                        );
                        assert!(
                            ((x1 - rcx).powi(2) + (y1 - rcy).powi(2)).sqrt() + hw <= rr + 0.5 * s
                        );
                    }
                }
                assert!(radar_lines >= 12);
            }
        }
    }
}

#[test]
fn expanded_tactical_map_renders_cleanly_in_indoor_7cp_9cp_and_outdoor_without_overflow() {
    for (is_indoor, cp_n, layout_lbl) in [
        (true, 7usize, "RING COMPLEX"),
        (true, 9usize, "RESEARCH LABYRINTH"),
        (false, 5usize, ""),
    ] {
        let (cp_pos, cps) = make_cp_set(cp_n, "CENTRAL ATRIUM", false);
        let base_hud = HudState {
            game_phase: GamePhase::Playing,
            cursor_locked: true,
            is_indoor_base: is_indoor,
            archetype_label: if is_indoor {
                "INDOOR BASE"
            } else {
                "CANYON CITADEL"
            },
            layout_label: layout_lbl,
            command_posts: cps,
            respawn_cp_map_pos: cp_pos,
            respawn_cp_count: cp_n,
            player_map_pos: Vec2::new(0.48, 0.56),
            camera_yaw_rad: 0.85,
            map_extent: if is_indoor { 134.0 } else { 420.0 },
            respawn_floorplan: if is_indoor {
                vec![
                    fp_rect(0.35, 0.35, 0.65, 0.65, 1),
                    fp_rect(0.38, 0.08, 0.62, 0.24, 2),
                ]
            } else {
                Vec::new()
            },
            map_buildings: if !is_indoor {
                vec![fp_rect(0.42, 0.44, 0.52, 0.54, 5)]
            } else {
                Vec::new()
            },
            hangar_mouths: if is_indoor {
                [
                    Some((
                        Vec2::new(0.41, 0.08),
                        Vec2::new(0.59, 0.08),
                        Faction::Vanguard,
                    )),
                    Some((
                        Vec2::new(0.41, 0.92),
                        Vec2::new(0.59, 0.92),
                        Faction::Dominion,
                    )),
                ]
            } else {
                [None, None]
            },
            blast_doors: if is_indoor {
                vec![
                    bdoor(0.0, -24.0, 3.2, true, 0, 0.0),
                    bdoor(24.0, 0.0, 3.2, false, 1, 0.5),
                    bdoor(0.0, 24.0, 3.2, true, 2, 1.0),
                ]
            } else {
                Vec::new()
            },
            respawn_dots: vec![
                map_dot(0.42, 0.48, Faction::Vanguard, RadarBlipKind::Infantry),
                map_dot(0.58, 0.52, Faction::Dominion, RadarBlipKind::Infantry),
            ],
            ..HudState::default()
        };
        let exp_hud = HudState {
            map_expanded: true,
            ..base_hud.clone()
        };

        for &(w, h) in &STD_RES {
            let s = clamp(h / 720.0, 0.75, 2.5);
            let q_base = build_at(&base_hud, w, h, 1.5);
            let q_exp = build_at(&exp_hud, w, h, 1.5);
            assert!(q_exp.len() > q_base.len() + 80);

            let vw = w / s;
            let (mx0, mx1, my0, my1) = (
                ((vw - 456.0) * 0.5) * s,
                ((vw + 456.0) * 0.5) * s,
                110.0 * s,
                542.0 * s,
            );
            let has_fov_arc = q_exp.iter().any(|q| {
                q.params[0] == HUD_MODE_CIRCLE
                    && (q.rect[2] - 56.0 * s).abs() < 1.5 * s
                    && q.params[2] > 0.10
            });
            let mut panel_glyphs = 0usize;
            for q in &q_exp {
                if q.params[0] == HUD_MODE_GLYPH
                    && q.rect[1] >= my0 - 1.0
                    && q.rect[1] <= my1 + 1.0
                    && q.rect[0] >= mx0 - 24.0 * s
                    && q.rect[0] <= mx1 + 24.0 * s
                {
                    panel_glyphs += 1;
                    assert!(q.rect[0] >= mx0 + 4.0 * s && q.rect[0] + q.rect[2] <= mx1 - 4.0 * s);
                    assert!(q.rect[1] >= my0 + 2.0 * s && q.rect[1] + q.rect[3] <= my1 - 2.0 * s);
                }
            }
            assert!(panel_glyphs >= 60 && has_fov_arc);
        }
    }
}

#[test]
fn hud_gamepad_prompts_are_pure_ascii_non_overlapping_and_preserve_keyboard_mode() {
    for (phase, in_ship, in_tank) in [
        (GamePhase::Title, false, false),
        (GamePhase::Playing, false, false),
        (GamePhase::Playing, true, false),
        (GamePhase::Playing, false, true),
        (GamePhase::Paused, false, false),
        (GamePhase::Respawn, false, false),
        (GamePhase::Victory, false, false),
        (GamePhase::Defeat, false, false),
    ] {
        let kb_hud = HudState {
            game_phase: phase,
            in_ship,
            in_tank,
            interact_prompt: Some("[E] BOARD STARFIGHTER".to_string()),
            orbital_spawn_available: true,
            command_posts: vec![make_single_cp()],
            ..HudState::default()
        };
        let gp_hud = HudState {
            gamepad_connected: true,
            using_gamepad: true,
            ..kb_hud.clone()
        };

        for &(w, h) in &STD_RES {
            let q_kb = build_at(&kb_hud, w, h, 1.5);
            let q_gp = build_at(&gp_hud, w, h, 1.5);
            assert!(!q_kb.is_empty() && !q_gp.is_empty());
            assert!(
                q_gp.len() != q_kb.len()
                    || q_gp
                        .iter()
                        .zip(q_kb.iter())
                        .any(|(a, b)| a.uv_rect != b.uv_rect)
            );
            let s = clamp(h / 720.0, 0.75, 2.5);
            for q in &q_gp {
                if q.params[0] == HUD_MODE_GLYPH {
                    assert!(q.rect[0] >= -1.0 && q.rect[0] + q.rect[2] <= w + 1.0);
                    assert!(q.rect[1] >= -1.0 && q.rect[1] + q.rect[3] <= h + 1.0);
                }
            }
            if phase == GamePhase::Playing {
                let (px0, px1, py0) =
                    ((w / s - 302.0) * s, (w / s - 16.0) * s, (h / s - 164.0) * s);
                for q in &q_gp {
                    if q.params[0] == HUD_MODE_GLYPH
                        && q.rect[0] >= px0 - 2.0
                        && q.rect[1] >= py0 - 2.0
                    {
                        assert!(q.rect[0] + q.rect[2] <= px1 - 4.0 * s);
                    }
                }
            }
            if phase == GamePhase::Paused {
                let pl = menu_layout::PauseMenuLayout::from_screen(w, h);
                assert_modal_glyphs_fit(&q_gp, pl.card, pl.scale, 8.0, 8.0, "gamepad pause");
            }
        }
    }
}

#[test]
fn prd033_hud_weapon_badge_spool_charge_arc_and_redeploy_selector_fit_cleanly() {
    for &(w, h) in &[(1280.0f32, 720.0f32), (1920.0, 1080.0), (2560.0, 1440.0)] {
        let mut hud = HudState {
            game_phase: GamePhase::Playing,
            player_class: InfantryClass::Heavy,
            weapon_name: "ROTARY CHAINGUN",
            weapon_tier: AwardTier::Mk3,
            weapon_mastery_pts: 640,
            weapon_charge: 0.72,
            weapon_charge_is_spool: true,
            class_mastery: [0, 640, 0, 0, 0, 0],
            combat_alerts: vec![CombatAlert {
                text: "ELITE AWARD // MK III ROTARY CHAINGUN",
                severity: AlertSeverity::Award,
                pulse: 0.9,
            }],
            ..HudState::default()
        };
        assert!(
            build_at(&hud, w, h, 2.5)
                .iter()
                .any(|q| q.color[0] > 0.95 && q.color[1] > 0.75 && q.color[2] < 0.45)
        );

        hud.player_class = InfantryClass::Marksman;
        hud.weapon_name = "CHARGE RAIL RIFLE";
        hud.weapon_charge = 0.95;
        hud.weapon_charge_is_spool = false;
        assert!(build_at(&hud, w, h, 3.0).len() > 80);

        let layout = respawn_layout::RespawnLayout::from_screen(w, h);
        for cls in InfantryClass::ALL {
            let rhud = HudState {
                game_phase: GamePhase::Respawn,
                player_class: cls,
                player_score: 800,
                unlocked_jet: true,
                unlocked_infiltrator: true,
                class_weapon_variants: [WeaponVariant::PrimaryB; 6],
                class_mastery: [620, 300, 620, 120, 650, 280],
                weapon_name: crate::sim::weapons::weapon_spec(cls, WeaponVariant::PrimaryB).name,
                ..HudState::default()
            };
            assert!(
                count_glyphs_in(
                    &build_at(&rhud, w, h, 4.0),
                    layout.weapon_strip,
                    layout.scale,
                    2.0
                ) >= 20
            );
        }
    }
}

#[test]
fn manual_target_lock_hud_distinguishes_none_acquiring_and_locked_states_across_modes() {
    let ti = tgt_info(
        "DOMINION HOVER TANK",
        Faction::Dominion,
        0.72,
        0.45,
        118.0,
        14.0,
    );
    for (in_ship, in_tank) in [(true, false), (false, true), (false, false)] {
        let base = HudState {
            game_phase: GamePhase::Playing,
            in_ship,
            in_tank,
            player_class: InfantryClass::Heavy,
            ..HudState::default()
        };
        let acq = HudState {
            has_manual_lock: true,
            missile_lock: 0.48,
            target_screen_pos: Some(Vec2::new(0.54, 0.46)),
            lead_pip_screen_pos: Some(Vec2::new(0.57, 0.45)),
            target_info: Some(ti),
            ..base.clone()
        };
        let locked = HudState {
            missile_lock: 1.0,
            ..acq.clone()
        };
        for &(w, h) in &STD_RES {
            let nb = build_at(&base, w, h, 1.0).len();
            assert!(
                build_at(&acq, w, h, 1.0).len() > nb + 30
                    && build_at(&locked, w, h, 1.0).len() > nb + 30
            );
        }
    }
}

#[test]
fn mp_lobby_badge_nametags_and_online_pause_render_cleanly_without_overlap() {
    let mk_room = |code: &str, biome, density, map_size, players, vt, dt| LobbyRoomRow {
        code: encode_ascii_fixed(code),
        biome,
        density,
        map_size,
        players,
        max_players: 16,
        vanguard_tickets: vt,
        dominion_tickets: dt,
        phase: 0,
    };
    let mut lobby_hud = HudState {
        game_phase: GamePhase::Lobby,
        lobby: LobbyHudState {
            server_online: true,
            server_rtt_ms: 84,
            server_rooms: 2,
            server_players: 5,
            callsign: encode_ascii_fixed("ACE_PILOT"),
            faction_pref: 2,
            code_input: encode_ascii_fixed("XK42"),
            code_len: 4,
            code_focused: true,
            status_text: encode_ascii_fixed("GOOGLE CLOUD RUN READY"),
            rooms: vec![
                mk_room("XK42", 0, 1, 1, 3, 184, 172),
                mk_room("CR77", 1, 2, 0, 2, 148, 150),
            ],
            hovered_btn: Some(0),
            hovered_room: Some(0),
            ..LobbyHudState::default()
        },
        ..HudState::default()
    };
    for &(w, h) in &STD_RES {
        assert!(build_at(&lobby_hud, w, h, 1.0).len() > 200);
    }
    lobby_hud.lobby.rooms.clear();
    assert!(build_at(&lobby_hud, 1280.0, 720.0, 1.0).len() > 140);

    let play_hud = HudState {
        game_phase: GamePhase::Playing,
        mp_online: true,
        mp_room_code: encode_ascii_fixed("XK42"),
        mp_player_count: 4,
        mp_ping_ms: 88,
        mp_nametags: vec![
            RemoteNametag {
                screen_pos: Vec2::new(0.42, 0.45),
                callsign: encode_ascii_fixed("ALLY_ONE"),
                faction: Faction::Vanguard,
                health_frac: 1.0,
                distance_m: 24.0,
                is_vehicle: false,
            },
            RemoteNametag {
                screen_pos: Vec2::new(0.60, 0.44),
                callsign: encode_ascii_fixed("DOM_ACE"),
                faction: Faction::Dominion,
                health_frac: 0.65,
                distance_m: 38.0,
                is_vehicle: true,
            },
        ],
        ..HudState::default()
    };
    let quads = build_at(&play_hud, 1280.0, 720.0, 1.0);
    let top_left_chips: Vec<&HudQuad> = quads
        .iter()
        .filter(|q| {
            q.params[0] == HUD_MODE_RECT
                && q.params[2] <= 0.01
                && (10.0..=20.0).contains(&q.rect[0])
                && (10.0..=60.0).contains(&q.rect[1])
                && q.rect[2] > 120.0
                && (16.0..=24.0).contains(&q.rect[3])
        })
        .collect();
    assert!(top_left_chips.len() >= 2);
    for (i, a) in top_left_chips.iter().enumerate() {
        for b in top_left_chips.iter().skip(i + 1) {
            assert!(!(a.rect[1] < b.rect[1] + b.rect[3] && a.rect[1] + a.rect[3] > b.rect[1]));
        }
    }

    let pause_hud = HudState {
        game_phase: GamePhase::Paused,
        mp_online: true,
        mp_room_code: encode_ascii_fixed("XK42"),
        mp_player_count: 3,
        mp_ping_ms: 88,
        mp_roster: sample_mp_roster(),
        ..HudState::default()
    };
    assert!(build_at(&pause_hud, 1920.0, 1080.0, 1.0).len() > 160);
}

#[test]
fn respawn_overlay_killer_attribution_card_has_zero_overlap_and_pure_ascii() {
    for di in [
        DeathAttribution::new(
            "RED_BARON",
            "DOMINION STARFIGHTER",
            Faction::Dominion,
            true,
            true,
        ),
        DeathAttribution::new(
            "DOMINION MARKSMAN",
            "LONGSHOT RIFLE",
            Faction::Dominion,
            false,
            false,
        ),
        DeathAttribution::new(
            "VANGUARD HOVER TANK",
            "MAIN CANNON",
            Faction::Vanguard,
            false,
            false,
        ),
        DeathAttribution::new("HAZARD", "FALL IMPACT", Faction::Neutral, false, false),
        DeathAttribution::new(
            "ABCDEFGHIJKLMNOPQRSTUVWXYZ012345",
            "EXPERIMENTAL PLASMA CANNON O",
            Faction::Dominion,
            true,
            true,
        ),
    ] {
        assert!(
            di.killer_bytes().iter().all(|b| (32..=95).contains(b))
                && di.cause_bytes().iter().all(|b| (32..=95).contains(b))
        );
        let hud = HudState {
            game_phase: GamePhase::Respawn,
            respawn_timer: 1.8,
            orbital_spawn_available: true,
            death_info: di,
            command_posts: vec![make_single_cp()],
            ..HudState::default()
        };

        for &(w, h) in &ALL_RES {
            let layout = respawn_layout::RespawnLayout::from_screen_for(w, h, true);
            let (s, kc) = (layout.scale, layout.killer_card.expect("killer card"));
            let quads = build_at(&hud, w, h, 2.0);
            assert!(quads.len() > 300 && quads.len() < 2200);
            assert_modal_glyphs_fit(&quads, layout.modal, s, 4.0, 4.0, "killer respawn");

            let (kc_x0, kc_y0, kc_x1, kc_y1) =
                (kc.x * s, kc.y * s, (kc.x + kc.w) * s, (kc.y + kc.h) * s);
            let badge_rects: Vec<[f32; 4]> = quads
                .iter()
                .filter(|q| {
                    q.params[0] == HUD_MODE_RECT
                        && q.params[2] <= 0.01
                        && q.rect[0] > kc_x0 + kc.w * 0.5 * s
                        && q.rect[1] >= kc_y0
                        && q.rect[1] + q.rect[3] <= kc_y1
                        && (18.0 * s..=26.0 * s).contains(&q.rect[3])
                        && q.rect[2] >= 40.0 * s
                })
                .map(|q| q.rect)
                .collect();
            assert_eq!(
                badge_rects.len(),
                usize::from(di.is_human_player) + usize::from(di.headshot)
            );
            let badge_min_x = badge_rects.iter().map(|r| r[0]).fold(kc_x1, f32::min);

            let mut card_glyphs = 0usize;
            for q in &quads {
                if q.params[0] == HUD_MODE_GLYPH
                    && q.rect[1] >= kc_y0 - 0.5
                    && q.rect[1] + q.rect[3] <= kc_y1 + 0.5
                {
                    card_glyphs += 1;
                    assert!(q.rect[0] >= kc_x0 && q.rect[0] + q.rect[2] <= kc_x1);
                    let in_badge = badge_rects
                        .iter()
                        .any(|br| q.rect[0] >= br[0] && q.rect[0] + q.rect[2] <= br[0] + br[2]);
                    if !in_badge {
                        assert!(q.rect[0] + q.rect[2] <= badge_min_x - 2.0 * s);
                    }
                }
            }
            assert!(card_glyphs >= 28);
        }
    }
}

#[test]
fn online_intermission_pause_and_respawn_side_switch_hud_no_overlap_and_pure_ascii() {
    let roster = sample_mp_roster();
    for &(w, h) in &ALL_RES {
        for &(phase, locked, density, notice_on) in &[
            (GamePhase::Victory, false, 1u8, false),
            (GamePhase::Defeat, true, 2u8, true),
        ] {
            let hud = HudState {
                game_phase: phase,
                vanguard_tickets: 142,
                dominion_tickets: 0,
                player_kills: 11,
                player_captures: 3,
                player_subsystems_destroyed: 1,
                mp_online: true,
                mp_room_code: encode_ascii_fixed("XK42"),
                mp_player_count: 3,
                mp_ping_ms: 42,
                mp_roster: roster.clone(),
                mp_room_config: MpRoomConfig {
                    seed: 43,
                    biome: 3,
                    archetype: 4,
                    density,
                    map_size: 1,
                    weather: 0,
                    map_locked: locked,
                    intermission_secs: 12,
                    ready_count: 1,
                    total_players: 3,
                    local_ready: !locked,
                },
                mp_notice_text: encode_ascii_fixed("MAP LOCKED // MATCH IN PROGRESS"),
                mp_notice_is_error: true,
                mp_notice_active: notice_on,
                ..HudState::default()
            };
            let quads = build_at(&hud, w, h, 2.0);
            let layout = menu_layout::IntermissionLayout::from_screen(w, h);
            assert!(quads.len() > 350);
            assert_modal_glyphs_fit(&quads, layout.modal, layout.scale, 4.0, 2.0, "intermission");
        }

        let pause_hud = HudState {
            game_phase: GamePhase::Paused,
            mp_online: true,
            mp_room_code: encode_ascii_fixed("XK42"),
            mp_player_count: 3,
            mp_ping_ms: 42,
            mp_roster: roster.clone(),
            mp_room_config: MpRoomConfig {
                map_locked: true,
                ..MpRoomConfig::default()
            },
            hovered_menu_btn: Some(menu_layout::OnlinePauseButton::SwitchSide as u8),
            ..HudState::default()
        };
        let pl = menu_layout::OnlinePauseLayout::from_screen(w, h);
        assert_modal_glyphs_fit(
            &build_at(&pause_hud, w, h, 2.0),
            pl.card,
            pl.scale,
            4.0,
            2.0,
            "online pause",
        );

        let respawn_hud = HudState {
            game_phase: GamePhase::Respawn,
            respawn_timer: 1.4,
            orbital_spawn_available: true,
            mp_online: true,
            mp_room_code: encode_ascii_fixed("XK42"),
            mp_player_count: 3,
            mp_ping_ms: 42,
            hovered_menu_btn: Some(1),
            death_info: DeathAttribution::new(
                "RED_BARON",
                "DOMINION STARFIGHTER",
                Faction::Dominion,
                true,
                true,
            ),
            command_posts: vec![make_single_cp()],
            ..HudState::default()
        };
        let rq = build_at(&respawn_hud, w, h, 2.0);
        let rl = respawn_layout::RespawnLayout::from_screen_for(w, h, true);
        let (rs, sw, kc) = (
            rl.scale,
            rl.switch_side_btn,
            rl.killer_card.expect("killer card"),
        );
        let (header_div_y, sw_x0, sw_y0, sw_x1, sw_y1) = (
            (rl.modal.y + 42.0) * rs,
            sw.x * rs,
            sw.y * rs,
            (sw.x + sw.w) * rs,
            (sw.y + sw.h) * rs,
        );
        let mut sw_glyphs = 0usize;
        for q in &rq {
            if q.params[0] == HUD_MODE_GLYPH
                && q.rect[1] >= rl.modal.y * rs
                && q.rect[1] + q.rect[3] <= header_div_y
            {
                if q.rect[0] >= sw_x0 - 0.5 {
                    sw_glyphs += 1;
                    assert!(
                        q.rect[0] + q.rect[2] <= sw_x1 + 0.5
                            && q.rect[1] >= sw_y0 - 0.5
                            && q.rect[1] + q.rect[3] <= sw_y1 + 0.5
                    );
                } else {
                    assert!(q.rect[0] + q.rect[2] <= sw_x0 - 4.0 * rs);
                }
            }
        }
        assert!(sw_glyphs >= 18 && sw.y + sw.h + 10.0 <= kc.y);
    }
}

#[test]
fn prd054_marksman_scope_hud_overlay_parity_bounds_and_gating() {
    let has_scope_mask = |qs: &[HudQuad], w: f32, h: f32| {
        let min_diag = (w * w + h * h).sqrt();
        qs.iter().any(|q| {
            q.params[0] == HUD_MODE_RECT
                && q.rect[2] >= min_diag
                && q.rect[3] >= min_diag
                && q.params[1] >= min_diag * 0.49
                && q.params[2] > h * 0.05
                && q.color[3] > 0.5
        })
    };

    for &(w, h) in &ALL_RES {
        let s = clamp(h / 720.0, 0.75, 2.5);
        let (lens_r_px, cx_px, cy_px) = (h * 0.415, w * 0.5, h * 0.5);

        for &(variant, range_m, heat, chg, oc, hostile) in &[
            (
                WeaponVariant::PrimaryA,
                184.0f32,
                0.0f32,
                0.0f32,
                false,
                true,
            ),
            (WeaponVariant::PrimaryA, 248.0, 0.0, 0.92, false, true),
            (WeaponVariant::PrimaryB, 0.0, 0.42, 0.0, false, false),
            (WeaponVariant::PrimaryB, 312.0, 0.0, 0.0, true, false),
        ] {
            let hud = HudState {
                game_phase: GamePhase::Playing,
                player_class: InfantryClass::Marksman,
                weapon_variant: variant,
                weapon_name: crate::sim::weapons::weapon_spec(InfantryClass::Marksman, variant)
                    .name,
                ads_factor: 1.0,
                scope_range_m: range_m,
                weapon_heat: heat,
                weapon_charge: chg,
                recon_overcharge_active: oc,
                target_info: hostile.then_some(tgt_info(
                    "DOMINION TROOPER",
                    Faction::Dominion,
                    0.85,
                    0.50,
                    range_m,
                    0.0,
                )),
                ..HudState::default()
            };
            let quads = build_at(&hud, w, h, 2.0);
            assert!(has_scope_mask(&quads, w, h));
            let mut has_crimson_center = false;
            let mut lower_lens_glyphs = 0usize;
            for q in &quads {
                let is_outer_mask = q.params[0] == HUD_MODE_RECT
                    && q.rect[2] > w
                    && q.params[1] >= q.rect[2] * 0.49;
                if !is_outer_mask && q.params[0] != HUD_MODE_LINE {
                    assert!(
                        q.rect[0] >= -4.0 * s
                            && q.rect[1] >= -4.0 * s
                            && q.rect[0] + q.rect[2] <= w + 4.0 * s
                            && q.rect[1] + q.rect[3] <= h + 4.0 * s
                    );
                }
                if q.params[0] == HUD_MODE_CIRCLE
                    && ((q.rect[0] + q.rect[2] * 0.5) - cx_px).abs() < 2.0 * s
                    && ((q.rect[1] + q.rect[3] * 0.5) - cy_px).abs() < 2.0 * s
                    && q.color[0] > 0.90
                    && q.color[1] < 0.35
                {
                    has_crimson_center = true;
                }
                if q.params[0] == HUD_MODE_GLYPH
                    && q.rect[1] >= cy_px + lens_r_px * 0.45
                    && q.rect[1] <= cy_px + lens_r_px * 0.65
                    && (q.rect[0] - cx_px).abs() < lens_r_px * 0.75
                {
                    lower_lens_glyphs += 1;
                }
            }
            assert!((!hostile || has_crimson_center) && lower_lens_glyphs >= 24);
        }

        let scope_test = |cls, ads, in_ship, in_tank, map_expanded| {
            has_scope_mask(
                &build_at(
                    &HudState {
                        game_phase: GamePhase::Playing,
                        player_class: cls,
                        ads_factor: ads,
                        in_ship,
                        in_tank,
                        map_expanded,
                        ..HudState::default()
                    },
                    w,
                    h,
                    2.0,
                ),
                w,
                h,
            )
        };
        assert!(!scope_test(
            InfantryClass::Marksman,
            0.0,
            false,
            false,
            false
        ));
        for cls in [
            InfantryClass::Trooper,
            InfantryClass::Heavy,
            InfantryClass::Engineer,
            InfantryClass::Jet,
            InfantryClass::Infiltrator,
            InfantryClass::Aegis,
        ] {
            assert!(!scope_test(cls, 1.0, false, false, false));
        }
        for (sh, tk, mp) in [
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            assert!(!scope_test(InfantryClass::Marksman, 1.0, sh, tk, mp));
        }
    }
}

#[test]
fn controls_overlay_layout_has_zero_overlap_and_pure_ascii_across_tabs_and_resolutions() {
    for lbl in [
        "CONTROLS & BINDINGS",
        "CONTROLLER CONNECTED",
        "KEYBOARD & MOUSE",
        "[1] CONTROLLER",
        "[2] KEYBOARD & MOUSE",
        "[3] TUNING",
        "PRESS ANY BUTTON...",
        "PRESS KEY / MOUSE...",
        "LOOK SENSITIVITY",
        "STICK DEADZONE",
        "INVERT Y-AXIS",
        "INVERT Y: ON",
        "INVERT Y: OFF",
        "[R] RESET DEFAULTS",
        "[Y] RESET DEFAULTS",
        "[ESC] BACK",
        "[B] BACK",
        "[K] CONTROLS",
        "[VIEW] CONTROLS",
    ] {
        assert!(lbl.bytes().all(|b| (32..=95).contains(&b)));
    }

    for &(w, h) in &[
        (1280.0f32, 720.0f32),
        (1920.0, 1080.0),
        (2560.0, 1440.0),
        (2880.0, 1800.0),
        (3024.0, 1964.0),
    ] {
        let cl = menu_layout::ControlsLayout::from_screen(w, h);
        let s = cl.scale;
        assert_no_overlaps(&cl.tabs);
        assert_no_overlaps(&cl.action_rows);
        assert_no_overlaps(&cl.tuning_cards);
        assert_no_overlaps(&[
            cl.sens_minus,
            cl.sens_plus,
            cl.deadzone_minus,
            cl.deadzone_plus,
            cl.invert_toggle,
            cl.aim_assist_minus,
            cl.aim_assist_value,
            cl.aim_assist_plus,
            cl.reset_btn,
            cl.back_btn,
        ]);
        for t in cl.tabs {
            assert!(!t.overlaps(cl.action_rows[0]) && !t.overlaps(cl.tuning_cards[0]));
        }
        for r in cl.action_rows.iter().chain(cl.tuning_cards.iter()) {
            assert!(!r.overlaps(cl.reset_btn) && !r.overlaps(cl.back_btn));
        }

        for (phase, tab, listening, gp) in [
            (GamePhase::Paused, 0u8, None, true),
            (GamePhase::Paused, 0u8, Some(GameAction::Fire as u8), true),
            (GamePhase::Paused, 1u8, None, false),
            (
                GamePhase::Title,
                1u8,
                Some(GameAction::ZoomAds as u8),
                false,
            ),
            (GamePhase::Paused, 2u8, None, false),
        ] {
            let hud = HudState {
                game_phase: phase,
                gamepad_connected: gp,
                using_gamepad: gp,
                controls: ControlBindings::defaults(),
                controls_open: true,
                controls_tab: tab,
                controls_selected_row: listening.unwrap_or(0),
                controls_listening: listening,
                controls_hovered: Some(menu_layout::ControlsHit::Tab(tab).as_u8()),
                controls_notice: if listening.is_some() {
                    ""
                } else {
                    "CONFLICT SWAPPED"
                },
                ..HudState::default()
            };
            let quads = build_at(&hud, w, h, 2.5);
            assert!(quads.len() > 200);
            let dim_idx = quads
                .iter()
                .rposition(|q| {
                    q.params[0] == HUD_MODE_RECT
                        && (q.rect[2] - w).abs() < 2.0
                        && (q.rect[3] - h).abs() < 2.0
                })
                .expect("controls backdrop");
            assert!(
                assert_modal_glyphs_fit(&quads[dim_idx..], cl.modal, s, 4.0, 4.0, "controls")
                    >= 120
            );
            let (fy0, fy1, rx1, bx0) = (
                cl.reset_btn.y * s,
                (cl.reset_btn.y + cl.reset_btn.h) * s,
                (cl.reset_btn.x + cl.reset_btn.w) * s,
                cl.back_btn.x * s,
            );
            for q in &quads[dim_idx..] {
                if q.params[0] == HUD_MODE_GLYPH && q.rect[1] >= fy0 && q.rect[1] + q.rect[3] <= fy1
                {
                    let (gx0, gx1) = (q.rect[0], q.rect[0] + q.rect[2]);
                    let in_reset = gx0 >= cl.reset_btn.x * s + 4.0 * s && gx1 <= rx1 - 4.0 * s;
                    let in_back = gx0 >= bx0 + 4.0 * s
                        && gx1 <= (cl.back_btn.x + cl.back_btn.w) * s - 4.0 * s;
                    let in_center = gx0 >= rx1 + 8.0 * s && gx1 <= bx0 - 8.0 * s;
                    assert!(in_reset || in_back || in_center);
                }
            }
        }
    }
}

#[test]
fn title_shared_map_config_grid_renders_longest_labels_without_clipping() {
    for &(w, h) in &[
        (800.0f32, 600.0f32),
        (1280.0, 720.0),
        (2400.0, 1080.0),
        (2560.0, 1440.0),
    ] {
        let tl = menu_layout::TitleLayout::from_screen(w, h);
        let s = tl.scale;
        for (is_indoor, using_gp) in [(false, false), (true, false), (false, true)] {
            let hud = HudState {
                game_phase: GamePhase::Title,
                player_faction: Faction::Dominion,
                biome_label: "VERDANT HIGHLANDS",
                archetype_label: "MESA ARCHIPELAGO",
                layout_label: "THREE-LANE DECK",
                density_label: if is_indoor { "INDOOR" } else { "OUTDOOR" },
                map_size_label: "MEDIUM",
                weather_label: "VOLCANIC ASHFALL",
                map_seed: 999_999,
                is_indoor_base: is_indoor,
                using_gamepad: using_gp,
                gamepad_connected: using_gp,
                hovered_menu_btn: Some(
                    menu_layout::TitleButton::MapField(menu_layout::MapConfigField::Biome).as_u8(),
                ),
                ..HudState::default()
            };
            let quads = build_at(&hud, w, h, 1.5);
            assert!(quads.len() > 260);
            let m0 = tl.map_grid.rect(menu_layout::MapConfigField::Mode);
            let (strip_y0, strip_y1) = (m0.y * s, (m0.y + m0.h) * s);
            let mut tile_glyph_counts = [0usize; menu_layout::MapConfigField::COUNT];
            for q in &quads {
                if q.params[0] == HUD_MODE_GLYPH
                    && q.rect[1] >= strip_y0 - 1.0
                    && q.rect[1] + q.rect[3] <= strip_y1 + 1.0
                {
                    let (gx0, gx1) = (q.rect[0], q.rect[0] + q.rect[2]);
                    let field = menu_layout::MapConfigField::ALL
                        .into_iter()
                        .find(|&f| {
                            let r = tl.map_grid.rect(f);
                            gx0 >= (r.x + 4.0) * s && gx1 <= (r.x + r.w - 4.0) * s
                        })
                        .expect("title map tile glyph overflowed");
                    tile_glyph_counts[field.index()] += 1;
                }
            }
            for field in menu_layout::MapConfigField::ALL {
                assert!(tile_glyph_counts[field.index()] >= 8);
            }
        }
    }
}

/// Decodes every rendered `HUD_MODE_GLYPH` quad back into ASCII text lines ordered top-to-bottom,
/// left-to-right so tests can verify exact rendered strings with zero false positives.
fn decode_hud_text(quads: &[HudQuad]) -> String {
    use crate::render::font::{ATLAS_COLS, ATLAS_HEIGHT, ATLAS_WIDTH, CELL_SIZE};
    let mut glyphs: Vec<(i32, i32, f32, char)> = quads
        .iter()
        .filter(|q| q.params[0] == HUD_MODE_GLYPH)
        .filter_map(|q| {
            let col = (q.uv_rect[0] * (ATLAS_WIDTH as f32) / (CELL_SIZE as f32)).floor() as u32;
            let row = (q.uv_rect[1] * (ATLAS_HEIGHT as f32) / (CELL_SIZE as f32)).floor() as u32;
            let code = 32 + row * ATLAS_COLS + col;
            (32..=95).contains(&code).then_some((
                (q.rect[1] / 6.0).round() as i32,
                q.rect[0].round() as i32,
                q.rect[2],
                char::from(code as u8),
            ))
        })
        .collect();
    glyphs.sort_by_key(|&(y, x, _, _)| (y, x));
    let mut out = String::with_capacity(glyphs.len() + 64);
    let (mut last_y, mut last_end, mut last_w) = (i32::MIN, 0.0f32, 5.0f32);
    for (y, x, w, ch) in glyphs {
        if last_y != i32::MIN {
            if y != last_y {
                out.push('\n');
            } else if (x as f32) - last_end > last_w * 0.65 {
                out.push(' ');
            }
        }
        out.push(ch);
        last_y = y;
        last_end = (x as f32) + w;
        last_w = w.max(2.0);
    }
    out
}

#[test]
fn hud_input_mode_helpers_match_touch_keyboard_gamepad_matrix() {
    for (touch, gp, hw_kb, exp_touch_only, exp_show_kb) in [
        (true, false, false, true, false),
        (true, false, true, true, true),
        (false, false, true, false, true),
        (false, true, false, false, true),
        (false, false, true, false, true),
    ] {
        let hud = HudState {
            using_touch: touch,
            using_gamepad: gp,
            has_hardware_keyboard: hw_kb,
            ..HudState::default()
        };
        assert_eq!(
            (hud.is_touch_only(), hud.show_keyboard_ui()),
            (exp_touch_only, exp_show_kb)
        );
    }
}

#[test]
fn touch_only_hud_has_zero_keyboard_clutter_across_all_screens_and_hardware_kb_restores_it() {
    const FORBIDDEN_TOUCH_TOKENS: &[&str] = &[
        "[D]",
        "[S]",
        "[M]",
        "[B]",
        "[W]",
        "[N]",
        "[F]",
        "[G]",
        "[P]",
        "[K]",
        "[Q]",
        "[E]",
        "[X]",
        "[R]",
        "[H]",
        "[L]",
        "[ESC",
        "[F3]",
        "[ENTER",
        "[1]",
        "[2]",
        "[3]",
        "[4]",
        "[5]",
        "[6]",
        "WASD",
        "KEYBOARD & MOUSE",
    ];
    let base_touch = HudState {
        game_phase: GamePhase::Title,
        using_touch: true,
        using_gamepad: false,
        has_hardware_keyboard: false,
        mp_room_code: *b"XK4200",
        mp_player_count: 4,
        mp_ping_ms: 42,
        mp_roster: vec![roster_row("PILOT1", 0, 5, 2, 42, true)],
        ..HudState::default()
    };
    let gp_inf = HudState {
        using_touch: true,
        using_gamepad: false,
        has_hardware_keyboard: false,
        in_ship: false,
        in_tank: false,
        can_switch_class: true,
        cursor_locked: false,
        has_manual_lock: true,
        missile_lock: 1.0,
        nearest_pad_dist: Some(48.0),
        interact_prompt: Some("[E] BOARD STRIKER".to_string()),
        secondary_name: "THERMAL FRAG",
        combat_alerts: vec![
            CombatAlert {
                text: "HANGAR APPROACH - [E] LAND",
                severity: AlertSeverity::Info,
                pulse: 0.7,
            },
            CombatAlert {
                text: "JET COMMANDO UNLOCKED [5]",
                severity: AlertSeverity::Award,
                pulse: 0.8,
            },
        ],
        ..rich_playing_hud()
    };
    let gp_tank = HudState {
        in_tank: true,
        can_switch_class: false,
        interact_prompt: Some("[E] CYCLE BLAST DOOR".to_string()),
        ..gp_inf.clone()
    };
    let gp_ship = HudState {
        using_touch: true,
        using_gamepad: false,
        has_hardware_keyboard: false,
        has_manual_lock: true,
        missile_lock: 1.0,
        map_expanded: true,
        ..rich_playing_hud()
    };

    let cases: Vec<(&str, HudState)> = vec![
        ("Title Outdoor", base_touch.clone()),
        (
            "Title Indoor",
            HudState {
                is_indoor_base: true,
                density_label: "INDOOR",
                layout_label: "RING",
                ..base_touch.clone()
            },
        ),
        ("Gameplay Infantry", gp_inf),
        ("Gameplay Hover Tank", gp_tank),
        ("Gameplay Starfighter + Map", gp_ship),
        (
            "Pause Solo",
            HudState {
                game_phase: GamePhase::Paused,
                ..base_touch.clone()
            },
        ),
        (
            "Pause Online",
            HudState {
                game_phase: GamePhase::Paused,
                mp_online: true,
                ..base_touch.clone()
            },
        ),
        (
            "Controls Controller Tab",
            HudState {
                controls_open: true,
                controls_tab: 0,
                ..base_touch.clone()
            },
        ),
        (
            "Controls Redirected Tab1",
            HudState {
                controls_open: true,
                controls_tab: 1,
                ..base_touch.clone()
            },
        ),
        (
            "Controls Tuning Tab",
            HudState {
                controls_open: true,
                controls_tab: 2,
                ..base_touch.clone()
            },
        ),
        (
            "Online Lobby",
            HudState {
                game_phase: GamePhase::Lobby,
                lobby: LobbyHudState {
                    server_online: true,
                    code_focused: true,
                    ..LobbyHudState::default()
                },
                ..base_touch.clone()
            },
        ),
        (
            "Redeployment Online",
            HudState {
                game_phase: GamePhase::Respawn,
                mp_online: true,
                orbital_spawn_available: true,
                ..base_touch.clone()
            },
        ),
        (
            "Online Intermission",
            HudState {
                game_phase: GamePhase::Victory,
                mp_online: true,
                mp_room_config: MpRoomConfig {
                    intermission_secs: 25,
                    total_players: 4,
                    ..MpRoomConfig::default()
                },
                ..base_touch.clone()
            },
        ),
        (
            "Solo Victory",
            HudState {
                game_phase: GamePhase::Victory,
                ..base_touch
            },
        ),
    ];

    for (name, hud) in &cases {
        let text = decode_hud_text(&build_at(hud, 2400.0, 1080.0, 1.5));
        assert!(!text.is_empty(), "touch screen {name} must render text");
        for forbidden in FORBIDDEN_TOUCH_TOKENS {
            assert!(
                !text.contains(forbidden),
                "touch screen `{name}` leaked `{forbidden}`:\n{text}"
            );
        }
    }
    let title_touch = decode_hud_text(&build_at(&cases[0].1, 2400.0, 1080.0, 1.5));
    assert!(
        title_touch.contains("TAP TO DEPLOY")
            && title_touch.contains("TAP TO SWITCH")
            && title_touch.contains("LEFT STICK MOVE")
    );
    let ctrl_touch = decode_hud_text(&build_at(&cases[8].1, 2400.0, 1080.0, 1.5));
    assert!(
        ctrl_touch.contains("CONTROLLER")
            && ctrl_touch.contains("TUNING")
            && ctrl_touch.contains("TOUCH CONTROLS")
            && !ctrl_touch.contains("KEYBOARD & MOUSE")
    );
    let title_kb = decode_hud_text(&build_at(
        &HudState {
            game_phase: GamePhase::Title,
            ..HudState::default()
        },
        1280.0,
        720.0,
        1.5,
    ));
    assert!(
        title_kb.contains("[D] MODE")
            && title_kb.contains("[ENTER / CLICK] DEPLOY TO BATTLE")
            && title_kb.contains("WASD MOVE/FLY")
    );
    let ctrl_kb = decode_hud_text(&build_at(
        &HudState {
            game_phase: GamePhase::Title,
            controls_open: true,
            controls_tab: 1,
            ..HudState::default()
        },
        1280.0,
        720.0,
        1.5,
    ));
    assert!(
        ctrl_kb.contains("[1] CONTROLLER")
            && ctrl_kb.contains("[2] KEYBOARD & MOUSE")
            && ctrl_kb.contains("[3] TUNING")
    );
}

#[test]
fn controls_layout_2tab_and_3tab_hit_testing_and_non_overlap() {
    for &(w, h) in &[(1280.0f32, 720.0f32), (2400.0, 1080.0), (800.0, 600.0)] {
        let c2 = menu_layout::ControlsLayout::from_screen_for(w, h, false);
        assert!(!c2.show_kbm_tab && c2.tabs[1].w == 0.0);
        assert!(
            !c2.tabs[0].overlaps(c2.tabs[2])
                && !c2.tabs[0].overlaps(c2.tuning_cards[0])
                && !c2.tabs[2].overlaps(c2.tuning_cards[0])
        );
        assert_eq!(
            c2.hit_test(c2.tabs[0].center(), 2),
            Some(menu_layout::ControlsHit::Tab(0))
        );
        assert_eq!(
            c2.hit_test(c2.tabs[2].center(), 0),
            Some(menu_layout::ControlsHit::Tab(2))
        );
        let gap_mid = Vec2::new(
            (c2.tabs[0].x + c2.tabs[0].w + c2.tabs[2].x) * 0.5,
            c2.tabs[0].center().y,
        );
        assert_eq!(c2.hit_test(gap_mid, 2), None);

        let c3 = menu_layout::ControlsLayout::from_screen_for(w, h, true);
        assert!(c3.show_kbm_tab);
        assert_no_overlaps(&c3.tabs);
        for i in 0..3 {
            assert_eq!(
                c3.hit_test(c3.tabs[i].center(), 2),
                Some(menu_layout::ControlsHit::Tab(i as u8))
            );
        }
    }
}

#[test]
fn campaign_touch_only_hud_has_zero_keyboard_prefixes_and_fits_title_and_warp_hook() {
    use crate::campaign::{
        CampaignDiff, CampaignEndState, FlagshipStatus, PostBattleReport, SUB_BRIDGE,
        SUB_SHIELD_GEN, SectorSize,
    };
    use crate::sim::Simulation;
    use crate::types::TelemetrySnapshot;

    const FORBIDDEN: &[&str] = &[
        "[M]", "[G]", "[E]", "[ESC", "[ENTER", "[R]", "[K]", "[H]", "[C]", "[S]", "[D]", "[F]",
        "[N]", "WASD",
    ];

    // 1. Title CAMPAIGN & CONTINUE button glyph bounds across 800x600, 1280x720, 2400x1080
    for &(w, h) in &[(800.0f32, 600.0f32), (1280.0, 720.0), (2400.0, 1080.0)] {
        let tl = menu_layout::TitleLayout::from_screen(w, h);
        for has_save in [false, true] {
            let hud = HudState {
                game_phase: GamePhase::Title,
                campaign_has_save: has_save,
                gamepad_connected: true,
                ..HudState::default()
            };
            let quads = build_at(&hud, w, h, 1.0);
            assert!(
                count_glyphs_in(&quads, tl.campaign_btn, tl.scale, 1.0) >= 8,
                "title campaign_btn missing glyphs at {w}x{h}"
            );
        }
    }

    // 2. Build live Simulation campaign HUD snapshots for every Campaign screen in touch-only mode
    let mut sim = Simulation::new(42);
    sim.using_touch = true;
    sim.using_gamepad = false;
    sim.has_hardware_keyboard = false;
    sim.start_new_campaign(
        0xCAFE_1234,
        SectorSize::Medium,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    sim.campaign.player_flagship = FlagshipStatus {
        hull_frac: 0.65,
        offline_sub_mask: SUB_SHIELD_GEN | SUB_BRIDGE,
    };
    sim.campaign.defense_node = Some(sim.campaign.player_homeworld());
    let tel = TelemetrySnapshot::default();

    let mut touch_cases: Vec<(&str, HudState)> = Vec::new();
    // Campaign Entry (with save & overwrite confirm)
    sim.campaign_ui.entry_open = true;
    sim.campaign_ui.confirm_overwrite = true;
    touch_cases.push((
        "Campaign Entry Confirm",
        sim.build_snapshot(&tel, 16.0 / 9.0).hud,
    ));
    // Campaign 3D Sector Flight Hub (default launch mode!) across flight, near drop-ready,
    // active autopilot cruise, and slipstream 2.2X boost!
    sim.campaign_ui.entry_open = false;
    sim.campaign_ui.confirm_overwrite = false;
    sim.campaign_ui.map_open = false;
    touch_cases.push((
        "Campaign 3D Hub Free-Roam",
        sim.build_snapshot(&tel, 2400.0 / 1080.0).hud,
    ));
    let drop_node = (0..sim.campaign.galaxy.planet_count as usize)
        .find(|&i| sim.campaign.is_planet_drop_ready(i))
        .expect("drop-ready node");
    sim.campaign_ui.selected_node = drop_node as u8;
    let p_drop = sim.campaign.galaxy.planets[drop_node];
    sim.campaign_ui.hub.ship_pos = p_drop.pos + Vec3::new(p_drop.radius_m + 180.0, 12.0, 0.0);
    sim.campaign_ui.hub.approached_node = Some(drop_node as u8);
    sim.campaign_ui.hub.in_slipstream = true;
    touch_cases.push((
        "Campaign 3D Hub Approach Drop",
        sim.build_snapshot(&tel, 2400.0 / 1080.0).hud,
    ));
    sim.campaign_ui.hub.autopilot_target = Some(drop_node as u8);
    sim.campaign_ui.hub.autopilot_elapsed = 1.5;
    sim.campaign_ui.hub.autopilot_duration = 3.5;
    touch_cases.push((
        "Campaign 3D Hub Autopilot",
        sim.build_snapshot(&tel, 2400.0 / 1080.0).hud,
    ));
    sim.campaign_ui.hub.autopilot_target = None;
    sim.campaign_ui.hub.in_slipstream = false;

    // Campaign 2D Sector Map across all 3 bay tabs
    sim.campaign_ui.map_open = true;
    for tab in 0..3u8 {
        sim.campaign_ui.bay_tab = tab;
        touch_cases.push((
            "Campaign Map Bay Tab",
            sim.build_snapshot(&tel, 16.0 / 9.0).hud,
        ));
    }

    // Campaign Pause
    sim.game_phase = GamePhase::Paused;
    touch_cases.push(("Campaign Pause", sim.build_snapshot(&tel, 16.0 / 9.0).hud));

    // Campaign Debrief (Ongoing + Ended Victory)
    sim.campaign.last_report = Some(PostBattleReport {
        planet_idx: 0,
        site_idx: 0,
        player_won: true,
        retreated: false,
        was_defense: false,
        supply_cr: 180,
        bounty_cr: 120,
        capture_bonus_cr: 100,
        cripple_bonus_cr: 0,
        defense_bonus_cr: 0,
        salvage_cr: 0,
        total_cr: 400,
        planet_captured: true,
        site_captured: true,
        shipyard_repaired_hull: 0.25,
        shipyard_repaired_sub: true,
        lost_undefended_node: None,
        new_defense_node: None,
        end_state: CampaignEndState::Ongoing,
    });
    sim.game_phase = GamePhase::Victory;
    touch_cases.push((
        "Campaign Debrief Ongoing",
        sim.build_snapshot(&tel, 16.0 / 9.0).hud,
    ));
    sim.campaign.end_state = CampaignEndState::Victory;
    touch_cases.push((
        "Campaign Debrief Ended",
        sim.build_snapshot(&tel, 16.0 / 9.0).hud,
    ));

    for (name, hud) in &touch_cases {
        let text = decode_hud_text(&build_at(hud, 2400.0, 1080.0, 1.5));
        assert!(!text.is_empty(), "{name} must render glyphs");
        for tok in FORBIDDEN {
            assert!(
                !text.contains(tok),
                "PRD 064 violation in `{name}`: leaked `{tok}`:\n{text}"
            );
        }
    }

    // 3. Fullscreen warp flash HudQuad hook renders at full viewport when warp_alpha > 0
    let warp_hud = HudState {
        game_phase: GamePhase::Campaign,
        warp_alpha: 1.0,
        ..HudState::default()
    };
    let warp_quads = build_at(&warp_hud, 1280.0, 720.0, 0.5);
    let last = warp_quads.last().expect("warp quad must be emitted last");
    assert_eq!(last.params[0], HUD_MODE_RECT);
    assert!((last.rect[2] - 1280.0).abs() < 1.0 && (last.rect[3] - 720.0).abs() < 1.0);
    assert!(last.color[3] > 0.99);
}

#[test]
fn prd070_orbital_breakout_and_patrol_hud_is_prd064_touch_clean_and_mode_accurate() {
    use crate::campaign::{CampaignDiff, SectorSize};
    use crate::sim::Simulation;
    use crate::types::TelemetrySnapshot;

    const FORBIDDEN_TOUCH: &[&str] = &[
        "[ENTER]", "[VIEW]", "[E]", "[R]", "[M]", "[ESC", "[A]", "[B]", "[X]", "[Y]", "WASD",
    ];

    let mut sim = Simulation::new(42);
    sim.start_new_campaign(
        0x7070_CAFE,
        SectorSize::Medium,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let hw = sim.campaign.player_homeworld() as usize;
    let tel = TelemetrySnapshot::default();

    // 1. Friendly world LAND / PATROL CTA on 3D Hub & 2D Map in Touch-Only mode
    sim.using_touch = true;
    sim.using_gamepad = false;
    sim.has_hardware_keyboard = false;
    sim.campaign_ui.entry_open = false;
    sim.campaign_ui.selected_node = hw as u8;
    let p_hw = sim.campaign.galaxy.planets[hw];
    sim.campaign_ui.hub.ship_pos = p_hw.pos + Vec3::new(p_hw.radius_m + 140.0, 10.0, 0.0);
    sim.campaign_ui.hub.approached_node = Some(hw as u8);

    sim.campaign_ui.map_open = false;
    let hub_patrol_txt = decode_hud_text(&build_at(
        &sim.build_snapshot(&tel, 2400.0 / 1080.0).hud,
        2400.0,
        1080.0,
        1.2,
    ));
    assert!(
        hub_patrol_txt.contains("LAND / PATROL"),
        "Hub must show LAND / PATROL on friendly world:\n{hub_patrol_txt}"
    );
    for tok in FORBIDDEN_TOUCH {
        assert!(
            !hub_patrol_txt.contains(tok),
            "Touch Hub patrol leaked `{tok}`:\n{hub_patrol_txt}"
        );
    }

    sim.campaign_ui.map_open = true;
    let map_patrol_txt = decode_hud_text(&build_at(
        &sim.build_snapshot(&tel, 2400.0 / 1080.0).hud,
        2400.0,
        1080.0,
        1.2,
    ));
    assert!(
        map_patrol_txt.contains("LAND / PATROL"),
        "2D Map must show LAND / PATROL on friendly world:\n{map_patrol_txt}"
    );
    for tok in FORBIDDEN_TOUCH {
        assert!(
            !map_patrol_txt.contains(tok),
            "Touch Map patrol leaked `{tok}`:\n{map_patrol_txt}"
        );
    }

    // 2. Friendly Patrol HUD banner, Pause RETURN TO ORBIT, High-Orbit Ready & Escape Velocity gauge
    assert!(sim.launch_campaign_battle(hw, 0));
    assert!(sim.campaign_patrol);

    // Put player in starfighter at High Orbit Ready (`3,000 m`)
    let pf = sim.world.player().faction;
    let ship_id = sim
        .world
        .starfighters
        .iter()
        .find(|s| s.alive && s.faction == pf)
        .expect("friendly ship")
        .id;
    sim.world.player_mut().in_ship_id = Some(ship_id);
    if let Some(s) = sim.world.fighter_by_id_mut(ship_id) {
        s.position = Vec3::new(0.0, 3_000.0, 0.0);
    }

    // Touch-only High Orbit Ready + Patrol Banner + ESC 3.5K marker
    let touch_orbit = decode_hud_text(&build_at(
        &sim.build_snapshot(&tel, 2400.0 / 1080.0).hud,
        2400.0,
        1080.0,
        1.5,
    ));
    assert!(touch_orbit.contains("FRIENDLY PATROL // BOARD SHIP & CLIMB > 3500M FOR GALAXY"));
    assert!(touch_orbit.contains("HIGH ORBIT // CLIMB PAST 3500M TO JUMP TO SECTOR"));
    assert!(touch_orbit.contains("ESC 3.5K"));
    for tok in FORBIDDEN_TOUCH {
        assert!(
            !touch_orbit.contains(tok),
            "Touch High-Orbit Patrol HUD leaked `{tok}`:\n{touch_orbit}"
        );
    }

    // Touch-only Escape Velocity Charging gauge (`y = 3,600 m`, `charge = 0.65`)
    if let Some(s) = sim.world.fighter_by_id_mut(ship_id) {
        s.position = Vec3::new(0.0, 3_600.0, 0.0);
    }
    sim.orbital_escape_charge = 0.65;
    let touch_chg = decode_hud_text(&build_at(
        &sim.build_snapshot(&tel, 2400.0 / 1080.0).hud,
        2400.0,
        1080.0,
        1.5,
    ));
    assert!(touch_chg.contains("ESCAPING ORBIT // JUMPING TO SECTOR HUB"));
    for tok in FORBIDDEN_TOUCH {
        assert!(
            !touch_chg.contains(tok),
            "Touch Escaping Orbit HUD leaked `{tok}`:\n{touch_chg}"
        );
    }

    // Touch-only Friendly Patrol Pause (`RETURN TO ORBIT` & `SAVE & TITLE`)
    sim.game_phase = GamePhase::Paused;
    let touch_pause = decode_hud_text(&build_at(
        &sim.build_snapshot(&tel, 2400.0 / 1080.0).hud,
        2400.0,
        1080.0,
        1.5,
    ));
    assert!(touch_pause.contains("RETURN TO ORBIT") && touch_pause.contains("SAVE & TITLE"));
    for tok in FORBIDDEN_TOUCH {
        assert!(
            !touch_pause.contains(tok),
            "Touch Patrol Pause leaked `{tok}`:\n{touch_pause}"
        );
    }

    // 3. KBM & Gamepad High-Orbit Ready + Active Battle Breaking Off Engagement labels
    sim.game_phase = GamePhase::Playing;
    sim.campaign_patrol = false;
    sim.orbital_escape_charge = 0.0;
    sim.using_touch = false;
    sim.has_hardware_keyboard = true;
    sim.using_gamepad = false;
    let kbm_orbit = decode_hud_text(&build_at(
        &sim.build_snapshot(&tel, 16.0 / 9.0).hud,
        1280.0,
        720.0,
        1.5,
    ));
    assert!(kbm_orbit.contains("HIGH ORBIT // CLIMB > 3500M OR [ENTER] JUMP TO SECTOR"));

    sim.using_gamepad = true;
    let gp_orbit = decode_hud_text(&build_at(
        &sim.build_snapshot(&tel, 16.0 / 9.0).hud,
        1280.0,
        720.0,
        1.5,
    ));
    assert!(gp_orbit.contains("HIGH ORBIT // CLIMB > 3500M OR [VIEW] JUMP TO SECTOR"));

    sim.orbital_escape_charge = 0.50;
    let battle_chg = decode_hud_text(&build_at(
        &sim.build_snapshot(&tel, 16.0 / 9.0).hud,
        1280.0,
        720.0,
        1.5,
    ));
    assert!(battle_chg.contains("ESCAPING ORBIT // BREAKING OFF ENGAGEMENT"));
}
