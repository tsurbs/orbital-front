use super::*;
use crate::math::Vec2;
use respawn_layout::UiRect;

const TEST_RES: [(f32, f32); 4] = [
    (1280.0, 720.0),
    (1920.0, 1080.0),
    (2560.0, 1440.0),
    (3024.0, 1964.0),
];

const SAMPLE_CP_NORM: [Vec2; 5] = [
    Vec2::new(0.50, 0.18),
    Vec2::new(0.22, 0.42),
    Vec2::new(0.50, 0.50),
    Vec2::new(0.78, 0.58),
    Vec2::new(0.50, 0.82),
];

fn assert_no_overlaps(rects: &[UiRect], label: &str) {
    for (i, &a) in rects.iter().enumerate() {
        for (j, &b) in rects.iter().enumerate().skip(i + 1) {
            assert!(!a.overlaps(b), "{label}: rects {i} and {j} overlap");
        }
    }
}

fn assert_contained_in(rects: &[UiRect], bounds: UiRect, label: &str) {
    for (i, r) in rects.iter().enumerate() {
        assert!(
            r.x >= bounds.x
                && r.x + r.w <= bounds.x + bounds.w
                && r.y >= bounds.y
                && r.y + r.h <= bounds.y + bounds.h,
            "{label}: rect {i} ({r:?}) overflowed bounds ({bounds:?})"
        );
    }
}

#[test]
fn mesh_id_indices_match_all_array() {
    for (idx, mesh) in MeshId::ALL.iter().enumerate() {
        assert_eq!(mesh.index(), idx);
    }
    assert_eq!(MeshId::ALL.len(), MeshId::COUNT);
}

#[test]
fn altitude_regime_transitions_match_prd() {
    for (alt, expected) in [
        (20.0, AltitudeRegime::Ground),
        (500.0, AltitudeRegime::LowAtmosphere),
        (1250.0, AltitudeRegime::CloudDeck),
        (2400.0, AltitudeRegime::UpperAtmosphere),
        (3600.0, AltitudeRegime::LowOrbit),
    ] {
        assert_eq!(AltitudeRegime::from_altitude(alt), expected);
    }
}

#[test]
fn input_state_edge_triggering_works() {
    let mut input = InputState::default();
    input.set_key(Key::E, true);
    assert!(input.is_down(Key::E));
    assert!(input.just_pressed(Key::E));
    input.begin_frame();
    assert!(input.is_down(Key::E));
    assert!(!input.just_pressed(Key::E));
    input.set_key(Key::E, false);
    assert!(!input.is_down(Key::E));
}

#[test]
fn input_state_trackpad_helpers_scroll_reset_and_focus_clear_work() {
    let mut input = InputState::default();
    assert_eq!(Key::X.index() + 1, Key::COUNT);
    assert!(!input.has_precise_scroll);
    assert_eq!(input.scroll_delta_x, 0.0);

    input.set_key(Key::F, true);
    assert!(input.primary_fire_down() && input.primary_fire_pressed());
    input.set_key(Key::Alt, true);
    assert!(input.secondary_aim_down() && input.secondary_aim_pressed());
    input.set_key(Key::Q, true);
    assert!(input.secondary_missile_pressed());

    input.set_key(Key::I, true);
    input.set_key(Key::J, true);
    assert_eq!(input.look_keyboard_axis(), Vec2::new(-1.0, 1.0));
    input.set_key(Key::L, true);
    assert_eq!(input.look_keyboard_axis(), Vec2::new(0.0, 1.0));
    input.set_key(Key::K, true);
    assert_eq!(input.look_keyboard_axis(), Vec2::ZERO);

    input.scroll_delta = 1.5;
    input.scroll_delta_x = -0.75;
    input.has_precise_scroll = true;
    input.begin_frame();
    assert_eq!((input.scroll_delta, input.scroll_delta_x), (0.0, 0.0));
    assert!(input.has_precise_scroll);
    assert!(input.primary_fire_down() && !input.primary_fire_pressed());
    assert!(input.secondary_aim_down() && !input.secondary_aim_pressed());

    input.set_mouse_left(true);
    input.set_mouse_right(true);
    input.mouse_delta = Vec2::new(12.0, -4.0);
    input.scroll_delta = 2.0;
    input.scroll_delta_x = 1.0;
    input.clear_held_inputs();
    assert!(!input.primary_fire_down() && !input.secondary_aim_down());
    assert!(!input.mouse_left_down && !input.mouse_right_down);
    assert_eq!(input.mouse_delta, Vec2::ZERO);
    assert_eq!((input.scroll_delta, input.scroll_delta_x), (0.0, 0.0));
    assert!(input.has_precise_scroll);
}

#[test]
fn hud_state_dynamic_defaults_and_class_ordnance_names_are_valid() {
    let hud = HudState::default();
    assert_eq!(
        (
            hud.stamina,
            hud.ads_factor,
            hud.scope_range_m,
            hud.fire_bloom
        ),
        (1.0, 0.0, 0.0, 0.0)
    );
    assert!(
        !hud.recon_overcharge_active && !hud.vanguard_ticket_bleed && !hud.dominion_ticket_bleed
    );
    assert!(!hud.can_switch_class && !hud.cursor_locked && !hud.orbital_spawn_available);
    assert!(hud.active_capture.is_none() && hud.target_info.is_none());
    assert!(
        hud.velocity_screen_pos.is_none()
            && hud.nearest_pad_dist.is_none()
            && hud.hovered_spawn_id.is_none()
    );
    assert!(
        hud.damage_indicators.is_empty()
            && hud.offscreen_markers.is_empty()
            && hud.combat_alerts.is_empty()
            && hud.score_popups.is_empty()
            && hud.respawn_dots.is_empty()
    );
    assert_eq!(hud.secondary_name, "THERMAL FRAG");
    for cls in InfantryClass::ALL {
        assert!(!cls.secondary_name().is_empty() && cls.secondary_name().is_ascii());
    }
}

#[test]
fn respawn_layout_hit_testing_matches_across_resolutions_and_retina_scales() {
    for &(w, h) in &TEST_RES {
        let layout = respawn_layout::RespawnLayout::from_screen(w, h);
        assert!(
            layout.modal.y >= 110.0,
            "modal below top Conquest bar at {w}x{h}"
        );
        assert!(layout.map_panel.x + layout.map_panel.w < layout.zone_info.x);
        assert!(layout.zone_info.y + layout.zone_info.h < layout.class_cards[0].y);
        assert!(layout.class_cards[5].y + layout.class_cards[5].h < layout.weapon_strip.y);
        assert!(layout.weapon_strip.y + layout.weapon_strip.h < layout.deploy_btn.y);
        assert!(layout.weapon_btn_a.x + layout.weapon_btn_a.w < layout.weapon_btn_b.x);
        assert_no_overlaps(&layout.class_cards, "respawn class_cards");

        for (i, &n) in SAMPLE_CP_NORM.iter().enumerate() {
            assert_eq!(
                layout.hit_test_spawn(
                    layout.to_logical(layout.cp_center_px(n)),
                    &SAMPLE_CP_NORM,
                    true
                ),
                Some(i)
            );
        }
        let orb_mp = layout.to_logical(layout.orbital_center_px());
        assert_eq!(
            layout.hit_test_spawn(orb_mp, &SAMPLE_CP_NORM, true),
            Some(ORBITAL_SPAWN_ID)
        );
        assert_eq!(layout.hit_test_spawn(orb_mp, &SAMPLE_CP_NORM, false), None);

        for (i, rect) in layout.class_cards.iter().enumerate() {
            assert_eq!(
                layout.hit_test_class(layout.to_logical(rect.center_px(layout.scale))),
                Some(i)
            );
        }
        assert_eq!(
            layout.hit_test_weapon(layout.to_logical(layout.weapon_btn_a.center_px(layout.scale))),
            Some(WeaponVariant::PrimaryA)
        );
        assert_eq!(
            layout.hit_test_weapon(layout.to_logical(layout.weapon_btn_b.center_px(layout.scale))),
            Some(WeaponVariant::PrimaryB)
        );
        assert!(
            layout.hit_test_deploy(layout.to_logical(layout.deploy_btn.center_px(layout.scale)))
        );
    }
}

#[test]
fn menu_layouts_hit_test_accurately_across_standard_and_retina_resolutions() {
    use menu_layout::{
        ControlsHit, ControlsLayout, EndgameButton, EndgameLayout, PauseButton, PauseMenuLayout,
    };
    for &(w, h) in &[
        (1280.0f32, 720.0f32),
        (1920.0, 1080.0),
        (2560.0, 1440.0),
        (2880.0, 1800.0),
        (3024.0, 1964.0),
    ] {
        let pl = PauseMenuLayout::from_screen(w, h);
        let pause_btns = [
            PauseButton::Resume,
            PauseButton::Controls,
            PauseButton::Haptics,
            PauseButton::Restart,
            PauseButton::MainMenu,
        ];
        let p_rects = pause_btns.map(|b| pl.button_rect(b));
        for pair in p_rects.windows(2) {
            assert!(pair[0].y + pair[0].h < pair[1].y);
        }
        assert!(pl.main_menu_btn.y + pl.main_menu_btn.h < pl.card.y + pl.card.h);
        for btn in pause_btns {
            assert_eq!(
                pl.hit_test(pl.to_logical(pl.button_center_px(btn))),
                Some(btn)
            );
        }
        assert_eq!(pl.hit_test(Vec2::new(4.0, 4.0)), None);

        let cl = ControlsLayout::from_screen(w, h);
        let (vw, vh) = (w / cl.scale, h / cl.scale);
        assert!(cl.modal.x >= 0.0 && cl.modal.x + cl.modal.w <= vw);
        assert!(cl.modal.y >= 106.0 && cl.modal.y + cl.modal.h <= vh);
        for (t, r) in cl.tabs.iter().enumerate() {
            assert_eq!(
                cl.hit_test(cl.to_logical(r.center_px(cl.scale)), 0),
                Some(ControlsHit::Tab(t as u8))
            );
        }
        for (r, rect) in cl.action_rows.iter().enumerate() {
            let mp = cl.to_logical(rect.center_px(cl.scale));
            assert_eq!(cl.hit_test(mp, 0), Some(ControlsHit::Row(r as u8)));
            assert_eq!(cl.hit_test(mp, 1), Some(ControlsHit::Row(r as u8)));
            if r + 1 < cl.action_rows.len() {
                assert!(rect.y + rect.h < cl.action_rows[r + 1].y);
            }
        }
        assert!(cl.tabs[0].y + cl.tabs[0].h < cl.action_rows[0].y);
        assert!(cl.action_rows[9].y + cl.action_rows[9].h < cl.reset_btn.y);
        assert!(cl.reset_btn.x + cl.reset_btn.w < cl.back_btn.x);
        for (r, expected) in [
            (cl.sens_minus, ControlsHit::SensMinus),
            (cl.sens_plus, ControlsHit::SensPlus),
            (cl.deadzone_minus, ControlsHit::DeadzoneMinus),
            (cl.deadzone_plus, ControlsHit::DeadzonePlus),
            (cl.invert_toggle, ControlsHit::InvertYToggle),
            (cl.aim_assist_minus, ControlsHit::AimAssistMinus),
            (cl.aim_assist_value, ControlsHit::AimAssistCycle),
            (cl.aim_assist_plus, ControlsHit::AimAssistPlus),
        ] {
            assert_eq!(
                cl.hit_test(cl.to_logical(r.center_px(cl.scale)), 2),
                Some(expected)
            );
        }
        for pair in cl.tuning_cards.windows(2) {
            assert!(pair[0].y + pair[0].h < pair[1].y);
        }
        assert!(cl.tuning_cards[3].y + cl.tuning_cards[3].h < cl.reset_btn.y);
        assert_eq!(
            cl.hit_test(cl.to_logical(cl.reset_btn.center_px(cl.scale)), 0),
            Some(ControlsHit::ResetDefaults)
        );
        assert_eq!(
            cl.hit_test(cl.to_logical(cl.back_btn.center_px(cl.scale)), 0),
            Some(ControlsHit::Back)
        );

        let tc = menu_layout::title_controls_rect(vw, vh);
        assert_contained_in(&[tc], UiRect::new(0.0, 0.0, vw, vh), "title_controls");
        assert!(menu_layout::hit_test_title_controls(
            w,
            h,
            tc.center_px(cl.scale)
        ));

        let el = EndgameLayout::from_screen(w, h);
        assert!(el.rematch_btn.x + el.rematch_btn.w < el.main_menu_btn.x);
        assert!(el.rematch_btn.y + el.rematch_btn.h < el.banner.y + el.banner.h);
        for btn in [EndgameButton::Rematch, EndgameButton::MainMenu] {
            assert_eq!(
                el.hit_test(el.to_logical(el.button_center_px(btn))),
                Some(btn)
            );
        }
        assert_eq!(el.hit_test(Vec2::new(4.0, 4.0)), None);
    }
}

#[test]
fn lobby_online_pause_layouts_and_text_input_helpers_are_clean_and_non_overlapping() {
    use menu_layout::{
        IntermissionButton, IntermissionLayout, LobbyButton, LobbyLayout, MapConfigField,
        OnlinePauseButton, OnlinePauseLayout,
    };

    let mut input = InputState::default();
    for &b in b"aB-9_!~ \n" {
        input.push_typed_ascii(b);
    }
    assert_eq!(input.typed_slice(), b"AB-9_");
    input.backspace_pressed = true;
    input.begin_frame();
    assert!(input.typed_slice().is_empty() && !input.backspace_pressed);

    for &(w, h) in &TEST_RES {
        let ll = LobbyLayout::from_screen(w, h);
        let buttons = [
            (ll.quick_play_btn, LobbyButton::QuickPlay),
            (ll.host_room_btn, LobbyButton::HostRoom),
            (ll.code_input_rect, LobbyButton::CodeInput),
            (ll.join_code_btn, LobbyButton::JoinCode),
            (ll.faction_btn, LobbyButton::Faction),
            (ll.refresh_btn, LobbyButton::Refresh),
            (ll.back_btn, LobbyButton::Back),
        ];
        assert_no_overlaps(&buttons.map(|(r, _)| r), "lobby buttons");
        for (r, btn) in buttons {
            assert_eq!(
                ll.hit_test_button(ll.to_logical(r.center_px(ll.scale))),
                Some(btn)
            );
        }
        for (i, r) in ll.room_rows.iter().enumerate() {
            assert_eq!(
                ll.hit_test_room(ll.to_logical(r.center_px(ll.scale)), 8),
                Some(i)
            );
        }

        let op = OnlinePauseLayout::from_screen(w, h);
        assert_no_overlaps(
            &[
                op.resume_btn,
                op.switch_side_btn,
                op.controls_btn,
                op.haptics_btn,
                op.leave_btn,
                op.map_lock_note,
                op.roster_panel,
            ],
            "online pause",
        );
        for (r, btn) in [
            (op.resume_btn, OnlinePauseButton::Resume),
            (op.switch_side_btn, OnlinePauseButton::SwitchSide),
            (op.controls_btn, OnlinePauseButton::Controls),
            (op.haptics_btn, OnlinePauseButton::Haptics),
            (op.leave_btn, OnlinePauseButton::LeaveMatch),
        ] {
            assert_eq!(op.hit_test(op.to_logical(r.center_px(op.scale))), Some(btn));
        }

        let il = IntermissionLayout::from_screen(w, h);
        assert!(il.modal.y >= 108.0);
        assert_contained_in(
            &[il.modal],
            UiRect::new(0.0, 0.0, w / il.scale, h / il.scale),
            "intermission modal",
        );
        let il_rects = [
            il.summary_bar,
            il.map_grid.rect(MapConfigField::Mode),
            il.map_grid.rect(MapConfigField::Size),
            il.map_grid.rect(MapConfigField::Terrain),
            il.map_grid.rect(MapConfigField::Biome),
            il.map_grid.rect(MapConfigField::Weather),
            il.map_grid.rect(MapConfigField::Seed),
            il.switch_side_btn,
            il.ready_btn,
            il.leave_btn,
            il.roster_panel,
            il.notice_bar,
        ];
        assert_contained_in(&il_rects, il.modal, "intermission children");
        assert_no_overlaps(&il_rects, "intermission children");
        for field in MapConfigField::ALL {
            let mp = il.to_logical(il.map_grid.field_center_px(field, il.scale));
            assert_eq!(il.map_grid.hit_test(mp), Some(field));
            let btn = IntermissionButton::from_map_field(field);
            assert_eq!(il.hit_test(mp), Some(btn));
            assert_eq!(
                IntermissionButton::hovered_map_field(Some(btn as u8)),
                Some(field)
            );
        }
        for (r, btn) in [
            (il.switch_side_btn, IntermissionButton::SwitchSide),
            (il.ready_btn, IntermissionButton::Ready),
            (il.leave_btn, IntermissionButton::LeaveMatch),
        ] {
            assert_eq!(il.hit_test(il.to_logical(r.center_px(il.scale))), Some(btn));
        }

        let rl = respawn_layout::RespawnLayout::from_screen_for(w, h, true);
        let kc = rl.killer_card.expect("killer card");
        assert_no_overlaps(
            &[rl.switch_side_btn, kc, rl.map_panel, rl.zone_info],
            "respawn switch_side",
        );
        assert!(rl.switch_side_btn.y + rl.switch_side_btn.h < rl.modal.y + 42.0);
        assert!(rl.hit_test_switch_side(rl.to_logical(rl.switch_side_btn.center_px(rl.scale))));
    }
}

#[test]
fn death_attribution_ascii_sanitization_truncation_and_clear() {
    let def = DeathAttribution::default();
    assert!(!def.active && def.killer_len == 0 && def.cause_len == 0);
    assert_eq!((def.killer_str(), def.cause_str()), ("", ""));
    assert!(!def.headshot && !def.is_human_player && def.killer_faction == Faction::Neutral);

    let mut da = DeathAttribution::new(
        "  red_baron\t\x07{ACE}~  ",
        "  longshot\x1f rifle | mk3  ",
        Faction::Dominion,
        true,
        true,
    );
    assert!(
        da.active && da.headshot && da.is_human_player && da.killer_faction == Faction::Dominion
    );
    assert_eq!(da.killer_str(), "RED_BARON ACE");
    assert_eq!(da.cause_str(), "LONGSHOT RIFLE  MK3");
    assert!(da.killer_bytes().iter().all(|b| (32..=95).contains(b)));
    assert!(da.cause_bytes().iter().all(|b| (32..=95).contains(b)));

    let trunc = DeathAttribution::new(
        "DOMINION SUPER HEAVY COMMANDER EXTRA LONG NAME",
        "EXPERIMENTAL PLASMA CANNON OVERCHARGE",
        Faction::Vanguard,
        false,
        false,
    );
    assert!(trunc.killer_len <= 32 && trunc.cause_len <= 28);
    assert_eq!(trunc.killer_str(), "DOMINION SUPER HEAVY COMMANDER E");
    assert_eq!(trunc.cause_str(), "EXPERIMENTAL PLASMA CANNON O");

    let mut raw_wire = [0u8; 16];
    raw_wire[..9].copy_from_slice(b"red_baron");
    raw_wire[10..16].copy_from_slice(b"IGNORE");
    let wire_da = DeathAttribution::from_fixed_killer(
        &raw_wire,
        &["DOMINION", " ", "STARFIGHTER"],
        Faction::Dominion,
        true,
        true,
    );
    assert_eq!(
        (wire_da.killer_str(), wire_da.cause_str()),
        ("RED_BARON", "DOMINION STARFIGHTER")
    );

    da.clear();
    assert!(!da.active && da.killer_len == 0 && da.cause_len == 0);
}

#[test]
fn respawn_layout_with_killer_card_is_non_overlapping_and_hit_tests_cleanly() {
    for &(w, h) in &TEST_RES {
        let l = respawn_layout::RespawnLayout::from_screen_for(w, h, true);
        let kc = l.killer_card.expect("killer card rect must be present");
        assert!(l.modal.y >= 110.0);
        assert_contained_in(
            &[l.modal],
            UiRect::new(0.0, 0.0, w / l.scale, h / l.scale),
            "respawn killer modal",
        );
        assert!(kc.y >= l.modal.y + 46.0);
        assert!(kc.x >= l.modal.x + 12.0 && kc.x + kc.w <= l.modal.x + l.modal.w - 12.0);
        assert!(kc.y + kc.h + 6.0 <= l.map_panel.y && kc.y + kc.h + 6.0 <= l.zone_info.y);

        let all_rects = [
            kc,
            l.map_panel,
            l.zone_info,
            l.class_cards[0],
            l.class_cards[1],
            l.class_cards[2],
            l.class_cards[3],
            l.class_cards[4],
            l.class_cards[5],
            l.weapon_strip,
            l.deploy_btn,
        ];
        assert_contained_in(&all_rects, l.modal, "respawn killer children");
        assert_no_overlaps(&all_rects, "respawn killer children");

        for (i, &n) in SAMPLE_CP_NORM.iter().enumerate() {
            assert_eq!(
                l.hit_test_spawn(l.to_logical(l.cp_center_px(n)), &SAMPLE_CP_NORM, true),
                Some(i)
            );
        }
        for (i, rect) in l.class_cards.iter().enumerate() {
            assert_eq!(
                l.hit_test_class(l.to_logical(rect.center_px(l.scale))),
                Some(i)
            );
        }
        assert!(l.hit_test_deploy(l.to_logical(l.deploy_btn.center_px(l.scale))));
    }
}

#[test]
fn title_layout_shared_map_config_grid_is_non_overlapping_and_touch_friendly() {
    use menu_layout::{MapConfigField, TitleButton, TitleLayout};

    for &(w, h) in &[
        (800.0f32, 600.0f32),
        (1280.0, 720.0),
        (1920.0, 1080.0),
        (2400.0, 1080.0),
        (2560.0, 1440.0),
        (2880.0, 1800.0),
        (3024.0, 1964.0),
    ] {
        let tl = TitleLayout::from_screen(w, h);
        let (vw, vh) = (w / tl.scale, h / tl.scale);
        let all_rects = [
            tl.side_btn,
            tl.controls_btn,
            tl.online_btn,
            tl.campaign_btn,
            tl.map_grid.rect(MapConfigField::Mode),
            tl.map_grid.rect(MapConfigField::Size),
            tl.map_grid.rect(MapConfigField::Terrain),
            tl.map_grid.rect(MapConfigField::Biome),
            tl.map_grid.rect(MapConfigField::Weather),
            tl.map_grid.rect(MapConfigField::Seed),
            tl.deploy_btn,
        ];
        assert_eq!(tl.campaign_btn, UiRect::new(vw - 224.0, 94.0, 208.0, 36.0));
        assert_contained_in(&all_rects, UiRect::new(0.0, 0.0, vw, vh), "title layout");
        assert_no_overlaps(&all_rects, "title layout");

        assert!(tl.side_btn.h >= 44.0 && tl.online_btn.h >= 44.0 && tl.deploy_btn.h >= 44.0);
        assert!(tl.side_btn.y + tl.side_btn.h < tl.controls_btn.y && tl.controls_btn.y >= 90.0);
        assert!(tl.online_btn.y + tl.online_btn.h < tl.campaign_btn.y && tl.campaign_btn.y == 94.0);
        let perf_pill = UiRect::new(vw - 110.0, vh - 60.0, 110.0, 60.0);
        let web_util_bar = UiRect::new(vw - 220.0, vh - 46.0, 220.0, 46.0);
        let center_vista = UiRect::new(0.0, 140.0, vw, vh - 178.0 - 140.0);

        for field in MapConfigField::ALL {
            let r = tl.map_grid.rect(field);
            assert!(r.h >= 44.0 && r.y + r.h < tl.deploy_btn.y && !r.overlaps(perf_pill));
            if vw >= 1252.0 {
                assert!(r.w >= 192.0);
            }
            let mp = tl.to_logical(tl.map_grid.field_center_px(field, tl.scale));
            assert_eq!(tl.map_grid.hit_test(mp), Some(field));
            assert_eq!(tl.hit_test(mp), Some(TitleButton::MapField(field)));
            assert_eq!(
                TitleButton::hovered_map_field(Some(TitleButton::MapField(field).as_u8())),
                Some(field)
            );
        }
        assert!(!tl.deploy_btn.overlaps(perf_pill) && !tl.campaign_btn.overlaps(perf_pill));
        assert!(!tl.campaign_btn.overlaps(web_util_bar));
        for r in all_rects {
            assert!(!r.overlaps(center_vista));
        }

        for btn in [
            TitleButton::Online,
            TitleButton::Controls,
            TitleButton::SwitchSide,
            TitleButton::Campaign,
            TitleButton::Deploy,
        ] {
            assert_eq!(
                tl.hit_test(tl.to_logical(tl.button_center_px(btn))),
                Some(btn)
            );
        }
        assert!(menu_layout::hit_test_title_online(
            w,
            h,
            tl.button_center_px(TitleButton::Online)
        ));
        assert!(menu_layout::hit_test_title_controls(
            w,
            h,
            tl.button_center_px(TitleButton::Controls)
        ));
        assert_eq!(tl.hit_test(Vec2::new(vw * 0.5, vh * 0.5)), None);
    }
}

#[test]
fn campaign_entry_map_and_debrief_layouts_are_non_overlapping_across_resolutions() {
    use menu_layout::{
        CampaignDebriefLayout, CampaignEntryButton, CampaignEntryLayout, CampaignMapHit,
        CampaignMapLayout, EndgameButton,
    };
    for &(w, h) in &[(800.0f32, 600.0f32), (1280.0, 720.0), (2400.0, 1080.0)] {
        let el = CampaignEntryLayout::from_screen(w, h);
        let (vw, vh) = (w / el.scale, h / el.scale);
        let bounds = UiRect::new(0.0, 0.0, vw, vh);
        assert_contained_in(&[el.modal], bounds, "campaign entry modal");
        assert_no_overlaps(
            &[
                el.save_card,
                el.config_tiles[0],
                el.config_tiles[1],
                el.config_tiles[2],
                el.config_tiles[3],
                el.summary_bar,
                el.confirm_bar,
                el.launch_btn,
                el.back_btn,
            ],
            "campaign entry rects",
        );
        assert_eq!(
            el.hit_test(el.continue_btn.center(), true),
            Some(CampaignEntryButton::Continue)
        );
        assert_eq!(el.hit_test(el.continue_btn.center(), false), None);
        assert_eq!(
            el.hit_test(el.launch_btn.center(), true),
            Some(CampaignEntryButton::Launch)
        );
        assert_eq!(
            el.hit_test(el.back_btn.center(), true),
            Some(CampaignEntryButton::Back)
        );

        let ml = CampaignMapLayout::from_screen(w, h);
        assert_contained_in(
            &[ml.header, ml.map_panel, ml.inspect_panel, ml.bay_panel],
            bounds,
            "campaign map panes",
        );
        assert_no_overlaps(
            &[ml.header, ml.map_panel, ml.inspect_panel, ml.bay_panel],
            "campaign map major panes",
        );
        assert_no_overlaps(
            &[
                ml.site_cards[0],
                ml.site_cards[1],
                ml.scar_panel,
                ml.drop_btn,
            ],
            "campaign inspect controls",
        );
        assert_no_overlaps(&ml.bay_tabs, "campaign bay tabs");
        assert_no_overlaps(
            &[
                ml.hull_card,
                ml.sub_btns[0],
                ml.sub_btns[1],
                ml.sub_btns[2],
                ml.sub_btns[3],
            ],
            "campaign repair tab",
        );
        assert_no_overlaps(
            &[
                ml.jet_btn,
                ml.elite_btn,
                ml.mk2_btns[0],
                ml.mk2_btns[1],
                ml.mk2_btns[2],
                ml.mk2_btns[3],
                ml.mk2_btns[4],
                ml.mk2_btns[5],
            ],
            "campaign unlocks tab",
        );
        assert_no_overlaps(&ml.order_btns, "campaign orders tab");
        assert_eq!(
            ml.hit_test_controls(ml.save_title_btn.center(), true, 2, 0),
            Some(CampaignMapHit::SaveTitle)
        );
        assert_eq!(
            ml.hit_test_controls(ml.drop_btn.center(), true, 2, 0),
            Some(CampaignMapHit::DropIn)
        );
        assert_eq!(
            ml.hit_test_controls(ml.repair_hull_btn.center(), true, 2, 0),
            Some(CampaignMapHit::RepairHull)
        );
        assert_eq!(
            ml.hit_test_controls(ml.jet_btn.center(), true, 2, 1),
            Some(CampaignMapHit::BuyJet)
        );
        assert_eq!(
            ml.hit_test_controls(ml.order_btns[2].center(), true, 2, 2),
            Some(CampaignMapHit::BuyOrder(2))
        );

        let dl = CampaignDebriefLayout::from_screen(w, h);
        assert_contained_in(&[dl.card], bounds, "campaign debrief card");
        assert!(!dl.primary_btn.overlaps(dl.secondary_btn));
        assert_eq!(
            dl.hit_test(dl.primary_btn.center()),
            Some(EndgameButton::Rematch)
        );
        assert_eq!(
            dl.hit_test(dl.secondary_btn.center()),
            Some(EndgameButton::MainMenu)
        );

        let hl = menu_layout::CampaignHubLayout::from_screen(w, h);
        let hub_rects = [
            hl.header_pill,
            hl.save_title_btn,
            hl.map_btn,
            hl.drop_btn,
            hl.site_toggle_btn,
        ];
        assert_contained_in(&hub_rects, bounds, "campaign 3d hub layout");
        assert_no_overlaps(&hub_rects, "campaign 3d hub layout");
        let perf_pill = UiRect::new(vw - 110.0, vh - 60.0, 110.0, 60.0);
        let web_util_bar = UiRect::new(vw - 220.0, vh - 46.0, 220.0, 46.0);
        assert!(!hl.drop_btn.overlaps(perf_pill) && !hl.drop_btn.overlaps(web_util_bar));
        assert!(!hl.site_toggle_btn.overlaps(perf_pill));
        assert!(hl.map_btn.h >= 44.0 && hl.drop_btn.h >= 44.0);
        assert_eq!(
            hl.hit_test(hl.map_btn.center(), true, true, false),
            Some(menu_layout::CampaignHubHit::MapBtn)
        );
        assert_eq!(
            hl.hit_test(hl.drop_btn.center(), true, true, false),
            Some(menu_layout::CampaignHubHit::DropBtn)
        );
        assert_eq!(
            hl.hit_test(hl.site_toggle_btn.center(), true, true, false),
            Some(menu_layout::CampaignHubHit::SiteToggle)
        );
        assert_eq!(
            hl.hit_test(hl.drop_btn.center(), true, false, true),
            Some(menu_layout::CampaignHubHit::CancelAutopilot)
        );
    }
}
