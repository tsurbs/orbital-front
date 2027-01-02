//! GPU-instanced 2D Dynamic Tactical HUD layout generator (PRD 007).
//!
//! Emits a flat list of `HudQuad` instances rendered in a single Metal / WebGL2 / GLES3 instanced
//! draw call over the tonemapped scene. All layout coordinates operate in a clean 720p logical
//! coordinate space scaled uniformly by `s = clamp(height / 720, 0.75, 2.5)` with zero per-frame
//! heap allocations.

mod campaign;
mod menus;
mod radar;
mod tactical;
#[cfg(test)]
mod tests;
mod widgets;

pub use widgets::{
    HUD_MODE_CIRCLE, HUD_MODE_DIAMOND, HUD_MODE_GLYPH, HUD_MODE_LINE, HUD_MODE_RECT, HudQuad,
};

use crate::math::Vec3;
use crate::types::{GamePhase, HudState};
use widgets::{
    ALIGN_LEFT, BOX_CHIP, GLASS_DARK, HudBuilder, REGIME_ACCENT, TEXT_MUTED, gp_str,
    marksman_scope_alpha, regime_idx, tb_meta,
};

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

    let accent = REGIME_ACCENT[regime_idx(hud.regime)];
    let mut b = HudBuilder::new(out, width, height, time);
    let s = b.s;

    let scope_alpha = marksman_scope_alpha(hud);
    if !matches!(
        hud.game_phase,
        GamePhase::Title | GamePhase::Lobby | GamePhase::Campaign
    ) && scope_alpha <= 0.001
    {
        tactical::draw_top_conquest_bar(&mut b, hud, accent);
    }
    match hud.game_phase {
        GamePhase::Title => {
            if hud.controls_open {
                menus::draw_controls_overlay(&mut b, hud);
            } else {
                menus::draw_title_overlay(&mut b, hud);
            }
        }
        GamePhase::Lobby => menus::draw_lobby_overlay(&mut b, hud),
        GamePhase::Campaign => campaign::draw_campaign_overlay(&mut b, hud),
        GamePhase::Playing => {
            tactical::draw_world_markers(&mut b, hud, camera_eye);
            tactical::draw_mp_nametags(&mut b, hud);
            if scope_alpha > 0.001 {
                tactical::draw_marksman_scope_overlay(&mut b, hud, accent, scope_alpha);
                tactical::draw_top_conquest_bar(&mut b, hud, accent);
            }
            tactical::draw_compass_tape(&mut b, hud, camera_eye, accent);
            tactical::draw_altitude_ribbon(&mut b, hud, accent);
            if !hud.map_expanded {
                tactical::draw_center_avionics(&mut b, hud, accent);
                let top_safe_y = tactical::draw_active_capture_and_alerts(&mut b, hud);
                tactical::draw_offscreen_markers(&mut b, hud, top_safe_y);
            }
            tactical::draw_score_popups(&mut b, hud);
            radar::draw_radar_and_pad_cue(&mut b, hud, time, accent);
            tactical::draw_status_cluster(&mut b, hud, accent);
            tactical::draw_kill_feed(&mut b, hud);
            if !hud.show_telemetry && !hud.cursor_locked && !hud.is_touch_only() {
                b.set_str(gp_str(
                    hud,
                    "XBOX PAD  [MENU] PAUSE",
                    "[CLICK] LOCK  [F] FIRE  [ESC] PAUSE",
                ));
                b.text_box(
                    14.0,
                    14.0,
                    18.0,
                    18.0,
                    GLASS_DARK,
                    accent,
                    TEXT_MUTED,
                    tb_meta(BOX_CHIP, ALIGN_LEFT, 8),
                );
            }
            if hud.mp_online {
                tactical::draw_mp_online_badge(&mut b, hud);
            }
            if hud.map_expanded {
                radar::draw_expanded_map(&mut b, hud, accent);
            }
        }
        GamePhase::Paused => {
            if hud.controls_open {
                menus::draw_controls_overlay(&mut b, hud);
            } else {
                menus::draw_pause_overlay(&mut b, hud);
            }
        }
        GamePhase::Respawn => menus::draw_respawn_overlay(&mut b, hud),
        GamePhase::Victory | GamePhase::Defeat => menus::draw_endgame_overlay(&mut b, hud),
    }

    if hud.show_telemetry {
        tactical::draw_telemetry_card(&mut b, hud);
    }

    // Fullscreen hyperspace warp-dive flash hook (PRD 069 Section 5.2)
    if hud.warp_alpha > 0.001 {
        let a = (hud.warp_alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        b.rect(0.0, 0.0, b.vw, b.vh, 0xD9F4_FF00 | (a as u32), 0.0);
    }

    // Uniformly scale all non-glyph 720p logical quads into device pixel coordinates in one pass.
    for q in out.iter_mut() {
        let m = q.params[0];
        if m != HUD_MODE_GLYPH {
            for v in &mut q.rect {
                *v *= s;
            }
            if m == HUD_MODE_RECT {
                q.params[1] *= s;
                if q.params[2] > 0.0 {
                    q.params[2] = (q.params[2] * s).max(1.0);
                }
            } else if m == HUD_MODE_LINE {
                q.params[1] = (q.params[1] * s).max(0.625);
            }
        }
    }
}
