//! Galactic Campaign HUD overlays: Campaign Entry, 2D Projected Tactical Sector Map,
//! Planet/Site Inspect & Drop Panel, Repair/Unlocks/Orders Bay, and Battle Debrief (PRD 069).
//!
//! Strictly zero heap allocations, pure uppercase ASCII (`32..=95`), and PRD 064 touch-only
//! compliant (zero keyboard key prefixes when `hud.is_touch_only()`).

use super::widgets::{
    ALIGN_CENTER, ALIGN_RIGHT, AMBER_ACCENT, BOX_CHIP, BOX_PANEL, BTN_AMBER, BTN_BACK, BTN_DANGER,
    BTN_GREEN, BTN_PRIMARY, BtnTheme, CYAN_ACCENT, DARK_PILL, DOMINION_LABEL, DOMINION_RED,
    ELITE_GOLD, F_VH, F_VW, GLASS_BG, GLASS_BORDER, GLASS_DARK, GREEN_ACCENT, HudBuilder, Op,
    RED_ACCENT, S10, S11, S12, S13, S15, S20, S45, StrBuf, TEXT_MUTED, TEXT_WHITE, VANGUARD_BLUE,
    VANGUARD_LABEL, ca, draw_menu_button, draw_modal_frame, faction_col, mode_str, op_rect,
    tb_meta,
};
use crate::campaign::{
    COST_ELITE_LICENSE, COST_HULL_REPAIR, COST_JET_LICENSE, COST_MK2_MASTERY,
    COST_ORDER_COVERT_SABOTAGE, COST_ORDER_ORBITAL_BARRAGE, COST_ORDER_REINFORCEMENTS,
    COST_SUBSYSTEM_REPAIR, CampaignEndState, FleetOrders, HUB_APPROACH_RANGE_M, MAX_LANES,
    MAX_PLANETS, PlanetOwner, PlanetPerk, PlanetTier, SUB_ALL_MASK, SUB_BRIDGE, SUB_ENGINES,
    SUB_SHIELD_GEN, SUB_TURRETS, UNLOCK_ELITE, UNLOCK_JET,
};
use crate::types::{CampaignHud, Faction, GamePhase, HudState, menu_layout};

const BTN_GOLD: BtnTheme = BtnTheme(0x2C20_08E8, 0x4733_10F4, AMBER_ACCENT, ELITE_GOLD);
const BTN_TAB_ON: BtnTheme = BtnTheme(0x1440_6EE8, 0x1A52_8BF4, CYAN_ACCENT, TEXT_WHITE);
const BTN_TAB_OFF: BtnTheme = BtnTheme(0x0713_24E0, 0x1027_45EC, GLASS_BORDER, TEXT_MUTED);
const BTN_DISABLED: BtnTheme = BtnTheme(0x0910_1AD8, 0x0910_1AD8, GLASS_BORDER, TEXT_MUTED);

#[inline(never)]
fn push_hex_seed(buf: &mut StrBuf, mut val: u64) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut digits = [0u8; 16];
    let mut n = 0usize;
    if val == 0 {
        digits[0] = b'0';
        n = 1;
    } else {
        while val > 0 && n < 8 {
            digits[n] = HEX[(val & 0xF) as usize];
            val >>= 4;
            n += 1;
        }
    }
    while n > 0 {
        n -= 1;
        buf.push(digits[n]);
    }
}

#[inline]
fn owner_color(owner: PlanetOwner) -> u32 {
    match owner {
        PlanetOwner::Vanguard => VANGUARD_BLUE,
        PlanetOwner::Dominion => DOMINION_RED,
        PlanetOwner::Neutral => 0xC8BC_84FA,
    }
}

#[inline]
fn perk_effect_label(perk: PlanetPerk) -> &'static str {
    match perk {
        PlanetPerk::Shipyard => "+25% HULL +1 SUB AFTER BATTLE",
        PlanetPerk::Munitions => "+15% TICKETS ON ADJ BATTLES",
        PlanetPerk::Refinery => "+80 CR PASSIVE SUPPLY",
        PlanetPerk::SpecOpsAcademy => "FREE JET UNLOCK IN BATTLE",
        PlanetPerk::SensorRelay => "REVEALS RAID TARGET +1 CP",
    }
}

/// Top-level dispatcher for `GamePhase::Campaign`.
#[inline(never)]
pub(super) fn draw_campaign_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    let default_ch = CampaignHud::default();
    let ch = hud.campaign_hud.as_deref().unwrap_or(&default_ch);

    if ch.entry_open || !ch.active {
        draw_campaign_entry_overlay(b, hud, ch);
        return;
    }
    if !ch.map_open {
        draw_campaign_hub_overlay(b, hud, ch);
        return;
    }
    draw_campaign_sector_map_overlay(b, hud, ch);
}

/// 3D Free-Roam Sector Flight Hub HUD overlay (PRD 069 Slice 3):
/// - `HUD_MODE_DIAMOND` pips for all visible planets (`< 400` total quads even at `N = 24`!).
/// - Full floating dispatch cards ONLY for hovered / approached / selected `1-2` planets.
/// - Clean corner `MAP`, `DROP IN` / `CRUISE`, and `TITLE` buttons with zero keyboard prefixes on touch.
#[inline(never)]
fn draw_campaign_hub_overlay(b: &mut HudBuilder<'_>, hud: &HudState, ch: &CampaignHud) {
    use menu_layout::{CampaignHubHit as Hit, CampaignHubLayout};

    let layout = CampaignHubLayout::from_logical(b.vw, b.vh, b.s);
    let n = (ch.planet_count as usize).min(MAX_PLANETS);
    let hov = ch.hovered_btn;
    let sel_idx = (ch.selected_node as usize).min(n.saturating_sub(1));
    let focus_idx = ch
        .hub_approached_node
        .map_or(sel_idx, |a| (a as usize).min(n.saturating_sub(1)));

    // ------------------------------------------------------------------------
    // 1. Projected 2D Diamond Pips for All Visible Worlds + Max 2 Detail Cards
    // ------------------------------------------------------------------------
    let mut cards_drawn = 0usize;
    let hov_node = ch.hovered_node.map(|h| h as usize);
    for (i, p) in ch.planets.iter().enumerate().take(n) {
        let Some(sp) = p.screen_pos else {
            continue;
        };
        let px = sp.x * b.vw;
        let py = sp.y * b.vh;
        // Keep pins clear of top header & bottom action strip
        if py < 56.0 || py > b.vh - 76.0 {
            continue;
        }
        let col = owner_color(p.owner);
        let is_def = ch.defense_node == Some(i as u8);
        let is_focus = i == focus_idx;
        let is_hovered = hov_node == Some(i);
        let is_sensor = ch.has_sensor_relay && ch.ai_target_node == Some(i as u8);

        // Crisp `HUD_MODE_DIAMOND` pip (negative radius emits HUD_MODE_DIAMOND in HudBuilder::circle)
        let r = if is_focus || is_hovered || is_def {
            -7.5
        } else {
            -5.5
        };
        b.circle(px, py, r, col, 0.0);
        if is_def {
            b.circle(
                px,
                py,
                -(12.5 + b.pulse * 2.5),
                b.pulse_col(AMBER_ACCENT, true),
                0.72,
            );
        } else if is_focus || is_hovered {
            b.circle(px, py, -11.5, ELITE_GOLD, 0.76);
        } else if p.drop_ready || p.patrol_ready || is_sensor {
            b.circle(
                px,
                py,
                -8.8,
                if is_sensor {
                    AMBER_ACCENT
                } else if p.patrol_ready {
                    ca(GREEN_ACCENT, 175)
                } else {
                    ca(TEXT_WHITE, 165)
                },
                0.78,
            );
        }

        // Full floating planet/dispatch card ONLY for hovered / approached / selected 1-2 worlds!
        let show_card = cards_drawn < 2 && (is_focus || is_hovered || (is_def && cards_drawn == 0));
        if show_card {
            cards_drawn += 1;
            let cw = 236.0f32;
            let ch_box = 44.0f32;
            let cx = if px + 18.0 + cw < b.vw - 16.0 {
                px + 16.0
            } else {
                (px - 16.0 - cw).max(16.0)
            };
            let cy = (py - ch_box * 0.5).clamp(60.0, b.vh - 118.0);
            let bd = if is_def {
                b.pulse_col(AMBER_ACCENT, true)
            } else if is_focus {
                ELITE_GOLD
            } else {
                col
            };
            b.box_ui(cx, cy, cw, ch_box, GLASS_DARK, bd, BOX_CHIP);
            b.txt(cx + 8.0, cy + 6.0, TEXT_WHITE, p.name(), S11);

            // Compact distance tag on top-right of card
            b.buf.clear();
            b.buf.push_int(p.distance_m.round());
            b.buf.push_str("M");
            b.flush(cx + cw - 8.0, cy + 7.0, CYAN_ACCENT, S10 | ALIGN_RIGHT);

            // 1-line Frontier Dispatch + Site Role tag
            b.buf.clear();
            b.buf.push_str(p.dispatch);
            if p.site_count > 0 {
                b.buf.push_str(" / ");
                b.buf.push_str(p.sites[0].role.label());
            }
            b.flush(
                cx + 8.0,
                cy + 24.0,
                if is_def { AMBER_ACCENT } else { TEXT_MUTED },
                S10,
            );
        }
    }

    // ------------------------------------------------------------------------
    // 2. Top Header Status Pill + Slipstream / Battle-Scar Indicators + TITLE
    // ------------------------------------------------------------------------
    let hp = layout.header_pill;
    b.box_rect(hp, GLASS_DARK, CYAN_ACCENT, BOX_CHIP);
    b.buf.clear();
    b.buf.push_str(ch.player_faction.name());
    b.buf.push_str(" // T");
    b.buf.push_int(ch.turn as f32);
    b.buf.push_str(" // ");
    b.buf.push_int(ch.player_worlds as f32);
    b.buf.push(b'/');
    b.buf.push_int(ch.planet_count.max(1) as f32);
    b.flush(hp.x + 12.0, hp.y + 12.0, TEXT_WHITE, S12);

    b.buf.clear();
    b.buf.push_int(ch.credits as f32);
    b.buf.push_str(" CR");
    b.flush(
        hp.x + hp.w - 12.0,
        hp.y + 12.0,
        ELITE_GOLD,
        S12 | ALIGN_RIGHT,
    );

    // Slipstream 2.2X / Boost indicator chip right below header
    if ch.hub_in_slipstream {
        b.chip_str(
            hp.x,
            hp.y + hp.h + 6.0,
            18.0,
            14.0,
            0x0B2B_42E8,
            CYAN_ACCENT,
            CYAN_ACCENT,
            tb_meta(BOX_CHIP, 0, 10),
            "SLIPSTREAM 2.2X",
        );
    } else if ch.player_flagship.has_scars() {
        b.chip_str(
            hp.x,
            hp.y + hp.h + 6.0,
            18.0,
            14.0,
            0x3212_0EE6,
            AMBER_ACCENT,
            AMBER_ACCENT,
            tb_meta(BOX_CHIP, 0, 10),
            "FLAGSHIP SCARS",
        );
    } else if !ch.notice.is_empty() {
        b.chip_str(
            hp.x,
            hp.y + hp.h + 6.0,
            18.0,
            14.0,
            GLASS_DARK,
            CYAN_ACCENT,
            AMBER_ACCENT,
            tb_meta(BOX_CHIP, 0, 10),
            ch.notice,
        );
    }

    draw_menu_button(
        b,
        layout.save_title_btn,
        mode_str(hud, "TITLE", "[B] TITLE", "[ESC] TITLE"),
        BTN_BACK,
        S11,
        hov == Some(Hit::SaveTitle.as_u8()),
    );

    // ------------------------------------------------------------------------
    // 3. Bottom Corner Action Buttons (`MAP` + `DROP IN` / `CRUISE` / `AUTOPILOT`)
    // ------------------------------------------------------------------------
    draw_menu_button(
        b,
        layout.map_btn,
        mode_str(hud, "MAP", "[X] MAP", "[M] MAP / BAY"),
        BTN_PRIMARY,
        S13,
        hov == Some(Hit::MapBtn.as_u8()),
    );

    if let Some(ap_idx) = ch.hub_autopilot_target
        && (ap_idx as usize) < n
    {
        let ap_btn = layout.drop_btn;
        b.box_rect(ap_btn, 0x0924_3AE8, CYAN_ACCENT, BOX_PANEL);
        b.bar(
            ap_btn.x + 10.0,
            ap_btn.y + ap_btn.h - 10.0,
            ap_btn.w - 20.0,
            4.0,
            ch.hub_autopilot_frac,
            CYAN_ACCENT,
            0,
        );
        b.txt(
            ap_btn.x + ap_btn.w * 0.5,
            ap_btn.y + 10.0,
            CYAN_ACCENT,
            mode_str(
                hud,
                "CRUISING // TAP STOP",
                "[B] CANCEL CRUISE",
                "[ESC] CANCEL",
            ),
            S11 | ALIGN_CENTER,
        );
    } else if n > 0 {
        let fp = &ch.planets[focus_idx];
        let is_def = ch.defense_node == Some(focus_idx as u8);
        let is_near = fp.distance_m <= HUB_APPROACH_RANGE_M;
        let can_land = fp.drop_ready || fp.patrol_ready;

        if can_land && is_near && fp.site_count >= 2 {
            let si = (ch.selected_site as usize).min((fp.site_count as usize).saturating_sub(1));
            let st = layout.site_toggle_btn;
            let st_hov = hov == Some(Hit::SiteToggle.as_u8());
            b.box_rect(
                st,
                if st_hov { 0x1438_5EE8 } else { GLASS_DARK },
                CYAN_ACCENT,
                BOX_CHIP,
            );
            b.buf.clear();
            b.buf.push_str(fp.sites[si].name());
            b.flush(
                st.x + st.w * 0.5,
                st.y + 10.0,
                TEXT_WHITE,
                S10 | ALIGN_CENTER,
            );
        }

        if can_land && is_near {
            let (lbl, theme) = if is_def {
                (
                    mode_str(hud, "DEFEND", "[A] DEFEND", "[E] DEFEND"),
                    BTN_AMBER,
                )
            } else if fp.patrol_ready {
                (
                    mode_str(
                        hud,
                        "LAND / PATROL",
                        "[A] LAND / PATROL",
                        "[E] LAND / PATROL",
                    ),
                    BTN_GREEN,
                )
            } else {
                (
                    mode_str(hud, "DROP IN", "[A] DROP IN", "[E] DROP IN"),
                    BTN_GOLD,
                )
            };
            draw_menu_button(
                b,
                layout.drop_btn,
                lbl,
                theme,
                S13,
                hov == Some(Hit::DropBtn.as_u8()),
            );
        } else if !is_near {
            draw_menu_button(
                b,
                layout.drop_btn,
                mode_str(hud, "CRUISE", "[A] CRUISE", "[E] CRUISE"),
                BTN_PRIMARY,
                S13,
                hov == Some(Hit::DropBtn.as_u8()),
            );
        }
    }

    // Compact bottom-center flight guide (100% PRD 064 touch-only clean!)
    let hint = mode_str(
        hud,
        "DRAG ORBIT // TAP PLANET",
        "[LS] FLY  [RT] BOOST",
        "W/S THRUST  A/D TURN  SHIFT BOOST",
    );
    b.txt(
        b.vw * 0.5,
        b.vh - 28.0,
        TEXT_MUTED,
        hint,
        S10 | ALIGN_CENTER,
    );
}

#[inline(never)]
fn draw_campaign_entry_overlay(b: &mut HudBuilder<'_>, hud: &HudState, ch: &CampaignHud) {
    use menu_layout::{CampaignEntryButton as Btn, CampaignEntryLayout};

    let layout = CampaignEntryLayout::from_logical(b.vw, b.vh, b.s);
    let m = layout.modal;
    let hov = ch.hovered_btn;

    draw_modal_frame(b, m, 188, AMBER_ACCENT, 24.0, 56.0, 442.0);
    b.txt(m.x + 24.0, m.y + 18.0, TEXT_WHITE, "GALACTIC CAMPAIGN", S20);
    b.txt(
        m.x + m.w - 24.0,
        m.y + 23.0,
        ELITE_GOLD,
        "FRONTIER ADVENTURE",
        S11 | ALIGN_RIGHT,
    );

    // Top save card: Continue existing run OR prompt to configure new galaxy
    let sc = layout.save_card;
    b.box_rect(
        sc,
        if ch.has_save {
            0x0A22_38E8
        } else {
            0x0610_1EE0
        },
        if ch.has_save {
            GREEN_ACCENT
        } else {
            GLASS_BORDER
        },
        BOX_PANEL,
    );
    if ch.has_save {
        b.txt(
            sc.x + 16.0,
            sc.y + 12.0,
            GREEN_ACCENT,
            "SAVED CAMPAIGN",
            S12,
        );
        b.buf.clear();
        b.buf.push_str(ch.save_faction.name());
        b.buf.push_sep(ch.save_size.label());
        b.buf.push_sep(ch.save_diff.label());
        b.flush(sc.x + 16.0, sc.y + 34.0, TEXT_WHITE, S12);

        b.buf.clear();
        b.buf.push_str("TURN ");
        b.buf.push_int(ch.save_turn as f32);
        b.buf.push_str(" // WORLDS ");
        b.buf.push_int(ch.save_worlds_held as f32);
        b.buf.push(b'/');
        b.buf.push_int(ch.save_worlds_total.max(1) as f32);
        b.buf.push_str(" // ");
        b.buf.push_int(ch.save_credits as f32);
        b.buf.push_str(" CR");
        b.flush(sc.x + 16.0, sc.y + 56.0, CYAN_ACCENT, S11);

        draw_menu_button(
            b,
            layout.continue_btn,
            mode_str(hud, "CONTINUE", "[A] CONTINUE", "[C] CONTINUE"),
            BTN_GREEN,
            S13,
            hov == Some(Btn::Continue as u8),
        );
    } else {
        b.txt(
            sc.x + sc.w * 0.5,
            sc.y + 24.0,
            TEXT_WHITE,
            "NO SAVED CAMPAIGN DETECTED",
            S13 | ALIGN_CENTER,
        );
        b.txt(
            sc.x + sc.w * 0.5,
            sc.y + 48.0,
            TEXT_MUTED,
            "CONFIGURE SECTOR SIZE, DIFFICULTY, FACTION & SEED BELOW",
            S10 | ALIGN_CENTER,
        );
    }

    b.t1(m.x + 24.0, m.y + 168.0, CYAN_ACCENT, "NEW GALAXY SETUP");

    // 2x2 Config Tiles
    let (size_val, size_sub) = match ch.draft_size {
        crate::campaign::SectorSize::Small => ("SMALL", "5-7 WORLDS // FAST RUN"),
        crate::campaign::SectorSize::Medium => ("MEDIUM", "8-12 WORLDS // STANDARD"),
        crate::campaign::SectorSize::Large => ("LARGE", "13-18 WORLDS // EPIC WAR"),
    };
    let (diff_val, diff_sub) = match ch.draft_diff {
        crate::campaign::CampaignDiff::Recruit => ("RECRUIT", "AI -20 TKTS // +150 CR"),
        crate::campaign::CampaignDiff::Standard => ("STANDARD", "BALANCED FRONTIER"),
        crate::campaign::CampaignDiff::Veteran => ("VETERAN", "AI +25 TKTS // IRON HOME"),
    };
    let is_dom = ch.draft_faction == Faction::Dominion;

    let tiles = [
        (
            Btn::Size,
            mode_str(hud, "SECTOR SIZE", "SECTOR SIZE [LEFT]", "[S] SECTOR SIZE"),
            size_val,
            size_sub,
            CYAN_ACCENT,
        ),
        (
            Btn::Difficulty,
            mode_str(hud, "DIFFICULTY", "DIFFICULTY [RIGHT]", "[D] DIFFICULTY"),
            diff_val,
            diff_sub,
            AMBER_ACCENT,
        ),
        (
            Btn::Faction,
            mode_str(hud, "FACTION", "FACTION [LB]", "[F] FACTION"),
            ch.draft_faction.name(),
            if is_dom {
                "FLAGSHIP: IDS SOVEREIGN"
            } else {
                "FLAGSHIP: VCS RESOLUTE"
            },
            if is_dom {
                DOMINION_LABEL
            } else {
                VANGUARD_LABEL
            },
        ),
        (
            Btn::Seed,
            mode_str(hud, "GALAXY SEED", "GALAXY SEED [X]", "[N] GALAXY SEED"),
            "",
            "TAP OR CLICK TO REROLL",
            ELITE_GOLD,
        ),
    ];

    for (idx, (btn, hdr, val, sub, col)) in tiles.into_iter().enumerate() {
        let r = layout.config_tiles[idx];
        let is_hov = hov == Some(btn as u8);
        b.box_rect(
            r,
            if is_hov { 0x122D_4CE8 } else { 0x0714_25E0 },
            if is_hov { col } else { GLASS_BORDER },
            BOX_PANEL,
        );
        b.t1(r.x + 12.0, r.y + 8.0, TEXT_MUTED, hdr);
        if idx == 3 {
            b.buf.clear();
            b.buf.push_str("0X");
            push_hex_seed(&mut b.buf, ch.draft_seed);
            b.flush(r.x + 12.0, r.y + 24.0, col, S15);
        } else {
            b.txt(r.x + 12.0, r.y + 24.0, col, val, S15);
        }
        b.t1(r.x + 12.0, r.y + 45.0, TEXT_MUTED, sub);
    }

    // Summary bar
    let sb = layout.summary_bar;
    b.box_rect(sb, 0x0612_22E0, ca(CYAN_ACCENT, 125), BOX_CHIP);
    b.txt(
        sb.x + sb.w * 0.5,
        sb.y + 15.0,
        TEXT_WHITE,
        "WIN: CAPTURE ENEMY HOMEWORLD OR 75% OF WORLDS  //  AUTO-SAVED",
        S10 | ALIGN_CENTER,
    );

    // Inline overwrite confirmation warning when a save exists
    let cb = layout.confirm_bar;
    if ch.has_save && ch.confirm_overwrite {
        let pulse = b.pulse_col(AMBER_ACCENT, true);
        b.box_rect(cb, 0x381C_08EC, pulse, BOX_PANEL);
        b.txt(
            cb.x + cb.w * 0.5,
            cb.y + 15.0,
            AMBER_ACCENT,
            "OVERWRITE EXISTING CAMPAIGN SAVE? CONFIRM BELOW OR BACK TO CANCEL",
            S11 | ALIGN_CENTER,
        );
    } else if ch.has_save {
        b.box_rect(cb, 0x0610_1CD0, ca(GLASS_BORDER, 90), BOX_CHIP);
        b.txt(
            cb.x + cb.w * 0.5,
            cb.y + 16.0,
            TEXT_MUTED,
            "STARTING A NEW GALAXY ASKS BEFORE OVERWRITING YOUR SAVED RUN",
            S10 | ALIGN_CENTER,
        );
    }

    // Bottom buttons: Launch / New Galaxy / Confirm Overwrite + Back
    let (launch_lbl, launch_theme) = if ch.has_save && ch.confirm_overwrite {
        (
            mode_str(
                hud,
                "CONFIRM OVERWRITE",
                "[A] CONFIRM OVERWRITE",
                "[ENTER] CONFIRM OVERWRITE",
            ),
            BTN_DANGER,
        )
    } else if ch.has_save {
        ("NEW GALAXY", BTN_GOLD)
    } else {
        (
            mode_str(
                hud,
                "LAUNCH CAMPAIGN",
                "[A] LAUNCH CAMPAIGN",
                "[ENTER] LAUNCH CAMPAIGN",
            ),
            BTN_GOLD,
        )
    };
    draw_menu_button(
        b,
        layout.launch_btn,
        launch_lbl,
        launch_theme,
        S13,
        hov == Some(Btn::Launch as u8),
    );
    draw_menu_button(
        b,
        layout.back_btn,
        if ch.confirm_overwrite {
            mode_str(hud, "CANCEL", "[B] CANCEL", "[ESC] CANCEL")
        } else {
            mode_str(hud, "BACK", "[B] BACK", "[ESC] BACK")
        },
        BTN_BACK,
        S13,
        hov == Some(Btn::Back as u8),
    );
}

#[inline(never)]
fn draw_campaign_sector_map_overlay(b: &mut HudBuilder<'_>, hud: &HudState, ch: &CampaignHud) {
    use menu_layout::{CampaignMapHit as Hit, CampaignMapLayout};

    let layout = CampaignMapLayout::from_logical(b.vw, b.vh, b.s);
    let hov = ch.hovered_btn;
    let n = (ch.planet_count as usize).min(MAX_PLANETS);
    let lane_n = (ch.lane_count as usize).min(MAX_LANES);
    let sel_idx = (ch.selected_node as usize).min(n.saturating_sub(1));

    // Subtle dark backdrop so the 2D tactical map reads crisply over the orbital background
    b.rect(0.0, 0.0, b.vw, b.vh, ca(DARK_PILL, 170), 0.0);

    // ------------------------------------------------------------------------
    // 1. Top Header Strip
    // ------------------------------------------------------------------------
    let hdr = layout.header;
    b.box_rect(hdr, GLASS_DARK, CYAN_ACCENT, BOX_PANEL);
    b.buf.clear();
    b.buf.push_str("GALACTIC CAMPAIGN // ");
    b.buf.push_str(ch.topology.label());
    b.flush(hdr.x + 14.0, hdr.y + 10.0, TEXT_WHITE, S13);

    b.buf.clear();
    b.buf.push_str(ch.player_faction.name());
    b.buf.push_str(" // TURN ");
    b.buf.push_int(ch.turn as f32);
    b.buf.push_str(" // WORLDS ");
    b.buf.push_int(ch.player_worlds as f32);
    b.buf.push(b'/');
    b.buf.push_int(ch.planet_count.max(1) as f32);
    b.buf.push_sep(ch.diff.label());
    b.flush(hdr.x + 14.0, hdr.y + 28.0, TEXT_MUTED, S10);

    // Credits chip left of 3D HUB toggle + SAVE & TITLE
    b.buf.clear();
    b.buf.push_str("CR ");
    b.buf.push_int(ch.credits as f32);
    b.text_box(
        layout.map_toggle_btn.x - 10.0,
        hdr.y + 10.0,
        28.0,
        18.0,
        0x261B_08E8,
        AMBER_ACCENT,
        ELITE_GOLD,
        tb_meta(BOX_CHIP, ALIGN_RIGHT, 10),
    );

    draw_menu_button(
        b,
        layout.map_toggle_btn,
        mode_str(hud, "3D HUB", "[X] 3D HUB", "[M] 3D HUB"),
        BTN_PRIMARY,
        S11,
        hov == Some(Hit::MapToggle.as_u8()),
    );

    draw_menu_button(
        b,
        layout.save_title_btn,
        mode_str(hud, "SAVE & TITLE", "[B] SAVE & TITLE", "SAVE & TITLE"),
        BTN_BACK,
        S11,
        hov == Some(Hit::SaveTitle.as_u8()),
    );

    // ------------------------------------------------------------------------
    // 2. Left Pane: Interactive 2D Projected Sector Map
    // ------------------------------------------------------------------------
    let mp = layout.map_panel;
    let mc = layout.map_canvas;
    b.box_rect(mp, GLASS_DARK, CYAN_ACCENT, BOX_PANEL);
    b.t1(
        mp.x + 12.0,
        mp.y + 9.0,
        CYAN_ACCENT,
        mode_str(
            hud,
            "SECTOR MAP // TAP PLANET TO INSPECT",
            "SECTOR MAP // [DPAD] SELECT PLANET",
            "SECTOR MAP // CLICK PLANET OR ARROWS",
        ),
    );
    if !ch.notice.is_empty() {
        b.txt(
            mp.x + mp.w - 12.0,
            mp.y + 9.0,
            AMBER_ACCENT,
            ch.notice,
            S10 | ALIGN_RIGHT,
        );
    } else if ch.defense_node.is_some() {
        b.txt(
            mp.x + mp.w - 12.0,
            mp.y + 9.0,
            b.pulse_col(AMBER_ACCENT, true),
            "DISTRESS RAID ACTIVE",
            S10 | ALIGN_RIGHT,
        );
    }
    b.box_rect(mc, 0x0308_12E6, ca(GLASS_BORDER, 110), BOX_CHIP);

    // Subtle sector grid crosshairs inside map canvas
    let grid_col = ca(CYAN_ACCENT, 26);
    for step in 1..4 {
        let f = (step as f32) * 0.25;
        b.line(
            mc.x + mc.w * f,
            mc.y + 4.0,
            mc.x + mc.w * f,
            mc.y + mc.h - 4.0,
            0.75,
            grid_col,
        );
        b.line(
            mc.x + 4.0,
            mc.y + mc.h * f,
            mc.x + mc.w - 4.0,
            mc.y + mc.h * f,
            0.75,
            grid_col,
        );
    }

    // Draw hyperlanes (highlight Sensor Relay `ai_target_node` lane in pulsing amber!)
    let enemy_owner = PlanetOwner::from_faction(ch.player_faction.enemy());
    for &(a_u8, b_u8) in &ch.lanes[..lane_n] {
        let (a, bi) = (a_u8 as usize, b_u8 as usize);
        if a >= n || bi >= n {
            continue;
        }
        let pa = layout.map_point(ch.planets[a].map_pos);
        let pb = layout.map_point(ch.planets[bi].map_pos);
        let is_sensor_lane = ch.has_sensor_relay
            && ch.ai_target_node.is_some_and(|t| {
                let tu = t as usize;
                (a == tu && ch.planets[bi].owner == enemy_owner)
                    || (bi == tu && ch.planets[a].owner == enemy_owner)
            });
        let (col, th) = if is_sensor_lane {
            (b.pulse_col(AMBER_ACCENT, false), 2.2)
        } else if a == sel_idx || bi == sel_idx {
            (ca(CYAN_ACCENT, 155), 1.5)
        } else {
            (ca(GLASS_BORDER, 90), 1.0)
        };
        b.line(pa.x, pa.y, pb.x, pb.y, th, col);
    }

    // Draw planet nodes
    for (i, p) in ch.planets.iter().enumerate().take(n) {
        let pt = layout.map_point(p.map_pos);
        let col = owner_color(p.owner);
        let r = match p.tier {
            PlanetTier::Homeworld => 12.5,
            PlanetTier::Core => 9.5,
            PlanetTier::Frontier => 7.0,
        };
        let is_selected = i == sel_idx;
        let is_hovered = ch.hovered_node == Some(i as u8);
        let is_defense = ch.defense_node == Some(i as u8);
        let is_sensor_target = ch.has_sensor_relay && ch.ai_target_node == Some(i as u8);
        let is_player_here = ch.player_node == i as u8;

        // Pulsing amber ring on active distress raid
        if is_defense {
            let pulse_r = r + 7.5 + b.pulse * 3.0;
            b.circle(pt.x, pt.y, pulse_r, b.pulse_col(AMBER_ACCENT, true), 0.72);
        } else if is_sensor_target {
            b.circle(pt.x, pt.y, r + 6.5, ca(AMBER_ACCENT, 185), 0.76);
        }

        // Homeworld halo ring
        if p.tier == PlanetTier::Homeworld {
            b.circle(pt.x, pt.y, r + 3.5, ca(col, 180), 0.78);
        }

        // Planet core disc
        b.circle(pt.x, pt.y, r, col, 0.0);
        // Drop-ready outer indicator pip
        if p.drop_ready && !is_defense {
            b.circle(pt.x, pt.y, r + 2.8, ca(TEXT_WHITE, 140), 0.80);
        }

        // Selection or hover reticle
        if is_selected {
            b.circle(pt.x, pt.y, r + 5.5, ELITE_GOLD, 0.78);
        } else if is_hovered {
            b.circle(pt.x, pt.y, r + 4.5, TEXT_WHITE, 0.80);
        }

        // Player flagship diamond marker
        if is_player_here {
            b.circle(pt.x, pt.y - r - 8.5, -5.5, CYAN_ACCENT, 0.0);
            b.circle(pt.x, pt.y - r - 8.5, -7.5, TEXT_WHITE, 0.70);
        }

        // Clean planet labels (show all for <= 12 worlds, or key/selected/hovered worlds on Large)
        let show_lbl =
            n <= 12 || is_selected || is_hovered || is_defense || p.tier == PlanetTier::Homeworld;
        if show_lbl {
            let lbl_pad = if is_defense { 13.0 } else { 6.5 };
            let lbl_y = if pt.y + r + lbl_pad + 10.0 < mc.y + mc.h - 14.0 {
                pt.y + r + lbl_pad
            } else {
                pt.y - r - 18.0
            };
            b.txt(
                pt.x,
                lbl_y,
                if is_selected {
                    ELITE_GOLD
                } else if is_defense {
                    AMBER_ACCENT
                } else {
                    TEXT_WHITE
                },
                p.name(),
                S10 | ALIGN_CENTER,
            );
        }
    }

    // Legend strip along bottom of map canvas
    b.txt(
        mc.x + 8.0,
        mc.y + mc.h - 14.0,
        TEXT_MUTED,
        "CYAN: VANGUARD   RED: DOMINION   GOLD: NEUTRAL   AMBER RING: RAID",
        S10,
    );

    // ------------------------------------------------------------------------
    // 3. Right Pane: Planet / Site Inspect & Drop Panel
    // ------------------------------------------------------------------------
    let ip = layout.inspect_panel;
    b.box_rect(ip, GLASS_DARK, CYAN_ACCENT, BOX_PANEL);
    if n > 0 {
        let p = &ch.planets[sel_idx];
        let is_def = ch.defense_node == Some(sel_idx as u8);
        let rx = ip.x + 12.0;
        let rw = ip.w - 24.0;

        b.txt(rx, ip.y + 12.0, TEXT_WHITE, p.name(), S15);
        b.chip_str(
            ip.x + ip.w - 12.0,
            ip.y + 10.0,
            18.0,
            14.0,
            GLASS_BG,
            owner_color(p.owner),
            owner_color(p.owner),
            tb_meta(BOX_CHIP, ALIGN_RIGHT, 8),
            p.owner.label(),
        );

        // Tier + Biome + Mood
        b.buf.clear();
        b.buf.push_str(p.tier.label());
        b.buf.push_sep(p.biome.label());
        b.buf.push_sep(p.mood.label());
        b.flush(rx, ip.y + 34.0, TEXT_MUTED, S10);

        // Frontier Dispatch banner
        let (disp_bg, disp_col) = if is_def {
            (0x381E_08EC, b.pulse_col(AMBER_ACCENT, true))
        } else if p.drop_ready {
            (0x0B24_3EE8, CYAN_ACCENT)
        } else {
            (0x0813_22E0, TEXT_MUTED)
        };
        b.box_ui(rx, ip.y + 52.0, rw, 26.0, disp_bg, disp_col, BOX_CHIP);
        b.txt(rx + 10.0, ip.y + 60.0, disp_col, p.dispatch, S11);
        if p.fortified {
            b.txt(
                rx + rw - 10.0,
                ip.y + 61.0,
                AMBER_ACCENT,
                "FORTIFIED",
                S10 | ALIGN_RIGHT,
            );
        }

        // Perk badge
        if let Some(perk) = p.perk {
            b.box_ui(rx, ip.y + 84.0, rw, 42.0, 0x0A1F_33E0, ELITE_GOLD, BOX_CHIP);
            b.buf.clear();
            b.buf.push_str("PERK: ");
            b.buf.push_str(perk.label());
            b.flush(rx + 10.0, ip.y + 92.0, ELITE_GOLD, S11);
            b.t1(rx + 10.0, ip.y + 109.0, TEXT_MUTED, perk_effect_label(perk));
        } else {
            b.box_ui(
                rx,
                ip.y + 84.0,
                rw,
                42.0,
                0x0610_1CD0,
                ca(GLASS_BORDER, 95),
                BOX_CHIP,
            );
            b.t1(rx + 10.0, ip.y + 94.0, TEXT_MUTED, "STRATEGIC SECTOR");
            b.t1(
                rx + 10.0,
                ip.y + 109.0,
                TEXT_MUTED,
                "PROVIDES PASSIVE WAR CREDIT SUPPLY",
            );
        }

        b.t1(rx, ip.y + 134.0, CYAN_ACCENT, "SURFACE SITES");

        // 1-2 Selectable Site Cards
        let sc = (p.site_count as usize).min(2);
        for (si, (site, &card)) in p
            .sites
            .iter()
            .zip(layout.site_cards.iter())
            .enumerate()
            .take(sc)
        {
            let is_sel = ch.selected_site as usize == si;
            let is_hov = hov == Some(Hit::Site(si as u8).as_u8());
            let bd = if is_sel {
                CYAN_ACCENT
            } else if is_hov {
                TEXT_WHITE
            } else {
                GLASS_BORDER
            };
            b.box_rect(
                card,
                if is_sel { 0x1030_52E8 } else { 0x0714_24E0 },
                bd,
                if is_sel { BOX_PANEL } else { BOX_CHIP },
            );
            b.txt(card.x + 10.0, card.y + 10.0, TEXT_WHITE, site.name(), S12);
            b.chip_str(
                card.x + card.w - 10.0,
                card.y + 8.0,
                16.0,
                12.0,
                GLASS_DARK,
                if site.captured {
                    GREEN_ACCENT
                } else {
                    CYAN_ACCENT
                },
                if site.captured {
                    GREEN_ACCENT
                } else {
                    CYAN_ACCENT
                },
                tb_meta(BOX_CHIP, ALIGN_RIGHT, 8),
                site.role.label(),
            );

            b.buf.clear();
            b.buf.push_str(site.map_size.label());
            if site.captured {
                b.buf.push_str(" // SECURED");
            } else if site.momentum {
                b.buf.push_str(" // MOMENTUM -20% DEF");
            } else if is_def && si == 0 {
                b.buf.push_str(" // DEFEND +25 TKTS");
            } else {
                b.buf.push_str(" // CONTESTED");
            }
            b.flush(
                card.x + 10.0,
                card.y + 34.0,
                if site.momentum {
                    GREEN_ACCENT
                } else {
                    TEXT_MUTED
                },
                S10,
            );
        }

        // Flagship Battle-Scar Warning Panel
        let sp = layout.scar_panel;
        if ch.player_flagship.has_scars() {
            let scar_col = if (ch.player_flagship.offline_sub_mask & SUB_ALL_MASK) != 0 {
                RED_ACCENT
            } else {
                AMBER_ACCENT
            };
            b.box_rect(sp, 0x3012_0EE6, scar_col, BOX_CHIP);
            b.buf.clear();
            b.buf.push_str("FLAGSHIP SCARS // HULL ");
            b.buf.push_int(ch.player_flagship.hull_pct() as f32);
            b.buf.push(b'%');
            b.flush(sp.x + 10.0, sp.y + 10.0, scar_col, S11);

            let m = ch.player_flagship.offline_sub_mask;
            b.buf.clear();
            let mut any = false;
            for &(bit, tag) in &[
                (SUB_SHIELD_GEN, "SHIELDS OFFLINE"),
                (SUB_BRIDGE, "BRIDGE OFFLINE"),
                (SUB_ENGINES, "ENGINES OFFLINE"),
                (SUB_TURRETS, "TURRETS OFFLINE"),
            ] {
                if (m & bit) != 0 {
                    if any {
                        b.buf.push_str(" / ");
                    }
                    b.buf.push_str(tag);
                    any = true;
                }
            }
            if !any {
                b.buf.push_str("HULL DAMAGED // REPAIR IN BAY BELOW");
            }
            b.flush(sp.x + 10.0, sp.y + 32.0, AMBER_ACCENT, S10);
        } else {
            b.box_rect(sp, 0x071C_1AE0, ca(GREEN_ACCENT, 130), BOX_CHIP);
            b.txt(
                sp.x + 10.0,
                sp.y + 11.0,
                GREEN_ACCENT,
                "FLAGSHIP READY",
                S11,
            );
            b.txt(
                sp.x + 10.0,
                sp.y + 31.0,
                TEXT_MUTED,
                "HULL 100% // ALL 4 SUBSYSTEMS ONLINE",
                S10,
            );
        }

        // Prominent DROP IN / DEFEND / LAND / PATROL / LOCKED CTA
        let can_land = p.drop_ready || p.patrol_ready;
        let (cta_lbl, cta_theme) = if is_def {
            (
                mode_str(
                    hud,
                    "DEFEND WORLD",
                    "[A] DEFEND WORLD",
                    "[E / ENTER] DEFEND",
                ),
                BTN_AMBER,
            )
        } else if p.drop_ready {
            (
                mode_str(hud, "DROP IN", "[A] DROP IN", "[E / ENTER] DROP IN"),
                BTN_GOLD,
            )
        } else if p.patrol_ready {
            (
                mode_str(
                    hud,
                    "LAND / PATROL",
                    "[A] LAND / PATROL",
                    "[E / ENTER] LAND / PATROL",
                ),
                BTN_GREEN,
            )
        } else if p.is_enemy_homeworld {
            ("LOCKED // NEED ADJ OR 50%", BTN_DISABLED)
        } else {
            ("LOCKED // ADVANCE FRONT", BTN_DISABLED)
        };
        draw_menu_button(
            b,
            layout.drop_btn,
            cta_lbl,
            cta_theme,
            S13,
            can_land && hov == Some(Hit::DropIn.as_u8()),
        );
    }

    // ------------------------------------------------------------------------
    // 4. Bottom Strip: Adventurer Repair, Unlocks & Fleet Orders Bay
    // ------------------------------------------------------------------------
    let bp = layout.bay_panel;
    b.box_rect(bp, GLASS_DARK, CYAN_ACCENT, BOX_PANEL);

    const TAB_LABELS: [&str; 3] = ["REPAIR BAY", "UNLOCKS & MK II", "FLEET ORDERS"];
    for (ti, &lbl) in TAB_LABELS.iter().enumerate() {
        let active = ch.bay_tab as usize == ti;
        let is_hov = hov == Some(Hit::BayTab(ti as u8).as_u8());
        draw_menu_button(
            b,
            layout.bay_tabs[ti],
            lbl,
            if active { BTN_TAB_ON } else { BTN_TAB_OFF },
            S11,
            active || is_hov,
        );
    }

    // Live Flagship Hull & Orders summary on right of bay tab strip
    let alive_subs = 4 - (ch.player_flagship.offline_sub_mask & SUB_ALL_MASK).count_ones();
    b.buf.clear();
    b.buf.push_str("HULL ");
    b.buf.push_int(ch.player_flagship.hull_pct() as f32);
    b.buf.push_str("% // SUBS ");
    b.buf.push_int(alive_subs as f32);
    b.buf.push_str("/4 // ORDERS ");
    b.buf.push_int(ch.pending_orders.bits().count_ones() as f32);
    b.flush(
        bp.x + bp.w - 14.0,
        bp.y + 20.0,
        if ch.player_flagship.has_scars() {
            AMBER_ACCENT
        } else {
            GREEN_ACCENT
        },
        S11 | ALIGN_RIGHT,
    );

    match ch.bay_tab {
        0 => draw_bay_repair_tab(b, &layout, ch, hov),
        1 => draw_bay_unlocks_tab(b, &layout, ch, hov),
        _ => draw_bay_orders_tab(b, &layout, ch, hov),
    }
}

#[inline(never)]
fn draw_bay_repair_tab(
    b: &mut HudBuilder<'_>,
    layout: &menu_layout::CampaignMapLayout,
    ch: &CampaignHud,
    hov: Option<u8>,
) {
    use menu_layout::CampaignMapHit as Hit;

    let hc = layout.hull_card;
    let hull_pct = ch.player_flagship.hull_pct();
    let hull_frac = ch.player_flagship.hull_frac.clamp(0.0, 1.0);
    let hull_cost = ch.diff.repair_cost(COST_HULL_REPAIR);
    let sub_cost = ch.diff.repair_cost(COST_SUBSYSTEM_REPAIR);

    b.box_rect(hc, 0x0612_22E0, ca(CYAN_ACCENT, 130), BOX_CHIP);
    let ship_name = if ch.player_faction == Faction::Dominion {
        "IDS SOVEREIGN"
    } else {
        "VCS RESOLUTE"
    };
    b.txt(hc.x + 12.0, hc.y + 12.0, TEXT_WHITE, ship_name, S13);
    b.buf.clear();
    b.buf.push_str("HULL ");
    b.buf.push_int(hull_pct as f32);
    b.buf.push(b'%');
    b.flush(
        hc.x + hc.w - 12.0,
        hc.y + 13.0,
        b.hp_col(hull_frac),
        S12 | ALIGN_RIGHT,
    );
    b.bar(
        hc.x + 12.0,
        hc.y + 42.0,
        hc.w - 24.0,
        10.0,
        hull_frac,
        b.hp_col(hull_frac),
        0,
    );
    b.t1(
        hc.x + 12.0,
        hc.y + 62.0,
        TEXT_MUTED,
        "CREW FIELD-PATCH FLOOR: 50% MIN",
    );

    let can_hull = hull_frac < 0.999 && ch.credits >= hull_cost;
    b.buf.clear();
    if hull_frac >= 0.999 {
        b.buf.push_str("HULL INTEGRITY 100%");
    } else {
        b.buf.push_str("REPAIR HULL +35% (");
        b.buf.push_int(hull_cost as f32);
        b.buf.push_str(" CR)");
    }
    let btn = layout.repair_hull_btn;
    b.box_rect(
        btn,
        if can_hull {
            if hov == Some(Hit::RepairHull.as_u8()) {
                0x164C_3AF2
            } else {
                0x0C30_26E8
            }
        } else {
            0x0910_1AD8
        },
        if can_hull { GREEN_ACCENT } else { GLASS_BORDER },
        BOX_PANEL,
    );
    b.flush(
        btn.x + btn.w * 0.5,
        btn.y + 17.5,
        if can_hull { GREEN_ACCENT } else { TEXT_MUTED },
        S12 | ALIGN_CENTER,
    );

    // 4 Subsystem repair cards (2x2)
    const SUBS: [(u8, &str, &str); 4] = [
        (
            SUB_SHIELD_GEN,
            "SHIELD GENERATOR",
            "REGENERATING DEFLECTORS",
        ),
        (SUB_BRIDGE, "COMMAND BRIDGE", "BROADSIDES FCS ACCURACY"),
        (SUB_ENGINES, "MAIN ENGINES", "STABILITY & LEVEL TRIM"),
        (SUB_TURRETS, "TURBOLASER TURRETS", "FULL VOLLEY FIRE RATE"),
    ];
    for (i, &(bit, name, desc)) in SUBS.iter().enumerate() {
        let r = layout.sub_btns[i];
        let offline = (ch.player_flagship.offline_sub_mask & bit) != 0;
        let can_fix = offline && ch.credits >= sub_cost;
        let is_hov = hov == Some(Hit::RepairSub(i as u8).as_u8());
        let (bg, bd, col) = if !offline {
            (0x071C_1AE0, ca(GREEN_ACCENT, 130), GREEN_ACCENT)
        } else if can_fix {
            (
                if is_hov { 0x452A_0CF4 } else { 0x2F1B_08E8 },
                AMBER_ACCENT,
                AMBER_ACCENT,
            )
        } else {
            (0x280E_10E0, RED_ACCENT, RED_ACCENT)
        };
        b.box_rect(r, bg, bd, BOX_PANEL);
        b.txt(r.x + 12.0, r.y + 12.0, TEXT_WHITE, name, S12);
        b.t1(r.x + 12.0, r.y + 30.0, TEXT_MUTED, desc);
        b.buf.clear();
        if !offline {
            b.buf.push_str("ONLINE");
        } else {
            b.buf.push_str("OFFLINE // REPAIR ");
            b.buf.push_int(sub_cost as f32);
            b.buf.push_str(" CR");
        }
        b.flush(r.x + 12.0, r.y + 48.0, col, S11);
    }
}

#[inline(never)]
fn draw_bay_unlocks_tab(
    b: &mut HudBuilder<'_>,
    layout: &menu_layout::CampaignMapLayout,
    ch: &CampaignHud,
    hov: Option<u8>,
) {
    use menu_layout::CampaignMapHit as Hit;

    let has_jet = (ch.unlock_mask & UNLOCK_JET) != 0;
    let has_elite = (ch.unlock_mask & UNLOCK_ELITE) != 0;
    let elite_name = if ch.player_faction == Faction::Dominion {
        "INFILTRATOR LICENSE"
    } else {
        "AEGIS WARDEN LICENSE"
    };

    for (btn, rect, owned, cost, title, sub) in [
        (
            Hit::BuyJet,
            layout.jet_btn,
            has_jet,
            COST_JET_LICENSE,
            "JET TROOPER LICENSE",
            "PERMANENT DEPLOY ACCESS FROM MATCH START",
        ),
        (
            Hit::BuyElite,
            layout.elite_btn,
            has_elite,
            COST_ELITE_LICENSE,
            elite_name,
            "PERMANENT FACTION ELITE ACCESS",
        ),
    ] {
        let can_buy = !owned && ch.credits >= cost;
        let is_hov = hov == Some(btn.as_u8());
        let (bg, bd, col) = if owned {
            (0x0720_1CE0, GREEN_ACCENT, GREEN_ACCENT)
        } else if can_buy {
            (
                if is_hov { 0x4532_10F4 } else { 0x2A1E_08E8 },
                AMBER_ACCENT,
                ELITE_GOLD,
            )
        } else {
            (0x0810_1CD8, GLASS_BORDER, TEXT_MUTED)
        };
        b.box_rect(rect, bg, bd, BOX_PANEL);
        b.txt(rect.x + 12.0, rect.y + 10.0, TEXT_WHITE, title, S12);
        b.t1(rect.x + 12.0, rect.y + 28.0, TEXT_MUTED, sub);
        b.buf.clear();
        if owned {
            b.buf.push_str("UNLOCKED");
        } else {
            b.buf.push_int(cost as f32);
            b.buf.push_str(" CR");
        }
        b.flush(
            rect.x + rect.w - 12.0,
            rect.y + 18.0,
            col,
            S13 | ALIGN_RIGHT,
        );
    }

    // 6 per-class MK II Mastery Floor buttons (250 CR each)
    let slot_names: [&str; 6] = [
        "TROOPER",
        "HEAVY",
        "MARKSMAN",
        "ENGINEER",
        "JET",
        if ch.player_faction == Faction::Dominion {
            "INFILTRATOR"
        } else {
            "AEGIS"
        },
    ];
    for (slot, &name) in slot_names.iter().enumerate() {
        let r = layout.mk2_btns[slot];
        let owned = (ch.mk2_mask & (1u8 << slot)) != 0;
        let can_buy = !owned && ch.credits >= COST_MK2_MASTERY;
        let is_hov = hov == Some(Hit::BuyMk2(slot as u8).as_u8());
        let (bg, bd, col) = if owned {
            (0x0A28_3EE6, CYAN_ACCENT, CYAN_ACCENT)
        } else if can_buy {
            (
                if is_hov { 0x163D_68F4 } else { 0x0B20_38E6 },
                ELITE_GOLD,
                ELITE_GOLD,
            )
        } else {
            (0x070F_1AD8, GLASS_BORDER, TEXT_MUTED)
        };
        b.box_rect(r, bg, bd, BOX_CHIP);
        b.txt(
            r.x + r.w * 0.5,
            r.y + 10.0,
            TEXT_WHITE,
            name,
            S11 | ALIGN_CENTER,
        );
        b.txt(
            r.x + r.w * 0.5,
            r.y + 26.0,
            TEXT_MUTED,
            "MK II FLOOR",
            S10 | ALIGN_CENTER,
        );
        b.buf.clear();
        if owned {
            b.buf.push_str("OWNED");
        } else {
            b.buf.push_int(COST_MK2_MASTERY as f32);
            b.buf.push_str(" CR");
        }
        b.flush(r.x + r.w * 0.5, r.y + 44.0, col, S11 | ALIGN_CENTER);
    }
}

#[inline(never)]
fn draw_bay_orders_tab(
    b: &mut HudBuilder<'_>,
    layout: &menu_layout::CampaignMapLayout,
    ch: &CampaignHud,
    hov: Option<u8>,
) {
    use menu_layout::CampaignMapHit as Hit;

    const ORDERS: [(u8, u32, &str, &str, &str); 3] = [
        (
            FleetOrders::REINFORCEMENTS,
            COST_ORDER_REINFORCEMENTS,
            "REINFORCEMENTS",
            "+30 PLAYER TICKETS",
            "NEXT BATTLE ONLY",
        ),
        (
            FleetOrders::ORBITAL_BARRAGE,
            COST_ORDER_ORBITAL_BARRAGE,
            "ORBITAL BARRAGE",
            "-25 ENEMY TICKETS",
            "NEXT BATTLE ONLY",
        ),
        (
            FleetOrders::COVERT_SABOTAGE,
            COST_ORDER_COVERT_SABOTAGE,
            "COVERT SABOTAGE",
            "ENEMY SHIELDS OFFLINE",
            "NEXT BATTLE ONLY",
        ),
    ];

    for (i, &(bit, cost, title, eff, sub)) in ORDERS.iter().enumerate() {
        let r = layout.order_btns[i];
        let armed = ch.pending_orders.contains(bit);
        let can_buy = !armed && ch.credits >= cost;
        let is_hov = hov == Some(Hit::BuyOrder(i as u8).as_u8());
        let (bg, bd, col) = if armed {
            (0x0B2E_24EA, GREEN_ACCENT, GREEN_ACCENT)
        } else if can_buy {
            (
                if is_hov { 0x4532_10F4 } else { 0x261B_08E6 },
                AMBER_ACCENT,
                ELITE_GOLD,
            )
        } else {
            (0x0710_1CD8, GLASS_BORDER, TEXT_MUTED)
        };
        b.box_rect(r, bg, bd, BOX_PANEL);
        b.txt(
            r.x + r.w * 0.5,
            r.y + 18.0,
            TEXT_WHITE,
            title,
            S13 | ALIGN_CENTER,
        );
        b.txt(
            r.x + r.w * 0.5,
            r.y + 44.0,
            CYAN_ACCENT,
            eff,
            S12 | ALIGN_CENTER,
        );
        b.txt(
            r.x + r.w * 0.5,
            r.y + 66.0,
            TEXT_MUTED,
            sub,
            S10 | ALIGN_CENTER,
        );
        b.buf.clear();
        if armed {
            b.buf.push_str("ARMED FOR NEXT DROP");
        } else {
            b.buf.push_int(cost as f32);
            b.buf.push_str(" CR");
        }
        b.flush(r.x + r.w * 0.5, r.y + 92.0, col, S13 | ALIGN_CENTER);
    }
}

/// Compact 1-panel Campaign Post-Battle Debrief & Campaign Victory/Defeat summary (PRD 069).
#[inline(never)]
pub(super) fn draw_campaign_debrief_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    let default_ch = CampaignHud::default();
    let ch = hud.campaign_hud.as_deref().unwrap_or(&default_ch);
    let layout = menu_layout::CampaignDebriefLayout::from_logical(b.vw, b.vh, b.s);
    let c = layout.card;
    let cx = c.x + c.w * 0.5;
    let is_victory = hud.game_phase == GamePhase::Victory;
    let ended = ch.end_state != CampaignEndState::Ongoing;

    let accent = match ch.end_state {
        CampaignEndState::Victory => ELITE_GOLD,
        CampaignEndState::Defeat => RED_ACCENT,
        CampaignEndState::Ongoing => faction_col(if is_victory {
            hud.player_faction
        } else {
            hud.player_faction.enemy()
        }),
    };

    const BG_OP: [Op; 1] = [op_rect(
        F_VW | F_VH,
        0.0,
        0.0,
        0.0,
        0.0,
        DARK_PILL,
        155,
        0.0,
    )];
    b.run_ops(0.0, 0.0, 0, &BG_OP);
    draw_modal_frame(b, c, 0, accent, 20.0, 74.0, 304.0);

    let title = match ch.end_state {
        CampaignEndState::Victory => "GALACTIC VICTORY",
        CampaignEndState::Defeat => "CAMPAIGN DEFEAT",
        CampaignEndState::Ongoing => {
            if is_victory {
                "BATTLE VICTORY"
            } else {
                "BATTLE DEFEAT"
            }
        }
    };
    b.txt(cx, c.y + 18.0, accent, title, S45 | ALIGN_CENTER);

    // Planet & Site subtitle + AUTO-SAVED pill
    if let Some(rep) = ch.last_report {
        let n = (ch.planet_count as usize).min(MAX_PLANETS);
        if (rep.planet_idx as usize) < n {
            let p = &ch.planets[rep.planet_idx as usize];
            b.buf.clear();
            b.buf.push_str(p.name());
            if (rep.site_idx as usize) < (p.site_count as usize).min(2) {
                b.buf.push_sep(p.sites[rep.site_idx as usize].name());
            }
            b.flush(c.x + 24.0, c.y + 88.0, TEXT_WHITE, S13);
        }
        b.chip_str(
            c.x + c.w - 24.0,
            c.y + 84.0,
            18.0,
            14.0,
            0x082A_20E6,
            GREEN_ACCENT,
            GREEN_ACCENT,
            tb_meta(BOX_CHIP, ALIGN_RIGHT, 8),
            "AUTO-SAVED",
        );

        // Territory & Bounty summary box
        b.box_ui(
            c.x + 24.0,
            c.y + 116.0,
            c.w - 48.0,
            110.0,
            0x0612_22E4,
            ca(accent, 145),
            BOX_CHIP,
        );

        let outcome_lbl = if rep.planet_captured {
            "WORLD LIBERATED // SECTOR CONTROL EXPANDED"
        } else if rep.was_defense && rep.player_won {
            "DISTRESS RAID REPELLED // WORLD IMMUNE 1 TURN"
        } else if rep.site_captured {
            "SURFACE SITE CAPTURED // OPERATIONAL MOMENTUM ACTIVE"
        } else if rep.was_defense {
            "DEFENSE LOST // WORLD FELL TO ENEMY RAID"
        } else {
            "FORCE WITHDRAWN // SALVAGE RECOVERED"
        };
        b.txt(c.x + 36.0, c.y + 128.0, accent, outcome_lbl, S12);

        b.buf.clear();
        b.buf.push_str("EARNED +");
        b.buf.push_int(rep.total_cr as f32);
        b.buf.push_str(" CR  (BALANCE: ");
        b.buf.push_int(ch.credits as f32);
        b.buf.push_str(" CR)");
        b.flush(c.x + 36.0, c.y + 154.0, ELITE_GOLD, S15);

        b.buf.clear();
        if rep.salvage_cr > 0 {
            b.buf.push_str("SALVAGE +");
            b.buf.push_int(rep.salvage_cr as f32);
        } else {
            b.buf.push_str("SUPPLY +");
            b.buf.push_int(rep.supply_cr as f32);
            b.buf.push_str("  BOUNTY +");
            b.buf.push_int(rep.bounty_cr as f32);
            if rep.capture_bonus_cr > 0 {
                b.buf.push_str("  CAPTURE +");
                b.buf.push_int(rep.capture_bonus_cr as f32);
            }
            if rep.cripple_bonus_cr > 0 {
                b.buf.push_str("  CRIPPLE +");
                b.buf.push_int(rep.cripple_bonus_cr as f32);
            }
            if rep.defense_bonus_cr > 0 {
                b.buf.push_str("  DEFENSE +");
                b.buf.push_int(rep.defense_bonus_cr as f32);
            }
        }
        b.flush(c.x + 36.0, c.y + 182.0, TEXT_MUTED, S10);

        // Flagship hull / Shipyard / New raid alert line
        b.buf.clear();
        b.buf.push_str("FLAGSHIP HULL ");
        b.buf.push_int(ch.player_flagship.hull_pct() as f32);
        b.buf.push(b'%');
        if rep.shipyard_repaired_hull > 0.005 || rep.shipyard_repaired_sub {
            b.buf.push_str(" // SHIPYARD AUTO-REPAIR");
        }
        if let Some(dn) = rep.new_defense_node
            && (dn as usize) < n
        {
            b.buf.push_str(" // RAID ON ");
            b.buf.push_str(ch.planets[dn as usize].name());
        }
        b.flush(c.x + 36.0, c.y + 204.0, CYAN_ACCENT, S10);
    }

    // Combat stats / Galaxy Seed footer strip
    if ended {
        b.buf.clear();
        b.buf.push_str("GALAXY SEED 0X");
        push_hex_seed(&mut b.buf, ch.galaxy_seed);
        b.buf.push_str("  //  TURNS ");
        b.buf.push_int(ch.turn as f32);
        b.buf.push_str("  //  WORLDS ");
        b.buf.push_int(ch.player_worlds as f32);
        b.buf.push(b'/');
        b.buf.push_int(ch.planet_count.max(1) as f32);
        b.flush(cx, c.y + 252.0, ELITE_GOLD, S13 | ALIGN_CENTER);
    } else {
        let stats = [
            hud.player_kills as f32,
            hud.player_captures as f32,
            hud.player_subsystems_destroyed as f32,
            ch.player_worlds as f32,
            ch.planet_count.max(1) as f32,
        ];
        b.fmt_txt(
            cx,
            c.y + 252.0,
            TEXT_WHITE,
            S12 | ALIGN_CENTER,
            "KILLS ~00   CAPTURES ~00   SUBS ~00   //   WORLDS ~00/~00",
            &stats,
            "",
        );
    }

    // Action Buttons
    let hov = hud.hovered_menu_btn;
    let primary_lbl = if ended {
        mode_str(hud, "NEW GALAXY", "[A] NEW GALAXY", "[ENTER] NEW GALAXY")
    } else {
        mode_str(
            hud,
            "LAUNCH TO ORBIT",
            "[A] LAUNCH TO ORBIT",
            "[ENTER] LAUNCH TO ORBIT",
        )
    };
    let secondary_lbl = if ended {
        mode_str(hud, "MAIN MENU", "[B / Y] MAIN MENU", "[M / ESC] MAIN MENU")
    } else {
        mode_str(
            hud,
            "SAVE & TITLE",
            "[B / Y] SAVE & TITLE",
            "[M / ESC] SAVE & TITLE",
        )
    };
    draw_menu_button(
        b,
        layout.primary_btn,
        primary_lbl,
        BTN_GOLD,
        S13,
        hov == Some(menu_layout::EndgameButton::Rematch as u8),
    );
    draw_menu_button(
        b,
        layout.secondary_btn,
        secondary_lbl,
        BTN_BACK,
        S13,
        hov == Some(menu_layout::EndgameButton::MainMenu as u8),
    );
}
