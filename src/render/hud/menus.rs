//! Interactive menu & modal overlays: Title, Pause, Online Pause, Controls, Lobby,
//! Online Intermission, Respawn/Redeploy, and Victory/Defeat.

use super::radar::draw_tactical_map_contents;
use super::widgets::{
    ALIGN_CENTER, ALIGN_RIGHT, AMBER_ACCENT, BOX_CHIP, BOX_PANEL, BTN_AMBER, BTN_BACK, BTN_CTRL,
    BTN_DANGER, BTN_GREEN, BTN_MUTED, BTN_PRIMARY, BTN_STEP, BtnTheme, CP_LABELS, CYAN_ACCENT,
    DARK_PILL, DOMINION_LABEL, DOMINION_RED, ELITE_GOLD, F_BOT, F_VH, F_VW, GLASS_BG, GLASS_BORDER,
    GLASS_DARK, GREEN_ACCENT, HudBuilder, MapConfigView, Op, RED_ACCENT, S10, S11, S12, S13, S15,
    S17, S18, S20, S45, S52, TEXT_MUTED, TEXT_WHITE, TRACK_BG, VANGUARD_BLUE, VANGUARD_LABEL, ca,
    class_unlocked, draw_faction_button, draw_map_config_grid, draw_menu_button, draw_modal_frame,
    faction_col, faction_label_col, fmt_fixed_bytes, gp_str, mode_str, op_panel, op_rect,
    snap_text_scale, tb_meta,
};
use crate::controls::{AimAssistLevel, DEADZONE_MAX, DEADZONE_MIN, GameAction, SENS_MAX, SENS_MIN};
use crate::math::{clamp, saturate};
use crate::render::font::GLYPH_ADVANCE;
use crate::terrain_math::{
    BiomeId, BuildingDensity, IndoorLayoutKind, MapArchetype, MapSize, WeatherKind,
};
use crate::types::{
    AwardTier, DeathAttribution, Faction, GamePhase, HudState, ORBITAL_SPAWN_ID, WeaponVariant,
    menu_layout, respawn_layout,
};

#[inline(never)]
fn switch_side_label(hud: &HudState, target_is_dom: bool, long_form: bool) -> &'static str {
    match (hud.is_touch_only(), target_is_dom, long_form) {
        (true, true, true) => "SWITCH SIDE: VANGUARD -> DOMINION",
        (true, false, true) => "SWITCH SIDE: DOMINION -> VANGUARD",
        (false, true, true) => "[F] SWITCH SIDE: VANGUARD -> DOMINION",
        (false, false, true) => "[F] SWITCH SIDE: DOMINION -> VANGUARD",
        (true, true, false) => "SWITCH TO DOMINION",
        (true, false, false) => "SWITCH TO VANGUARD",
        (false, true, false) => "[F] SWITCH TO DOMINION",
        (false, false, false) => "[F] SWITCH TO VANGUARD",
    }
}

pub(super) fn draw_title_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    const OPS: [Op; 5] = [
        op_rect(F_VW, 0.0, 0.0, 0.0, 140.0, DARK_PILL, 194, 0.0),
        op_rect(F_VW | F_BOT, 0.0, -178.0, 0.0, 178.0, DARK_PILL, 204, 0.0),
        op_rect(F_VW, 0.0, 140.0, 0.0, 1.5, CYAN_ACCENT, 97, 0.0),
        op_rect(F_VW | F_BOT, 0.0, -179.5, 0.0, 1.5, CYAN_ACCENT, 97, 0.0),
        op_rect(0, -230.0, 64.0, 460.0, 2.25, CYAN_ACCENT, 0, 1.0),
    ];
    const TITLE_ROWS: [(f32, u8, u32, &str); 2] = [
        (18.0, S52, TEXT_WHITE, "ORBITAL FRONT"),
        (
            -24.0,
            S10,
            TEXT_MUTED,
            "VANGUARD COALITION VS IRON DOMINION  //  SEAMLESS SPACE-TO-GROUND COMBINED ARMS",
        ),
    ];
    const BTN_ONLINE: BtnTheme = BtnTheme(0x0C30_26E6, 0x144E_3DF4, GREEN_ACCENT, GREEN_ACCENT);
    const BTN_TITLE_CTRL: BtnTheme = BtnTheme(0x0A20_38E6, 0x153D_66F4, CYAN_ACCENT, CYAN_ACCENT);
    const BTN_TITLE_CAMP: BtnTheme = BtnTheme(0x2A1E_08E6, 0x4532_10F4, AMBER_ACCENT, ELITE_GOLD);
    const BTN_SIDE_DOM: BtnTheme = BtnTheme(0x360C_0EE6, 0x5218_1CF4, DOMINION_RED, DOMINION_LABEL);
    const BTN_SIDE_VAN: BtnTheme =
        BtnTheme(0x0B24_42E6, 0x1642_72F4, VANGUARD_BLUE, VANGUARD_LABEL);

    let cx = b.vw * 0.5;
    let layout = menu_layout::TitleLayout::from_logical(b.vw, b.vh, b.s);
    b.run_ops(cx, 0.0, 0, &OPS);
    b.draw_centered_rows(0.0, &TITLE_ROWS);
    b.txt(
        cx,
        b.vh - 46.0,
        TEXT_MUTED,
        mode_str(
            hud,
            "LEFT STICK MOVE  DRAG AIM  USE ON-SCREEN COMBAT BUTTONS",
            "[A] DEPLOY  [DPAD] MODE/MAP  [X] SEED  [Y] BIOME  [RB] WEATHER  [LB] SIDE",
            "WASD MOVE/FLY  IJKL/MOUSE AIM  F/LMB FIRE  X LOCK  Q/RMB MSL  Z/ALT ADS  C ROLL  E BOARD  [/] SENS  T INV",
        ),
        S12 | ALIGN_CENTER,
    );
    if hud.gamepad_connected {
        b.chip_str(
            cx,
            103.0,
            18.0,
            16.0,
            GLASS_DARK,
            GREEN_ACCENT,
            GREEN_ACCENT,
            tb_meta(BOX_CHIP, ALIGN_CENTER, 8),
            "XBOX PAD",
        );
    }

    let hov = hud.hovered_menu_btn;
    draw_menu_button(
        b,
        layout.online_btn,
        mode_str(hud, "ONLINE", "[P] ONLINE", "[P] ONLINE"),
        BTN_ONLINE,
        S13,
        hov == Some(menu_layout::TitleButton::Online.as_u8()),
    );
    b.txt(
        b.vw - 16.0,
        63.0,
        TEXT_MUTED,
        "GOOGLE CLOUD // MULTIPLAYER",
        S10 | ALIGN_RIGHT,
    );
    draw_menu_button(
        b,
        layout.campaign_btn,
        if hud.campaign_has_save {
            mode_str(hud, "CONTINUE", "[MENU] CONTINUE", "[G] CONTINUE")
        } else {
            mode_str(hud, "CAMPAIGN", "[MENU] CAMPAIGN", "[G] CAMPAIGN")
        },
        BTN_TITLE_CAMP,
        S12,
        hov == Some(menu_layout::TitleButton::Campaign.as_u8()),
    );

    // Live Sector Identity & Seeded Map Preview Banner
    b.buf.clear();
    b.buf.push_str("SECTOR ");
    b.buf.push_str(hud.sector_code);
    b.buf.push(b'-');
    b.buf.push_int(hud.sector_num as f32);
    b.buf.push_sep(hud.biome_label);
    if hud.is_indoor_base {
        b.buf.push_sep(hud.density_label);
        if !hud.layout_label.is_empty() {
            b.buf.push_sep(hud.layout_label);
        }
    } else {
        b.buf.push_sep(hud.archetype_label);
        b.buf.push_sep(hud.density_label);
    }
    b.buf.push_sep(hud.map_size_label);
    b.buf.push_str(" // ");
    b.buf
        .push_int(hud.command_posts.len().max(hud.respawn_cp_count) as f32);
    b.buf.push_str(" CPS");
    if !hud.is_indoor_base {
        b.buf.push_sep(hud.weather_label);
    }
    b.buf.push_str(" // SEED ");
    b.buf.push_int((hud.map_seed % 1_000_000) as f32);
    b.flush(cx, 76.0, CYAN_ACCENT, S12 | ALIGN_CENTER);

    let is_dom = hud.player_faction == Faction::Dominion;
    draw_menu_button(
        b,
        layout.side_btn,
        if is_dom {
            "SIDE: DOMINION"
        } else {
            "SIDE: VANGUARD"
        },
        if is_dom { BTN_SIDE_DOM } else { BTN_SIDE_VAN },
        S13,
        hov == Some(menu_layout::TitleButton::SwitchSide.as_u8()),
    );
    b.t1(
        16.0,
        63.0,
        TEXT_MUTED,
        mode_str(hud, "TAP TO SWITCH", "[LB] SWITCH SIDE", "[F] SWITCH SIDE"),
    );

    draw_menu_button(
        b,
        layout.controls_btn,
        mode_str(hud, "CONTROLS", "[VIEW] CONTROLS", "[K] CONTROLS"),
        BTN_TITLE_CTRL,
        S12,
        hov == Some(menu_layout::TitleButton::Controls.as_u8()),
    );

    let terrain_lbl = if hud.is_indoor_base {
        if hud.layout_label.is_empty() {
            "INDOOR BASE"
        } else {
            hud.layout_label
        }
    } else {
        hud.archetype_label
    };
    let cfg_view = MapConfigView {
        density_label: hud.density_label,
        size_label: hud.map_size_label,
        terrain_label: terrain_lbl,
        biome_label: hud.biome_label,
        weather_label: hud.weather_label,
        seed: hud.map_seed,
        is_indoor: hud.is_indoor_base,
        locked: false,
        touch: hud.is_touch_only(),
        gamepad: hud.using_gamepad,
        mp_keys: false,
    };
    draw_map_config_grid(
        b,
        &layout.map_grid,
        &cfg_view,
        menu_layout::TitleButton::hovered_map_field(hov),
    );

    let deploy_hovered = hov == Some(menu_layout::TitleButton::Deploy.as_u8());
    let pulse_cyan = b.pulse_col(CYAN_ACCENT, false);
    draw_menu_button(
        b,
        layout.deploy_btn,
        mode_str(
            hud,
            "TAP TO DEPLOY",
            "[A] DEPLOY TO BATTLE",
            "[ENTER / CLICK] DEPLOY TO BATTLE",
        ),
        BtnTheme(0x0A24_42E8, 0x1644_74F5, pulse_cyan, TEXT_WHITE),
        S13,
        deploy_hovered,
    );
    if !deploy_hovered {
        b.rbox_rect(layout.deploy_btn, pulse_cyan, 4.0, 1.5);
    }
}

pub(super) fn draw_pause_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    if hud.mp_online {
        draw_online_pause_overlay(b, hud);
        return;
    }
    let layout = menu_layout::PauseMenuLayout::from_logical(b.vw, b.vh, b.s);
    let (cx, py) = (b.vw * 0.5, layout.card.y);
    const OPS: [Op; 4] = [
        op_rect(F_VW | F_VH, 0.0, 0.0, 0.0, 0.0, DARK_PILL, 138, 0.0),
        op_panel(
            -310.0,
            0.0,
            620.0,
            370.0,
            GLASS_DARK,
            CYAN_ACCENT,
            0,
            BOX_PANEL,
        ),
        op_rect(0, -180.0, 60.0, 360.0, 2.0, CYAN_ACCENT, 180, 1.0),
        op_rect(0, -280.0, 324.0, 560.0, 1.0, GLASS_BORDER, 110, 0.0),
    ];
    b.run_ops(cx, py, 0, &OPS);
    b.txt(cx, py + 20.0, TEXT_WHITE, "PAUSED", S45 | ALIGN_CENTER);

    const BTN_SPEC: [([&str; 3], BtnTheme); 9] = [
        (
            ["[ESC / P] RESUME", "[MENU / A / B] RESUME", "RESUME"],
            BTN_PRIMARY,
        ),
        (["[K] CONTROLS", "[VIEW] CONTROLS", "CONTROLS"], BTN_CTRL),
        (
            ["[H] HAPTICS: ON", "[LB] HAPTICS: ON", "HAPTICS: ON"],
            BTN_GREEN,
        ),
        (
            ["[H] HAPTICS: OFF", "[LB] HAPTICS: OFF", "HAPTICS: OFF"],
            BTN_MUTED,
        ),
        (
            ["[R] RESTART MATCH", "[X] RESTART MATCH", "RESTART MATCH"],
            BTN_AMBER,
        ),
        (["[M] MAIN MENU", "[Y] MAIN MENU", "MAIN MENU"], BTN_BACK),
        (
            [
                "[R] RETREAT TO ORBIT",
                "[X] RETREAT TO ORBIT",
                "RETREAT TO ORBIT",
            ],
            BTN_AMBER,
        ),
        (
            ["[M] SAVE & TITLE", "[Y] SAVE & TITLE", "SAVE & TITLE"],
            BTN_BACK,
        ),
        (
            [
                "[R] RETURN TO ORBIT",
                "[X] RETURN TO ORBIT",
                "RETURN TO ORBIT",
            ],
            BTN_GREEN,
        ),
    ];
    let hov = hud.hovered_menu_btn;
    let in_campaign = hud.campaign_hud.as_ref().is_some_and(|c| c.active);
    let in_patrol = hud.campaign_patrol;
    let mode_idx = if hud.is_touch_only() {
        2usize
    } else if hud.using_gamepad {
        1usize
    } else {
        0usize
    };
    let rects = [
        layout.resume_btn,
        layout.controls_btn,
        layout.haptics_btn,
        layout.restart_btn,
        layout.main_menu_btn,
    ];
    let spec_idx = [
        0usize,
        1,
        if hud.haptics_enabled { 2 } else { 3 },
        if in_patrol {
            8
        } else if in_campaign {
            6
        } else {
            4
        },
        if in_campaign { 7 } else { 5 },
    ];
    for i in 0..5 {
        let (lbls, theme) = BTN_SPEC[spec_idx[i]];
        draw_menu_button(
            b,
            rects[i],
            lbls[mode_idx],
            theme,
            S13,
            hov == Some(i as u8),
        );
    }

    if !hud.is_touch_only() {
        b.txt(
            cx,
            py + 340.0,
            TEXT_MUTED,
            gp_str(
                hud,
                "LS MOVE  RS AIM  RT FIRE  LT ADS  RB SEC  A JUMP  X BOARD  [VIEW] REMAP",
                "WASD MOVE/FLY  F/LMB FIRE  Z/ALT ADS  Q/RMB MSL  E BOARD  [K] REMAP",
            ),
            S10 | ALIGN_CENTER,
        );
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn draw_tuning_card(
    b: &mut HudBuilder<'_>,
    card: menu_layout::UiRect,
    selected: bool,
    title: &str,
    subtitle: &str,
    bar: Option<(f32, f32, u32)>,
) {
    b.box_rect(
        card,
        if selected { 0x0B20_38E6 } else { 0x0610_1EE0 },
        if selected { CYAN_ACCENT } else { GLASS_BORDER },
        BOX_PANEL,
    );
    b.txt(card.x + 18.0, card.y + 14.0, TEXT_WHITE, title, S13);
    b.t1(card.x + 18.0, card.y + 34.0, TEXT_MUTED, subtitle);
    if let Some((y_off, frac, col)) = bar {
        b.bar(card.x + 18.0, card.y + y_off, 440.0, 6.0, frac, col, 0);
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn draw_stepper_pair(
    b: &mut HudBuilder<'_>,
    minus: menu_layout::UiRect,
    plus: menu_layout::UiRect,
    hov: Option<u8>,
    minus_id: u8,
    plus_id: u8,
) {
    draw_menu_button(b, minus, "-", BTN_STEP, S15, hov == Some(minus_id));
    draw_menu_button(b, plus, "+", BTN_STEP, S15, hov == Some(plus_id));
}

#[inline(never)]
fn draw_stepper_val_chip(
    b: &mut HudBuilder<'_>,
    minus: menu_layout::UiRect,
    plus: menu_layout::UiRect,
    col: u32,
) {
    let vx = minus.x + minus.w + 6.0;
    let vw = plus.x - vx - 6.0;
    b.box_ui(vx, minus.y, vw, 36.0, DARK_PILL, GLASS_BORDER, BOX_CHIP);
    b.flush(vx + vw * 0.5, minus.y + 13.0, col, S13 | ALIGN_CENTER);
}

/// Interactive GPU Controls Remapping & Input Tuning Modal (PRD 055 & PRD 064).
#[inline(never)]
pub(super) fn draw_controls_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    use menu_layout::ControlsHit;

    let show_kbm = hud.show_keyboard_ui();
    let touch_only = hud.is_touch_only();
    let layout = menu_layout::ControlsLayout::from_logical_for(b.vw, b.vh, b.s, show_kbm);
    let m = layout.modal;
    let hov = hud.controls_hovered;
    let tab = if !show_kbm && hud.controls_tab == 1 {
        2
    } else {
        hud.controls_tab.min(2)
    };

    draw_modal_frame(b, m, 185, CYAN_ACCENT, 22.0, 52.0, 480.0);
    b.txt(
        m.x + 22.0,
        m.y + 18.0,
        TEXT_WHITE,
        "CONTROLS & BINDINGS",
        S20,
    );

    let (badge_txt, badge_bg, badge_bd, badge_col) = if !hud.controls_notice.is_empty() {
        (hud.controls_notice, 0x2B20_0AE6, AMBER_ACCENT, AMBER_ACCENT)
    } else if hud.gamepad_connected {
        (
            "CONTROLLER CONNECTED",
            0x082A_20E6,
            GREEN_ACCENT,
            GREEN_ACCENT,
        )
    } else if !show_kbm {
        (
            "TOUCH CONTROLS",
            0x0A1D_33E6,
            ca(CYAN_ACCENT, 180),
            CYAN_ACCENT,
        )
    } else {
        (
            "KEYBOARD & MOUSE",
            0x0A1D_33E6,
            ca(CYAN_ACCENT, 180),
            TEXT_MUTED,
        )
    };
    b.chip_str(
        m.x + m.w - 22.0,
        m.y + 17.0,
        24.0,
        18.0,
        badge_bg,
        badge_bd,
        badge_col,
        tb_meta(BOX_CHIP, ALIGN_RIGHT, 9),
        badge_txt,
    );

    const TAB_FULL: [&str; 3] = ["[1] CONTROLLER", "[2] KEYBOARD & MOUSE", "[3] TUNING"];
    const TAB_TOUCH: [&str; 3] = ["CONTROLLER", "KEYBOARD & MOUSE", "TUNING"];
    const TAB_ACTIVE: BtnTheme = BtnTheme(0x1440_6EE8, 0x1A52_8BF4, CYAN_ACCENT, TEXT_WHITE);
    const TAB_IDLE: BtnTheme = BtnTheme(0x0713_24E0, 0x1027_45EC, GLASS_BORDER, TEXT_MUTED);
    let labels = if touch_only { &TAB_TOUCH } else { &TAB_FULL };
    for (i, &label) in labels.iter().enumerate() {
        if i == 1 && !show_kbm {
            continue;
        }
        let r = layout.tabs[i];
        let active = tab == i as u8;
        let is_hov = hov == Some(ControlsHit::Tab(i as u8).as_u8());
        draw_menu_button(
            b,
            r,
            label,
            if active { TAB_ACTIVE } else { TAB_IDLE },
            S12,
            is_hov || active,
        );
        if active {
            b.rect(
                r.x + 12.0,
                r.y + r.h - 3.0,
                r.w - 24.0,
                2.5,
                CYAN_ACCENT,
                1.0,
            );
        }
    }

    if tab == 2 {
        let sel = hud.controls_selected_row;

        // 1. Look Sensitivity (0.40..=2.50)
        let sens_frac = clamp(
            (hud.controls.look_sensitivity - SENS_MIN) / (SENS_MAX - SENS_MIN),
            0.0,
            1.0,
        );
        draw_tuning_card(
            b,
            layout.tuning_cards[0],
            sel == 0,
            "LOOK SENSITIVITY",
            if !show_kbm {
                "TOUCH DRAG & RIGHT STICK AIM SPEED"
            } else {
                "MOUSE, TRACKPAD & RIGHT STICK AIM SPEED"
            },
            Some((52.0, sens_frac, CYAN_ACCENT)),
        );
        draw_stepper_pair(
            b,
            layout.sens_minus,
            layout.sens_plus,
            hov,
            ControlsHit::SensMinus.as_u8(),
            ControlsHit::SensPlus.as_u8(),
        );
        b.buf.clear();
        fmt_fixed_bytes(
            &mut b.buf,
            hud.controls.look_sensitivity,
            2,
            0,
            false,
            false,
        );
        b.buf.push(b'X');
        draw_stepper_val_chip(b, layout.sens_minus, layout.sens_plus, CYAN_ACCENT);

        // 2. Stick Deadzone (0.05..=0.35)
        let dz_frac = clamp(
            (hud.controls.deadzone - DEADZONE_MIN) / (DEADZONE_MAX - DEADZONE_MIN),
            0.0,
            1.0,
        );
        draw_tuning_card(
            b,
            layout.tuning_cards[1],
            sel == 1,
            "STICK DEADZONE",
            "CONTROLLER RADIAL INNER DEADZONE",
            Some((52.0, dz_frac, AMBER_ACCENT)),
        );
        draw_stepper_pair(
            b,
            layout.deadzone_minus,
            layout.deadzone_plus,
            hov,
            ControlsHit::DeadzoneMinus.as_u8(),
            ControlsHit::DeadzonePlus.as_u8(),
        );
        b.buf.clear();
        b.buf.push_int((hud.controls.deadzone * 100.0).round());
        b.buf.push(b'%');
        draw_stepper_val_chip(b, layout.deadzone_minus, layout.deadzone_plus, AMBER_ACCENT);

        // 3. Invert Y Toggle
        draw_tuning_card(
            b,
            layout.tuning_cards[2],
            sel == 2,
            "INVERT Y-AXIS",
            "INVERTS VERTICAL PITCH ON FOOT, TANK & FLIGHT",
            None,
        );
        let inv = hud.controls.invert_y;
        draw_menu_button(
            b,
            layout.invert_toggle,
            if inv { "INVERT Y: ON" } else { "INVERT Y: OFF" },
            if inv {
                BtnTheme(0x0C30_26E6, 0x144A_3AF2, GREEN_ACCENT, GREEN_ACCENT)
            } else {
                BtnTheme(0x1018_26E6, 0x1A26_3CF2, GLASS_BORDER, TEXT_MUTED)
            },
            S12,
            hov == Some(ControlsHit::InvertYToggle.as_u8()),
        );

        // 4. Aim Assist
        let aa = hud.controls.aim_assist;
        let aa_col = match aa {
            AimAssistLevel::Off => TEXT_MUTED,
            AimAssistLevel::Light => CYAN_ACCENT,
            AimAssistLevel::Standard => GREEN_ACCENT,
            AimAssistLevel::Strong => AMBER_ACCENT,
        };
        draw_tuning_card(
            b,
            layout.tuning_cards[3],
            sel == 3,
            if !show_kbm {
                "AIM ASSIST"
            } else {
                "AIM ASSIST (CTRL/TOUCH)"
            },
            if !show_kbm {
                "TOUCH & CONTROLLER TARGET ASSIST"
            } else {
                "CONTROLLER & TOUCH ONLY // MOUSE & KB ALWAYS PURE"
            },
            Some((53.0, (aa as u8 as f32) / 3.0, aa_col)),
        );
        draw_stepper_pair(
            b,
            layout.aim_assist_minus,
            layout.aim_assist_plus,
            hov,
            ControlsHit::AimAssistMinus.as_u8(),
            ControlsHit::AimAssistPlus.as_u8(),
        );
        let aa_off = aa == AimAssistLevel::Off;
        draw_menu_button(
            b,
            layout.aim_assist_value,
            aa.label(),
            BtnTheme(
                if aa_off { 0x1018_26E6 } else { 0x0A24_36E6 },
                0x1438_52F2,
                if aa_off { GLASS_BORDER } else { aa_col },
                aa_col,
            ),
            S12,
            hov == Some(ControlsHit::AimAssistCycle.as_u8()),
        );

        if !touch_only {
            let c3 = layout.tuning_cards[3];
            b.box_ui(
                c3.x,
                m.y + 432.0,
                c3.w,
                38.0,
                0x050E_1CE0,
                ca(GLASS_BORDER, 110),
                BOX_CHIP,
            );
            b.txt(
                m.x + m.w * 0.5,
                m.y + 446.0,
                TEXT_MUTED,
                "[UP/DOWN] SELECT   [LEFT/RIGHT] ADJUST   [R] RESET   [ESC] BACK",
                S10 | ALIGN_CENTER,
            );
        }
    } else {
        for (i, action) in GameAction::ALL.iter().copied().enumerate() {
            let r = layout.action_rows[i];
            let listening = hud.controls_listening == Some(i as u8);
            let active = hov == Some(ControlsHit::Row(i as u8).as_u8())
                || hud.controls_selected_row == i as u8;
            let row_bg = if listening {
                0x3624_0AE8
            } else if active {
                0x0F2B_48E6
            } else if i % 2 == 0 {
                0x0713_22C8
            } else {
                0x050E_1AA8
            };
            let row_bd = if listening {
                b.pulse_col(AMBER_ACCENT, false)
            } else if active {
                CYAN_ACCENT
            } else {
                ca(GLASS_BORDER, 95)
            };
            b.box_rect(r, row_bg, row_bd, BOX_CHIP);
            if listening {
                b.rbox_rect(r, row_bd, 2.5, 1.75);
            }
            if active || listening {
                b.rect(
                    r.x + 3.0,
                    r.y + 6.0,
                    3.0,
                    r.h - 12.0,
                    if listening { AMBER_ACCENT } else { CYAN_ACCENT },
                    1.0,
                );
            }
            b.txt(
                r.x + 16.0,
                r.y + 11.0,
                if listening {
                    AMBER_ACCENT
                } else if active {
                    TEXT_WHITE
                } else {
                    0xDCEB_F8F5
                },
                action.label(),
                S12,
            );

            let (badge_w, badge_x) = (216.0, r.x + r.w - 224.0);
            if tab == 1 && !listening {
                let alt = hud.controls.kbm_fallback_hint(action);
                if !alt.is_empty() {
                    b.txt(
                        badge_x - 14.0,
                        r.y + 12.0,
                        TEXT_MUTED,
                        alt,
                        S10 | ALIGN_RIGHT,
                    );
                }
            }

            let (badge_bg, badge_bd, badge_txt_col, badge_label) = if listening {
                (
                    0x472C_09F0,
                    b.pulse_col(AMBER_ACCENT, false),
                    TEXT_WHITE,
                    if tab == 0 {
                        "PRESS ANY BUTTON..."
                    } else {
                        "PRESS KEY / MOUSE..."
                    },
                )
            } else {
                let lbl = if tab == 0 {
                    hud.controls.gamepad_label(action)
                } else {
                    hud.controls.kbm_label(action)
                };
                (
                    if active { 0x1030_52EC } else { 0x0718_2BE0 },
                    if active {
                        CYAN_ACCENT
                    } else {
                        ca(CYAN_ACCENT, 150)
                    },
                    if active { TEXT_WHITE } else { CYAN_ACCENT },
                    lbl,
                )
            };
            b.box_ui(
                badge_x,
                r.y + 4.0,
                badge_w,
                r.h - 8.0,
                badge_bg,
                badge_bd,
                BOX_CHIP,
            );
            b.txt(
                badge_x + badge_w * 0.5,
                r.y + 11.0,
                badge_txt_col,
                badge_label,
                S12 | ALIGN_CENTER,
            );
        }
    }

    draw_menu_button(
        b,
        layout.reset_btn,
        mode_str(
            hud,
            "RESET DEFAULTS",
            "[Y] RESET DEFAULTS",
            "[R] RESET DEFAULTS",
        ),
        BTN_AMBER,
        S12,
        hov == Some(ControlsHit::ResetDefaults.as_u8()),
    );
    draw_menu_button(
        b,
        layout.back_btn,
        mode_str(hud, "BACK", "[B] BACK", "[ESC] BACK"),
        BTN_PRIMARY,
        S12,
        hov == Some(ControlsHit::Back.as_u8()),
    );

    let hint = if touch_only {
        if hud.controls_listening.is_some() {
            "PRESS CONTROLLER BUTTON TO BIND"
        } else if tab == 2 {
            "TAP - / + TO ADJUST // AUTO-SAVED"
        } else {
            "TAP ACTION TO REBIND // AUTO-SWAPS"
        }
    } else if hud.controls_listening.is_some() {
        "PRESS INPUT TO BIND // [ESC] CANCEL"
    } else if tab == 2 {
        "[LEFT/RIGHT] ADJUST // AUTO-SAVED"
    } else if hud.using_gamepad {
        "CLICK OR [A] TO REBIND // AUTO-SWAPS"
    } else {
        "CLICK OR [ENTER] TO REBIND // AUTO-SWAPS"
    };
    b.txt(
        (layout.reset_btn.x + layout.reset_btn.w + layout.back_btn.x) * 0.5,
        layout.reset_btn.y + 14.0,
        if hud.controls_listening.is_some() {
            AMBER_ACCENT
        } else {
            TEXT_MUTED
        },
        hint,
        S10 | ALIGN_CENTER,
    );
}

/// Shared live human player roster panel rendered in Online Pause & Intermission (PRD 048 & 053).
#[inline(never)]
fn draw_mp_roster_panel(
    b: &mut HudBuilder<'_>,
    rp: menu_layout::UiRect,
    hud: &HudState,
    max_rows: usize,
) {
    b.box_rect(rp, 0x050E_1CE0, ca(CYAN_ACCENT, 130), BOX_PANEL);
    let dom_cnt = hud.mp_roster.iter().filter(|r| r.faction == 1).count();
    let van_cnt = hud.mp_roster.len() - dom_cnt;

    b.buf.clear();
    b.buf.push_str("LIVE TEAM ROSTER (");
    b.buf.push_int(hud.mp_roster.len().max(1) as f32);
    b.buf.push(b')');
    b.flush(rp.x + 12.0, rp.y + 10.0, CYAN_ACCENT, S12);

    b.buf.clear();
    b.buf.push_str("VAN ");
    b.buf.push_int(van_cnt as f32);
    b.buf.push_str(" // DOM ");
    b.buf.push_int(dom_cnt as f32);
    b.flush(
        rp.x + rp.w - 12.0,
        rp.y + 12.0,
        TEXT_MUTED,
        S10 | ALIGN_RIGHT,
    );

    let (side_x, kd_x, ping_x, hy) = (
        rp.x + rp.w - 196.0,
        rp.x + rp.w - 76.0,
        rp.x + rp.w - 14.0,
        rp.y + 32.0,
    );
    b.t1(rp.x + 12.0, hy, TEXT_MUTED, "CALLSIGN");
    b.t1(side_x, hy, TEXT_MUTED, "SIDE");
    b.txt(kd_x, hy, TEXT_MUTED, "K/D", S10 | ALIGN_RIGHT);
    b.txt(ping_x, hy, TEXT_MUTED, "PING", S10 | ALIGN_RIGHT);
    b.rect(
        rp.x + 10.0,
        hy + 13.0,
        rp.w - 20.0,
        1.0,
        ca(GLASS_BORDER, 110),
        0.0,
    );

    for (i, row) in hud.mp_roster.iter().take(max_rows).enumerate() {
        let ry = rp.y + 52.0 + (i as f32) * 23.0;
        let bg = if row.is_local {
            0x0E30_4AD8
        } else if i % 2 == 0 {
            0x0816_2899
        } else {
            0x050E_1B66
        };
        b.rect(rp.x + 8.0, ry - 3.0, rp.w - 16.0, 20.0, bg, 2.0);

        b.buf.clear();
        b.buf.push_fixed_ascii(&row.callsign);
        if b.buf.len == 0 {
            b.buf.push_str("PILOT");
        }
        b.flush(
            rp.x + 12.0,
            ry + 2.0,
            if row.is_local {
                CYAN_ACCENT
            } else {
                TEXT_WHITE
            },
            S11,
        );

        let (side_lbl, side_col) = if row.faction == 1 {
            ("DOMINION", DOMINION_LABEL)
        } else {
            ("VANGUARD", VANGUARD_LABEL)
        };
        b.txt(side_x, ry + 2.0, side_col, side_lbl, S11);

        b.buf.clear();
        b.buf.push_int(row.kills as f32);
        b.buf.push(b'/');
        b.buf.push_int(row.deaths as f32);
        b.flush(kd_x, ry + 2.0, TEXT_WHITE, S11 | ALIGN_RIGHT);

        b.buf.clear();
        b.buf.push_int(row.ping_ms as f32);
        b.buf.push_str("MS");
        b.flush(ping_x, ry + 2.0, GREEN_ACCENT, S11 | ALIGN_RIGHT);
    }
}

/// Online Pause Menu with Room Code, `[F] SWITCH SIDE`, map-lock status, `[L] LEAVE MATCH`,
/// and live human Player Roster (PRD 048 & PRD 053).
#[inline(never)]
fn draw_online_pause_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    use menu_layout::OnlinePauseButton as Btn;
    let layout = menu_layout::OnlinePauseLayout::from_logical(b.vw, b.vh, b.s);
    let card = layout.card;
    draw_modal_frame(b, card, 145, CYAN_ACCENT, 24.0, 62.0, card.h - 38.0);
    b.txt(card.x + 24.0, card.y + 20.0, TEXT_WHITE, "PAUSED", S20);

    b.buf.clear();
    b.buf.push_str("ROOM CODE: ");
    b.buf.push_room_code(&hud.mp_room_code);
    b.buf.push_str("  //  ONLINE ");
    b.buf.push_int(hud.mp_ping_ms as f32);
    b.buf.push_str(" MS");
    b.text_box(
        card.x + card.w - 24.0,
        card.y + 20.0,
        28.0,
        20.0,
        0x082A_22E6,
        GREEN_ACCENT,
        GREEN_ACCENT,
        tb_meta(BOX_PANEL, ALIGN_RIGHT, 10),
    );

    let hov = hud.hovered_menu_btn;
    let target_is_dom = hud.player_faction != Faction::Dominion;
    draw_menu_button(
        b,
        layout.resume_btn,
        mode_str(hud, "RESUME", "[ESC / P] RESUME", "[ESC / P] RESUME"),
        BTN_PRIMARY,
        S13,
        hov == Some(Btn::Resume as u8),
    );
    draw_faction_button(
        b,
        layout.switch_side_btn,
        target_is_dom,
        switch_side_label(hud, target_is_dom, false),
        S12,
        hov == Some(Btn::SwitchSide as u8),
    );
    draw_menu_button(
        b,
        layout.controls_btn,
        mode_str(hud, "CONTROLS", "[VIEW] CONTROLS", "[K] CONTROLS"),
        BTN_CTRL,
        S13,
        hov == Some(Btn::Controls as u8),
    );
    draw_menu_button(
        b,
        layout.haptics_btn,
        match (hud.is_touch_only(), hud.haptics_enabled) {
            (true, true) => "HAPTICS: ON",
            (true, false) => "HAPTICS: OFF",
            (false, true) => "[H] HAPTICS: ON",
            (false, false) => "[H] HAPTICS: OFF",
        },
        if hud.haptics_enabled {
            BTN_GREEN
        } else {
            BTN_MUTED
        },
        S13,
        hov == Some(Btn::Haptics as u8),
    );
    draw_menu_button(
        b,
        layout.leave_btn,
        mode_str(hud, "LEAVE MATCH", "[L] LEAVE MATCH", "[L] LEAVE MATCH"),
        BTN_DANGER,
        S13,
        hov == Some(Btn::LeaveMatch as u8),
    );

    let note = layout.map_lock_note;
    let (n_bg, n_bd) = if hud.mp_notice_active {
        if hud.mp_notice_is_error {
            (0x2D16_0EE0, AMBER_ACCENT)
        } else {
            (0x0826_1EE0, GREEN_ACCENT)
        }
    } else {
        (0x1614_0BE0, ca(AMBER_ACCENT, 155))
    };
    b.box_rect(note, n_bg, n_bd, BOX_CHIP);
    if hud.mp_notice_active {
        b.buf.clear();
        b.buf.push_fixed_ascii(&hud.mp_notice_text);
        b.flush(
            note.x + 12.0,
            note.y + 12.0,
            if hud.mp_notice_is_error {
                AMBER_ACCENT
            } else {
                GREEN_ACCENT
            },
            S10,
        );
        b.t1(
            note.x + 12.0,
            note.y + 30.0,
            TEXT_MUTED,
            "MAP LOCKED IN MATCH",
        );
        b.t1(
            note.x + 12.0,
            note.y + 46.0,
            CYAN_ACCENT,
            "CHANGE MAP BETWEEN ROUNDS",
        );
    } else {
        b.txt(
            note.x + 12.0,
            note.y + 11.0,
            AMBER_ACCENT,
            "MAP LOCKED IN MATCH",
            S11,
        );
        b.t1(
            note.x + 12.0,
            note.y + 30.0,
            TEXT_MUTED,
            "CHANGE MAP BETWEEN ROUNDS",
        );
        b.t1(
            note.x + 12.0,
            note.y + 46.0,
            CYAN_ACCENT,
            "SIDE SWITCHING ALWAYS OPEN",
        );
    }

    draw_mp_roster_panel(b, layout.roster_panel, hud, 9);

    if !hud.is_touch_only() {
        b.txt(
            card.x + card.w * 0.5,
            card.y + card.h - 24.0,
            TEXT_MUTED,
            "[ESC/P] RESUME   [F] SWITCH SIDE   [K] CONTROLS   [H] HAPTICS   [L] LEAVE",
            S10 | ALIGN_CENTER,
        );
    }
}

/// Interactive Google Cloud Run Online Multiplayer Lobby (`GamePhase::Lobby`, PRD 048).
#[inline(never)]
pub(super) fn draw_lobby_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    use menu_layout::LobbyButton as Btn;
    const BIOME_SHORT: [&str; 5] = ["CANYON", "CRYO", "VOLCANIC", "HIGHLAND", "DUSK"];
    const MODE_SHORT: [&str; 3] = ["OUTDOOR", "MIXED", "INDOOR"];

    let layout = menu_layout::LobbyLayout::from_logical(b.vw, b.vh, b.s);
    let m = layout.modal;
    let l = &hud.lobby;

    draw_modal_frame(b, m, 150, CYAN_ACCENT, 20.0, 50.0, m.h - 40.0);
    b.txt(
        m.x + 20.0,
        m.y + 16.0,
        TEXT_WHITE,
        "ONLINE MULTIPLAYER LOBBY",
        S18,
    );

    b.buf.clear();
    let (h_bg, h_bd, h_col) = if l.server_online {
        b.buf.push_str("GOOGLE CLOUD // ONLINE // ");
        b.buf.push_int(l.server_rtt_ms as f32);
        b.buf.push_str(" MS");
        (0x092C_22E6, GREEN_ACCENT, GREEN_ACCENT)
    } else if l.server_checking {
        b.buf.push_str("GOOGLE CLOUD // CONNECTING...");
        (0x2B21_0DE6, AMBER_ACCENT, AMBER_ACCENT)
    } else {
        b.buf.push_str("GOOGLE CLOUD // OFFLINE");
        (0x360E_12E6, RED_ACCENT, DOMINION_LABEL)
    };
    b.text_box(
        m.x + m.w - 20.0,
        m.y + 14.0,
        26.0,
        18.0,
        h_bg,
        h_bd,
        h_col,
        tb_meta(BOX_PANEL, ALIGN_RIGHT, 9),
    );

    let touch_only = hud.is_touch_only();
    let side_lbl = match (touch_only, l.faction_pref) {
        (true, 0) => "SIDE: VANGUARD",
        (true, 1) => "SIDE: DOMINION",
        (true, _) => "SIDE: AUTO",
        (false, 0) => "[F] SIDE: VANGUARD",
        (false, 1) => "[F] SIDE: DOMINION",
        (false, _) => "[F] SIDE: AUTO",
    };
    let side_theme = match l.faction_pref {
        0 => BtnTheme(0x0B24_42E6, 0x143D_6BF2, VANGUARD_BLUE, VANGUARD_LABEL),
        1 => BtnTheme(0x360C_0EE6, 0x5216_1AF2, DOMINION_RED, DOMINION_LABEL),
        _ => BtnTheme(0x0B20_32E6, 0x1436_52F2, CYAN_ACCENT, CYAN_ACCENT),
    };
    draw_menu_button(
        b,
        layout.faction_btn,
        side_lbl,
        side_theme,
        S11,
        l.hovered_btn == Some(Btn::Faction as u8),
    );

    b.buf.clear();
    b.buf.push_str("CALLSIGN: ");
    b.buf.push_fixed_ascii(&l.callsign);
    b.buf.push_str("  //  HOST: ");
    b.buf.push_str(hud.biome_label);
    b.buf.push_str(" / ");
    b.buf.push_str(hud.density_label);
    b.buf.push_str(" / ");
    b.buf.push_str(hud.map_size_label);
    b.flush(m.x + 286.0, m.y + 68.0, TEXT_MUTED, S11);

    draw_menu_button(
        b,
        layout.quick_play_btn,
        if touch_only {
            "QUICK PLAY"
        } else {
            "[1] QUICK PLAY"
        },
        BtnTheme(0x0C34_56E8, 0x1652_84F5, CYAN_ACCENT, TEXT_WHITE),
        S15,
        l.hovered_btn == Some(Btn::QuickPlay as u8),
    );
    draw_menu_button(
        b,
        layout.host_room_btn,
        if touch_only {
            "HOST ROOM"
        } else {
            "[2] HOST ROOM"
        },
        BtnTheme(0x2D22_0CE8, 0x4835_12F5, AMBER_ACCENT, AMBER_ACCENT),
        S15,
        l.hovered_btn == Some(Btn::HostRoom as u8),
    );

    let cr = layout.code_input_rect;
    b.txt(
        cr.x,
        cr.y - 18.0,
        if l.code_focused {
            CYAN_ACCENT
        } else {
            TEXT_MUTED
        },
        match (touch_only, l.code_focused) {
            (true, true) => "TYPE ROOM CODE",
            (true, false) => "JOIN BY ROOM CODE",
            (false, true) => "[3] TYPE ROOM CODE + [ENTER]",
            (false, false) => "[3] JOIN BY ROOM CODE",
        },
        S11,
    );
    let code_bd = if l.code_focused {
        b.pulse_col(CYAN_ACCENT, false)
    } else if l.hovered_btn == Some(Btn::CodeInput as u8) {
        CYAN_ACCENT
    } else {
        GLASS_BORDER
    };
    b.box_rect(cr, 0x030B_18F0, code_bd, BOX_PANEL);
    b.buf.clear();
    let clen = (l.code_len as usize).min(l.code_input.len());
    if clen > 0 {
        b.buf.push_fixed_ascii(&l.code_input[..clen]);
    }
    if l.code_focused && b.pulse >= 0.5 {
        b.buf.push(b'_');
    } else if clen == 0 && !l.code_focused {
        b.buf.push_str("CODE...");
    }
    b.flush(
        cr.x + 12.0,
        cr.y + 12.0,
        if clen > 0 || l.code_focused {
            TEXT_WHITE
        } else {
            TEXT_MUTED
        },
        S15,
    );
    draw_menu_button(
        b,
        layout.join_code_btn,
        "JOIN",
        BtnTheme(0x0D30_26E8, 0x164E_3DF4, GREEN_ACCENT, GREEN_ACCENT),
        S13,
        l.hovered_btn == Some(Btn::JoinCode as u8),
    );

    b.t1(
        cr.x,
        cr.y + 48.0,
        TEXT_MUTED,
        "REGION: GCP US-EAST1 // 20 HZ",
    );
    b.t1(
        cr.x,
        cr.y + 64.0,
        TEXT_MUTED,
        if touch_only {
            "TAP ANY ROOM ROW TO JOIN LIVE"
        } else {
            "CLICK ANY ROOM ROW TO JOIN LIVE"
        },
    );

    draw_menu_button(
        b,
        layout.back_btn,
        if touch_only {
            "BACK TO SOLO"
        } else {
            "[ESC] BACK TO SOLO"
        },
        BtnTheme(0x101A_2BE4, 0x1B2D_4AF2, GLASS_BORDER, VANGUARD_LABEL),
        S12,
        l.hovered_btn == Some(Btn::Back as u8),
    );

    let bp = layout.browser_panel;
    b.box_rect(bp, 0x050E_1CE0, ca(CYAN_ACCENT, 130), BOX_PANEL);
    b.buf.clear();
    b.buf.push_str("LIVE ROOM BROWSER (");
    b.buf.push_int(l.rooms.len() as f32);
    b.buf.push(b')');
    b.flush(bp.x + 12.0, bp.y + 11.0, CYAN_ACCENT, S12);

    draw_menu_button(
        b,
        layout.refresh_btn,
        if touch_only { "REFRESH" } else { "[R] REFRESH" },
        BtnTheme(0x0B24_3AE6, 0x1540_62F2, CYAN_ACCENT, TEXT_WHITE),
        S10,
        l.hovered_btn == Some(Btn::Refresh as u8),
    );

    let ch_y = bp.y + 38.0;
    b.t1(bp.x + 18.0, ch_y, TEXT_MUTED, "CODE");
    b.t1(bp.x + 92.0, ch_y, TEXT_MUTED, "BIOME");
    b.t1(bp.x + 218.0, ch_y, TEXT_MUTED, "MODE");
    b.t1(bp.x + 318.0, ch_y, TEXT_MUTED, "PLAYERS");
    b.txt(
        bp.x + bp.w - 18.0,
        ch_y,
        TEXT_MUTED,
        "TICKETS",
        S10 | ALIGN_RIGHT,
    );
    b.rect(
        bp.x + 10.0,
        ch_y + 12.0,
        bp.w - 20.0,
        1.0,
        ca(GLASS_BORDER, 110),
        0.0,
    );

    if l.rooms.is_empty() {
        b.txt(
            bp.x + bp.w * 0.5,
            bp.y + bp.h * 0.5 - 6.0,
            TEXT_MUTED,
            if touch_only {
                "NO ACTIVE ROOMS -- TAP QUICK PLAY OR HOST ROOM"
            } else {
                "NO ACTIVE ROOMS -- PRESS [1] QUICK PLAY OR [2] HOST ROOM"
            },
            S11 | ALIGN_CENTER,
        );
    } else {
        for (i, room) in l.rooms.iter().take(8).enumerate() {
            let rr = layout.room_rows[i];
            let is_hov = l.hovered_room == Some(i);
            let bg = if is_hov {
                0x1338_5CE8
            } else if i % 2 == 0 {
                0x0816_28A8
            } else {
                0x050E_1C88
            };
            b.rect_ui(rr, bg, 2.5);
            b.rbox_rect(
                rr,
                if is_hov {
                    CYAN_ACCENT
                } else {
                    ca(GLASS_BORDER, 90)
                },
                2.5,
                if is_hov { 1.4 } else { 0.8 },
            );

            let ty = rr.y + 9.0;
            b.buf.clear();
            b.buf.push_fixed_ascii(&room.code);
            b.flush(rr.x + 8.0, ty, CYAN_ACCENT, S12);

            b.txt(
                rr.x + 82.0,
                ty,
                TEXT_WHITE,
                BIOME_SHORT[(room.biome as usize).min(4)],
                S11,
            );
            b.txt(
                rr.x + 208.0,
                ty,
                TEXT_MUTED,
                MODE_SHORT[(room.density as usize).min(2)],
                S11,
            );

            b.buf.clear();
            b.buf.push_int(room.players as f32);
            b.buf.push(b'/');
            b.buf.push_int(room.max_players.max(1) as f32);
            b.flush(rr.x + 308.0, ty, GREEN_ACCENT, S11);

            b.buf.clear();
            b.buf.push_int(room.vanguard_tickets as f32);
            b.buf.push(b'-');
            b.buf.push_int(room.dominion_tickets as f32);
            b.flush(rr.x + rr.w - 8.0, ty, AMBER_ACCENT, S11 | ALIGN_RIGHT);
        }
    }

    let st_col = if l.is_error {
        RED_ACCENT
    } else if l.connecting {
        AMBER_ACCENT
    } else if l.server_online {
        GREEN_ACCENT
    } else {
        TEXT_MUTED
    };
    b.buf.clear();
    b.buf.push_fixed_ascii(&l.status_text);
    if b.buf.len == 0 {
        b.buf.push_str("READY");
    }
    b.flush(m.x + 20.0, m.y + m.h - 26.0, st_col, S11);
    if !touch_only {
        b.txt(
            m.x + m.w - 20.0,
            m.y + m.h - 26.0,
            TEXT_MUTED,
            "[1] QUICK  [2] HOST  [3] CODE  [R] REFRESH  [F] SIDE  [ESC] BACK",
            S10 | ALIGN_RIGHT,
        );
    }
}

#[inline(never)]
fn draw_death_attribution_card(
    b: &mut HudBuilder<'_>,
    kc: respawn_layout::UiRect,
    di: &DeathAttribution,
) {
    let (bg, accent, label_col) = match di.killer_faction {
        Faction::Dominion => (0x2B09_0CE8, DOMINION_RED, DOMINION_LABEL),
        Faction::Vanguard => (0x081F_38E8, CYAN_ACCENT, VANGUARD_LABEL),
        Faction::Neutral => (0x291B_06E8, AMBER_ACCENT, AMBER_ACCENT),
    };

    b.box_rect(kc, bg, accent, BOX_PANEL);
    b.rect(kc.x + 2.0, kc.y + 3.0, 4.5, kc.h - 6.0, accent, 1.0);
    b.rect(
        kc.x + kc.w - 5.0,
        kc.y + 6.0,
        2.0,
        kc.h - 12.0,
        ca(accent, 145),
        1.0,
    );

    let (em_x, em_y) = (kc.x + 21.0, kc.y + kc.h * 0.5);
    b.diamond(em_x, em_y, 8.0, accent, 0.72, false);
    b.diamond(
        em_x,
        em_y,
        3.5,
        if di.headshot {
            b.pulse_col(AMBER_ACCENT, false)
        } else {
            TEXT_WHITE
        },
        0.0,
        false,
    );

    let mut badge_right = kc.x + kc.w - 14.0;
    let pill_y = kc.y + (kc.h - 22.0) * 0.5;
    if di.headshot {
        let bd = b.pulse_col(AMBER_ACCENT, false);
        badge_right -= b.chip_str(
            badge_right,
            pill_y,
            22.0,
            14.0,
            0x440D_0BEB,
            bd,
            AMBER_ACCENT,
            tb_meta(BOX_CHIP, ALIGN_RIGHT, 8),
            "[HEADSHOT]",
        ) + 8.0;
    }
    if di.is_human_player {
        badge_right -= b.chip_str(
            badge_right,
            pill_y,
            22.0,
            14.0,
            0x0C24_3EEB,
            CYAN_ACCENT,
            ELITE_GOLD,
            tb_meta(BOX_CHIP, ALIGN_RIGHT, 8),
            "[PLAYER]",
        ) + 8.0;
    }

    let text_x = kc.x + 38.0;
    let killer_bytes = if di.killer_len > 0 {
        di.killer_bytes()
    } else {
        b"UNKNOWN"
    };
    let avail_w = (badge_right - text_x - 10.0).max(120.0);
    let (head_sa, head_scale, head_y) = if b.measure_n(14 + killer_bytes.len(), 1.5) <= avail_w {
        (S15, 1.5, kc.y + 7.0)
    } else {
        (S13, 1.375, kc.y + 9.0)
    };
    b.txt(text_x, head_y, label_col, "ELIMINATED BY ", head_sa);
    let snapped = snap_text_scale(head_scale * b.s) / b.s;
    b.buf.clear();
    b.buf.push_bytes(killer_bytes);
    b.flush(
        text_x + 14.0 * GLYPH_ADVANCE * snapped,
        head_y,
        TEXT_WHITE,
        head_sa,
    );

    let cause_bytes = if di.cause_len > 0 {
        di.cause_bytes()
    } else {
        b"COMBAT DAMAGE"
    };
    let prefix = if di.killer_faction == Faction::Neutral {
        "CAUSE // "
    } else {
        "WEAPON // "
    };
    let sub_snapped = snap_text_scale(b.s) / b.s;
    let sub_y = kc.y + 30.0;
    b.t1(text_x, sub_y, TEXT_MUTED, prefix);
    b.buf.clear();
    b.buf.push_bytes(cause_bytes);
    b.flush(
        text_x + (prefix.len() as f32) * GLYPH_ADVANCE * sub_snapped,
        sub_y,
        label_col,
        S10,
    );
}

#[inline(never)]
pub(super) fn draw_respawn_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    let layout =
        respawn_layout::RespawnLayout::from_logical_for(b.vw, b.vh, b.s, hud.death_info.active);
    let m = layout.modal;

    draw_modal_frame(b, m, 116, CYAN_ACCENT, 16.0, 0.0, 0.0);
    b.rect(m.x + 16.0, m.y + 2.0, m.w - 32.0, 2.0, CYAN_ACCENT, 1.0);
    b.txt(m.x + 18.0, m.y + 12.0, TEXT_WHITE, "REDEPLOYMENT", S20);

    if hud.mp_online {
        b.buf.clear();
        let col = if hud.mp_notice_active {
            b.buf.push_fixed_ascii(&hud.mp_notice_text);
            if hud.mp_notice_is_error {
                AMBER_ACCENT
            } else {
                GREEN_ACCENT
            }
        } else {
            b.buf.push_str("ROOM ");
            b.buf.push_room_code(&hud.mp_room_code);
            b.buf.push_str(" // SIDE: ");
            b.buf.push_str(hud.player_faction.name());
            faction_label_col(hud.player_faction)
        };
        b.flush(m.x + 178.0, m.y + 17.0, col, S10);
        let target_is_dom = hud.player_faction != Faction::Dominion;
        draw_faction_button(
            b,
            layout.switch_side_btn,
            target_is_dom,
            switch_side_label(hud, target_is_dom, false),
            S11,
            hud.hovered_menu_btn == Some(1),
        );
    } else {
        b.buf.clear();
        b.buf.push_str("SECTOR ");
        b.buf.push_str(hud.sector_code);
        b.buf.push(b'-');
        b.buf.push_int(hud.sector_num as f32);
        b.buf.push_sep(hud.archetype_label);
        b.flush(m.x + m.w - 18.0, m.y + 17.0, CYAN_ACCENT, S10 | ALIGN_RIGHT);
    }
    b.line(
        m.x + 16.0,
        m.y + 42.0,
        m.x + m.w - 16.0,
        m.y + 42.0,
        1.0,
        ca(CYAN_ACCENT, 85),
    );

    if let Some(kc) = layout.killer_card {
        draw_death_attribution_card(b, kc, &hud.death_info);
    }

    let (mp, mc) = (layout.map_panel, layout.map_canvas);
    b.box_rect(mp, GLASS_BG, ca(CYAN_ACCENT, 145), BOX_CHIP);
    b.t1(mp.x + 10.0, mp.y + 8.0, CYAN_ACCENT, "TACTICAL MAP");
    b.txt(
        mp.x + mp.w - 10.0,
        mp.y + 8.0,
        TEXT_MUTED,
        hud.biome_label,
        S10 | ALIGN_RIGHT,
    );
    draw_tactical_map_contents(b, hud, mc, true, false);

    let ob = layout.orbital_badge;
    let orb_sel = hud.selected_spawn_cp == ORBITAL_SPAWN_ID;
    let orb_hov = hud.hovered_spawn_id == Some(ORBITAL_SPAWN_ID);
    let my_ship_name = crate::world::flagship_name(hud.player_faction);
    let is_dom = hud.player_faction == Faction::Dominion;
    let my_fcol = faction_col(hud.player_faction);
    let my_lcol = faction_label_col(hud.player_faction);
    let my_accent = if is_dom { DOMINION_LABEL } else { CYAN_ACCENT };
    if hud.orbital_spawn_available {
        let (ob_bg, ob_bd, ob_style) = if orb_sel {
            (
                if is_dom { 0x4A14_1AEB } else { 0x1642_74EB },
                b.pulse_col(my_accent, false),
                BOX_PANEL,
            )
        } else if orb_hov {
            (
                if is_dom { 0x3610_14EB } else { 0x102E_54EB },
                TEXT_WHITE,
                BOX_CHIP,
            )
        } else {
            (
                if is_dom { 0x2409_0CE0 } else { 0x0817_2CE0 },
                my_fcol,
                BOX_CHIP,
            )
        };
        b.box_rect(ob, ob_bg, ob_bd, ob_style);
        b.chevron(ob.x + 12.0, ob.y + 14.0, 0.0, -1.0, 6.0, 1.8, my_accent);
        b.t1(
            ob.x + 22.0,
            ob.y + 6.5,
            if orb_sel { TEXT_WHITE } else { my_lcol },
            my_ship_name,
        );
        b.t1(
            ob.x + 22.0,
            ob.y + 19.5,
            if orb_sel { GREEN_ACCENT } else { my_accent },
            if orb_sel {
                "[ORBIT] ACTIVE"
            } else {
                "[ORBIT] HANGAR"
            },
        );
    } else {
        b.box_rect(ob, GLASS_DARK, ca(DOMINION_RED, 110), BOX_CHIP);
        b.t1(ob.x + 12.0, ob.y + 6.5, TEXT_MUTED, my_ship_name);
        b.t1(ob.x + 12.0, ob.y + 19.5, DOMINION_RED, "[ORBIT LOST]");
    }

    b.buf.clear();
    if !hud.is_touch_only() && !hud.using_gamepad && !hud.mp_online && hud.is_indoor_base {
        b.buf.push_str("FLOORPLAN  ");
    }
    b.buf.push_str(if is_dom {
        "RED:SPAWN  BLUE:FOE  "
    } else {
        "BLUE:SPAWN  RED:FOE  "
    });
    b.buf.push_str(if hud.is_touch_only() {
        "TAP ZONE TO SELECT"
    } else if hud.using_gamepad {
        "[DPAD/LS] ZONE  [LB/RB] CLASS"
    } else if hud.mp_online {
        "CLICK/ARROWS  [F] SWITCH SIDE"
    } else if hud.is_indoor_base {
        "CLICK / A-I / ARROWS"
    } else {
        "^:PAD  CLICK / A-I / ARROWS"
    });
    b.flush(
        mp.x + mp.w * 0.5,
        mp.y + mp.h - 17.5,
        TEXT_MUTED,
        S10 | ALIGN_CENTER,
    );

    let zi = layout.zone_info;
    let is_orbital_sel = orb_sel && hud.orbital_spawn_available;
    let sel_cp = hud.command_posts.get(hud.selected_spawn_cp);
    let (badge_txt, badge_col, zone_name) = if is_orbital_sel {
        if is_dom {
            ("ORBITAL HANGAR", my_accent, "IDS SOVEREIGN HANGAR")
        } else {
            ("ORBITAL HANGAR", CYAN_ACCENT, "VCS RESOLUTE HANGAR")
        }
    } else if let Some(cp) = sel_cp {
        if cp.contested {
            ("CONTESTED", AMBER_ACCENT, cp.name)
        } else {
            ("READY", GREEN_ACCENT, cp.name)
        }
    } else if is_dom {
        ("READY", GREEN_ACCENT, "DOMINION FORWARD BASE")
    } else {
        ("READY", GREEN_ACCENT, "VANGUARD FORWARD BASE")
    };
    b.box_rect(zi, GLASS_BG, badge_col, BOX_PANEL);
    b.t1(zi.x + 10.0, zi.y + 9.0, TEXT_MUTED, "DEPLOY ZONE");
    b.chip_str(
        zi.x + zi.w - 10.0,
        zi.y + 6.0,
        14.0,
        12.0,
        GLASS_DARK,
        badge_col,
        badge_col,
        tb_meta(BOX_CHIP, ALIGN_RIGHT, 8),
        badge_txt,
    );
    b.txt(zi.x + 10.0, zi.y + 27.0, TEXT_WHITE, zone_name, S12);
    if is_orbital_sel {
        b.t1(
            zi.x + 10.0,
            zi.y + 48.0,
            CYAN_ACCENT,
            "HANGAR DECK // STARFIGHTER READY",
        );
    } else {
        b.fmt_txt(
            zi.x + 10.0,
            zi.y + 48.0,
            VANGUARD_LABEL,
            S10,
            mode_str(
                hud,
                "CP ~s // TAP MAP NODE TO SELECT",
                "CP ~s // [DPAD] SELECT ZONE",
                "CP ~s // CLICK MAP NODE OR A-I",
            ),
            &[],
            CP_LABELS[hud.selected_spawn_cp.min(8)],
        );
    }

    b.t1(
        zi.x + 2.0,
        zi.y + zi.h + 7.0,
        TEXT_MUTED,
        mode_str(
            hud,
            "INFANTRY CLASS",
            "INFANTRY CLASS [LB/RB]",
            "INFANTRY CLASS [1-6]",
        ),
    );
    b.num1(
        zi.x + zi.w - 2.0,
        zi.y + zi.h + 7.0,
        CYAN_ACCENT,
        S10 | ALIGN_RIGHT,
        "PTS ~00",
        hud.player_score as f32,
    );

    let fprof = crate::world::FactionProfile::for_faction(hud.player_faction);
    for (i, &card) in layout.class_cards.iter().enumerate() {
        let cls = crate::sim::shields::class_for_slot(hud.player_faction, i);
        let thresh = cls.unlock_threshold();
        let is_bonus = thresh > 0;
        let unlocked = class_unlocked(hud, cls);
        let active = cls == hud.player_class && unlocked;
        let cls_tier = AwardTier::from_mastery(hud.class_mastery[cls.slot_index()]);
        let accent_bd = if is_bonus { ELITE_GOLD } else { CYAN_ACCENT };
        let (bg, bd, style, tc) = if !unlocked {
            (
                GLASS_DARK,
                ca(GLASS_BORDER, 92),
                BOX_CHIP,
                ca(TEXT_MUTED, 145),
            )
        } else if active {
            (0x163A_66E6, accent_bd, BOX_PANEL, TEXT_WHITE)
        } else if is_bonus {
            (0x1222_38E0, ca(ELITE_GOLD, 195), BOX_CHIP, TEXT_WHITE)
        } else {
            (GLASS_DARK, GLASS_BORDER, BOX_CHIP, TEXT_MUTED)
        };
        b.box_rect(card, bg, bd, style);
        if active {
            b.rect(
                card.x + 2.0,
                card.y + 4.0,
                3.0,
                card.h - 8.0,
                accent_bd,
                1.0,
            );
        }
        let display_name = crate::sim::shields::class_display_name(hud.player_faction, cls);
        if hud.is_touch_only() {
            b.t1(card.x + 8.0, card.y + 7.0, tc, display_name);
        } else {
            b.fmt_txt(
                card.x + 8.0,
                card.y + 7.0,
                tc,
                S10,
                "[~00] ~s",
                &[(i + 1) as f32],
                display_name,
            );
        }
        b.t1(
            card.x + 8.0,
            card.y + 19.0,
            if !unlocked {
                ca(TEXT_MUTED, 130)
            } else if active {
                CYAN_ACCENT
            } else {
                TEXT_MUTED
            },
            crate::sim::shields::class_role_label(cls),
        );
        let (bar_x, bar_y, bar_w) = (card.x + 8.0, card.y + 58.0, card.w - 16.0);
        if !unlocked {
            b.num1(
                bar_x,
                card.y + 36.0,
                AMBER_ACCENT,
                S10,
                "LOCKED ~00 PTS",
                thresh as f32,
            );
            b.bar(
                bar_x,
                bar_y,
                bar_w,
                4.0,
                hud.player_score as f32 / (thresh.max(1) as f32),
                AMBER_ACCENT,
                0,
            );
        } else {
            if cls_tier != AwardTier::Mk1 {
                b.txt(
                    card.x + card.w - 8.0,
                    card.y + 19.0,
                    if cls_tier == AwardTier::Mk3 {
                        ELITE_GOLD
                    } else {
                        CYAN_ACCENT
                    },
                    cls_tier.badge(),
                    S10 | ALIGN_RIGHT,
                );
            } else if is_bonus {
                b.txt(
                    card.x + card.w - 8.0,
                    card.y + 19.0,
                    ELITE_GOLD,
                    "ELITE",
                    S10 | ALIGN_RIGHT,
                );
            }
            let (cls_hp, cls_sh) = (
                cls.max_health() * fprof.hp_mul,
                cls.max_shield() * fprof.shield_mul,
            );
            b.fmt_txt(
                bar_x,
                card.y + 32.0,
                GREEN_ACCENT,
                S10,
                "HP ~00  SHD ~00",
                &[cls_hp, cls_sh],
                "",
            );
            b.t1(
                bar_x,
                card.y + 44.0,
                if active { my_lcol } else { TEXT_MUTED },
                cls.secondary_name(),
            );
            let (hp_w, sh_w) = (
                bar_w * saturate(cls_hp / 230.0),
                bar_w * saturate(cls_sh / 230.0),
            );
            b.rect(bar_x, bar_y, bar_w, 4.0, TRACK_BG, 1.5);
            b.rect(bar_x, bar_y, hp_w, 4.0, GREEN_ACCENT, 1.5);
            b.rect(bar_x + hp_w + 1.0, bar_y, sh_w, 4.0, CYAN_ACCENT, 1.5);
        }
    }

    let ws = layout.weapon_strip;
    let sel_var = hud.class_weapon_variants[hud.player_class.slot_index()];
    let sel_tier = AwardTier::from_mastery(hud.class_mastery[hud.player_class.slot_index()]);
    let spec_a = crate::sim::weapons::weapon_spec(hud.player_class, WeaponVariant::PrimaryA);
    let spec_b = crate::sim::weapons::weapon_spec(hud.player_class, WeaponVariant::PrimaryB);
    b.t1(
        ws.x + 2.0,
        ws.y + 2.0,
        TEXT_MUTED,
        mode_str(hud, "PRIMARY WEAPON", "PRIMARY [Y]", "PRIMARY [R]"),
    );
    b.txt(
        ws.x + ws.w - 2.0,
        ws.y + 2.0,
        match sel_tier {
            AwardTier::Mk3 => ELITE_GOLD,
            AwardTier::Mk2 => CYAN_ACCENT,
            AwardTier::Mk1 => TEXT_MUTED,
        },
        sel_tier.badge(),
        S10 | ALIGN_RIGHT,
    );
    for (var, btn, spec) in [
        (WeaponVariant::PrimaryA, layout.weapon_btn_a, spec_a),
        (WeaponVariant::PrimaryB, layout.weapon_btn_b, spec_b),
    ] {
        let is_sel = sel_var == var;
        let bd = if is_sel {
            if sel_tier == AwardTier::Mk3 {
                ELITE_GOLD
            } else {
                CYAN_ACCENT
            }
        } else {
            GLASS_BORDER
        };
        b.box_rect(
            btn,
            if is_sel { 0x163A_66E6 } else { GLASS_DARK },
            bd,
            if is_sel { BOX_PANEL } else { BOX_CHIP },
        );
        b.tc1(
            btn.x + btn.w * 0.5,
            btn.y + 6.0,
            if is_sel { TEXT_WHITE } else { TEXT_MUTED },
            spec.short_name,
        );
    }

    let db = layout.deploy_btn;
    if hud.respawn_timer > 0.05 {
        b.box_rect(db, GLASS_DARK, AMBER_ACCENT, BOX_PANEL);
        b.num1(
            db.x + db.w * 0.5,
            db.y + 15.0,
            AMBER_ACCENT,
            S12 | ALIGN_CENTER,
            "REDEPLOY READY IN ~01S",
            hud.respawn_timer,
        );
        b.bar(
            db.x + 12.0,
            db.y + db.h - 10.0,
            db.w - 24.0,
            3.5,
            saturate(1.0 - hud.respawn_timer / 3.5),
            AMBER_ACCENT,
            0,
        );
    } else {
        let cta_col = b.pulse_col(CYAN_ACCENT, false);
        b.box_rect(db, 0x123C_6AE8, cta_col, BOX_PANEL);
        b.rbox_rect(db, cta_col, 3.0, 1.5);
        b.txt(
            db.x + db.w * 0.5,
            db.y + 20.5,
            TEXT_WHITE,
            mode_str(hud, "DEPLOY", "[A] DEPLOY", "[ENTER / CLICK] DEPLOY"),
            S13 | ALIGN_CENTER,
        );
    }
}

/// Online Between-Rounds Intermission Menu with live map/side customization, lock badge,
/// ready counter, and team roster (PRD 053).
#[inline(never)]
fn draw_online_intermission_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    use menu_layout::IntermissionButton as Btn;
    let layout = menu_layout::IntermissionLayout::from_logical(b.vw, b.vh, b.s);
    let m = layout.modal;
    let cfg = hud.mp_room_config;
    let is_victory = hud.game_phase == GamePhase::Victory;
    let accent = faction_col(if is_victory {
        hud.player_faction
    } else {
        hud.player_faction.enemy()
    });

    draw_modal_frame(b, m, 150, accent, 20.0, 72.0, m.h - 46.0);
    b.rect(m.x + 18.0, m.y + 2.0, m.w - 36.0, 2.0, accent, 1.0);

    b.txt(
        m.x + 22.0,
        m.y + 12.0,
        accent,
        if is_victory { "VICTORY" } else { "DEFEAT" },
        S20,
    );
    b.txt(
        m.x + 132.0,
        m.y + 17.0,
        CYAN_ACCENT,
        "// NEXT ROUND INTERMISSION",
        S12,
    );
    let stats = [
        hud.vanguard_tickets.max(0) as f32,
        hud.dominion_tickets.max(0) as f32,
        hud.player_kills as f32,
        hud.player_captures as f32,
        hud.player_subsystems_destroyed as f32,
    ];
    b.fmt_txt(
        m.x + 22.0,
        m.y + 45.0,
        TEXT_WHITE,
        S10,
        "VANGUARD ~00 - ~00 DOMINION  //  KILLS ~00  CAP ~00  SUB ~00",
        &stats,
        "",
    );

    let total_p = cfg.total_players.max(hud.mp_player_count).max(1);
    b.buf.clear();
    b.buf.push_str("NEXT ROUND IN ");
    b.buf.push_int(cfg.intermission_secs as f32);
    b.buf.push_str("S // READY ");
    b.buf.push_int(cfg.ready_count as f32);
    b.buf.push(b'/');
    b.buf.push_int(total_p as f32);
    b.text_box(
        m.x + m.w - 20.0,
        m.y + 12.0,
        24.0,
        16.0,
        0x0A24_42E6,
        CYAN_ACCENT,
        TEXT_WHITE,
        tb_meta(BOX_PANEL, ALIGN_RIGHT, 9),
    );

    let (lk_txt, lk_bg, lk_bd, lk_col) = if cfg.map_locked {
        (
            "MAP LOCKED // PLAYERS SPAWNED",
            0x2D1E_0AE6,
            AMBER_ACCENT,
            AMBER_ACCENT,
        )
    } else {
        ("MAP CONFIG: OPEN", 0x082C_20E6, GREEN_ACCENT, GREEN_ACCENT)
    };
    b.chip_str(
        m.x + m.w - 20.0,
        m.y + 42.0,
        20.0,
        14.0,
        lk_bg,
        lk_bd,
        lk_col,
        tb_meta(BOX_CHIP, ALIGN_RIGHT, 8),
        lk_txt,
    );

    let biome_lbl = BiomeId::ALL[(cfg.biome as usize).min(BiomeId::ALL.len() - 1)].label();
    let dens = BuildingDensity::ALL[(cfg.density as usize).min(BuildingDensity::ALL.len() - 1)];
    let is_indoor = dens.is_indoor();
    let terrain_lbl = if is_indoor {
        IndoorLayoutKind::ALL[(cfg.archetype as usize).min(IndoorLayoutKind::ALL.len() - 1)].label()
    } else {
        MapArchetype::ALL[(cfg.archetype as usize).min(MapArchetype::ALL.len() - 1)].label()
    };
    let size_lbl = MapSize::ALL[(cfg.map_size as usize).min(MapSize::ALL.len() - 1)].label();
    let weather_lbl =
        WeatherKind::ALL[(cfg.weather as usize).min(WeatherKind::ALL.len() - 1)].label();

    let sb = layout.summary_bar;
    b.box_rect(sb, 0x0715_28E8, ca(CYAN_ACCENT, 145), BOX_CHIP);
    b.buf.clear();
    b.buf.push_str(biome_lbl);
    b.buf.push_sep(terrain_lbl);
    b.buf.push_sep(dens.label());
    b.buf.push_sep(size_lbl);
    if !is_indoor {
        b.buf.push_sep(weather_lbl);
    }
    b.buf.push_str(" // SEED ");
    b.buf.push_int((cfg.seed % 1_000_000) as f32);
    b.flush(
        sb.x + sb.w * 0.5,
        sb.y + 10.5,
        CYAN_ACCENT,
        S11 | ALIGN_CENTER,
    );

    let lx = layout.map_grid.rect(menu_layout::MapConfigField::Mode).x;
    b.t1(lx, m.y + 125.0, CYAN_ACCENT, "NEXT ROUND MAP CONFIG");
    b.buf.clear();
    b.buf.push_str("ROOM ");
    b.buf.push_room_code(&hud.mp_room_code);
    b.flush(lx + 486.0, m.y + 125.0, TEXT_MUTED, S10 | ALIGN_RIGHT);

    let hov = hud.hovered_menu_btn;
    let cfg_view = MapConfigView {
        density_label: dens.label(),
        size_label: size_lbl,
        terrain_label: terrain_lbl,
        biome_label: biome_lbl,
        weather_label: weather_lbl,
        seed: cfg.seed as u64,
        is_indoor,
        locked: cfg.map_locked,
        touch: hud.is_touch_only(),
        gamepad: hud.using_gamepad,
        mp_keys: true,
    };
    draw_map_config_grid(b, &layout.map_grid, &cfg_view, Btn::hovered_map_field(hov));

    let target_is_dom = hud.player_faction != Faction::Dominion;
    draw_faction_button(
        b,
        layout.switch_side_btn,
        target_is_dom,
        switch_side_label(hud, target_is_dom, true),
        S12,
        hov == Some(Btn::SwitchSide as u8),
    );
    draw_menu_button(
        b,
        layout.ready_btn,
        match (hud.is_touch_only(), cfg.local_ready) {
            (true, true) => "READY // WAITING",
            (true, false) => "READY UP",
            (false, true) => "[ENTER] READY // WAITING",
            (false, false) => "[ENTER] READY UP",
        },
        if cfg.local_ready {
            BtnTheme(0x0E3A_2CE8, 0x165A_42F5, GREEN_ACCENT, GREEN_ACCENT)
        } else {
            BtnTheme(0x143D_6BE8, 0x1D58_96F5, CYAN_ACCENT, TEXT_WHITE)
        },
        S13,
        hov == Some(Btn::Ready as u8),
    );
    draw_menu_button(
        b,
        layout.leave_btn,
        mode_str(hud, "LEAVE MATCH", "[L] LEAVE MATCH", "[L] LEAVE MATCH"),
        BTN_DANGER,
        S12,
        hov == Some(Btn::LeaveMatch as u8),
    );

    draw_mp_roster_panel(b, layout.roster_panel, hud, 10);

    let nb = layout.notice_bar;
    let (nb_bg, nb_bd, nb_col) = if hud.mp_notice_active {
        if hud.mp_notice_is_error {
            (0x2D16_0EE0, AMBER_ACCENT, AMBER_ACCENT)
        } else {
            (0x0828_1EE0, GREEN_ACCENT, GREEN_ACCENT)
        }
    } else {
        (0x0713_22D8, ca(GLASS_BORDER, 110), TEXT_MUTED)
    };
    b.box_rect(nb, nb_bg, nb_bd, BOX_CHIP);
    if hud.mp_notice_active {
        b.buf.clear();
        b.buf.push_fixed_ascii(&hud.mp_notice_text);
        b.flush(nb.x + nb.w * 0.5, nb.y + 10.0, nb_col, S10 | ALIGN_CENTER);
    } else {
        b.txt(
            nb.x + nb.w * 0.5,
            nb.y + 10.0,
            nb_col,
            "ALL MAP & SIDE CHANGES SYNC LIVE TO EVERY PLAYER IN THE ROOM",
            S10 | ALIGN_CENTER,
        );
    }

    if !hud.is_touch_only() {
        b.txt(
            m.x + m.w * 0.5,
            m.y + m.h - 28.0,
            TEXT_MUTED,
            "[D] MODE  [S] SIZE  [M] MAP  [B] BIOME  [W] WEATHER  [N] SEED  [F] SIDE  [ENTER] READY  [L] LEAVE",
            S10 | ALIGN_CENTER,
        );
    }
}

pub(super) fn draw_endgame_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    if hud.mp_online {
        draw_online_intermission_overlay(b, hud);
        return;
    }
    if hud.campaign_hud.as_ref().is_some_and(|c| c.active) {
        super::campaign::draw_campaign_debrief_overlay(b, hud);
        return;
    }
    let layout = menu_layout::EndgameLayout::from_logical(b.vw, b.vh, b.s);
    const OPS: [Op; 4] = [
        op_rect(F_VW | F_VH, 0.0, 0.0, 0.0, 0.0, DARK_PILL, 140, 0.0),
        op_rect(F_VW, 0.0, 0.0, 0.0, 240.0, GLASS_DARK, 0, 0.0),
        op_rect(F_VW, 0.0, 0.0, 0.0, 3.0, 0, 0, 0.0),
        op_rect(F_VW, 0.0, 237.0, 0.0, 3.0, 0, 0, 0.0),
    ];
    let is_victory = hud.game_phase == GamePhase::Victory;
    let accent = faction_col(if is_victory {
        hud.player_faction
    } else {
        hud.player_faction.enemy()
    });
    let (title, sub) = match (is_victory, hud.player_faction) {
        (true, Faction::Dominion) => ("VICTORY", "IRON DOMINION SECURED THE ORBITAL FRONT"),
        (true, _) => ("VICTORY", "VANGUARD COALITION SECURED THE ORBITAL FRONT"),
        (false, Faction::Dominion) => ("DEFEAT", "VANGUARD COALITION OVERRAN THE SECTOR"),
        (false, _) => ("DEFEAT", "IRON DOMINION OVERRAN THE SECTOR"),
    };
    const END_ROWS: [(f32, u8, u32, &str, usize); 2] = [
        (94.0, S17, TEXT_WHITE, "VANGUARD ~00  -  ~00 DOMINION", 0),
        (
            126.0,
            S13,
            CYAN_ACCENT,
            "KILLS: ~00    CAPTURES: ~00    SUBSYSTEMS: ~00",
            2,
        ),
    ];
    let (cx, by) = (b.vw * 0.5, layout.banner.y);
    b.run_ops(0.0, by, accent, &OPS);

    b.txt(cx, by + 20.0, accent, title, S45 | ALIGN_CENTER);
    b.txt(cx, by + 62.0, TEXT_WHITE, sub, S15 | ALIGN_CENTER);
    let vals = [
        hud.vanguard_tickets.max(0) as f32,
        hud.dominion_tickets.max(0) as f32,
        hud.player_kills as f32,
        hud.player_captures as f32,
        hud.player_subsystems_destroyed as f32,
    ];
    for &(dy, sa, col, pat, off) in &END_ROWS {
        b.fmt_txt(
            cx,
            by + dy,
            col,
            sa | ALIGN_CENTER,
            pat,
            vals.get(off..).unwrap_or(&[]),
            "",
        );
    }

    let hov = hud.hovered_menu_btn;
    draw_menu_button(
        b,
        layout.rematch_btn,
        mode_str(hud, "REMATCH", "[A] REMATCH", "[ENTER / R] REMATCH"),
        BtnTheme(0x143D_6BE6, 0x1E5A_96F4, AMBER_ACCENT, AMBER_ACCENT),
        S13,
        hov == Some(menu_layout::EndgameButton::Rematch as u8),
    );
    draw_menu_button(
        b,
        layout.main_menu_btn,
        mode_str(hud, "MAIN MENU", "[B / Y] MAIN MENU", "[M / ESC] MAIN MENU"),
        BtnTheme(0x0C1C_30E4, 0x1735_57F4, CYAN_ACCENT, TEXT_WHITE),
        S13,
        hov == Some(menu_layout::EndgameButton::MainMenu as u8),
    );
}
