//! GPU-instanced 2D Battlefront HUD layout generator.
//!
//! Emits a flat list of `HudQuad` instances rendered in a single Metal instanced
//! draw call over the tonemapped scene. Covers all Battlefront HUD elements from
//! PRD 005: Conquest ticket header, 5 Command Post diamonds, Capital Cruiser bars,
//! 3D world-projected objective markers, infantry/starfighter reticles, target box,
//! lead pip, missile lock ring, circular Tactical Radar, bottom-right status card,
//! top-right kill feed, top-left `F3` observability telemetry card, and Title /
//! Respawn / Victory / Defeat overlays.

use core::fmt::Write as _;

use crate::math::{Vec3, clamp, saturate};
use crate::render::font::{GLYPH_ADVANCE, GLYPH_H, GLYPH_W, glyph_uv, measure_text};
use crate::types::{
    AltitudeRegime, CapitalShipHud, Faction, GamePhase, HudState, InfantryClass, RadarBlipKind,
    SubsystemKind,
};

pub const HUD_MODE_RECT: f32 = 0.0;
pub const HUD_MODE_GLYPH: f32 = 1.0;
pub const HUD_MODE_CIRCLE: f32 = 2.0;
pub const HUD_MODE_DIAMOND: f32 = 3.0;
pub const HUD_MODE_LINE: f32 = 4.0;

/// 64-byte GPU instance matching `HudQuad` in `shaders.rs`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct HudQuad {
    /// For rects/glyphs/circles/diamonds: `[x, y, w, h]` in top-left pixel coordinates.
    /// For lines (`HUD_MODE_LINE`): `[x0, y0, x1, y1]` in top-left pixel coordinates.
    pub rect: [f32; 4],
    /// For glyphs: `[u0, v0, u1, v1]` in font atlas. Unused otherwise.
    pub uv_rect: [f32; 4],
    /// Straight-alpha sRGB color `[r, g, b, a]`.
    pub color: [f32; 4],
    /// `[mode, param1, param2, param3]`:
    /// - `RECT`: `param1` = corner radius px, `param2` = border width px (0 = filled)
    /// - `GLYPH`: `param1` = drop shadow strength (`0..1`)
    /// - `CIRCLE`: `param1` = inner radius ratio (`0` = filled disc), `param2` = arc fill fraction (`0..1`, `<=0` = full circle)
    /// - `DIAMOND`: `param1` = inner ratio (`0` = filled, `0.65` = hollow ring)
    /// - `LINE`: `param1` = line half-width in pixels
    pub params: [f32; 4],
}

const GLASS_BG: [f32; 4] = [0.03, 0.06, 0.11, 0.72];
const GLASS_DARK: [f32; 4] = [0.02, 0.04, 0.08, 0.84];
const GLASS_BORDER: [f32; 4] = [0.36, 0.72, 0.98, 0.48];
const TEXT_WHITE: [f32; 4] = [0.95, 0.98, 1.0, 0.98];
const TEXT_MUTED: [f32; 4] = [0.70, 0.80, 0.90, 0.88];
const CYAN_ACCENT: [f32; 4] = [0.24, 0.82, 1.0, 0.96];
const AMBER_ACCENT: [f32; 4] = [1.0, 0.76, 0.24, 0.98];
const RED_ACCENT: [f32; 4] = [1.0, 0.28, 0.28, 0.98];
const GREEN_ACCENT: [f32; 4] = [0.24, 0.92, 0.56, 0.96];
const VANGUARD_BLUE: [f32; 4] = [0.22, 0.64, 1.0, 0.96];
const DOMINION_RED: [f32; 4] = [1.0, 0.26, 0.26, 0.96];
const VANGUARD_LABEL: [f32; 4] = [0.58, 0.86, 1.0, 1.0];
const DOMINION_LABEL: [f32; 4] = [1.0, 0.58, 0.56, 1.0];

#[inline]
fn snap_text_scale(scale: f32) -> f32 {
    if scale < 2.25 {
        scale.round().max(1.0)
    } else {
        (scale * 2.0).round() * 0.5
    }
}

struct HudBuilder<'a> {
    out: &'a mut Vec<HudQuad>,
    buf: String,
}

impl<'a> HudBuilder<'a> {
    fn new(out: &'a mut Vec<HudQuad>) -> Self {
        Self {
            out,
            buf: String::with_capacity(96),
        }
    }

    #[inline]
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4], radius: f32) {
        if w <= 0.1 || h <= 0.1 || color[3] <= 0.001 {
            return;
        }
        self.out.push(HudQuad {
            rect: [x, y, w, h],
            uv_rect: [0.0; 4],
            color,
            params: [HUD_MODE_RECT, radius, 0.0, 0.0],
        });
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn rect_outline(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: [f32; 4],
        radius: f32,
        thickness: f32,
    ) {
        if w <= 0.1 || h <= 0.1 || color[3] <= 0.001 {
            return;
        }
        self.out.push(HudQuad {
            rect: [x, y, w, h],
            uv_rect: [0.0; 4],
            color,
            params: [HUD_MODE_RECT, radius, thickness.max(1.0), 0.0],
        });
    }

    #[inline]
    fn glass_panel(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, border: [f32; 4]) {
        self.rect(x, y, w, h, GLASS_BG, radius);
        self.rect_outline(x, y, w, h, border, radius, 1.25);
    }

    #[inline]
    fn circle(&mut self, cx: f32, cy: f32, radius: f32, color: [f32; 4], inner_ratio: f32) {
        self.arc(cx, cy, radius, color, inner_ratio, 0.0);
    }

    #[inline]
    fn arc(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        color: [f32; 4],
        inner_ratio: f32,
        fraction: f32,
    ) {
        if radius <= 0.5 || color[3] <= 0.001 {
            return;
        }
        let d = radius * 2.0;
        self.out.push(HudQuad {
            rect: [cx - radius, cy - radius, d, d],
            uv_rect: [0.0; 4],
            color,
            params: [HUD_MODE_CIRCLE, inner_ratio, fraction, 0.0],
        });
    }

    #[inline]
    fn diamond(&mut self, cx: f32, cy: f32, radius: f32, color: [f32; 4], inner_ratio: f32) {
        if radius <= 0.5 || color[3] <= 0.001 {
            return;
        }
        let d = radius * 2.0;
        self.out.push(HudQuad {
            rect: [cx - radius, cy - radius, d, d],
            uv_rect: [0.0; 4],
            color,
            params: [HUD_MODE_DIAMOND, inner_ratio, 0.0, 0.0],
        });
    }

    #[inline]
    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32, color: [f32; 4]) {
        if color[3] <= 0.001 {
            return;
        }
        self.out.push(HudQuad {
            rect: [x0, y0, x1, y1],
            uv_rect: [0.0; 4],
            color,
            params: [HUD_MODE_LINE, (thickness * 0.5).max(0.6), 0.0, 0.0],
        });
    }

    fn text(&mut self, x: f32, y: f32, scale: f32, color: [f32; 4], s: &str) {
        if color[3] <= 0.001 || s.is_empty() {
            return;
        }
        // Snap small bitmap font scales to whole pixels so every 5x7 glyph renders razor-sharp.
        let snapped = snap_text_scale(scale);
        let gw = GLYPH_W * snapped;
        let gh = GLYPH_H * snapped;
        let adv = GLYPH_ADVANCE * snapped;
        let mut cursor = x.round();
        let py = y.round();
        for ch in s.chars() {
            if ch != ' ' {
                self.out.push(HudQuad {
                    rect: [cursor, py, gw, gh],
                    uv_rect: glyph_uv(ch),
                    color,
                    params: [HUD_MODE_GLYPH, 0.85, 0.0, 0.0],
                });
            }
            cursor += adv;
        }
    }

    fn text_centered(&mut self, cx: f32, y: f32, scale: f32, color: [f32; 4], s: &str) {
        let snapped = snap_text_scale(scale);
        let w = measure_text(s, snapped);
        self.text(cx - w * 0.5, y, snapped, color, s);
    }

    fn text_right(&mut self, right_x: f32, y: f32, scale: f32, color: [f32; 4], s: &str) {
        let snapped = snap_text_scale(scale);
        let w = measure_text(s, snapped);
        self.text(right_x - w, y, snapped, color, s);
    }

    #[allow(clippy::too_many_arguments)]
    fn progress_bar(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        frac: f32,
        fill_color: [f32; 4],
        right_to_left: bool,
    ) {
        self.rect(x, y, w, h, [0.06, 0.10, 0.16, 0.85], 2.0);
        let fw = w * saturate(frac);
        if fw > 0.5 {
            let fx = if right_to_left { x + (w - fw) } else { x };
            self.rect(fx, y, fw, h, fill_color, 2.0);
        }
    }
}

fn regime_badge_color(regime: AltitudeRegime) -> [f32; 4] {
    match regime {
        AltitudeRegime::Ground => [0.30, 0.82, 0.55, 0.95],
        AltitudeRegime::LowAtmosphere => [0.30, 0.72, 1.0, 0.95],
        AltitudeRegime::CloudDeck => [0.96, 0.88, 0.58, 0.95],
        AltitudeRegime::UpperAtmosphere => [1.0, 0.52, 0.22, 0.98],
        AltitudeRegime::LowOrbit => [0.64, 0.54, 1.0, 0.98],
    }
}

/// Populates `out` with all instanced 2D HUD quads for the current frame.
pub fn build_hud_quads(
    hud: &HudState,
    camera_eye: Vec3,
    width: f32,
    height: f32,
    time: f32,
    out: &mut Vec<HudQuad>,
) {
    out.clear();
    if width < 64.0 || height < 64.0 {
        return;
    }

    let s = clamp(height / 720.0, 0.75, 2.5);
    let mut b = HudBuilder::new(out);

    match hud.game_phase {
        GamePhase::Title => {
            draw_title_overlay(&mut b, hud, width, height, s, time);
        }
        GamePhase::Playing => {
            draw_world_markers(&mut b, hud, camera_eye, width, height, s, time);
            draw_top_conquest_bar(&mut b, hud, width, s, time);
            draw_reticle_and_flight(&mut b, hud, width, height, s, time);
            draw_radar(&mut b, hud, height, s);
            draw_status_cluster(&mut b, hud, width, height, s);
            draw_kill_feed(&mut b, hud, width, s);
        }
        GamePhase::Respawn => {
            draw_top_conquest_bar(&mut b, hud, width, s, time);
            draw_respawn_overlay(&mut b, hud, width, height, s);
        }
        GamePhase::Victory | GamePhase::Defeat => {
            draw_top_conquest_bar(&mut b, hud, width, s, time);
            draw_endgame_overlay(&mut b, hud, width, height, s);
        }
    }

    if hud.show_telemetry {
        draw_telemetry_card(&mut b, hud, s);
    }
}

fn draw_top_conquest_bar(b: &mut HudBuilder<'_>, hud: &HudState, width: f32, s: f32, time: f32) {
    let cx = width * 0.5;
    let panel_w = 570.0 * s;
    let panel_h = 52.0 * s;
    let px = cx - panel_w * 0.5;
    let py = 12.0 * s;

    b.glass_panel(px, py, panel_w, panel_h, 6.0 * s, GLASS_BORDER);
    // Subtle faction accent strips along top edges
    b.rect(
        px + 2.0 * s,
        py + 1.0,
        170.0 * s,
        2.5 * s,
        VANGUARD_BLUE,
        1.0,
    );
    b.rect(
        px + panel_w - 172.0 * s,
        py + 1.0,
        170.0 * s,
        2.5 * s,
        DOMINION_RED,
        1.0,
    );

    let max_t = hud.max_tickets.max(1) as f32;
    let van_frac = saturate(hud.vanguard_tickets.max(0) as f32 / max_t);
    let dom_frac = saturate(hud.dominion_tickets.max(0) as f32 / max_t);

    // Vanguard side (left)
    b.text(
        px + 14.0 * s,
        py + 9.0 * s,
        1.45 * s,
        VANGUARD_LABEL,
        "VANGUARD",
    );
    b.buf.clear();
    let _ = write!(b.buf, "{}", hud.vanguard_tickets.max(0));
    let van_num = b.buf.clone();
    b.text_right(cx - 88.0 * s, py + 8.0 * s, 2.1 * s, TEXT_WHITE, &van_num);
    b.progress_bar(
        px + 14.0 * s,
        py + 30.0 * s,
        182.0 * s,
        11.0 * s,
        van_frac,
        VANGUARD_BLUE,
        true,
    );

    // Dominion side (right)
    b.text_right(
        px + panel_w - 14.0 * s,
        py + 9.0 * s,
        1.45 * s,
        DOMINION_LABEL,
        "DOMINION",
    );
    b.buf.clear();
    let _ = write!(b.buf, "{}", hud.dominion_tickets.max(0));
    let dom_num = b.buf.clone();
    b.text(cx + 88.0 * s, py + 8.0 * s, 2.1 * s, TEXT_WHITE, &dom_num);
    b.progress_bar(
        px + panel_w - 196.0 * s,
        py + 30.0 * s,
        182.0 * s,
        11.0 * s,
        dom_frac,
        DOMINION_RED,
        false,
    );

    // Center 5 Command Post diamonds (A..E)
    let cp_count = hud.command_posts.len().min(5);
    let spacing = 29.0 * s;
    let start_x = cx - ((cp_count.saturating_sub(1) as f32) * spacing) * 0.5;
    let cp_y = py + 26.0 * s;
    let pulse = 0.55 + 0.45 * (time * 6.0).sin();

    for (i, cp) in hud.command_posts.iter().take(5).enumerate() {
        let dx = start_x + (i as f32) * spacing;
        let col = cp.owner.color();
        b.diamond(dx, cp_y, 12.0 * s, [0.02, 0.04, 0.08, 0.92], 0.0);
        b.diamond(dx, cp_y, 10.5 * s, [col[0], col[1], col[2], 0.88], 0.0);
        b.diamond(dx, cp_y, 12.5 * s, [col[0], col[1], col[2], 0.95], 0.78);
        if cp.contested {
            b.diamond(
                dx,
                cp_y,
                (14.5 + pulse * 2.5) * s,
                [1.0, 0.85, 0.25, 0.55 + 0.4 * pulse],
                0.80,
            );
        }
        let letter = char::from(b'A' + (cp.id.min(4) as u8));
        let mut lb = [0u8; 1];
        lb[0] = letter as u8;
        let label = core::str::from_utf8(&lb).unwrap_or("?");
        b.text_centered(dx, cp_y - 3.5 * s, 1.0 * s, [0.02, 0.04, 0.08, 0.98], label);
    }

    // Dual Orbital Cruiser mini-bars tucked directly below Conquest bar
    let cruiser_w = 480.0 * s;
    let cruiser_h = if hud.in_ship || hud.altitude > 400.0 {
        26.0 * s
    } else {
        20.0 * s
    };
    let cr_x = cx - cruiser_w * 0.5;
    let cr_y = py + panel_h + 4.0 * s;
    b.rect(
        cr_x,
        cr_y,
        cruiser_w,
        cruiser_h,
        [0.02, 0.04, 0.09, 0.78],
        4.0 * s,
    );
    b.rect_outline(
        cr_x,
        cr_y,
        cruiser_w,
        cruiser_h,
        [0.34, 0.62, 0.88, 0.42],
        4.0 * s,
        1.0,
    );

    draw_cruiser_mini_bar(
        b,
        &hud.vanguard_cruiser,
        cr_x + 8.0 * s,
        cr_y + 3.0 * s,
        cruiser_w * 0.5 - 16.0 * s,
        cruiser_h - 6.0 * s,
        s,
        true,
    );
    draw_cruiser_mini_bar(
        b,
        &hud.dominion_cruiser,
        cx + 8.0 * s,
        cr_y + 3.0 * s,
        cruiser_w * 0.5 - 16.0 * s,
        cruiser_h - 6.0 * s,
        s,
        false,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_cruiser_mini_bar(
    b: &mut HudBuilder<'_>,
    ship: &CapitalShipHud,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    s: f32,
    is_left: bool,
) {
    let hull_frac = saturate(ship.hull / ship.max_hull.max(1.0));
    let shield_frac = saturate(ship.shield / ship.max_shield.max(1.0));
    let col = ship.faction.color();
    let name = if ship.name.is_empty() {
        ship.faction.name()
    } else {
        ship.name
    };

    let label_col = match ship.faction {
        Faction::Vanguard => VANGUARD_LABEL,
        Faction::Dominion => DOMINION_LABEL,
        Faction::Neutral => TEXT_WHITE,
    };
    let label_scale = 1.05 * s;
    if is_left {
        b.text(x, y, label_scale, label_col, name);
    } else {
        b.text_right(x + w, y, label_scale, label_col, name);
    }

    // Subsystem status pips
    let pip_count = ship.subsystems.len().min(4);
    for (i, sub) in ship.subsystems.iter().take(pip_count).enumerate() {
        let px = if is_left {
            x + w - ((pip_count - i) as f32) * 8.0 * s
        } else {
            x + (i as f32) * 8.0 * s
        };
        let pcol = if sub.destroyed {
            [0.25, 0.25, 0.30, 0.55]
        } else {
            [col[0], col[1], col[2], 0.95]
        };
        b.rect(px, y + 1.0 * s, 5.5 * s, 5.5 * s, pcol, 1.0);
    }

    let bar_y = y + (h - 7.5 * s).max(8.0 * s);
    b.progress_bar(x, bar_y, w, 4.0 * s, hull_frac, col, is_left);
    b.progress_bar(
        x,
        bar_y + 4.8 * s,
        w,
        2.5 * s,
        shield_frac,
        CYAN_ACCENT,
        is_left,
    );
}

fn draw_world_markers(
    b: &mut HudBuilder<'_>,
    hud: &HudState,
    camera_eye: Vec3,
    width: f32,
    height: f32,
    s: f32,
    time: f32,
) {
    let pulse = 0.5 + 0.5 * (time * 5.0).sin();

    // Ground Command Post 3D Markers
    for cp in &hud.command_posts {
        let Some(sp) = cp.screen_pos else {
            continue;
        };
        if !(0.03..=0.97).contains(&sp.x) || !(0.12..=0.88).contains(&sp.y) {
            continue;
        }
        let px = sp.x * width;
        let py = sp.y * height;
        let col = cp.owner.color();
        let dist = (cp.world_pos - camera_eye).length();

        b.diamond(px, py, 10.5 * s, [0.02, 0.04, 0.08, 0.72], 0.0);
        b.diamond(px, py, 9.0 * s, [col[0], col[1], col[2], 0.92], 0.62);
        if cp.contested {
            b.diamond(
                px,
                py,
                (12.5 + pulse * 3.0) * s,
                [1.0, 0.85, 0.25, 0.75],
                0.80,
            );
        }

        let letter = char::from(b'A' + (cp.id.min(4) as u8));
        let mut lb = [0u8; 1];
        lb[0] = letter as u8;
        let label = core::str::from_utf8(&lb).unwrap_or("?");
        b.text_centered(px, py - 3.5 * s, 1.0 * s, TEXT_WHITE, label);

        b.buf.clear();
        let _ = write!(b.buf, "{}M", dist.round() as i32);
        let dist_str = b.buf.clone();
        let dw = measure_text(&dist_str, (1.0 * s).round().max(1.0)) + 8.0 * s;
        b.rect(
            px - dw * 0.5,
            py + 12.0 * s,
            dw,
            12.0 * s,
            [0.02, 0.04, 0.08, 0.72],
            2.5 * s,
        );
        b.text_centered(
            px,
            py + 14.5 * s,
            1.0 * s,
            [col[0], col[1], col[2], 0.96],
            &dist_str,
        );
    }

    // Orbital Capital Ship Subsystem 3D Markers (compact de-collided pills; full label on locked target)
    let sub_scale = snap_text_scale(1.0 * s);
    let focus_px = hud
        .target_screen_pos
        .map(|tp| (tp.x * width, tp.y * height))
        .unwrap_or((width * 0.5, height * 0.5));

    let mut visible_subs: [(f32, f32, f32, f32, Faction, SubsystemKind, bool); 8] = [(
        0.0,
        0.0,
        0.0,
        0.0,
        Faction::Neutral,
        SubsystemKind::Bridge,
        false,
    ); 8];
    let mut sub_count = 0usize;
    let mut best_idx: Option<usize> = None;
    let mut best_focus_d2 = f32::MAX;

    let ships = [&hud.dominion_cruiser, &hud.vanguard_cruiser];
    for ship in ships {
        for sub in &ship.subsystems {
            if sub.destroyed || sub_count >= visible_subs.len() {
                continue;
            }
            let Some(sp) = sub.screen_pos else {
                continue;
            };
            if !(0.04..=0.96).contains(&sp.x) || !(0.12..=0.88).contains(&sp.y) {
                continue;
            }
            let px = sp.x * width;
            let py = sp.y * height;
            let hp_frac = saturate(sub.health / sub.max_health.max(1.0));
            let dist = (sub.world_pos - camera_eye).length();
            let fd2 = (px - focus_px.0).powi(2) + (py - focus_px.1).powi(2);
            if fd2 < best_focus_d2 && (hud.target_screen_pos.is_some() || fd2 < (180.0 * s).powi(2))
            {
                best_focus_d2 = fd2;
                best_idx = Some(sub_count);
            }
            visible_subs[sub_count] = (px, py, hp_frac, dist, sub.faction, sub.kind, false);
            sub_count += 1;
        }
    }
    if let Some(bi) = best_idx {
        visible_subs[bi].6 = true;
    }

    // Track placed label pill rects `[x0, y0, x1, y1]` to prevent overlapping text pills.
    let mut placed_pills: [[f32; 4]; 16] = [[0.0; 4]; 16];
    let mut pill_count = 0usize;

    for &(px, py, hp_frac, dist, faction, kind, is_primary) in &visible_subs[..sub_count] {
        let col = faction.color();
        let txt_col = match faction {
            Faction::Vanguard => VANGUARD_LABEL,
            Faction::Dominion => DOMINION_LABEL,
            Faction::Neutral => TEXT_WHITE,
        };

        b.diamond(px, py, 7.5 * s, [0.02, 0.04, 0.08, 0.72], 0.0);
        b.diamond(px, py, 6.5 * s, [col[0], col[1], col[2], 0.94], 0.62);
        b.progress_bar(
            px - 15.0 * s,
            py + 9.0 * s,
            30.0 * s,
            3.0 * s,
            hp_frac,
            col,
            false,
        );

        let lbl = if is_primary {
            kind.label()
        } else {
            match kind {
                SubsystemKind::ShieldGenerator => "SHD",
                SubsystemKind::Bridge => "BRG",
                SubsystemKind::Engines => "ENG",
                SubsystemKind::Turrets => "TUR",
            }
        };
        let lw = measure_text(lbl, sub_scale) + 8.0 * s;
        let lh = 11.5 * s;

        // Candidate vertical offsets alternating above/below diamond so clustered subsystems stagger cleanly.
        let candidates = if is_primary {
            [-36.0 * s, -48.0 * s, 26.0 * s, 38.0 * s]
        } else {
            [-20.0 * s, 16.0 * s, -34.0 * s, 30.0 * s]
        };
        let mut chosen_y = py + candidates[0];
        for &dy in &candidates {
            let cy0 = py + dy;
            let r = [px - lw * 0.5, cy0, px + lw * 0.5, cy0 + lh];
            let collides = placed_pills[..pill_count].iter().any(|p| {
                r[0] < p[2] + 3.0 * s
                    && r[2] + 3.0 * s > p[0]
                    && r[1] < p[3] + 2.0 * s
                    && r[3] + 2.0 * s > p[1]
            });
            if !collides {
                chosen_y = cy0;
                break;
            }
        }
        if pill_count < placed_pills.len() {
            placed_pills[pill_count] = [px - lw * 0.5, chosen_y, px + lw * 0.5, chosen_y + lh];
            pill_count += 1;
        }
        // Subtle leader tick if staggered away from the diamond
        if (chosen_y + lh * 0.5 - py).abs() > 22.0 * s {
            let y_edge = if chosen_y < py {
                chosen_y + lh
            } else {
                chosen_y
            };
            b.line(px, py, px, y_edge, 1.0 * s, [col[0], col[1], col[2], 0.55]);
        }

        b.rect(
            px - lw * 0.5,
            chosen_y,
            lw,
            lh,
            [0.02, 0.04, 0.08, 0.80],
            2.0 * s,
        );
        b.text_centered(px, chosen_y + 2.2 * s, sub_scale, txt_col, lbl);

        // Show distance readout exclusively for the focused/locked subsystem to eliminate clutter.
        if is_primary {
            b.buf.clear();
            let _ = write!(b.buf, "{}M", dist.round() as i32);
            let dstr = b.buf.clone();
            let dw = measure_text(&dstr, sub_scale) + 8.0 * s;
            let dy_dist = if chosen_y < py {
                chosen_y - 12.5 * s
            } else {
                chosen_y + lh + 2.0 * s
            };
            b.rect(
                px - dw * 0.5,
                dy_dist,
                dw,
                11.0 * s,
                [0.02, 0.04, 0.08, 0.78],
                2.0 * s,
            );
            b.text_centered(px, dy_dist + 2.0 * s, sub_scale, TEXT_WHITE, &dstr);
        }
    }
}

fn draw_reticle_and_flight(
    b: &mut HudBuilder<'_>,
    hud: &HudState,
    width: f32,
    height: f32,
    s: f32,
    time: f32,
) {
    let cx = width * 0.5;
    let cy = height * 0.5;
    let ret_col = if hud.weapon_overheated {
        RED_ACCENT
    } else {
        [0.72, 0.94, 1.0, 0.90]
    };

    if hud.in_ship {
        // Starfighter tactical bracket reticle + flight telemetry ladders
        let br = 34.0 * s;
        let bh = 22.0 * s;
        // Left & right angled brackets
        b.line(cx - br, cy - bh, cx - br - 8.0 * s, cy, 2.0 * s, ret_col);
        b.line(cx - br - 8.0 * s, cy, cx - br, cy + bh, 2.0 * s, ret_col);
        b.line(cx + br, cy - bh, cx + br + 8.0 * s, cy, 2.0 * s, ret_col);
        b.line(cx + br + 8.0 * s, cy, cx + br, cy + bh, 2.0 * s, ret_col);

        // Horizon reference ticks
        b.line(
            cx - 88.0 * s,
            cy,
            cx - 56.0 * s,
            cy,
            1.6 * s,
            [0.45, 0.85, 1.0, 0.55],
        );
        b.line(
            cx + 56.0 * s,
            cy,
            cx + 88.0 * s,
            cy,
            1.6 * s,
            [0.45, 0.85, 1.0, 0.55],
        );
        b.circle(cx, cy, 2.5 * s, TEXT_WHITE, 0.0);

        // Left-of-reticle Speed indicator + Boost bar
        let spd_x = cx - 156.0 * s;
        b.glass_panel(
            spd_x - 66.0 * s,
            cy - 26.0 * s,
            72.0 * s,
            52.0 * s,
            4.0 * s,
            GLASS_BORDER,
        );
        b.text_centered(spd_x - 30.0 * s, cy - 21.0 * s, 1.1 * s, TEXT_MUTED, "SPD");
        b.buf.clear();
        let _ = write!(b.buf, "{}", hud.speed.round() as i32);
        let spd_str = b.buf.clone();
        b.text_centered(
            spd_x - 30.0 * s,
            cy - 8.0 * s,
            1.8 * s,
            CYAN_ACCENT,
            &spd_str,
        );
        b.progress_bar(
            spd_x - 58.0 * s,
            cy + 14.0 * s,
            56.0 * s,
            5.0 * s,
            hud.boost,
            AMBER_ACCENT,
            false,
        );

        // Right-of-reticle Altitude indicator + Regime badge
        let alt_x = cx + 156.0 * s;
        let reg_col = regime_badge_color(hud.regime);
        b.glass_panel(
            alt_x - 6.0 * s,
            cy - 26.0 * s,
            84.0 * s,
            52.0 * s,
            4.0 * s,
            reg_col,
        );
        b.text_centered(
            alt_x + 36.0 * s,
            cy - 21.0 * s,
            1.1 * s,
            TEXT_MUTED,
            "ALT M",
        );
        b.buf.clear();
        let _ = write!(b.buf, "{}", hud.altitude.round() as i32);
        let alt_str = b.buf.clone();
        b.text_centered(
            alt_x + 36.0 * s,
            cy - 8.0 * s,
            1.8 * s,
            TEXT_WHITE,
            &alt_str,
        );
        b.text_centered(
            alt_x + 36.0 * s,
            cy + 11.5 * s,
            1.05 * s,
            reg_col,
            hud.regime.label(),
        );
    } else {
        // Infantry Battlefront dynamic 4-tick crosshair
        let gap = (7.0 + hud.weapon_heat * 10.0) * s;
        let len = 9.0 * s;
        let thick = 2.0 * s;
        b.line(cx - gap - len, cy, cx - gap, cy, thick, ret_col);
        b.line(cx + gap, cy, cx + gap + len, cy, thick, ret_col);
        b.line(cx, cy - gap - len, cx, cy - gap, thick, ret_col);
        b.line(cx, cy + gap, cx, cy + gap + len, thick, ret_col);
        b.circle(cx, cy, 2.0 * s, TEXT_WHITE, 0.0);
    }

    // Compact weapon heat bar directly under reticle when firing/hot
    if hud.weapon_heat > 0.03 || hud.weapon_overheated {
        let hw = 64.0 * s;
        let heat_col = if hud.weapon_overheated {
            RED_ACCENT
        } else if hud.weapon_heat > 0.72 {
            [1.0, 0.45, 0.16, 0.95]
        } else {
            AMBER_ACCENT
        };
        b.progress_bar(
            cx - hw * 0.5,
            cy + 30.0 * s,
            hw,
            4.5 * s,
            hud.weapon_heat,
            heat_col,
            false,
        );
        if hud.weapon_overheated {
            b.text_centered(cx, cy + 38.0 * s, 1.15 * s, RED_ACCENT, "OVERHEAT");
        }
    }

    // Hit / Kill Confirmation X Marker
    let hm = hud.hit_marker.max(hud.kill_marker);
    if hm > 0.02 {
        let col = if hud.kill_marker > 0.05 {
            [1.0, 0.34, 0.24, saturate(hm)]
        } else {
            [1.0, 0.98, 0.92, saturate(hm)]
        };
        let d0 = 6.0 * s;
        let d1 = 15.0 * s;
        let th = 2.4 * s;
        b.line(cx - d1, cy - d1, cx - d0, cy - d0, th, col);
        b.line(cx + d0, cy - d0, cx + d1, cy - d1, th, col);
        b.line(cx - d1, cy + d1, cx - d0, cy + d0, th, col);
        b.line(cx + d0, cy + d0, cx + d1, cy + d1, th, col);
    }

    // Enemy Target Bracket Box + Missile Lock Ring
    let mut target_px = None;
    if let Some(tp) = hud.target_screen_pos
        && (0.02..=0.98).contains(&tp.x)
        && (0.04..=0.96).contains(&tp.y)
    {
        let tx = tp.x * width;
        let ty = tp.y * height;
        target_px = Some((tx, ty));
        let half = 16.0 * s;
        let arm = 6.0 * s;
        let tcol = if hud.missile_lock >= 0.95 {
            RED_ACCENT
        } else {
            [1.0, 0.55, 0.24, 0.95]
        };
        // 4 crisp corner brackets
        b.line(
            tx - half,
            ty - half,
            tx - half + arm,
            ty - half,
            2.0 * s,
            tcol,
        );
        b.line(
            tx - half,
            ty - half,
            tx - half,
            ty - half + arm,
            2.0 * s,
            tcol,
        );
        b.line(
            tx + half,
            ty - half,
            tx + half - arm,
            ty - half,
            2.0 * s,
            tcol,
        );
        b.line(
            tx + half,
            ty - half,
            tx + half,
            ty - half + arm,
            2.0 * s,
            tcol,
        );
        b.line(
            tx - half,
            ty + half,
            tx - half + arm,
            ty + half,
            2.0 * s,
            tcol,
        );
        b.line(
            tx - half,
            ty + half,
            tx - half,
            ty + half - arm,
            2.0 * s,
            tcol,
        );
        b.line(
            tx + half,
            ty + half,
            tx + half - arm,
            ty + half,
            2.0 * s,
            tcol,
        );
        b.line(
            tx + half,
            ty + half,
            tx + half,
            ty + half - arm,
            2.0 * s,
            tcol,
        );

        if hud.missile_lock > 0.02 {
            let lock_frac = saturate(hud.missile_lock);
            let ring_r = (26.0 - 5.0 * lock_frac) * s;
            let ring_col = if lock_frac >= 0.95 {
                let blink = 0.65 + 0.35 * (time * 16.0).sin();
                [1.0, 0.22, 0.22, blink]
            } else {
                AMBER_ACCENT
            };
            b.arc(tx, ty, ring_r, ring_col, 0.84, lock_frac);
            if lock_frac >= 0.95 {
                b.text_centered(tx, ty + half + 6.0 * s, 1.15 * s, RED_ACCENT, "LOCK");
            }
        }
    }

    // Target Lead Pip Circle
    if let Some(lp) = hud.lead_pip_screen_pos
        && (0.02..=0.98).contains(&lp.x)
        && (0.04..=0.96).contains(&lp.y)
    {
        let lx = lp.x * width;
        let ly = lp.y * height;
        if let Some((tx, ty)) = target_px {
            b.line(tx, ty, lx, ly, 1.2 * s, [1.0, 0.82, 0.32, 0.45]);
        }
        b.circle(lx, ly, 8.5 * s, [1.0, 0.86, 0.30, 0.92], 0.72);
        b.circle(lx, ly, 2.0 * s, TEXT_WHITE, 0.0);
    }

    // Context Interaction Prompt Pill
    if let Some(prompt) = &hud.interact_prompt
        && !prompt.is_empty()
    {
        let pscale = snap_text_scale(1.6 * s);
        let tw = measure_text(prompt, pscale);
        let pw = tw + 28.0 * s;
        let ph = 30.0 * s;
        let px = cx - pw * 0.5;
        let py = cy + 92.0 * s;
        b.glass_panel(px, py, pw, ph, 6.0 * s, CYAN_ACCENT);
        b.text_centered(
            cx,
            py + (ph - GLYPH_H * pscale) * 0.5,
            pscale,
            TEXT_WHITE,
            prompt,
        );
    }
}

fn draw_radar(b: &mut HudBuilder<'_>, hud: &HudState, height: f32, s: f32) {
    let radius = 74.0 * s;
    let cx = 20.0 * s + radius;
    let cy = height - 22.0 * s - radius;

    // Translucent dark circular radar dish + range rings + FOV cone
    b.circle(cx, cy, radius, GLASS_BG, 0.0);
    b.circle(cx, cy, radius, GLASS_BORDER, 0.96);
    b.circle(cx, cy, radius * 0.52, [0.32, 0.66, 0.92, 0.22], 0.96);
    b.line(
        cx - radius * 0.92,
        cy,
        cx + radius * 0.92,
        cy,
        1.0 * s,
        [0.32, 0.66, 0.92, 0.18],
    );
    b.line(
        cx,
        cy - radius * 0.92,
        cx,
        cy + radius * 0.92,
        1.0 * s,
        [0.32, 0.66, 0.92, 0.18],
    );
    // Forward FOV wedge pointing UP (-Z)
    let cone = radius * 0.88;
    b.line(
        cx,
        cy,
        cx - cone * 0.55,
        cy - cone * 0.82,
        1.2 * s,
        [0.40, 0.85, 1.0, 0.30],
    );
    b.line(
        cx,
        cy,
        cx + cone * 0.55,
        cy - cone * 0.82,
        1.2 * s,
        [0.40, 0.85, 1.0, 0.30],
    );

    let range = hud.radar_range.max(50.0);
    for blip in &hud.radar_blips {
        let mut nx = blip.rel_x / range;
        let mut nz = blip.rel_z / range;
        let len_sq = nx * nx + nz * nz;
        if len_sq > 0.8464 {
            // Clamp to 0.92 radius edge
            let inv = 0.92 / len_sq.sqrt();
            nx *= inv;
            nz *= inv;
        }
        let bx = cx + nx * radius;
        let by = cy + nz * radius; // -Z forward => negative nz => UP on screen
        let col = blip.faction.color();

        match blip.kind {
            RadarBlipKind::CommandPost => {
                b.diamond(bx, by, 5.5 * s, [0.02, 0.04, 0.08, 0.9], 0.0);
                b.diamond(bx, by, 4.2 * s, col, 0.0);
            }
            RadarBlipKind::CapitalShip => {
                b.line(bx - 6.0 * s, by + 3.0 * s, bx, by - 5.0 * s, 2.2 * s, col);
                b.line(bx, by - 5.0 * s, bx + 6.0 * s, by + 3.0 * s, 2.2 * s, col);
            }
            RadarBlipKind::Subsystem => {
                b.diamond(bx, by, 3.6 * s, AMBER_ACCENT, 0.0);
            }
            RadarBlipKind::Starfighter => {
                b.line(bx - 3.8 * s, by + 2.5 * s, bx, by - 3.8 * s, 1.7 * s, col);
                b.line(bx, by - 3.8 * s, bx + 3.8 * s, by + 2.5 * s, 1.7 * s, col);
            }
            RadarBlipKind::HoverTank => {
                b.rect(bx - 3.2 * s, by - 3.2 * s, 6.4 * s, 6.4 * s, col, 1.0);
            }
            RadarBlipKind::Infantry => {
                b.circle(bx, by, 2.8 * s, col, 0.0);
            }
        }

        // Subtle altitude delta stalk for orbital / aerial blips
        if blip.rel_y.abs() > 90.0 {
            let dir = if blip.rel_y > 0.0 { -1.0 } else { 1.0 };
            b.line(
                bx,
                by + dir * 4.0 * s,
                bx,
                by + dir * 9.0 * s,
                1.1 * s,
                [col[0], col[1], col[2], 0.65],
            );
        }
    }

    // Player center chevron
    b.line(
        cx - 4.0 * s,
        cy + 4.0 * s,
        cx,
        cy - 5.0 * s,
        2.0 * s,
        TEXT_WHITE,
    );
    b.line(
        cx,
        cy - 5.0 * s,
        cx + 4.0 * s,
        cy + 4.0 * s,
        2.0 * s,
        TEXT_WHITE,
    );

    // Radar range pill at bottom edge
    b.buf.clear();
    let _ = write!(b.buf, "{}M", range.round() as i32);
    let rstr = b.buf.clone();
    b.rect(
        cx - 24.0 * s,
        cy + radius - 9.0 * s,
        48.0 * s,
        14.0 * s,
        GLASS_DARK,
        3.0 * s,
    );
    b.text_centered(cx, cy + radius - 6.0 * s, 1.1 * s, TEXT_MUTED, &rstr);
}

fn draw_status_cluster(b: &mut HudBuilder<'_>, hud: &HudState, width: f32, height: f32, s: f32) {
    let pw = 276.0 * s;
    let ph = 116.0 * s;
    let px = width - pw - 18.0 * s;
    let py = height - ph - 18.0 * s;

    b.glass_panel(px, py, pw, ph, 6.0 * s, GLASS_BORDER);

    // Header: Class / Ship + Regime Badge
    let unit_label = if hud.in_ship {
        "STARFIGHTER"
    } else {
        hud.player_class.name()
    };
    b.text(
        px + 12.0 * s,
        py + 10.0 * s,
        1.4 * s,
        CYAN_ACCENT,
        unit_label,
    );

    let reg_col = regime_badge_color(hud.regime);
    let reg_label = hud.regime.label();
    let badge_scale = snap_text_scale(1.0 * s);
    let badge_w = measure_text(reg_label, badge_scale) + 12.0 * s;
    let badge_x = px + pw - badge_w - 10.0 * s;
    b.rect(
        badge_x,
        py + 7.0 * s,
        badge_w,
        15.0 * s,
        [
            reg_col[0] * 0.22,
            reg_col[1] * 0.22,
            reg_col[2] * 0.22,
            0.85,
        ],
        3.0 * s,
    );
    b.rect_outline(
        badge_x,
        py + 7.0 * s,
        badge_w,
        15.0 * s,
        reg_col,
        3.0 * s,
        1.0,
    );
    b.text_centered(
        badge_x + badge_w * 0.5,
        py + 10.5 * s,
        badge_scale,
        reg_col,
        reg_label,
    );

    // Shield bar
    let sh_frac = saturate(hud.player_shield / hud.player_max_shield.max(1.0));
    b.text(px + 12.0 * s, py + 31.0 * s, 1.0 * s, CYAN_ACCENT, "SHD");
    b.progress_bar(
        px + 44.0 * s,
        py + 31.0 * s,
        172.0 * s,
        9.0 * s,
        sh_frac,
        CYAN_ACCENT,
        false,
    );
    b.buf.clear();
    let _ = write!(b.buf, "{}", hud.player_shield.round() as i32);
    let sh_str = b.buf.clone();
    b.text_right(
        px + pw - 12.0 * s,
        py + 31.0 * s,
        1.0 * s,
        TEXT_WHITE,
        &sh_str,
    );

    // Health bar
    let hp_frac = saturate(hud.player_health / hud.player_max_health.max(1.0));
    let hp_col = if hp_frac > 0.5 {
        GREEN_ACCENT
    } else if hp_frac > 0.25 {
        AMBER_ACCENT
    } else {
        RED_ACCENT
    };
    b.text(px + 12.0 * s, py + 48.0 * s, 1.0 * s, hp_col, "HP");
    b.progress_bar(
        px + 44.0 * s,
        py + 48.0 * s,
        172.0 * s,
        11.0 * s,
        hp_frac,
        hp_col,
        false,
    );
    b.buf.clear();
    let _ = write!(b.buf, "{}", hud.player_health.round() as i32);
    let hp_str = b.buf.clone();
    b.text_right(
        px + pw - 12.0 * s,
        py + 49.0 * s,
        1.0 * s,
        TEXT_WHITE,
        &hp_str,
    );

    // Weapon heat bar
    let heat_col = if hud.weapon_overheated {
        RED_ACCENT
    } else {
        AMBER_ACCENT
    };
    b.text(px + 12.0 * s, py + 67.0 * s, 1.0 * s, heat_col, "WPN");
    b.progress_bar(
        px + 44.0 * s,
        py + 67.0 * s,
        172.0 * s,
        7.5 * s,
        hud.weapon_heat,
        heat_col,
        false,
    );
    b.buf.clear();
    let _ = write!(
        b.buf,
        "{}%",
        (saturate(hud.weapon_heat) * 100.0).round() as i32
    );
    let ht_str = b.buf.clone();
    b.text_right(
        px + pw - 12.0 * s,
        py + 66.5 * s,
        1.1 * s,
        TEXT_MUTED,
        &ht_str,
    );

    // Boost / Secondary bar
    if hud.in_ship {
        b.text(
            px + 12.0 * s,
            py + 82.0 * s,
            1.1 * s,
            [0.98, 0.72, 0.26, 0.95],
            "BST",
        );
        b.progress_bar(
            px + 44.0 * s,
            py + 82.0 * s,
            172.0 * s,
            7.0 * s,
            hud.boost,
            [0.98, 0.72, 0.26, 0.95],
            false,
        );
        b.buf.clear();
        let _ = write!(b.buf, "MSL {}", hud.ammo.max(0));
        let msl = b.buf.clone();
        b.text_right(
            px + pw - 12.0 * s,
            py + 81.5 * s,
            1.05 * s,
            TEXT_MUTED,
            &msl,
        );
    } else {
        let ready = hud.secondary_cooldown <= 0.05;
        let cd_frac = if ready {
            1.0
        } else {
            saturate(1.0 - hud.secondary_cooldown / 8.0)
        };
        b.text(px + 12.0 * s, py + 82.0 * s, 1.1 * s, TEXT_MUTED, "ORD");
        b.progress_bar(
            px + 44.0 * s,
            py + 82.0 * s,
            172.0 * s,
            7.0 * s,
            cd_frac,
            if ready {
                CYAN_ACCENT
            } else {
                [0.45, 0.55, 0.65, 0.8]
            },
            false,
        );
        b.text_right(
            px + pw - 12.0 * s,
            py + 81.5 * s,
            1.05 * s,
            if ready { CYAN_ACCENT } else { TEXT_MUTED },
            if ready { "RDY" } else { "WAIT" },
        );
    }

    // Bottom telemetry strip: Speed, Altitude, Kills
    b.buf.clear();
    let _ = write!(
        b.buf,
        "SPD {:>3}   ALT {:>4}M   K {}",
        hud.speed.round() as i32,
        hud.altitude.round() as i32,
        hud.player_kills
    );
    let foot = b.buf.clone();
    b.text(px + 12.0 * s, py + 98.0 * s, 1.15 * s, TEXT_MUTED, &foot);
}

fn draw_kill_feed(b: &mut HudBuilder<'_>, hud: &HudState, width: f32, s: f32) {
    if hud.kill_feed.is_empty() {
        return;
    }
    let scale = snap_text_scale(1.0 * s);
    let right_edge = width - 18.0 * s;
    let mut y = 16.0 * s;

    for entry in hud.kill_feed.iter().rev().take(4) {
        let fade = clamp(1.0 - (entry.age_sec - 4.5) * 0.5, 0.0, 1.0);
        if fade <= 0.02 {
            continue;
        }
        let tw = measure_text(&entry.text, scale);
        let bw = (tw + 20.0 * s).min(340.0 * s);
        let bh = 19.0 * s;
        let bx = right_edge - bw;
        let fcol = entry.faction.color();

        b.rect(bx, y, bw, bh, [0.02, 0.05, 0.09, 0.64 * fade], 3.0 * s);
        b.rect(
            bx + bw - 3.5 * s,
            y,
            3.5 * s,
            bh,
            [fcol[0], fcol[1], fcol[2], 0.95 * fade],
            1.0,
        );
        b.text(
            bx + 8.0 * s,
            y + 5.5 * s,
            scale,
            [0.94, 0.97, 1.0, 0.95 * fade],
            &entry.text,
        );
        y += bh + 4.0 * s;
    }
}

/// Formats a finite `f32` with 0, 1, or 2 decimal places right-aligned to `min_width`
/// without pulling `core::num::flt2dec` into the release binary.
#[inline(never)]
fn push_hud_fixed(out: &mut String, val: f32, decimals: u8, min_width: usize) {
    let mut tmp = [0u8; 24];
    let mut len = 0usize;
    let scale: u64 = match decimals {
        0 => 1,
        1 => 10,
        _ => 100,
    };
    let clean = if val.is_finite() { val } else { 0.0 };
    let negative = clean < 0.0;
    let scaled = ((clean.abs() as f64) * (scale as f64)).round() as u64;
    let mut int_part = scaled / scale;
    let frac = scaled % scale;

    if decimals >= 2 {
        tmp[len] = b'0' + (frac % 10) as u8;
        len += 1;
        tmp[len] = b'0' + ((frac / 10) % 10) as u8;
        len += 1;
        tmp[len] = b'.';
        len += 1;
    } else if decimals == 1 {
        tmp[len] = b'0' + (frac % 10) as u8;
        len += 1;
        tmp[len] = b'.';
        len += 1;
    }

    loop {
        tmp[len] = b'0' + (int_part % 10) as u8;
        len += 1;
        int_part /= 10;
        if int_part == 0 {
            break;
        }
    }
    if negative && scaled > 0 {
        tmp[len] = b'-';
        len += 1;
    }
    for _ in len..min_width {
        out.push(' ');
    }
    while len > 0 {
        len -= 1;
        out.push(tmp[len] as char);
    }
}

fn draw_telemetry_card(b: &mut HudBuilder<'_>, hud: &HudState, s: f32) {
    let t = &hud.telemetry_snapshot;
    let x = 16.0 * s;
    let y = 16.0 * s;
    let w = 266.0 * s;
    let h = 132.0 * s;

    b.glass_panel(x, y, w, h, 6.0 * s, GREEN_ACCENT);
    b.rect(
        x + 2.0 * s,
        y + 1.0,
        w - 4.0 * s,
        2.5 * s,
        GREEN_ACCENT,
        1.0,
    );
    b.text(
        x + 10.0 * s,
        y + 9.0 * s,
        1.25 * s,
        GREEN_ACCENT,
        "TELEMETRY [F3]",
    );

    let sc = 1.15 * s;
    let mut row_y = y + 27.0 * s;
    let step = 16.5 * s;

    b.buf.clear();
    b.buf.push_str("FPS ");
    push_hud_fixed(&mut b.buf, t.fps, 1, 5);
    b.buf.push_str("   FRAME ");
    push_hud_fixed(&mut b.buf, t.frame_ms, 2, 5);
    b.buf.push_str(" MS");
    let l1 = b.buf.clone();
    b.text(x + 10.0 * s, row_y, sc, TEXT_WHITE, &l1);
    row_y += step;

    b.buf.clear();
    b.buf.push_str("P50 ");
    push_hud_fixed(&mut b.buf, t.p50_ms, 1, 4);
    b.buf.push_str("  P95 ");
    push_hud_fixed(&mut b.buf, t.p95_ms, 1, 4);
    b.buf.push_str("  P99 ");
    push_hud_fixed(&mut b.buf, t.p99_ms, 1, 4);
    let l2 = b.buf.clone();
    b.text(x + 10.0 * s, row_y, sc, TEXT_MUTED, &l2);
    row_y += step;

    b.buf.clear();
    b.buf.push_str("SIM ");
    push_hud_fixed(&mut b.buf, t.sim_ms, 2, 4);
    b.buf.push_str(" MS   RND ");
    push_hud_fixed(&mut b.buf, t.render_ms, 2, 4);
    b.buf.push_str(" MS");
    let l3 = b.buf.clone();
    b.text(x + 10.0 * s, row_y, sc, TEXT_MUTED, &l3);
    row_y += step;

    b.buf.clear();
    let _ = write!(
        b.buf,
        "DRAWS {:>3}    INST {:>5}",
        t.draw_calls, t.instances
    );
    let l4 = b.buf.clone();
    b.text(x + 10.0 * s, row_y, sc, CYAN_ACCENT, &l4);
    row_y += step;

    b.buf.clear();
    b.buf.push_str("ALT ");
    push_hud_fixed(&mut b.buf, t.altitude_m, 0, 5);
    b.buf.push_str("M   [");
    b.buf.push_str(t.regime.label());
    b.buf.push(']');
    let l5 = b.buf.clone();
    b.text(x + 10.0 * s, row_y, sc, regime_badge_color(t.regime), &l5);
    row_y += step;

    b.buf.clear();
    b.buf.push_str("POS ");
    push_hud_fixed(&mut b.buf, t.player_pos.x, 0, 0);
    b.buf.push_str(", ");
    push_hud_fixed(&mut b.buf, t.player_pos.y, 0, 0);
    b.buf.push_str(", ");
    push_hud_fixed(&mut b.buf, t.player_pos.z, 0, 0);
    let l6 = b.buf.clone();
    b.text(x + 10.0 * s, row_y, sc, TEXT_MUTED, &l6);
}

fn draw_title_overlay(
    b: &mut HudBuilder<'_>,
    _hud: &HudState,
    width: f32,
    height: f32,
    s: f32,
    time: f32,
) {
    let cx = width * 0.5;
    // Sleek dark cinematic letterbox bars top & bottom with hairline cyan border
    b.rect(0.0, 0.0, width, 128.0 * s, [0.01, 0.02, 0.05, 0.74], 0.0);
    b.rect(0.0, 128.0 * s, width, 1.5 * s, [0.24, 0.78, 1.0, 0.35], 0.0);
    b.rect(
        0.0,
        height - 132.0 * s,
        width,
        132.0 * s,
        [0.01, 0.02, 0.05, 0.78],
        0.0,
    );
    b.rect(
        0.0,
        height - 133.5 * s,
        width,
        1.5 * s,
        [0.24, 0.78, 1.0, 0.35],
        0.0,
    );

    // Main title emblem
    let title_y = 26.0 * s;
    b.text_centered(cx, title_y, 5.2 * s, TEXT_WHITE, "ORBITAL FRONT");
    // Sleek flanking cyan/gold accent lines
    b.rect(
        cx - 230.0 * s,
        title_y + 44.0 * s,
        460.0 * s,
        2.5 * s,
        CYAN_ACCENT,
        1.0,
    );
    b.text_centered(
        cx,
        title_y + 54.0 * s,
        1.55 * s,
        [0.78, 0.90, 1.0, 0.95],
        "CONTINUOUS SPACE-TO-GROUND COMBINED ARMS",
    );

    // Pulsing Deploy CTA button (dynamically sized to exact snapped text width + generous padding)
    let pulse = 0.65 + 0.35 * (time * 3.5).sin();
    let cta_text = "[ENTER / CLICK] DEPLOY TO BATTLE";
    let cta_scale = snap_text_scale(1.8 * s);
    let cta_w = measure_text(cta_text, cta_scale) + 48.0 * s;
    let cta_h = 40.0 * s;
    let cta_x = cx - cta_w * 0.5;
    let cta_y = height - 108.0 * s;
    b.rect(
        cta_x,
        cta_y,
        cta_w,
        cta_h,
        [0.05, 0.14, 0.26, 0.88],
        6.0 * s,
    );
    b.rect_outline(
        cta_x,
        cta_y,
        cta_w,
        cta_h,
        [0.32, 0.84, 1.0, 0.65 + 0.35 * pulse],
        6.0 * s,
        2.0 * s,
    );
    b.text_centered(
        cx,
        cta_y + (cta_h - GLYPH_H * cta_scale) * 0.5,
        cta_scale,
        TEXT_WHITE,
        cta_text,
    );

    // Concise keybind strip
    b.text_centered(
        cx,
        height - 46.0 * s,
        1.25 * s,
        TEXT_MUTED,
        "WASD MOVE/FLY   MOUSE AIM   LMB FIRE   RMB MISSILE   E BOARD/EXIT   V CAM   1-4 CLASS   F3 STATS",
    );
    b.text_centered(
        cx,
        height - 24.0 * s,
        1.1 * s,
        [0.45, 0.72, 0.95, 0.80],
        "VANGUARD COALITION VS IRON DOMINION  //  SEAMLESS CANYON TO LOW ORBIT",
    );
}

fn draw_respawn_overlay(b: &mut HudBuilder<'_>, hud: &HudState, width: f32, height: f32, s: f32) {
    let cx = width * 0.5;
    let cy = height * 0.5;
    let pw = 560.0 * s;
    let ph = 256.0 * s;
    let px = cx - pw * 0.5;
    let py = cy - ph * 0.5 + 16.0 * s;

    b.rect(0.0, 0.0, width, height, [0.01, 0.02, 0.05, 0.48], 0.0);
    b.glass_panel(px, py, pw, ph, 8.0 * s, CYAN_ACCENT);
    b.text_centered(cx, py + 18.0 * s, 2.4 * s, TEXT_WHITE, "REDEPLOYMENT");

    // Class selection row ([1]..[4])
    b.text_centered(
        cx,
        py + 52.0 * s,
        1.25 * s,
        TEXT_MUTED,
        "SELECT INFANTRY CLASS [1-4]",
    );
    let card_w = 122.0 * s;
    let card_h = 54.0 * s;
    let gap = 10.0 * s;
    let row_w = card_w * 4.0 + gap * 3.0;
    let row_x = cx - row_w * 0.5;
    let row_y = py + 72.0 * s;

    for (i, cls) in InfantryClass::ALL.iter().enumerate() {
        let x = row_x + (i as f32) * (card_w + gap);
        let selected = *cls == hud.player_class;
        let bg = if selected {
            [0.10, 0.26, 0.44, 0.90]
        } else {
            [0.04, 0.08, 0.14, 0.78]
        };
        let border = if selected { CYAN_ACCENT } else { GLASS_BORDER };
        b.rect(x, row_y, card_w, card_h, bg, 5.0 * s);
        b.rect_outline(
            x,
            row_y,
            card_w,
            card_h,
            border,
            5.0 * s,
            if selected { 2.0 } else { 1.0 },
        );

        b.buf.clear();
        let _ = write!(b.buf, "[{}] {}", i + 1, cls.name());
        let cname = b.buf.clone();
        b.text_centered(
            x + card_w * 0.5,
            row_y + 12.0 * s,
            1.25 * s,
            if selected { TEXT_WHITE } else { TEXT_MUTED },
            &cname,
        );
        b.buf.clear();
        let _ = write!(
            b.buf,
            "HP {} SHD {}",
            cls.max_health() as i32,
            cls.max_shield() as i32
        );
        let stats = b.buf.clone();
        b.text_centered(
            x + card_w * 0.5,
            row_y + 32.0 * s,
            1.05 * s,
            CYAN_ACCENT,
            &stats,
        );
    }

    // Spawn Command Post status
    let cp_name = hud
        .command_posts
        .get(hud.selected_spawn_cp)
        .map(|cp| cp.name)
        .unwrap_or("VANGUARD FORWARD BASE");
    b.buf.clear();
    let _ = write!(b.buf, "SPAWN ZONE [LEFT/RIGHT]: {cp_name}");
    let sp_str = b.buf.clone();
    b.text_centered(cx, py + 148.0 * s, 1.35 * s, VANGUARD_BLUE, &sp_str);

    // Countdown or Ready Deploy prompt
    let cta_y = py + 188.0 * s;
    if hud.respawn_timer > 0.05 {
        b.buf.clear();
        b.buf.push_str("REDEPLOY READY IN ");
        push_hud_fixed(&mut b.buf, hud.respawn_timer, 1, 0);
        b.buf.push('S');
        let wait_str = b.buf.clone();
        b.text_centered(cx, cta_y + 8.0 * s, 1.75 * s, AMBER_ACCENT, &wait_str);
    } else {
        b.rect(
            cx - 140.0 * s,
            cta_y,
            280.0 * s,
            36.0 * s,
            [0.08, 0.24, 0.42, 0.90],
            5.0 * s,
        );
        b.rect_outline(
            cx - 140.0 * s,
            cta_y,
            280.0 * s,
            36.0 * s,
            CYAN_ACCENT,
            5.0 * s,
            1.8,
        );
        b.text_centered(
            cx,
            cta_y + 11.0 * s,
            1.65 * s,
            TEXT_WHITE,
            "[ENTER / SPACE] DEPLOY",
        );
    }
}

fn draw_endgame_overlay(b: &mut HudBuilder<'_>, hud: &HudState, width: f32, height: f32, s: f32) {
    let cx = width * 0.5;
    let cy = height * 0.5;
    let victory = hud.game_phase == GamePhase::Victory;
    let accent = if victory { VANGUARD_BLUE } else { DOMINION_RED };

    b.rect(0.0, 0.0, width, height, [0.01, 0.02, 0.05, 0.55], 0.0);
    let bh = 210.0 * s;
    let by = cy - bh * 0.5;
    b.rect(0.0, by, width, bh, GLASS_DARK, 0.0);
    b.rect(0.0, by, width, 3.0 * s, accent, 0.0);
    b.rect(0.0, by + bh - 3.0 * s, width, 3.0 * s, accent, 0.0);

    let title = if victory { "VICTORY" } else { "DEFEAT" };
    let subtitle = if victory {
        "VANGUARD COALITION SECURED THE ORBITAL FRONT"
    } else {
        "IRON DOMINION OVERRAN THE SECTOR"
    };
    b.text_centered(cx, by + 22.0 * s, 4.4 * s, accent, title);
    b.text_centered(cx, by + 64.0 * s, 1.5 * s, TEXT_WHITE, subtitle);

    b.buf.clear();
    let _ = write!(
        b.buf,
        "VANGUARD {}  -  {} DOMINION",
        hud.vanguard_tickets.max(0),
        hud.dominion_tickets.max(0)
    );
    let score = b.buf.clone();
    b.text_centered(cx, by + 96.0 * s, 1.8 * s, TEXT_WHITE, &score);

    b.buf.clear();
    let _ = write!(
        b.buf,
        "KILLS: {}    CAPTURES: {}    SUBSYSTEMS: {}",
        hud.player_kills, hud.player_captures, hud.player_subsystems_destroyed
    );
    let stats = b.buf.clone();
    b.text_centered(cx, by + 130.0 * s, 1.4 * s, CYAN_ACCENT, &stats);

    b.text_centered(
        cx,
        by + 168.0 * s,
        1.65 * s,
        AMBER_ACCENT,
        "[R / ENTER] PLAY AGAIN",
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Vec2;
    use crate::types::{CommandPostHud, KillFeedEntry, RadarBlip, SubsystemHud};

    fn rich_playing_hud() -> HudState {
        let mut hud = HudState {
            game_phase: GamePhase::Playing,
            vanguard_tickets: 132,
            dominion_tickets: 118,
            in_ship: true,
            speed: 245.0,
            altitude: 1420.0,
            regime: AltitudeRegime::CloudDeck,
            boost: 0.72,
            weapon_heat: 0.45,
            missile_lock: 0.98,
            hit_marker: 0.8,
            target_screen_pos: Some(Vec2::new(0.54, 0.46)),
            lead_pip_screen_pos: Some(Vec2::new(0.57, 0.44)),
            interact_prompt: Some("[E] BOARD VANGUARD INTERCEPTOR".to_string()),
            show_telemetry: true,
            radar_range: 1800.0,
            ..HudState::default()
        };
        hud.command_posts.push(CommandPostHud {
            id: 2,
            name: "CENTRAL CITADEL",
            world_pos: Vec3::new(0.0, 58.0, 0.0),
            screen_pos: Some(Vec3::new(0.5, 0.65, 0.3)),
            owner: Faction::Vanguard,
            capture_progress: 0.6,
            contested: true,
        });
        hud.dominion_cruiser.subsystems.push(SubsystemHud {
            kind: SubsystemKind::ShieldGenerator,
            faction: Faction::Dominion,
            world_pos: Vec3::new(400.0, 3650.0, 500.0),
            screen_pos: Some(Vec3::new(0.62, 0.35, 0.1)),
            health: 220.0,
            max_health: 300.0,
            destroyed: false,
        });
        hud.radar_blips.push(RadarBlip {
            rel_x: 120.0,
            rel_z: -240.0,
            rel_y: 180.0,
            faction: Faction::Dominion,
            kind: RadarBlipKind::Starfighter,
        });
        hud.kill_feed.push(KillFeedEntry {
            text: "VANGUARD PILOT DESTROYED IDS TURRETS".to_string(),
            faction: Faction::Vanguard,
            age_sec: 1.2,
        });
        hud
    }

    #[test]
    fn hud_generates_quads_for_all_game_phases() {
        let mut quads = Vec::new();
        for phase in [
            GamePhase::Title,
            GamePhase::Playing,
            GamePhase::Respawn,
            GamePhase::Victory,
            GamePhase::Defeat,
        ] {
            let mut hud = rich_playing_hud();
            hud.game_phase = phase;
            build_hud_quads(&hud, Vec3::ZERO, 1280.0, 720.0, 2.5, &mut quads);
            assert!(
                quads.len() > 20,
                "phase {phase:?} should generate rich HUD quads, got {}",
                quads.len()
            );
            for q in &quads {
                assert!(q.rect.iter().all(|v| v.is_finite()));
                assert!(q.color.iter().all(|v| v.is_finite()));
            }
        }
    }

    #[test]
    fn hud_includes_telemetry_when_enabled() {
        let mut hud = HudState {
            game_phase: GamePhase::Playing,
            show_telemetry: false,
            ..HudState::default()
        };
        let mut q_off = Vec::new();
        build_hud_quads(&hud, Vec3::ZERO, 1280.0, 720.0, 1.0, &mut q_off);

        hud.show_telemetry = true;
        let mut q_on = Vec::new();
        build_hud_quads(&hud, Vec3::ZERO, 1280.0, 720.0, 1.0, &mut q_on);

        assert!(q_on.len() > q_off.len() + 30);
    }

    #[test]
    fn title_cta_box_contains_all_glyphs_without_overflow() {
        let hud = HudState {
            game_phase: GamePhase::Title,
            ..HudState::default()
        };
        let mut quads = Vec::new();
        build_hud_quads(&hud, Vec3::ZERO, 1280.0, 720.0, 1.0, &mut quads);

        // Locate the outlined CTA button rect (mode 0, thickness > 1.5, y > 550)
        let cta = quads
            .iter()
            .find(|q| {
                q.params[0] == HUD_MODE_RECT
                    && q.params[2] >= 1.5
                    && q.rect[1] > 550.0
                    && q.rect[3] >= 35.0
            })
            .expect("title CTA button outline");

        // Every glyph vertically inside the CTA button must fit cleanly within its horizontal bounds
        let mut inside_glyphs = 0usize;
        for q in &quads {
            if q.params[0] == HUD_MODE_GLYPH
                && q.rect[1] >= cta.rect[1]
                && q.rect[1] + q.rect[3] <= cta.rect[1] + cta.rect[3]
            {
                inside_glyphs += 1;
                assert!(
                    q.rect[0] >= cta.rect[0] + 8.0,
                    "CTA glyph left overflow: {} < {}",
                    q.rect[0],
                    cta.rect[0]
                );
                assert!(
                    q.rect[0] + q.rect[2] <= cta.rect[0] + cta.rect[2] - 8.0,
                    "CTA glyph right overflow: {} > {}",
                    q.rect[0] + q.rect[2],
                    cta.rect[0] + cta.rect[2]
                );
            }
        }
        assert!(inside_glyphs >= 20, "expected CTA button glyphs");
    }

    #[test]
    fn push_hud_fixed_matches_standard_width_and_decimals() {
        let mut s = String::new();
        push_hud_fixed(&mut s, 451.4, 1, 5);
        assert_eq!(s, "451.4");
        s.clear();
        push_hud_fixed(&mut s, 2.202, 2, 5);
        assert_eq!(s, " 2.20");
        s.clear();
        push_hud_fixed(&mut s, 0.05, 2, 4);
        assert_eq!(s, "0.05");
        s.clear();
        push_hud_fixed(&mut s, 128.0, 0, 5);
        assert_eq!(s, "  128");
        s.clear();
        push_hud_fixed(&mut s, -42.4, 0, 0);
        assert_eq!(s, "-42");
        s.clear();
        push_hud_fixed(&mut s, f32::NAN, 1, 4);
        assert_eq!(s, " 0.0");
    }
}
