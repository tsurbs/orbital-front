//! Gameplay combat HUD: compass, conquest bar, altitude ribbon, world markers,
//! avionics/reticles/scope, target card, capture widget, alerts, status cluster, kill feed & telemetry.

use super::widgets::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, ALLY_CHEVRON, ALLY_TEAL, ALT_BANDS, AMBER_ACCENT,
    BOX_BRACKETS, BOX_CHIP, BOX_PANEL, CARDINALS, CP_LABELS, CYAN_ACCENT, DARK_PILL,
    DOMINION_LABEL, DOMINION_RED, ELITE_GOLD, GLASS_BG, GLASS_DARK, GREEN_ACCENT, HOSTILE_RED,
    HudBuilder, Op, RED_ACCENT, S10, S11, S12, S13, S18, S20, TEXT_MUTED, TEXT_WHITE, TRACK_BG,
    VANGUARD_BLUE, VANGUARD_LABEL, altitude_to_ribbon_t, ca, class_unlocked, dim_a, faction_col,
    faction_label_col, is_enemy, is_friendly, marksman_scope_alpha, mode_str, op_circ, op_line,
    op_panel, op_rect, push_touch_clean_alert, rate_col, regime_idx, scale_alpha, tb_meta, wrap_pi,
};
use crate::math::{PI, TAU, Vec3, clamp, lerp, saturate};
use crate::types::{
    ActiveCaptureHud, AlertSeverity, AwardTier, Faction, HudState, InfantryClass,
    OffscreenMarkerKind, SubsystemKind, TargetInfoHud,
};

/// Top-center 360-degree scrolling dynamic compass tape with 15-deg ticks, cardinals, and CP pips.
pub(super) fn draw_compass_tape(
    b: &mut HudBuilder<'_>,
    hud: &HudState,
    camera_eye: Vec3,
    accent: u32,
) {
    const OPS: [Op; 4] = [
        op_rect(0, -198.0, 8.0, 396.0, 23.0, DARK_PILL, 173, 3.0),
        op_line(-192.0, 31.0, 192.0, 31.0, 1.0, 0, 108),
        op_line(-3.0, 28.0, 0.0, 32.5, 1.5, 0, 0),
        op_line(3.0, 28.0, 0.0, 32.5, 1.5, 0, 0),
    ];
    let cx = b.vw * 0.5;
    let px_per_rad = 198.0 / (PI / 3.0);
    b.run_ops(cx, 0.0, accent, &OPS);

    for step in 0..24u32 {
        let delta = wrap_pi((step as f32) * (PI / 12.0) - hud.camera_yaw_rad);
        let t = delta.abs();
        if t > 1.0 {
            continue;
        }
        let x = cx + delta * px_per_rad;
        let ef = 1.0 - t * t * t;
        let (q, r) = (step / 3, step % 3);
        let is_card = r == 0;
        let is_n = step == 0;
        let a = (ef * if is_card { 230.0 } else { 115.0 }) as u8;
        let tcol = ca(
            if is_n {
                AMBER_ACCENT
            } else if is_card {
                accent
            } else {
                TEXT_MUTED
            },
            a,
        );
        b.line(x, if is_card { 24.5 } else { 27.5 }, x, 31.0, 1.25, tcol);
        if is_card && t > 0.116 {
            b.tc1(
                x,
                12.5,
                if is_n { tcol } else { ca(TEXT_WHITE, a) },
                CARDINALS[(q & 7) as usize],
            );
        }
    }

    for cp in &hud.command_posts {
        let (dx, dz) = (cp.world_pos.x - camera_eye.x, cp.world_pos.z - camera_eye.z);
        if dx * dx + dz * dz < 16.0 {
            continue;
        }
        let delta = wrap_pi(dx.atan2(-dz) - hud.camera_yaw_rad);
        if delta.abs() <= 0.985 {
            let px = cx + delta * px_per_rad;
            b.diamond(px, 29.5, 2.75, faction_col(cp.owner), 0.0, true);
            if cp.contested {
                b.diamond(px, 29.5, 5.0 + b.pulse * 1.5, AMBER_ACCENT, 0.75, false);
            }
        }
    }

    let hdg = ((hud.camera_yaw_rad * (180.0 / PI)).round() as i32).rem_euclid(360);
    b.fmt_buf("~z", &[hdg as f32], "");
    b.text_box(
        cx,
        9.5,
        15.0,
        16.0,
        GLASS_DARK,
        accent,
        TEXT_WHITE,
        tb_meta(BOX_CHIP, ALIGN_CENTER, 8),
    );
}

#[inline(never)]
pub(super) fn draw_top_conquest_bar(b: &mut HudBuilder<'_>, hud: &HudState, accent: u32) {
    let cx = b.vw * 0.5;
    if hud.campaign_patrol {
        let bw = 492.0;
        let bx = cx - bw * 0.5;
        b.box_ui(bx, 38.0, bw, 32.0, GLASS_BG, GREEN_ACCENT, BOX_PANEL);
        b.rect(bx + 10.0, 39.0, bw - 20.0, 2.0, GREEN_ACCENT, 1.0);
        b.txt(
            cx,
            49.0,
            CYAN_ACCENT,
            "FRIENDLY PATROL // BOARD SHIP & CLIMB > 3500M FOR GALAXY",
            S11 | ALIGN_CENTER,
        );
        return;
    }

    const OPS: [Op; 2] = [
        op_panel(-268.0, 36.0, 536.0, 40.0, GLASS_BG, 0, 0, BOX_PANEL),
        op_panel(-216.0, 79.0, 432.0, 20.0, GLASS_DARK, 0, 82, BOX_CHIP),
    ];
    struct SideCfg {
        name: &'static str,
        arrows: &'static str,
        lcol: u32,
        fcol: u32,
        bcol: u32,
        bar_dx: f32,
        edge_dx: f32,
        inner_dx: f32,
        bleed_dx: f32,
        cr_dx: f32,
        cr_lbl_dx: f32,
        al_edge: u8,
        al_in: u8,
        rtl: u8,
    }
    const CFG: [SideCfg; 2] = [
        SideCfg {
            name: "VANGUARD",
            arrows: "<<<",
            lcol: VANGUARD_LABEL,
            fcol: VANGUARD_BLUE,
            bcol: RED_ACCENT,
            bar_dx: -256.0,
            edge_dx: -256.0,
            inner_dx: -98.0,
            bleed_dx: -138.0,
            cr_dx: -208.0,
            cr_lbl_dx: -208.0,
            al_edge: ALIGN_LEFT,
            al_in: ALIGN_RIGHT,
            rtl: 1,
        },
        SideCfg {
            name: "DOMINION",
            arrows: ">>>",
            lcol: DOMINION_LABEL,
            fcol: DOMINION_RED,
            bcol: AMBER_ACCENT,
            bar_dx: 100.0,
            edge_dx: 256.0,
            inner_dx: 98.0,
            bleed_dx: 138.0,
            cr_dx: 8.0,
            cr_lbl_dx: 208.0,
            al_edge: ALIGN_RIGHT,
            al_in: ALIGN_LEFT,
            rtl: 0,
        },
    ];

    let max_t = hud.max_tickets.max(1) as f32;
    b.run_ops(cx, 0.0, accent, &OPS);

    for (idx, c) in CFG.iter().enumerate() {
        let is_left = idx == 0;
        let (tickets, bleed, cruiser) = if is_left {
            (
                hud.vanguard_tickets.max(0),
                hud.vanguard_ticket_bleed,
                &hud.vanguard_cruiser,
            )
        } else {
            (
                hud.dominion_tickets.max(0),
                hud.dominion_ticket_bleed,
                &hud.dominion_cruiser,
            )
        };
        b.rect(cx + c.bar_dx, 37.0, 156.0, 2.0, c.fcol, 1.0);
        b.txt(cx + c.edge_dx, 43.0, c.lcol, c.name, S12 | c.al_edge);
        b.num1(
            cx + c.inner_dx,
            42.0,
            TEXT_WHITE,
            S18 | c.al_in,
            "~00",
            tickets as f32,
        );
        if bleed {
            b.txt(
                cx + c.bleed_dx,
                45.0,
                b.pulse_col(c.bcol, false),
                c.arrows,
                S10 | c.al_in,
            );
        }
        b.bar(
            cx + c.bar_dx,
            60.5,
            156.0,
            8.5,
            tickets as f32 / max_t,
            c.fcol,
            c.rtl,
        );

        let cr_x = cx + c.cr_dx;
        b.txt(
            cx + c.cr_lbl_dx,
            81.5,
            c.lcol,
            cruiser.name,
            S10 | c.al_edge,
        );
        let pip_count = cruiser.subsystems.len().min(4);
        let sub_base = cx
            + if is_left {
                -8.0 - (pip_count as f32) * 7.5
            } else {
                8.0
            };
        for (i, sub) in cruiser.subsystems.iter().take(pip_count).enumerate() {
            b.rect(
                sub_base + (i as f32) * 7.5,
                82.5,
                5.0,
                5.0,
                if sub.destroyed { TRACK_BG } else { c.fcol },
                1.0,
            );
        }
        b.bar(
            cr_x,
            89.5,
            200.0,
            3.5,
            cruiser.hull / cruiser.max_hull.max(1.0),
            c.fcol,
            c.rtl,
        );
        b.bar(
            cr_x,
            94.0,
            200.0,
            2.0,
            cruiser.shield / cruiser.max_shield.max(1.0),
            CYAN_ACCENT,
            c.rtl,
        );
    }

    let cp_count = hud.command_posts.len().min(9);
    let step = if cp_count <= 5 {
        26.0
    } else {
        (160.0 / ((cp_count - 1) as f32)).min(24.0)
    };
    let rad = if cp_count <= 5 {
        10.0
    } else if cp_count <= 7 {
        8.6
    } else {
        7.6
    };
    let start_x = cx - ((cp_count.saturating_sub(1) as f32) * step) * 0.5;
    for (i, cp) in hud.command_posts.iter().take(9).enumerate() {
        let dx = start_x + (i as f32) * step;
        b.diamond(dx, 56.0, rad, faction_col(cp.owner), 0.0, true);
        if cp.contested {
            b.diamond(
                dx,
                56.0,
                rad + 2.8 + b.pulse * 2.0,
                AMBER_ACCENT,
                0.80,
                false,
            );
        }
        b.tc1(dx, 52.5, DARK_PILL, CP_LABELS[cp.id.min(8)]);
    }
}

/// Vertical 5-band Space-to-Ground Altitude Ribbon along the right flank.
pub(super) fn draw_altitude_ribbon(b: &mut HudBuilder<'_>, hud: &HudState, accent: u32) {
    const SZ: [[f32; 4]; 2] = [[148.0, 40.0, 5.0, 183.0], [244.0, 52.0, 8.0, 268.0]];

    let full = hud.in_ship;
    let [ribbon_h, panel_w, rail_w, total_h] = SZ[usize::from(full)];
    let y_mid = b.vh * 0.46;
    let (y_top, y_bot) = (y_mid - ribbon_h * 0.5, y_mid + ribbon_h * 0.5);
    let px = b.vw - panel_w - 14.0;
    let rail_x = px + 8.0;

    let acc_d = dim_a(accent, 240, full);
    b.box_ui(
        px,
        y_top - 16.0,
        panel_w,
        total_h,
        dim_a(GLASS_BG, 166, full),
        acc_d,
        BOX_PANEL,
    );
    b.tc1(px + panel_w * 0.5, y_top - 12.0, acc_d, "ALT");

    let mut by1 = y_bot;
    for (i, &(_, t1, col, name)) in ALT_BANDS.iter().enumerate() {
        let by0 = y_bot - t1 * ribbon_h;
        let bh = (by1 - by0 - 1.5).max(1.0);
        let col_d = dim_a(col, 228, full);
        b.rect(
            rail_x,
            by0 + 0.75,
            rail_w,
            bh,
            dim_a(col, if i == 2 || i == 3 { 88 } else { 56 }, full),
            1.0,
        );
        b.rect(rail_x, by0 + 0.75, 2.25, bh, col_d, 0.5);
        if full || i.is_multiple_of(2) {
            b.t1(rail_x + rail_w + 4.0, (by0 + by1) * 0.5 - 3.5, col_d, name);
        }
        by1 = by0;
    }

    b.diamond(
        rail_x + rail_w * 0.5,
        y_bot - 0.89 * ribbon_h,
        3.25,
        dim_a(CYAN_ACCENT, 224, full),
        0.0,
        false,
    );

    // Campaign Starfighter Escape-Orbit (`ESC 3.5K`) gauge marker (PRD 070)
    if full && hud.campaign_hud.as_ref().is_some_and(|c| c.active) {
        let esc_y = y_bot - altitude_to_ribbon_t(3_500.0) * ribbon_h;
        let esc_col = if hud.orbital_escape_charge > 0.01 {
            if hud.campaign_patrol {
                b.pulse_col(CYAN_ACCENT, true)
            } else {
                b.pulse_col(AMBER_ACCENT, true)
            }
        } else if hud.orbital_escape_ready {
            CYAN_ACCENT
        } else {
            ca(CYAN_ACCENT, 210)
        };
        b.line(
            rail_x - 3.5,
            esc_y,
            rail_x + rail_w + 3.5,
            esc_y,
            1.75,
            esc_col,
        );
        b.box_ui(
            px - 8.0,
            y_top - 35.0,
            panel_w + 8.0,
            16.0,
            GLASS_DARK,
            esc_col,
            BOX_CHIP,
        );
        b.tc1(
            px + (panel_w - 8.0) * 0.5,
            y_top - 31.0,
            esc_col,
            "ESC 3.5K",
        );
    }

    let ptr_y = y_bot - altitude_to_ribbon_t(hud.altitude) * ribbon_h;
    let reg_col = ALT_BANDS[regime_idx(hud.regime)].2;
    b.line(
        rail_x - 4.0,
        ptr_y,
        rail_x + rail_w + 4.0,
        ptr_y,
        2.0,
        TEXT_WHITE,
    );
    b.chevron(rail_x - 2.0, ptr_y, 1.0, 0.0, 5.5, 1.75, reg_col);

    let (ax, ay, asa) = if full {
        let cx0 = px - 78.0;
        let cy0 = clamp(ptr_y - 15.5, y_top - 10.0, y_bot - 25.0);
        b.box_ui(cx0, cy0, 72.0, 31.0, GLASS_DARK, reg_col, BOX_CHIP);
        b.num1(
            cx0 + 66.0,
            cy0 + 18.5,
            rate_col(hud.vertical_speed),
            S10 | ALIGN_RIGHT,
            "~+ M/S",
            hud.vertical_speed,
        );
        (cx0 + 66.0, cy0 + 4.5, S12 | ALIGN_RIGHT)
    } else {
        (px + panel_w * 0.5, y_bot + 6.5, S10 | ALIGN_CENTER)
    };
    b.num1(ax, ay, TEXT_WHITE, asa, "~00M", hud.altitude);
}

pub(super) fn draw_world_markers(b: &mut HudBuilder<'_>, hud: &HudState, camera_eye: Vec3) {
    let (vw, vh) = (b.vw, b.vh);

    let mut cp_pts = [(0.0f32, 0.0f32); 9];
    let mut cp_n = 0usize;
    for cp in &hud.command_posts {
        let Some((px, py)) = cp
            .screen_pos
            .and_then(|sp| b.on_screen(sp.x, sp.y, 0.03, 0.14))
        else {
            continue;
        };
        if cp_n < 9 {
            cp_pts[cp_n] = (px, py);
            cp_n += 1;
        }
        let col = faction_col(cp.owner);
        b.diamond(px, py, 8.5, col, 0.625, true);
        if cp.contested {
            b.diamond(px, py, 12.0 + b.pulse * 2.75, AMBER_ACCENT, 0.80, false);
        }
        b.tc1(px, py - 3.5, TEXT_WHITE, CP_LABELS[cp.id.min(8)]);
        b.pill(px, py + 11.5, col, (cp.world_pos - camera_eye).length());
    }

    // In-world overhead Friend-or-Foe IFF chevrons + mini enemy HP bars
    let manual_lock_active =
        hud.has_manual_lock || (hud.in_ship && hud.target_screen_pos.is_some());
    let lock_px = manual_lock_active
        .then_some(hud.target_screen_pos)
        .flatten()
        .map(|tp| (tp.x * vw, tp.y * vh));
    let card_active = !hud.in_ship && !manual_lock_active && hud.target_info.is_some();
    let card_y0 = if marksman_scope_alpha(hud) > 0.50 {
        vh * 0.5 + (vh * 0.415) * 0.67
    } else {
        vh * 0.5 + 48.0
    };
    for m in &hud.iff_markers {
        let Some((px, py)) = b.on_screen(m.screen_pos.x, m.screen_pos.y, 0.03, 0.14) else {
            continue;
        };
        let near_cp = cp_pts[..cp_n]
            .iter()
            .any(|&(cx, cy)| (px - cx).abs() < 26.0 && (py - cy).abs() < 26.0);
        let near_lock =
            lock_px.is_some_and(|(lx, ly)| (px - lx).abs() < 24.0 && (py - ly).abs() < 24.0);
        let in_card = card_active
            && (px - vw * 0.5).abs() < 152.0
            && py > card_y0 - 10.0
            && py < card_y0 + 36.0;
        if near_cp || near_lock || in_card {
            continue;
        }
        if is_enemy(hud, m.faction) {
            let sz = if m.is_vehicle { 6.5 } else { 5.25 };
            b.chevron(px, py + 0.5, 0.0, 1.0, sz + 1.25, 3.25, DARK_PILL);
            b.chevron(px, py, 0.0, 1.0, sz, 1.85, HOSTILE_RED);
            if m.is_vehicle {
                b.diamond(px, py - sz - 1.5, 2.25, HOSTILE_RED, 0.0, true);
            }
            if m.health_frac < 0.98 || m.distance_m <= 75.0 || m.is_aimed {
                let (bw, bh) = if m.is_vehicle {
                    (32.0, 3.5)
                } else {
                    (24.0, 3.0)
                };
                let by = py - sz - if m.is_vehicle { 8.5 } else { 5.5 };
                b.outlined_bar(px, by, bw, bh, m.health_frac, HOSTILE_RED);
            }
        } else if is_friendly(hud, m.faction) {
            b.chevron(px, py - 4.5, 0.0, -1.0, 5.75, 2.8, ca(DARK_PILL, 150));
            b.chevron(px, py - 5.0, 0.0, -1.0, 5.0, 1.6, ALLY_CHEVRON);
            if m.health_frac < 0.75 {
                b.bar(px - 10.0, py - 11.0, 20.0, 2.5, m.health_frac, ALLY_TEAL, 0);
            }
        }
    }

    let focus_px = hud
        .target_screen_pos
        .map(|tp| (tp.x * vw, tp.y * vh))
        .unwrap_or((vw * 0.5, vh * 0.5));
    let locked_is_sub = hud.target_info.is_some_and(|ti| ti.is_subsystem);

    let in_cruiser_on_foot = hud.in_hangar && !hud.in_ship;
    let mut placed = [(0.0f32, 0.0f32); 8];
    let mut pcount = 0usize;
    for ship in [&hud.dominion_cruiser, &hud.vanguard_cruiser] {
        for sub in &ship.subsystems {
            let dist = (sub.world_pos - camera_eye).length();
            if in_cruiser_on_foot && dist > 260.0 {
                continue;
            }
            let can_revive = in_cruiser_on_foot
                && is_friendly(hud, sub.faction)
                && hud.player_class == InfantryClass::Engineer;
            if sub.destroyed && !can_revive {
                continue;
            }
            let Some((px, py)) = sub
                .screen_pos
                .and_then(|sp| b.on_screen(sp.x, sp.y, 0.04, 0.14))
            else {
                continue;
            };
            let hp_frac = sub.health / sub.max_health.max(1.0);
            let col = if in_cruiser_on_foot && is_friendly(hud, sub.faction) && hp_frac < 0.99 {
                ALLY_TEAL
            } else {
                faction_col(sub.faction)
            };
            b.diamond(px, py, 6.25, col, 0.625, !sub.destroyed);
            b.bar(px - 14.0, py + 8.5, 28.0, 2.75, hp_frac, col, 0);

            let (dfx, dfy) = (px - focus_px.0, py - focus_px.1);
            let fd2 = dfx * dfx + dfy * dfy;
            if locked_is_sub && fd2 < 784.0 {
                continue;
            }
            let is_focus = !locked_is_sub && fd2 < 6400.0;
            let mut cy0 = py - 20.0;
            for &(ox, oy) in &placed[..pcount.min(8)] {
                if (px - ox).abs() < 34.0 && (cy0 - oy).abs() < 13.5 {
                    cy0 = py + 15.0;
                    break;
                }
            }
            if pcount < 8 {
                placed[pcount] = (px, cy0);
                pcount += 1;
            }
            let dist_y = if cy0 < py { cy0 - 12.5 } else { cy0 + 13.5 };
            if in_cruiser_on_foot {
                if sub.destroyed {
                    b.fmt_buf("~s REPAIR", &[], sub.kind.core_label());
                } else {
                    b.fmt_buf("~s ~00%", &[hp_frac * 100.0], sub.kind.core_label());
                }
                let lbl_col = if is_friendly(hud, sub.faction) && hp_frac < 0.99 {
                    ALLY_TEAL
                } else {
                    faction_label_col(sub.faction)
                };
                b.pill(px, cy0, lbl_col, -1.0);
                b.pill(px, dist_y, TEXT_WHITE, dist);
            } else {
                let lbl = if is_focus {
                    sub.kind.label()
                } else {
                    match sub.kind {
                        SubsystemKind::ShieldGenerator => "SHD",
                        SubsystemKind::Bridge => "BRG",
                        SubsystemKind::Engines => "ENG",
                        SubsystemKind::Turrets => "TUR",
                    }
                };
                b.set_str(lbl);
                b.pill(px, cy0, faction_label_col(sub.faction), -1.0);
                if is_focus {
                    b.pill(px, dist_y, TEXT_WHITE, dist);
                }
            }
        }
    }
}

/// Compact top-left live multiplayer status badge (`ONLINE // ROOM XXXX // 2P // 88MS`).
#[inline(never)]
pub(super) fn draw_mp_online_badge(b: &mut HudBuilder<'_>, hud: &HudState) {
    let y = if hud.show_telemetry {
        168.0
    } else if !hud.cursor_locked {
        38.0
    } else {
        14.0
    };
    b.buf.clear();
    b.buf.push_str("ONLINE // ROOM ");
    b.buf.push_room_code(&hud.mp_room_code);
    b.buf.push_str(" // ");
    b.buf.push_int(hud.mp_player_count.max(1) as f32);
    b.buf.push_str("P // ");
    b.buf.push_int(hud.mp_ping_ms as f32);
    b.buf.push_str("MS");
    b.text_box(
        14.0,
        y,
        19.0,
        18.0,
        0x0620_18E2,
        GREEN_ACCENT,
        GREEN_ACCENT,
        tb_meta(BOX_CHIP, ALIGN_LEFT, 8),
    );
}

/// Floating callsign nametags projected over visible remote human players (PRD 048).
#[inline(never)]
pub(super) fn draw_mp_nametags(b: &mut HudBuilder<'_>, hud: &HudState) {
    let cx = b.vw * 0.5;
    for tag in &hud.mp_nametags {
        let Some((px, py)) = b.on_screen(tag.screen_pos.x, tag.screen_pos.y, 0.03, 0.14) else {
            continue;
        };
        let enemy = is_enemy(hud, tag.faction);
        let pill_y = py - if enemy { 22.0 } else { 18.0 };
        if (px - cx).abs() < 268.0 && pill_y < 104.0 {
            continue;
        }
        let (bd_col, txt_col) = if enemy {
            (HOSTILE_RED, 0xFF9E_68FA)
        } else {
            (CYAN_ACCENT, CYAN_ACCENT)
        };
        b.buf.clear();
        b.buf.push_fixed_ascii(&tag.callsign);
        if b.buf.len == 0 {
            b.buf.push_str("PILOT");
        }
        b.text_box(
            px,
            pill_y,
            14.0,
            10.0,
            DARK_PILL,
            bd_col,
            txt_col,
            tb_meta(BOX_CHIP, ALIGN_CENTER, 8),
        );
        if enemy {
            let bw = if tag.is_vehicle { 46.0 } else { 36.0 };
            let by = pill_y + 16.0;
            b.outlined_bar(px, by, bw, 3.5, tag.health_frac, HOSTILE_RED);
            b.chevron(px, by + 7.5, 0.0, 1.0, 4.5, 1.6, HOSTILE_RED);
        } else {
            b.chevron(px, pill_y + 18.0, 0.0, 1.0, 4.0, 1.5, CYAN_ACCENT);
        }
    }
}

/// Center combat avionics: Starfighter horizon/pitch-ladder/prograde/arcs OR Infantry crosshair,
/// directional damage arcs, hit markers, lock-on box/lead-pip, target telemetry card, interact prompt.
pub(super) fn draw_center_avionics(b: &mut HudBuilder<'_>, hud: &HudState, accent: u32) {
    const HIT_OPS: [Op; 4] = [
        op_line(-6.0, -6.0, -14.5, -14.5, 2.25, 0, 0),
        op_line(6.0, -6.0, 14.5, -14.5, 2.25, 0, 0),
        op_line(-6.0, 6.0, -14.5, 14.5, 2.25, 0, 0),
        op_line(6.0, 6.0, 14.5, 14.5, 2.25, 0, 0),
    ];
    const LEAD_OPS: [Op; 2] = [
        op_circ(0.0, 0.0, 8.0, AMBER_ACCENT, 240, 72),
        op_circ(0.0, 0.0, 2.0, TEXT_WHITE, 0, 0),
    ];

    let (cx, cy) = (b.vw * 0.5, b.vh * 0.5);
    let aim_faction = if !hud.in_ship {
        hud.target_info.map(|ti| ti.faction)
    } else if let (Some(ti), Some(tp)) = (hud.target_info, hud.target_screen_pos)
        && (tp.x - 0.5).abs() < 0.055
        && (tp.y - 0.5).abs() < 0.075
    {
        Some(ti.faction)
    } else {
        None
    };
    let ret_col = if hud.weapon_overheated {
        RED_ACCENT
    } else {
        match aim_faction {
            Some(f) if is_enemy(hud, f) => HOSTILE_RED,
            Some(f) if is_friendly(hud, f) => ALLY_TEAL,
            _ => accent,
        }
    };

    if hud.in_ship {
        draw_starfighter_horizon_and_arcs(b, hud, cx, cy, accent, ret_col);
    } else {
        draw_infantry_reticle_and_arcs(b, hud, cx, cy, accent, ret_col, aim_faction);
    }

    let dmg_r = if hud.in_ship { 96.0 } else { 86.0 };
    for di in &hud.damage_indicators {
        let inten = saturate(di.intensity);
        if inten > 0.02 {
            b.arc_at(
                cx,
                cy,
                dmg_r,
                ca(RED_ACCENT, (inten * 230.0) as u8),
                0.84,
                di.rel_angle_rad - 0.108 * PI,
                0.108,
            );
        }
    }

    let hm = saturate(hud.hit_marker.max(hud.kill_marker));
    if hm > 0.02 {
        let col = ca(
            if hud.kill_marker > 0.05 {
                RED_ACCENT
            } else {
                TEXT_WHITE
            },
            (hm * 255.0) as u8,
        );
        b.run_ops(cx, cy, col, &HIT_OPS);
    }

    let lead_px = hud
        .lead_pip_screen_pos
        .and_then(|lp| b.on_screen(lp.x, lp.y, 0.02, 0.04));
    let target_px = hud
        .target_screen_pos
        .and_then(|tp| b.on_screen(tp.x, tp.y, 0.02, 0.04));
    let manual_active = hud.has_manual_lock || (hud.in_ship && target_px.is_some());
    let lf = saturate(hud.missile_lock);
    let is_locked = lf >= 0.98;

    if manual_active {
        if let Some((tx, ty)) = target_px {
            let half = lerp(21.0, 15.0, lf);
            let diam_r = if is_locked {
                15.5 + b.pulse * 2.0
            } else {
                lerp(24.0, 15.5, lf)
            };
            let primary_col = if is_locked {
                b.pulse_col(RED_ACCENT, true)
            } else {
                AMBER_ACCENT
            };
            b.diamond(tx, ty, diam_r, primary_col, 0.78, false);
            b.box_ui(
                tx - half,
                ty - half,
                half * 2.0,
                half * 2.0,
                0,
                if is_locked { RED_ACCENT } else { AMBER_ACCENT },
                BOX_BRACKETS,
            );
            let clear_of_reticle = (tx - cx).abs() > 96.0 || (ty - cy).abs() > 86.0;
            if is_locked {
                b.diamond(tx, ty, 11.0, AMBER_ACCENT, 0.78, false);
                b.arc_at(tx, ty, 20.5, primary_col, 0.85, 0.0, 1.0);
                if clear_of_reticle {
                    b.set_str(mode_str(hud, "LOCKED", "LOCKED [RB]", "LOCKED [Q]"));
                    b.pill(tx, ty + half + 9.0, RED_ACCENT, -1.0);
                }
            } else {
                b.arc_at(
                    tx,
                    ty,
                    lerp(27.5, 20.5, lf),
                    AMBER_ACCENT,
                    0.85,
                    0.0,
                    lf.max(0.04),
                );
                if clear_of_reticle {
                    b.set_str("ACQUIRING");
                    b.pill(tx, ty + half + 9.0, AMBER_ACCENT, -1.0);
                }
            }
            if let Some(ti) = &hud.target_info {
                draw_target_card(
                    b,
                    ti,
                    hud.player_faction,
                    tx,
                    ty,
                    lead_px.map_or(-1.0, |(lx, _)| lx),
                );
            }
        }

        let chip_y = cy + 88.0;
        let chip_col = if is_locked {
            b.pulse_col(RED_ACCENT, true)
        } else {
            AMBER_ACCENT
        };
        b.box_ui(
            cx - 46.0,
            chip_y,
            92.0,
            if is_locked { 16.0 } else { 19.0 },
            GLASS_DARK,
            chip_col,
            BOX_CHIP,
        );
        if is_locked {
            b.tc1(
                cx,
                chip_y + 3.5,
                RED_ACCENT,
                mode_str(hud, "LOCKED", "LOCKED [RB]", "LOCKED [Q]"),
            );
        } else {
            b.tc1(cx, chip_y + 2.5, AMBER_ACCENT, "ACQUIRING");
            b.bar(cx - 40.0, chip_y + 13.0, 80.0, 3.0, lf, AMBER_ACCENT, 0);
        }
    } else if !hud.in_ship
        && let Some(ti) = &hud.target_info
    {
        let card_y = if marksman_scope_alpha(hud) > 0.50 {
            b.vh * 0.5 + (b.vh * 0.415) * 0.67
        } else {
            0.0
        };
        draw_target_card(b, ti, hud.player_faction, -1.0, card_y, -1.0);
    }

    if let Some((lx, ly)) = lead_px {
        if let Some((tx, ty)) = target_px {
            b.line(tx, ty, lx, ly, 1.0, ca(AMBER_ACCENT, 102));
        }
        b.run_ops(lx, ly, 0, &LEAD_OPS);
    }

    if let Some(prompt) = &hud.interact_prompt
        && !prompt.is_empty()
    {
        if let Some(rest) = prompt.strip_prefix("[E] ")
            && (hud.is_touch_only() || hud.using_gamepad)
        {
            b.buf.clear();
            b.buf
                .push_str(if hud.is_touch_only() { "TAP " } else { "[X] " });
            b.buf.push_str(rest);
        } else {
            b.set_str(prompt);
        }
        b.text_box(
            cx,
            cy + 146.0,
            26.0,
            26.0,
            GLASS_DARK,
            accent,
            TEXT_WHITE,
            tb_meta(BOX_PANEL, ALIGN_CENTER, 12),
        );
    }
}

#[inline(never)]
fn draw_flight_pill(b: &mut HudBuilder<'_>, right: bool, val: f32, warn: bool, wcol: u32) {
    const PILLS: [(f32, f32, u8, &str, &str, &str); 2] = [
        (-128.0, -86.0, ALIGN_RIGHT, "SPD", "~00", "BOOST"),
        (82.0, 86.0, ALIGN_LEFT, "THR", "~00%", "HEAT"),
    ];
    let (cx, cy) = (b.vw * 0.5, b.vh * 0.5);
    let &(bxo, txo, align, lbl, pat, wtxt) = &PILLS[usize::from(right)];
    b.rect(
        cx + bxo,
        cy - 15.0,
        46.0,
        if warn { 34.0 } else { 24.0 },
        TRACK_BG,
        2.5,
    );
    b.txt(cx + txo, cy - 12.5, TEXT_MUTED, lbl, S10 | align);
    b.num1(cx + txo, cy - 2.0, TEXT_WHITE, S13 | align, pat, val);
    if warn {
        b.txt(cx + txo, cy + 10.5, wcol, wtxt, S10 | align);
    }
}

fn draw_starfighter_horizon_and_arcs(
    b: &mut HudBuilder<'_>,
    hud: &HudState,
    cx: f32,
    cy: f32,
    accent: u32,
    ret_col: u32,
) {
    const BORESIGHT_OPS: [Op; 5] = [
        op_line(-16.0, 0.0, -6.5, 0.0, 1.75, 0, 0),
        op_line(-6.5, 0.0, -3.0, 3.5, 1.75, 0, 0),
        op_line(16.0, 0.0, 6.5, 0.0, 1.75, 0, 0),
        op_line(6.5, 0.0, 3.0, 3.5, 1.75, 0, 0),
        op_circ(0.0, 0.0, 2.25, TEXT_WHITE, 0, 0),
    ];
    const FPM_OPS: [Op; 4] = [
        op_circ(0.0, 0.0, 6.25, 0, 0, 72),
        op_line(-12.5, 0.0, -6.25, 0.0, 1.5, 0, 0),
        op_line(6.25, 0.0, 12.5, 0.0, 1.5, 0, 0),
        op_line(0.0, -6.25, 0.0, -11.0, 1.5, 0, 0),
    ];

    let roll = hud.ship_roll_rad;
    let (tx, ty) = (roll.cos(), roll.sin());
    let (nx, ny) = (-ty, tx);

    for step in -5..=5i32 {
        let shift = (hud.camera_pitch_rad - (step as f32) * (PI / 12.0)) * 240.0;
        if shift.abs() > 79.0 {
            continue;
        }
        let (rcx, rcy) = (cx + nx * shift, cy + ny * shift);
        let u = shift * (1.0 / 84.5);
        let fade = 1.0 - u * u;
        let col = ca(accent, (fade * if step == 0 { 148.0 } else { 107.0 }) as u8);
        let outer = if step == 0 { 54.0 } else { 44.0 };
        let hook = if step > 0 { 4.5 } else { -4.5 };

        for side in [-1.0f32, 1.0] {
            let (dx, dy) = (tx * side, ty * side);
            b.clipped_seg(
                rcx,
                rcy,
                dx,
                dy,
                20.0,
                if step < 0 { 29.5 } else { outer },
                col,
            );
            if step < 0 {
                b.clipped_seg(rcx, rcy, dx, dy, 34.5, 44.0, col);
            }
            b.clipped_seg(rcx + dx * outer, rcy + dy * outer, nx, ny, 0.0, hook, col);
        }

        if step != 0 && fade > 0.35 {
            let (lx, ly) = (rcx + tx * 31.0 - nx * 8.5, rcy + ty * 31.0 - ny * 8.5);
            let (dlx, dly) = (lx - cx, ly - cy);
            if dlx * dlx + dly * dly < 2500.0 {
                b.num1(
                    lx,
                    ly - 3.5,
                    ca(TEXT_WHITE, (fade * 173.0) as u8),
                    S10 | ALIGN_CENTER,
                    "~+",
                    (step * 15) as f32,
                );
            }
        }
    }

    b.arc_at(cx, cy, 104.0, ca(accent, 76), 0.985, -PI * 0.25, 0.25);
    for step in -3..=3i32 {
        let a = (step as f32) * (PI / 12.0);
        let (sx, sy, len) = (a.sin(), -a.cos(), if step == 0 { 7.0 } else { 4.5 });
        let (x0, y0) = (cx + sx * 104.0, cy + sy * 104.0);
        b.line(
            x0,
            y0,
            x0 + sx * len,
            y0 + sy * len,
            1.25,
            ca(accent, if step == 0 { 200 } else { 112 }),
        );
    }
    let bank_a = clamp(roll, -PI * 0.25, PI * 0.25);
    let (bsx, bsy) = (bank_a.sin(), -bank_a.cos());
    b.chevron(
        cx + bsx * 102.0,
        cy + bsy * 102.0,
        bsx,
        bsy,
        5.0,
        1.5,
        TEXT_WHITE,
    );

    b.run_ops(cx, cy, ret_col, &BORESIGHT_OPS);

    if let Some((vx, vy)) = hud
        .velocity_screen_pos
        .and_then(|vp| b.on_screen(vp.x, vp.y, 0.06, 0.12))
    {
        b.run_ops(vx, vy, GREEN_ACCENT, &FPM_OPS);
    }

    let boost_col = b.boost_col(hud);
    let heat_col = b.heat_col(hud);
    let hp_frac = saturate(hud.player_health / hud.player_max_health.max(1.0));
    let sh_frac = saturate(hud.player_shield / hud.player_max_shield.max(1.0));

    b.flank_arc(
        76.5,
        0.955,
        false,
        sh_frac,
        CYAN_ACCENT,
        if sh_frac > 0.01 { 0 } else { 88 },
    );
    b.flank_arc(69.5, 0.908, false, hp_frac, b.hp_col(hp_frac), 0);
    b.flank_arc(59.5, 0.945, false, hud.boost, boost_col, 0);
    b.low_hp_badge(cx - 82.0, cy - 36.0, hud.player_health, hp_frac);

    b.flank_arc(76.0, 0.92, true, hud.throttle, accent, 0);
    b.flank_arc(67.0, 0.91, true, hud.weapon_heat, heat_col, 0);

    draw_flight_pill(b, false, hud.speed, hud.is_boosting, boost_col);
    draw_flight_pill(
        b,
        true,
        saturate(hud.throttle) * 100.0,
        hud.weapon_overheated,
        RED_ACCENT,
    );
}

/// Tactical circular Marksman optical scope overlay (PRD 054).
/// Uses a single square `HUD_MODE_RECT` circular cutout (`r = outer_r`, `th = outer_r - lens_r`)
/// for exact `0.75 px` subpixel AA on both Metal and WebGL2 with zero seams or corner leaks.
#[inline(never)]
pub(super) fn draw_marksman_scope_overlay(
    b: &mut HudBuilder<'_>,
    hud: &HudState,
    accent: u32,
    scope_alpha: f32,
) {
    let sa = saturate(scope_alpha);
    if sa <= 0.001 {
        return;
    }
    let ab = |base: f32| (base * sa).round() as u8;
    let (cx, cy) = (b.vw * 0.5, b.vh * 0.5);
    let r = b.vh * 0.415;

    let aim_faction = hud.target_info.map(|ti| ti.faction);
    let is_hostile = aim_faction.is_some_and(|f| is_enemy(hud, f));
    let is_ally = aim_faction.is_some_and(|f| is_friendly(hud, f));

    // 1. Seamless circular matte outer housing mask + machined bezel rings
    let outer_r = (cx * cx + cy * cy).sqrt() + 8.0;
    for &(rad, col, th) in &[
        (outer_r, ca(0x0508_0DFF, ab(245.0)), outer_r - r),
        (r + 3.5, ca(0x1624_36FF, ab(235.0)), 3.5),
        (r, ca(accent, ab(188.0)), 1.5),
        (r * 0.48, ca(accent, ab(52.0)), 1.0),
    ] {
        b.rbox(cx - rad, cy - rad, rad * 2.0, rad * 2.0, col, rad, th);
    }
    b.circle(cx, cy, r * 0.98, ca(0x0204_08FF, ab(108.0)), 0.92);

    // Radial bezel degree index ticks (every 30 deg, skipping cardinal posts)
    let tick_col = ca(accent, ab(120.0));
    for step in 0..12u32 {
        if step.is_multiple_of(3) {
            continue;
        }
        let ang = (step as f32) * (TAU / 12.0);
        let (sx, sy) = (ang.sin(), -ang.cos());
        b.line(
            cx + sx * (r - 8.0),
            cy + sy * (r - 8.0),
            cx + sx * (r - 2.0),
            cy + sy * (r - 2.0),
            1.25,
            tick_col,
        );
    }

    // 4. Precision illuminated stadia posts, fine hairlines, windage/BDC ticks & center micro-dot
    let post_bg = ca(0x050A_12FF, ab(218.0));
    let post_fg = ca(accent, ab(175.0));
    let hair_bg = ca(0x0408_0FFF, ab(120.0));
    let hair_fg = ca(accent, ab(205.0));
    let post_in = r * 0.28;
    let top_in = r * 0.36;
    let gap = (r * 0.032).max(8.5);

    for &(dx, dy, inner) in &[
        (-1.0f32, 0.0f32, post_in),
        (1.0, 0.0, post_in),
        (0.0, 1.0, post_in),
        (0.0, -1.0, top_in),
    ] {
        b.dual_line(
            cx + dx * r,
            cy + dy * r,
            cx + dx * inner,
            cy + dy * inner,
            4.0,
            post_bg,
            1.6,
            post_fg,
        );
        b.dual_line(
            cx + dx * inner,
            cy + dy * inner,
            cx + dx * gap,
            cy + dy * gap,
            1.8,
            hair_bg,
            0.9,
            hair_fg,
        );
    }

    for i in 1..=4u32 {
        let dist = r * (0.04 + (i as f32) * 0.056);
        let h = if i.is_multiple_of(2) { 5.5 } else { 3.5 };
        for s in [-1.0f32, 1.0] {
            let x = cx + s * dist;
            b.dual_line(x, cy - h, x, cy + h, 1.8, hair_bg, 0.95, hair_fg);
        }
        let y = cy + dist;
        let hw = 3.5 + (i as f32) * 2.2;
        b.dual_line(cx - hw, y, cx + hw, y, 1.8, hair_bg, 0.95, hair_fg);
    }
    for i in 1..=2u32 {
        let y = cy - r * (0.09 * (i as f32));
        b.dual_line(cx - 4.0, y, cx + 4.0, y, 1.8, hair_bg, 0.95, hair_fg);
    }

    let dot_col = if hud.weapon_overheated {
        RED_ACCENT
    } else if is_hostile {
        HOSTILE_RED
    } else if is_ally {
        ALLY_TEAL
    } else {
        CYAN_ACCENT
    };
    b.circle(cx, cy, 3.2, ca(0x0408_0FFF, ab(155.0)), 0.0);
    b.circle(
        cx,
        cy,
        if is_hostile { 2.35 } else { 1.85 },
        ca(dot_col, ab(252.0)),
        0.0,
    );
    if is_hostile {
        let hc = ca(HOSTILE_RED, ab(230.0));
        for sx in [-1.0f32, 1.0] {
            for sy in [-1.0f32, 1.0] {
                b.line(
                    cx + sx * 6.5,
                    cy + sy * 6.5,
                    cx + sx * 10.5,
                    cy + sy * 10.5,
                    1.35,
                    hc,
                );
            }
        }
    }

    // 5. Compact optical telemetry readouts tucked inside lower lens bezel (pure uppercase ASCII)
    let y1 = cy + r * 0.50;
    let y2 = y1 + 14.5;
    let chip_bg = ca(DARK_PILL, ab(158.0));
    let chip_bd = ca(accent, ab(92.0));

    let wep_short =
        crate::sim::weapons::weapon_spec(InfantryClass::Marksman, hud.weapon_variant).short_name;
    let lw = b.measure_n(wep_short.len().max(10), 1.125) + 14.0;
    let lx0 = cx - 18.0 - lw;
    b.box_ui(lx0, y1 - 4.5, lw, 30.5, chip_bg, chip_bd, BOX_CHIP);
    b.txt(
        cx - 24.0,
        y1,
        ca(accent, ab(240.0)),
        "3.0X OPTIC",
        S11 | ALIGN_RIGHT,
    );
    b.txt(
        cx - 24.0,
        y2,
        ca(TEXT_WHITE, ab(224.0)),
        wep_short,
        S10 | ALIGN_RIGHT,
    );

    let chg = saturate(hud.weapon_charge);
    let show_chg_bar = chg > 0.01 && !hud.weapon_charge_is_spool;
    let (rw, rx0, rh) = (104.0, cx + 18.0, if show_chg_bar { 36.5 } else { 30.5 });
    b.box_ui(
        rx0,
        y1 - 4.5,
        rw,
        rh,
        chip_bg,
        if is_hostile {
            ca(HOSTILE_RED, ab(165.0))
        } else {
            chip_bd
        },
        BOX_CHIP,
    );
    if hud.scope_range_m > 0.5 && hud.scope_range_m.is_finite() {
        b.num1(
            cx + 24.0,
            y1,
            ca(if is_hostile { HOSTILE_RED } else { TEXT_WHITE }, ab(248.0)),
            S11 | ALIGN_LEFT,
            "RNG ~00M",
            hud.scope_range_m,
        );
    } else {
        b.txt(
            cx + 24.0,
            y1,
            ca(TEXT_MUTED, ab(205.0)),
            "RNG ---",
            S11 | ALIGN_LEFT,
        );
    }

    if hud.recon_overcharge_active {
        b.txt(
            cx + 24.0,
            y2,
            scale_alpha(b.pulse_col(ELITE_GOLD, false), sa),
            "OVERCHARGE",
            S10,
        );
    } else if hud.weapon_overheated {
        b.txt(
            cx + 24.0,
            y2,
            scale_alpha(b.pulse_col(RED_ACCENT, true), sa),
            "OVERHEAT",
            S10,
        );
    } else if show_chg_bar && chg >= 0.85 {
        b.txt(cx + 24.0, y2, ca(ELITE_GOLD, ab(248.0)), "RAIL PIERCE", S10);
    } else if show_chg_bar {
        b.num1(
            cx + 24.0,
            y2,
            ca(CYAN_ACCENT, ab(238.0)),
            S10,
            "CHARGE ~00%",
            chg * 100.0,
        );
    } else if hud.weapon_heat > 0.05 {
        b.num1(
            cx + 24.0,
            y2,
            scale_alpha(b.heat_col(hud), sa),
            S10,
            "HEAT ~00%",
            saturate(hud.weapon_heat) * 100.0,
        );
    } else {
        b.txt(cx + 24.0, y2, ca(GREEN_ACCENT, ab(235.0)), "READY", S10);
    }

    if show_chg_bar {
        let bar_col = ca(
            if chg >= 0.85 { ELITE_GOLD } else { CYAN_ACCENT },
            ab(if chg >= 0.85 { 245.0 } else { 235.0 }),
        );
        b.bar(cx + 24.0, y2 + 10.5, rw - 12.0, 3.0, chg, bar_col, 0);
    }
}

fn draw_infantry_reticle_and_arcs(
    b: &mut HudBuilder<'_>,
    hud: &HudState,
    cx: f32,
    cy: f32,
    accent: u32,
    ret_col: u32,
    aim_faction: Option<Faction>,
) {
    const MARKSMAN_OPS: [Op; 2] = [
        op_line(-24.0, -7.0, -24.0, 7.0, 1.25, 0, 0),
        op_line(24.0, -7.0, 24.0, 7.0, 1.25, 0, 0),
    ];
    let scope_alpha = marksman_scope_alpha(hud);
    let hip_alpha = 1.0 - scope_alpha;
    let ads = saturate(hud.ads_factor);
    let gap = lerp(8.0, 2.75, ads) + saturate(hud.fire_bloom) * 13.0 + hud.weapon_heat * 6.0;
    let is_hostile = aim_faction.is_some_and(|f| is_enemy(hud, f));
    let is_ally = aim_faction.is_some_and(|f| is_friendly(hud, f));
    let base_dot_col = if is_hostile {
        HOSTILE_RED
    } else if is_ally {
        ALLY_TEAL
    } else {
        TEXT_WHITE
    };

    if hud.in_tank {
        let spread = saturate(hud.fire_bloom) * 8.0;
        let (gx, bx) = (10.0 + spread, 26.0 + spread);
        let thick = if is_hostile { 2.4 } else { 2.0 };
        for s in [-1.0f32, 1.0] {
            b.line(cx + s * gx, cy, cx + s * bx, cy, thick, ret_col);
            b.line(cx + s * bx, cy - 10.0, cx + s * bx, cy + 10.0, 2.0, ret_col);
            b.line(
                cx + s * bx,
                cy - 10.0,
                cx + s * (bx - 6.0),
                cy - 10.0,
                1.75,
                ret_col,
            );
            b.line(
                cx + s * bx,
                cy + 10.0,
                cx + s * (bx - 6.0),
                cy + 10.0,
                1.75,
                ret_col,
            );
            b.line(
                cx,
                cy + s * (9.0 + spread * 0.5),
                cx,
                cy + s * (15.5 + spread * 0.5),
                1.5,
                ret_col,
            );
        }
        b.circle(cx, cy, 2.25, base_dot_col, 0.0);
        if is_ally {
            b.diamond(cx, cy, 9.0, ALLY_TEAL, 0.76, false);
        }
    } else if hip_alpha > 0.02 {
        let (len, thick) = (
            lerp(9.0, 6.5, ads),
            lerp(2.0, 1.5, ads) + if is_hostile { 0.4 } else { 0.0 },
        );
        let rc = scale_alpha(ret_col, hip_alpha);
        for s in [-1.0f32, 1.0] {
            b.line(cx + s * gap, cy, cx + s * (gap + len), cy, thick, rc);
            b.line(cx, cy + s * gap, cx, cy + s * (gap + len), thick, rc);
        }
        b.circle(
            cx,
            cy,
            lerp(2.0, 1.5, ads),
            scale_alpha(base_dot_col, hip_alpha),
            0.0,
        );
        if is_ally {
            b.diamond(cx, cy, 8.5, scale_alpha(ALLY_TEAL, hip_alpha), 0.76, false);
        }
        if hud.player_class == InfantryClass::Marksman && ads > 0.25 {
            b.run_ops(
                cx,
                cy,
                ca(accent, (ads * hip_alpha * 166.0) as u8),
                &MARKSMAN_OPS,
            );
        }

        let chg = saturate(hud.weapon_charge);
        if chg > 0.01 && scope_alpha <= 0.50 {
            let (arc_col, lbl) = if hud.weapon_charge_is_spool {
                (
                    if chg >= 0.99 {
                        ELITE_GOLD
                    } else {
                        AMBER_ACCENT
                    },
                    if chg >= 0.99 { "MAX RPM" } else { "SPOOL" },
                )
            } else if chg >= 0.85 {
                (ELITE_GOLD, "RAIL PIERCE")
            } else {
                (CYAN_ACCENT, "CHARGE")
            };
            b.flank_arc(
                34.0,
                0.78,
                true,
                chg,
                arc_col,
                (240.0 * hip_alpha).max(1.0) as u8,
            );
            b.tc1(cx, cy - 38.0, scale_alpha(arc_col, hip_alpha), lbl);
        }
    }

    if hip_alpha <= 0.02 {
        return;
    }
    let arc_a = |base: u8| -> u8 {
        if hip_alpha >= 0.99 {
            base
        } else {
            (if base == 0 { 245.0 } else { base as f32 } * hip_alpha).max(1.0) as u8
        }
    };

    let hp_frac = saturate(hud.player_health / hud.player_max_health.max(1.0));
    let sh_frac = saturate(hud.player_shield / hud.player_max_shield.max(1.0));
    b.flank_arc(
        68.0,
        0.95,
        false,
        sh_frac,
        CYAN_ACCENT,
        arc_a(if sh_frac > 0.01 { 235 } else { 80 }),
    );
    b.flank_arc(60.0, 0.89, false, hp_frac, b.hp_col(hp_frac), arc_a(0));
    if scope_alpha <= 0.50 {
        b.low_hp_badge(cx - 74.0, cy - 8.5, hud.player_health, hp_frac);
    }

    let heat = saturate(hud.weapon_heat);
    if hud.in_tank {
        let cannon_ready = hud.secondary_cooldown <= 0.05;
        b.flank_arc(
            68.0,
            0.945,
            true,
            saturate(1.0 - hud.secondary_cooldown / 1.15),
            if cannon_ready {
                GREEN_ACCENT
            } else {
                AMBER_ACCENT
            },
            arc_a(235),
        );
    } else if hud.cloak_frac > 0.01 {
        let cloak_col = 0x6EE0_FFF5;
        b.flank_arc(68.0, 0.945, true, hud.cloak_frac, cloak_col, arc_a(235));
        b.box_ui(
            cx - 46.0,
            cy + 27.0,
            92.0,
            15.0,
            GLASS_DARK,
            cloak_col,
            BOX_CHIP,
        );
        b.tc1(cx, cy + 29.0, cloak_col, "CLOAK");
        b.bar(
            cx - 41.0,
            cy + 37.5,
            82.0,
            3.0,
            hud.cloak_frac,
            cloak_col,
            0,
        );
    } else if hud.player_class == InfantryClass::Jet || hud.jet_fuel < 0.99 {
        let jf = saturate(hud.jet_fuel);
        b.flank_arc(
            68.0,
            0.945,
            true,
            jf,
            if jf > 0.25 { CYAN_ACCENT } else { AMBER_ACCENT },
            arc_a(225),
        );
    }
    b.flank_arc(
        60.0,
        0.91,
        true,
        heat,
        b.heat_col(hud),
        arc_a(if hud.weapon_overheated || heat > 0.08 {
            235
        } else {
            64
        }),
    );
}

/// Unified target readout: holographic telemetry card (`tx >= 0`, starfighter lock),
/// or compact centered target strip (`tx < 0`, infantry crosshair).
#[inline(never)]
fn draw_target_card(
    b: &mut HudBuilder<'_>,
    ti: &TargetInfoHud,
    player_faction: Faction,
    tx: f32,
    ty: f32,
    lx: f32,
) {
    const CFG: [[f32; 10]; 2] = [
        [292.0, 29.0, 8.0, 4.5, 16.0, 4.5, 22.0, 2.5, 284.0, 4.5],
        [278.0, 42.0, 7.0, 5.0, 16.0, 4.5, 21.5, 3.0, 7.0, 29.0],
    ];
    let (vw, vh) = (b.vw, b.vh);
    let (fcol, lcol, pat) = if ti.faction == player_faction {
        (
            ALLY_TEAL,
            ALLY_TEAL,
            if tx >= 0.0 { "[ALLY] ~s" } else { "ALLY // ~s" },
        )
    } else if ti.faction != Faction::Neutral {
        (
            HOSTILE_RED,
            0xFF6E_6EFF,
            if tx >= 0.0 && ti.name != "AUTO-TURRET" {
                "[FOE] ~s"
            } else {
                "HOSTILE // ~s"
            },
        )
    } else {
        (faction_col(ti.faction), TEXT_WHITE, "~s")
    };
    let is_ship = tx >= 0.0;
    let cfg = &CFG[usize::from(is_ship)];

    let (x, y) = if is_ship {
        let cw = cfg[0];
        let place_left = tx > vw - (cw + 136.0) || (lx > tx + 6.0 && tx > cw + 84.0);
        let cx0 = clamp(
            if place_left {
                tx - (cw + 30.0)
            } else {
                tx + 30.0
            },
            120.0,
            vw - (cw + 138.0),
        );
        let mut cy0 = clamp(ty - 21.0, 114.0, vh - 196.0);
        let (scx, scy) = (vw * 0.5, vh * 0.5);
        if (cx0 + cw * 0.5 - scx).abs() < (cw * 0.5 + 119.0) && (cy0 + 19.0 - scy).abs() < 45.0 {
            cy0 = (scy - 68.0).max(114.0);
        }
        let (ex, tex) = if place_left {
            (cx0 + cw, tx - 21.0)
        } else {
            (cx0, tx + 21.0)
        };
        if (ex - tex).abs() < 42.0 {
            b.line(ex, cy0 + 21.0, tex, ty, 1.0, fcol);
        }
        (cx0, cy0)
    } else {
        (
            vw * 0.5 - 146.0,
            if ty > 0.0 { ty } else { vh * 0.5 + 48.0 },
        )
    };

    let (w, h, pad) = (cfg[0], cfg[1], cfg[2]);
    let bw = w - pad * 2.0;
    b.box_ui(x, y, w, h, GLASS_DARK, fcol, BOX_PANEL);
    if !is_ship {
        b.rect(x + 1.0, y + 1.0, 3.0, h - 2.0, fcol, 1.0);
    }
    b.fmt_txt(x + pad, y + cfg[3], lcol, S10, pat, &[], ti.name);
    b.bar(x + pad, y + cfg[4], bw, cfg[5], ti.health_frac, fcol, 0);
    if is_ship || ti.shield_frac > 0.01 {
        b.bar(
            x + pad,
            y + cfg[6],
            bw,
            cfg[7],
            ti.shield_frac,
            CYAN_ACCENT,
            0,
        );
    }
    b.num1(
        x + cfg[8],
        y + cfg[9],
        if is_ship { TEXT_WHITE } else { TEXT_MUTED },
        S10 | if is_ship { ALIGN_LEFT } else { ALIGN_RIGHT },
        "~00M",
        ti.distance_m,
    );
    if is_ship {
        b.num1(
            x + w - pad,
            y + 29.0,
            rate_col(ti.closing_speed),
            S10 | ALIGN_RIGHT,
            "~+ M/S",
            ti.closing_speed,
        );
    }
}

/// Active Command Post Capture Widget (on foot) + Contextual Combat Alerts Stack.
pub(super) fn draw_active_capture_and_alerts(b: &mut HudBuilder<'_>, hud: &HudState) -> f32 {
    const ALERT_CFG: [(u32, u32, u32); 4] = [
        (RED_ACCENT, 0x3D08_0AD6, 0xFFDB_D6FA),
        (AMBER_ACCENT, 0x331C_05CC, 0xFFEB_B3FA),
        (CYAN_ACCENT, 0x081A_2EC7, TEXT_WHITE),
        (ELITE_GOLD, 0x3828_04DC, 0xFFF2_B8FA),
    ];
    let cx = b.vw * 0.5;
    let mut alert_y = if hud.campaign_patrol { 78.0 } else { 108.0 };

    // High-Orbit Breakout Prompt & Escape Velocity Auto-Charge Gauge (PRD 070)
    if hud.orbital_escape_charge > 0.005 {
        let chg = saturate(hud.orbital_escape_charge);
        let (col, bg, lbl) = if hud.campaign_patrol {
            (
                CYAN_ACCENT,
                0x0720_36E4,
                "ESCAPING ORBIT // JUMPING TO SECTOR HUB",
            )
        } else {
            (
                AMBER_ACCENT,
                0x341C_06E4,
                "ESCAPING ORBIT // BREAKING OFF ENGAGEMENT",
            )
        };
        let border = b.pulse_col(col, true);
        let pw = 392.0;
        let px = cx - pw * 0.5;
        b.box_ui(px, alert_y, pw, 36.0, bg, border, BOX_PANEL);
        b.txt(px + 12.0, alert_y + 7.0, col, lbl, S10);
        b.num1(
            px + pw - 12.0,
            alert_y + 7.0,
            TEXT_WHITE,
            S11 | ALIGN_RIGHT,
            "~00%",
            chg * 100.0,
        );
        b.bar(px + 12.0, alert_y + 22.0, pw - 24.0, 6.5, chg, col, 8 << 1);
        alert_y += 42.0;
    } else if hud.orbital_escape_ready {
        let col = if hud.campaign_patrol {
            GREEN_ACCENT
        } else {
            CYAN_ACCENT
        };
        let prompt = mode_str(
            hud,
            "HIGH ORBIT // CLIMB PAST 3500M TO JUMP TO SECTOR",
            "HIGH ORBIT // CLIMB > 3500M OR [VIEW] JUMP TO SECTOR",
            "HIGH ORBIT // CLIMB > 3500M OR [ENTER] JUMP TO SECTOR",
        );
        b.set_str(prompt);
        let pw = b.text_box(
            cx,
            alert_y,
            22.0,
            34.0,
            0x071E_30DC,
            b.pulse_col(col, false),
            TEXT_WHITE,
            tb_meta(BOX_CHIP, ALIGN_CENTER, 10),
        );
        let px = cx - pw * 0.5;
        for dx in [3.0, pw - 6.0] {
            b.rect(px + dx, alert_y + 4.5, 3.0, 13.0, col, 1.0);
        }
        alert_y += 28.0;
    }

    if let Some(cap) = &hud.active_capture {
        draw_active_capture_widget(b, cap, hud.player_faction, cx, alert_y);
        alert_y += 50.0;
    }

    for alert in hud.combat_alerts.iter().take(3) {
        let idx = match alert.severity {
            AlertSeverity::Critical => 0,
            AlertSeverity::Warning => 1,
            AlertSeverity::Info => 2,
            AlertSeverity::Award => 3,
        };
        let (bc, bg, txt_col) = ALERT_CFG[idx];
        let border = b.pulse_col(bc, false);
        if hud.is_touch_only() {
            push_touch_clean_alert(&mut b.buf, alert.text);
        } else {
            b.set_str(alert.text);
        }
        let pw = b.text_box(
            cx,
            alert_y,
            21.0,
            34.0,
            bg,
            border,
            txt_col,
            tb_meta(BOX_CHIP, ALIGN_CENTER, 10),
        );
        let px = cx - pw * 0.5;
        for dx in [3.0, pw - 6.0] {
            b.rect(px + dx, alert_y + 4.0, 3.0, 13.0, border, 1.0);
        }
        alert_y += 25.0;
    }

    alert_y
}

fn draw_active_capture_widget(
    b: &mut HudBuilder<'_>,
    cap: &ActiveCaptureHud,
    player_faction: Faction,
    cx: f32,
    y: f32,
) {
    let my_col = faction_col(player_faction);
    let foe_col = faction_col(player_faction.enemy());
    let rel_prog = if player_faction == Faction::Dominion {
        -cap.progress
    } else {
        cap.progress
    };
    let x = cx - 143.0;
    let (pat, mut fill_col, mut border_col) = if cap.contested {
        ("CONTESTED ~s", my_col, AMBER_ACCENT)
    } else if rel_prog >= 0.99 {
        ("SECURED ~s", my_col, my_col)
    } else if rel_prog > 0.0 {
        ("CAPTURING ~s", my_col, CYAN_ACCENT)
    } else if rel_prog <= -0.99 {
        ("HOSTILE ~s", foe_col, foe_col)
    } else {
        ("NEUTRALIZING ~s", AMBER_ACCENT, AMBER_ACCENT)
    };
    if cap.contested {
        if rel_prog < 0.0 {
            fill_col = foe_col;
        }
        border_col = b.pulse_col(AMBER_ACCENT, false);
    }

    b.box_ui(x, y, 286.0, 44.0, GLASS_DARK, border_col, BOX_PANEL);
    b.fmt_txt(x + 10.0, y + 6.0, border_col, S10, pat, &[], cap.name);
    b.num1(
        x + 276.0,
        y + 6.0,
        TEXT_WHITE,
        S11 | ALIGN_RIGHT,
        "~00%",
        cap.progress.abs() * 100.0,
    );
    b.bar(
        x + 10.0,
        y + 18.5,
        266.0,
        8.0,
        cap.progress.abs(),
        fill_col,
        8 << 1,
    );

    let py = y + 32.0;
    for (cnt, sx, step, col) in [
        (cap.friendly_count, x + 14.0, 9.0, my_col),
        (cap.enemy_count, x + 272.0, -9.0, foe_col),
    ] {
        for i in 0..cnt.min(6) {
            b.circle(sx + (i as f32) * step, py + 3.0, 3.0, col, 0.0);
        }
    }
    b.fmt_txt(
        cx,
        py,
        TEXT_MUTED,
        S10 | ALIGN_CENTER,
        "~00 VS ~00",
        &[cap.friendly_count as f32, cap.enemy_count as f32],
        "",
    );
}

/// Sleek glowing off-screen directional edge chevrons clamped safely within viewport margins.
pub(super) fn draw_offscreen_markers(b: &mut HudBuilder<'_>, hud: &HudState, top_safe_y: f32) {
    let (vw, vh) = (b.vw, b.vh);
    let (cx, cy) = (vw * 0.5, vh * 0.5);
    let right_pad = if hud.in_ship { 142.0 } else { 82.0 };

    for m in hud.offscreen_markers.iter().take(4) {
        let (dx, dy) = (m.angle_rad.sin(), -m.angle_rad.cos());
        let px = clamp(cx + dx * vw * 0.43, 34.0, vw - right_pad);
        let min_y = if (px - cx).abs() < 185.0 {
            top_safe_y + 12.0
        } else {
            114.0
        };
        let py = clamp(cy + dy * vh * 0.37, min_y, vh - 168.0);

        let mc = match m.kind {
            OffscreenMarkerKind::NearestPad => CYAN_ACCENT,
            OffscreenMarkerKind::ContestedCp => AMBER_ACCENT,
            OffscreenMarkerKind::LockedTarget | OffscreenMarkerKind::CapitalCruiser => {
                faction_col(m.faction)
            }
        };
        let col = if m.kind == OffscreenMarkerKind::NearestPad {
            CYAN_ACCENT
        } else {
            b.pulse_col(mc, false)
        };
        b.chevron(px, py, dx, dy, 10.0, 2.25, col);

        b.fmt_buf(
            if m.label.is_empty() {
                "~00M"
            } else {
                "~s ~00M"
            },
            &[m.distance_m],
            m.label,
        );
        let lw = b.measure_n(b.buf.len, 1.0) + 10.0;
        let lx = clamp(
            px - lw * 0.5 - dx * (lw * 0.5 + 14.0),
            14.0,
            vw - right_pad - lw + 4.0,
        );
        let ly = clamp(py - 6.5 - dy * 18.5, min_y, vh - 164.0);
        b.text_box(
            lx,
            ly,
            13.0,
            10.0,
            GLASS_DARK,
            col,
            col,
            tb_meta(BOX_CHIP, ALIGN_LEFT, 8),
        );
    }
}

/// Rising, fading floating combat score popups offset cleanly right of center reticle.
pub(super) fn draw_score_popups(b: &mut HudBuilder<'_>, hud: &HudState) {
    let (x, base_y) = (b.vw * 0.5 + 132.0, b.vh * 0.5 - 24.0);
    for (idx, sp) in hud.score_popups.iter().take(4).enumerate() {
        let fade = saturate(1.0 - (sp.age_sec - 1.45) / 0.95);
        if fade > 0.02 {
            b.fmt_buf("~+ ~s", &[sp.points as f32], sp.text);
            b.feed_card(
                x,
                base_y - sp.age_sec * 16.0 + (idx as f32) * 21.0,
                S11,
                fade,
                faction_col(sp.faction),
                false,
            );
        }
    }
}

#[inline(never)]
fn draw_stat_row(
    b: &mut HudBuilder<'_>,
    dy: f32,
    lbl: &str,
    col: u32,
    frac: f32,
    val: f32,
    pat: &str,
) {
    let seg = dy < 35.0;
    let (px, y) = (b.vw - 302.0, b.vh - 164.0 + dy);
    b.t1(px + 12.0, y, col, lbl);
    b.bar(
        px + 44.0,
        y - 0.5,
        186.0,
        if seg { 7.0 } else { 6.0 },
        frac,
        col,
        if seg { 5 << 1 } else { 0 },
    );
    b.num1(
        px + 275.0,
        y,
        if seg { TEXT_WHITE } else { TEXT_MUTED },
        S10 | ALIGN_RIGHT,
        pat,
        if val < 0.0 {
            saturate(frac) * 100.0
        } else {
            val
        },
    );
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn draw_shield_strip(
    b: &mut HudBuilder<'_>,
    px: f32,
    y: f32,
    lbl: &str,
    col: u32,
    frac: f32,
    bar_flags: u8,
    right_col: u32,
    pat: &str,
    val: f32,
) {
    b.box_ui(px, y, 286.0, 16.0, GLASS_DARK, ca(col, 185), BOX_CHIP);
    b.t1(px + 10.0, y + 2.5, col, lbl);
    b.bar(px + 56.0, y + 5.5, 162.0, 5.0, frac, col, bar_flags);
    b.num1(px + 275.0, y + 2.5, right_col, S10 | ALIGN_RIGHT, pat, val);
}

/// Sleek redesigned bottom-right Status & Loadout Cluster with prominent 2.0x HP headline,
/// separated cyan Shield bar, thick segmented HP gauge, ordnance, and contextual hints.
pub(super) fn draw_status_cluster(b: &mut HudBuilder<'_>, hud: &HudState, accent: u32) {
    const OPS: [Op; 3] = [
        op_panel(0.0, 0.0, 286.0, 148.0, GLASS_BG, 0, 0, BOX_PANEL),
        op_rect(0, 10.0, 36.0, 266.0, 30.0, GLASS_DARK, 214, 2.5),
        op_rect(0, 10.0, 99.0, 266.0, 19.0, GLASS_DARK, 194, 2.5),
    ];
    let (px, py) = (b.vw - 302.0, b.vh - 164.0);

    // Compact Score / Next Bonus Class Unlock readout directly above the status cluster
    let sy = py - 22.0;
    let slot6_cls = crate::sim::shields::class_for_slot(hud.player_faction, 5);
    let jet_ok = class_unlocked(hud, InfantryClass::Jet);
    let inf_ok = class_unlocked(hud, slot6_cls);
    let (s_col, s_frac, s_pat) = if !jet_ok {
        (
            CYAN_ACCENT,
            hud.player_score as f32 / 400.0,
            "PTS ~00 // JET 400",
        )
    } else if !inf_ok {
        (
            AMBER_ACCENT,
            hud.player_score as f32 / 750.0,
            if slot6_cls == InfantryClass::Aegis {
                "PTS ~00 // AEG 750"
            } else {
                "PTS ~00 // INF 750"
            },
        )
    } else {
        (ELITE_GOLD, 1.0, "PTS ~00 // ELITE")
    };
    b.box_ui(px, sy, 286.0, 18.0, GLASS_DARK, ca(s_col, 180), BOX_CHIP);
    b.num1(
        px + 10.0,
        sy + 3.5,
        s_col,
        S10,
        s_pat,
        hud.player_score as f32,
    );
    b.bar(px + 178.0, sy + 6.5, 98.0, 5.0, s_frac, s_col, 0);

    // Physical shield integrity gauges (`R-SHD` / `DOME`) stacked cleanly above Score strip
    let mut stack_y = sy - 20.0;
    if !hud.in_ship && !hud.in_tank && hud.riot_shield_max_hp > 0.0 {
        let r_frac = saturate(hud.riot_shield_hp / hud.riot_shield_max_hp.max(1.0));
        let broken = hud.riot_shield_hp <= 0.0;
        let r_col = if broken {
            RED_ACCENT
        } else if hud.riot_shield_active {
            CYAN_ACCENT
        } else {
            TEXT_MUTED
        };
        draw_shield_strip(
            b,
            px,
            stack_y,
            "R-SHD",
            r_col,
            r_frac,
            4 << 1,
            if broken { RED_ACCENT } else { TEXT_WHITE },
            if broken { "BRK" } else { "~00" },
            hud.riot_shield_hp.max(0.0),
        );
        stack_y -= 18.0;
    }
    if hud.dome_shield_ttl > 0.0 && hud.dome_shield_max_hp > 0.0 {
        let d_frac = saturate(hud.dome_shield_hp / hud.dome_shield_max_hp.max(1.0));
        let d_col = if d_frac < 0.30 {
            AMBER_ACCENT
        } else {
            0x4FE8_FFFA
        };
        draw_shield_strip(
            b,
            px,
            stack_y,
            "DOME",
            d_col,
            d_frac,
            0,
            d_col,
            "~00S",
            hud.dome_shield_ttl.ceil(),
        );
    }

    b.run_ops(px, py, accent, &OPS);
    let tier_col = match hud.weapon_tier {
        AwardTier::Mk3 => ELITE_GOLD,
        AwardTier::Mk2 => CYAN_ACCENT,
        AwardTier::Mk1 => TEXT_MUTED,
    };
    let header = if hud.in_ship {
        if hud.weapon_name.is_empty() {
            "STARFIGHTER"
        } else {
            hud.weapon_name
        }
    } else if hud.in_tank {
        if hud.weapon_name.is_empty() {
            "HOVER TANK"
        } else {
            hud.weapon_name
        }
    } else {
        hud.player_class.name()
    };
    b.txt(px + 12.0, py + 8.0, accent, header, S13);

    if !hud.in_ship && !hud.in_tank {
        let wname = if hud.weapon_name.is_empty() {
            "PULSE RIFLE"
        } else {
            hud.weapon_name
        };
        b.set_str(hud.weapon_tier.badge());
        let bw = b.text_box(
            px + 276.0,
            py + 6.5,
            14.0,
            10.0,
            if hud.weapon_tier == AwardTier::Mk3 {
                0x3624_04EB
            } else {
                GLASS_DARK
            },
            tier_col,
            tier_col,
            tb_meta(BOX_CHIP, ALIGN_RIGHT, 8),
        );
        b.txt(
            px + 272.0 - bw,
            py + 9.5,
            if hud.weapon_tier == AwardTier::Mk3 {
                0xFFF0_B0FA
            } else {
                TEXT_WHITE
            },
            wname,
            S10 | ALIGN_RIGHT,
        );
    } else {
        let reg_col = ALT_BANDS[regime_idx(hud.regime)].2;
        b.set_str(hud.regime.label());
        b.text_box(
            px + 276.0,
            py + 6.5,
            14.0,
            12.0,
            GLASS_DARK,
            reg_col,
            reg_col,
            tb_meta(BOX_CHIP, ALIGN_RIGHT, 8),
        );
    }

    draw_stat_row(
        b,
        24.5,
        "SHD",
        CYAN_ACCENT,
        hud.player_shield / hud.player_max_shield.max(1.0),
        hud.player_shield,
        "~00",
    );

    let hp_frac = saturate(hud.player_health / hud.player_max_health.max(1.0));
    let hp_col = b.hp_col(hp_frac);
    b.rect(px + 10.0, py + 36.0, 3.0, 30.0, hp_col, 1.0);
    if hp_frac <= 0.30 {
        b.rbox(px + 10.0, py + 36.0, 266.0, 30.0, hp_col, 2.5, 1.25);
    }
    b.txt(px + 18.0, py + 47.0, hp_col, "HP", S11);
    b.bar(px + 44.0, py + 44.0, 168.0, 14.0, hp_frac, hp_col, 5 << 1);
    b.num1(
        px + 271.0,
        py + 44.0,
        hp_col,
        S20 | ALIGN_RIGHT,
        "~00",
        hud.player_health.max(0.0),
    );

    draw_stat_row(
        b,
        72.0,
        "WPN",
        b.heat_col(hud),
        hud.weapon_heat,
        -1.0,
        "~00%",
    );
    let (lbl, col, frac, val, pat) = if hud.in_ship {
        (
            "BST",
            b.boost_col(hud),
            hud.boost,
            hud.ammo.max(0) as f32,
            if hud.secondary_name == "PROTON TORPEDO" {
                "TRP ~00"
            } else {
                "MSL ~00"
            },
        )
    } else if hud.in_tank {
        ("BST", b.boost_col(hud), hud.boost, -1.0, "~00%")
    } else if hud.player_class == InfantryClass::Jet || hud.jet_fuel < 0.99 {
        (
            "JET",
            if hud.jet_fuel > 0.25 {
                CYAN_ACCENT
            } else {
                AMBER_ACCENT
            },
            hud.jet_fuel,
            -1.0,
            "~00%",
        )
    } else {
        ("STM", GREEN_ACCENT, hud.stamina, -1.0, "~00%")
    };
    draw_stat_row(b, 85.0, lbl, col, frac, val, pat);

    let ord_y = py + 99.0;
    let ready = hud.secondary_cooldown <= 0.05;
    if !hud.in_ship && !hud.in_tank && hud.cloak_frac > 0.01 {
        let cloak_col = 0x6EE0_FFF5;
        b.t1(px + 15.0, ord_y + 3.5, cloak_col, "OPTICAL CAMO ACTIVE");
        b.num1(
            px + 271.0,
            ord_y + 3.5,
            cloak_col,
            S10 | ALIGN_RIGHT,
            "~00%",
            saturate(hud.cloak_frac) * 100.0,
        );
        b.bar(
            px + 15.0,
            ord_y + 13.5,
            256.0,
            3.0,
            hud.cloak_frac,
            cloak_col,
            0,
        );
    } else if hud.in_tank {
        let ord_col = if ready { GREEN_ACCENT } else { AMBER_ACCENT };
        b.t1(
            px + 15.0,
            ord_y + 3.5,
            ord_col,
            mode_str(
                hud,
                if ready { "CANNON RDY" } else { "CANNON" },
                if ready {
                    "[RT] CANNON RDY"
                } else {
                    "[RT] CANNON"
                },
                if ready {
                    "[F/LMB] CANNON RDY"
                } else {
                    "[F/LMB] CANNON"
                },
            ),
        );
        if ready {
            b.txt(
                px + 271.0,
                ord_y + 3.5,
                TEXT_MUTED,
                if hud.secondary_name.is_empty() {
                    "HEAVY"
                } else {
                    hud.secondary_name
                },
                S10 | ALIGN_RIGHT,
            );
        } else {
            b.num1(
                px + 271.0,
                ord_y + 3.5,
                AMBER_ACCENT,
                S10 | ALIGN_RIGHT,
                "~01S",
                hud.secondary_cooldown,
            );
        }
        b.bar(
            px + 15.0,
            ord_y + 13.5,
            256.0,
            3.0,
            saturate(1.0 - hud.secondary_cooldown / 1.15),
            ord_col,
            0,
        );
    } else {
        let ord_col = if ready { accent } else { TEXT_MUTED };
        b.fmt_txt(
            px + 15.0,
            ord_y + 3.5,
            ord_col,
            S10,
            mode_str(
                hud,
                "~s",
                "[RB] ~s",
                if hud.in_ship { "[Q/RMB] ~s" } else { "[Q] ~s" },
            ),
            &[],
            if hud.secondary_name.is_empty() {
                "ORDNANCE"
            } else {
                hud.secondary_name
            },
        );
        b.num1(
            px + 271.0,
            ord_y + 3.5,
            if ready { GREEN_ACCENT } else { AMBER_ACCENT },
            S10 | ALIGN_RIGHT,
            if ready { "RDY" } else { "~00S" },
            hud.secondary_cooldown.ceil(),
        );
        b.bar(
            px + 15.0,
            ord_y + 13.5,
            256.0,
            3.0,
            saturate(1.0 - hud.secondary_cooldown * 0.125),
            ord_col,
            0,
        );
    }

    let foot_y = py + 125.0;
    if hud.is_touch_only() {
        b.t1(
            px + 12.0,
            foot_y,
            TEXT_MUTED,
            if hud.in_ship {
                "STARFIGHTER"
            } else if hud.in_tank {
                "HOVER TANK"
            } else {
                hud.player_class.name()
            },
        );
        b.num1(
            px + 275.0,
            foot_y,
            accent,
            S10 | ALIGN_RIGHT,
            "K ~00",
            hud.player_kills as f32,
        );
    } else if !hud.in_ship && !hud.in_tank && hud.can_switch_class {
        for i in 0..6 {
            let cls = crate::sim::shields::class_for_slot(hud.player_faction, i);
            let unlocked = class_unlocked(hud, cls);
            let col = if cls == hud.player_class {
                CYAN_ACCENT
            } else if !unlocked {
                ca(TEXT_MUTED, 92)
            } else if cls.unlock_threshold() > 0 {
                AMBER_ACCENT
            } else {
                TEXT_MUTED
            };
            b.tc1(
                px + 28.0 + (i as f32) * 46.0,
                foot_y,
                col,
                crate::sim::shields::class_short_tag(hud.player_faction, i),
            );
        }
    } else {
        b.t1(
            px + 12.0,
            foot_y,
            TEXT_MUTED,
            if hud.using_gamepad {
                if hud.in_ship || hud.in_tank {
                    "RT FIRE RB MSL LT BST X EXIT"
                } else {
                    "RT FIRE LT ADS RB SEC LB ROLL"
                }
            } else if hud.in_ship {
                "[F] FIRE [X] LOCK [Q] MSL"
            } else if hud.in_tank {
                "[F] CAN [X] LOCK [Q] MSL"
            } else if hud.player_class == InfantryClass::Jet {
                "[F] FIRE [X] TGT [C] DASH"
            } else {
                "[F] FIRE [X] TGT [Z] ADS"
            },
        );
        b.num1(
            px + 275.0,
            foot_y,
            accent,
            S10 | ALIGN_RIGHT,
            "K ~00",
            hud.player_kills as f32,
        );
    }
}

pub(super) fn draw_kill_feed(b: &mut HudBuilder<'_>, hud: &HudState) {
    let mut y = 14.0;
    for entry in hud.kill_feed.iter().rev().take(4) {
        let fade = clamp(1.0 - (entry.age_sec - 4.5) * 0.5, 0.0, 1.0);
        if fade > 0.02 {
            b.set_str(&entry.text);
            b.feed_card(b.vw - 14.0, y, S10, fade, faction_col(entry.faction), true);
            y += 21.5;
        }
    }
}

pub(super) fn draw_telemetry_card(b: &mut HudBuilder<'_>, hud: &HudState) {
    const OPS: [Op; 2] = [
        op_panel(
            0.0,
            0.0,
            264.0,
            148.0,
            GLASS_DARK,
            GREEN_ACCENT,
            0,
            BOX_PANEL,
        ),
        op_rect(0, 10.0, 1.0, 244.0, 2.0, GREEN_ACCENT, 0, 1.0),
    ];
    const ROWS: [(&str, u32, usize); 7] = [
        ("TELEMETRY [F3]", GREEN_ACCENT, 0),
        ("FPS ~51   FRAME ~52 MS", TEXT_WHITE, 0),
        ("P50 ~41  P95 ~41  P99 ~41", TEXT_MUTED, 2),
        ("SIM ~42 MS   RND ~42 MS", TEXT_MUTED, 5),
        ("DRAWS ~30    INST ~50", CYAN_ACCENT, 7),
        ("ALT ~50M   [~s]", 0, 9),
        ("POS ~00, ~00, ~00", TEXT_MUTED, 10),
    ];
    let t = &hud.telemetry_snapshot;
    b.run_ops(14.0, 14.0, 0, &OPS);

    let vals = [
        t.fps,
        t.frame_ms,
        t.p50_ms,
        t.p95_ms,
        t.p99_ms,
        t.sim_ms,
        t.render_ms,
        t.draw_calls as f32,
        t.instances as f32,
        t.altitude_m,
        t.player_pos.x,
        t.player_pos.y,
        t.player_pos.z,
    ];
    for (i, &(pat, c, off)) in ROWS.iter().enumerate() {
        b.fmt_txt(
            24.0,
            23.5 + (i as f32) * 16.5,
            if c == 0 {
                ALT_BANDS[regime_idx(t.regime)].2
            } else {
                c
            },
            if i == 0 { S12 } else { S11 },
            if i == 0 && hud.is_touch_only() {
                "TELEMETRY"
            } else {
                pat
            },
            vals.get(off..).unwrap_or(&[]),
            t.regime.label(),
        );
    }
    b.fmt_txt(
        24.0,
        23.5 + 7.0 * 16.5,
        CYAN_ACCENT,
        S11,
        "SEED ~00  ~s",
        &[(hud.map_seed % 1_000_000) as f32],
        hud.biome_label,
    );
}
