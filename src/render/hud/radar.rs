//! Corner Tactical Radar, indoor floorplan/blast-door clipping, and expandable Full-Field Tactical Map.

use super::widgets::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, AMBER_ACCENT, BOX_BRACKETS, BOX_CHIP, BOX_PANEL,
    BOX_RECT, CP_LABELS, CYAN_ACCENT, DARK_PILL, DOMINION_LABEL, DOMINION_RED, FLOOR_STYLES,
    GLASS_BG, GLASS_DARK, HOSTILE_RED, HudBuilder, Op, S10, TEXT_MUTED, TEXT_WHITE, TRACK_BG, ca,
    faction_col, faction_label_col, is_friendly, mode_str, op_circ, op_line, op_panel, tb_meta,
};
use crate::math::{TAU, Vec2, clamp};
use crate::types::{Faction, HudState, RadarBlipKind, respawn_layout};

#[inline(never)]
fn blast_door_col(b: &HudBuilder<'_>, status: u8) -> u32 {
    match status {
        0 => HOSTILE_RED,
        1 => b.pulse_col(AMBER_ACCENT, true),
        _ => CYAN_ACCENT,
    }
}

/// Analytically clips segment `(x0, y0)..(x1, y1)` inside `circle(cx, cy, clip_r - th*0.5)` so
/// no stroke pixel or capsule endcap ever bleeds outside the corner minimap ring.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn radar_clipped_line(
    b: &mut HudBuilder<'_>,
    cx: f32,
    cy: f32,
    clip_r: f32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    th: f32,
    col: u32,
) {
    let r_eff = (clip_r - th * 0.5).max(1.0);
    let r2 = r_eff * r_eff;
    let (ax, ay, dx, dy) = (x0 - cx, y0 - cy, x1 - x0, y1 - y0);
    let a = dx * dx + dy * dy;
    if a < 1e-4 {
        if ax * ax + ay * ay <= r2 {
            b.line(x0, y0, x0 + 0.25, y0, th, col);
        }
        return;
    }
    let hb = ax * dx + ay * dy;
    let disc = hb * hb - a * (ax * ax + ay * ay - r2);
    if disc <= 0.0 {
        return;
    }
    let sq = disc.sqrt();
    let (t0, t1) = (
        clamp((-hb - sq) / a, 0.0, 1.0),
        clamp((-hb + sq) / a, 0.0, 1.0),
    );
    if t1 - t0 > 1e-4 {
        b.line(
            x0 + dx * t0,
            y0 + dy * t0,
            x0 + dx * t1,
            y0 + dy * t1,
            th,
            col,
        );
    }
}

/// Renders an oriented rectangle (interior fill strips + 4 crisp edges) clipped strictly inside
/// the circular corner minimap `(cx, cy, clip_r)`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn draw_radar_oriented_rect(
    b: &mut HudBuilder<'_>,
    cx: f32,
    cy: f32,
    clip_r: f32,
    ox: f32,
    oy: f32,
    hx: f32,
    hz: f32,
    ux: f32,
    uy: f32,
    fill_col: u32,
    edge_col: u32,
    edge_th: f32,
) {
    let bound_r = (hx * hx + hz * hz).sqrt();
    let max_d = clip_r + bound_r;
    if ox * ox + oy * oy > max_d * max_d {
        return;
    }
    let (vx, vy) = (-uy, ux);
    let (mx, my) = (cx + ox, cy + oy);

    // Subtle interior fill via parallel strips along the longer axis, inset so caps stay inside walls
    if (fill_col & 0xFF) != 0 && hx >= 0.7 && hz >= 0.7 {
        let (lx, ly, hl, sx, sy, hs) = if hx >= hz {
            (ux, uy, hx, vx, vy, hz)
        } else {
            (vx, vy, hz, ux, uy, hx)
        };
        let n = ((2.0 * hs) / 3.8).ceil().clamp(1.0, 8.0) as usize;
        let step = (2.0 * hs) / (n as f32);
        let th = (step + 0.35).min(hs * 2.0);
        let span = (hl - th * 0.5).max(0.15);
        for i in 0..n {
            let off = -hs + ((i as f32) + 0.5) * step;
            let (bx, by) = (mx + sx * off, my + sy * off);
            radar_clipped_line(
                b,
                cx,
                cy,
                clip_r - 0.5,
                bx - lx * span,
                by - ly * span,
                bx + lx * span,
                by + ly * span,
                th,
                fill_col,
            );
        }
    }

    // Crisp perimeter wall edges
    let c = [
        (mx - ux * hx - vx * hz, my - uy * hx - vy * hz),
        (mx + ux * hx - vx * hz, my + uy * hx - vy * hz),
        (mx + ux * hx + vx * hz, my + uy * hx + vy * hz),
        (mx - ux * hx + vx * hz, my - uy * hx + vy * hz),
    ];
    for i in 0..4 {
        let (x0, y0) = c[i];
        let (x1, y1) = c[(i + 1) & 3];
        radar_clipped_line(b, cx, cy, clip_r, x0, y0, x1, y1, edge_th, edge_col);
    }
}

/// Renders live rotated Indoor Base floorplan rooms/corridors, Cruiser interior decks, outdoor
/// building footprints/pads, and live state-colored Blast Doors clipped cleanly inside the radar.
#[inline(never)]
fn draw_radar_architecture_and_doors(
    b: &mut HudBuilder<'_>,
    hud: &HudState,
    cx: f32,
    cy: f32,
    r: f32,
    range: f32,
) {
    let clip_r = r - 4.0;
    let px_per_m = r / range;
    let (sin_y, cos_y) = hud.camera_yaw_rad.sin_cos();

    if !hud.floorplan_rects.is_empty() {
        let (ux, uy) = (cos_y, -sin_y);
        for fp in &hud.floorplan_rects {
            let wcx = (fp.min_x + fp.max_x) * 0.5 - hud.radar_player_pos.x;
            let wcz = (fp.min_z + fp.max_z) * 0.5 - hud.radar_player_pos.y;
            let ox = (wcx * cos_y + wcz * sin_y) * px_per_m;
            let oy = (-wcx * sin_y + wcz * cos_y) * px_per_m;
            let hx = (fp.max_x - fp.min_x) * 0.5 * px_per_m;
            let hz = (fp.max_z - fp.min_z) * 0.5 * px_per_m;
            let (fill, col, a) = FLOOR_STYLES[(fp.kind as usize).min(4)];
            draw_radar_oriented_rect(
                b,
                cx,
                cy,
                clip_r,
                ox,
                oy,
                hx,
                hz,
                ux,
                uy,
                fill,
                ca(col, a),
                1.2,
            );
        }
    }

    for mb in &hud.minimap_boxes {
        let (ox, oy) = (mb.rel_x * px_per_m, mb.rel_z * px_per_m);
        if mb.kind == 6 {
            let lim = clip_r - 5.5;
            if ox * ox + oy * oy <= lim * lim {
                b.chevron(
                    cx + ox,
                    cy + oy - 2.0,
                    0.0,
                    -1.0,
                    4.4,
                    1.3,
                    ca(CYAN_ACCENT, 185),
                );
            }
        } else if mb.kind == 5 {
            draw_radar_oriented_rect(
                b,
                cx,
                cy,
                clip_r,
                ox,
                oy,
                (mb.half_x * px_per_m).max(1.8),
                (mb.half_z * px_per_m).max(1.8),
                mb.ux,
                mb.uy,
                0x1632_4CA4,
                ca(CYAN_ACCENT, 138),
                1.0,
            );
        } else {
            let (fill, col, a) = FLOOR_STYLES[(mb.kind as usize).min(4)];
            draw_radar_oriented_rect(
                b,
                cx,
                cy,
                clip_r,
                ox,
                oy,
                mb.half_x * px_per_m,
                mb.half_z * px_per_m,
                mb.ux,
                mb.uy,
                fill,
                ca(col, a),
                1.15,
            );
        }
    }

    // Live timed Blast Doors: Red (closed), Amber (cycling), Cyan (open)
    for d in &hud.blast_doors {
        let (dx, dz) = (d.x - hud.radar_player_pos.x, d.z - hud.radar_player_pos.y);
        let ox = (dx * cos_y + dz * sin_y) * px_per_m;
        let oy = (-dx * sin_y + dz * cos_y) * px_per_m;
        let hl = (d.half_w * px_per_m).max(2.6);
        let lim = clip_r + hl;
        if ox * ox + oy * oy > lim * lim {
            continue;
        }
        let (dir_x, dir_y) = if d.axis_x {
            (cos_y, -sin_y)
        } else {
            (sin_y, cos_y)
        };
        let col = blast_door_col(b, d.status);
        let (mx, my) = (cx + ox, cy + oy);
        let th = match d.status {
            0 => 2.6,
            1 => 2.3,
            _ => 1.75,
        };
        radar_clipped_line(
            b,
            cx,
            cy,
            clip_r,
            mx - dir_x * hl,
            my - dir_y * hl,
            mx + dir_x * hl,
            my + dir_y * hl,
            th,
            col,
        );
    }
}

/// Upgraded animated Tactical Radar (bottom-left) + Nearest Starfighter Pad directional cue.
pub(super) fn draw_radar_and_pad_cue(
    b: &mut HudBuilder<'_>,
    hud: &HudState,
    time: f32,
    accent: u32,
) {
    const RADAR_OPS: [Op; 7] = [
        op_circ(0.0, 0.0, 72.0, GLASS_BG, 0, 0),
        op_circ(0.0, 0.0, 72.0, 0, 148, 96),
        op_circ(0.0, 0.0, 36.0, 0, 52, 96),
        op_line(-66.0, 0.0, 66.0, 0.0, 1.0, 0, 40),
        op_line(0.0, -66.0, 0.0, 66.0, 1.0, 0, 40),
        op_line(0.0, 0.0, -33.0, -53.0, 1.0, 0, 72),
        op_line(0.0, 0.0, 33.0, -53.0, 1.0, 0, 72),
    ];
    const NORTH_OPS: [Op; 2] = [
        op_circ(0.0, 0.0, 7.5, GLASS_DARK, 0, 0),
        op_circ(0.0, 0.0, 7.5, AMBER_ACCENT, 217, 80),
    ];
    const PAD_OPS: [Op; 3] = [
        op_panel(0.0, 0.0, 152.0, 30.0, GLASS_DARK, CYAN_ACCENT, 0, BOX_PANEL),
        op_circ(16.0, 15.0, 9.5, TRACK_BG, 217, 0),
        op_circ(16.0, 15.0, 9.5, CYAN_ACCENT, 115, 86),
    ];
    const SWEEPS: [(f32, u8); 2] = [(0.13, 16), (0.04, 34)];

    let (r, cx, cy) = (72.0, 92.0, b.vh - 98.0);
    b.run_ops(cx, cy, accent, &RADAR_OPS);
    let sweep = time * 1.45;
    for &(sw, a) in &SWEEPS {
        b.arc_at(cx, cy, 70.0, ca(accent, a), 0.0, sweep - sw * TAU, sw);
    }
    b.line(
        cx,
        cy,
        cx + sweep.sin() * 69.0,
        cy - sweep.cos() * 69.0,
        1.25,
        ca(accent, 140),
    );

    let range = hud.radar_range.max(50.0);
    draw_radar_architecture_and_doors(b, hud, cx, cy, r, range);

    let show_labeled_cps = !hud.command_posts.is_empty() && !hud.in_hangar && range < 1000.0;
    let any_contested_cp = hud.command_posts.iter().any(|cp| cp.contested);

    for blip in &hud.radar_blips {
        if show_labeled_cps && blip.kind == RadarBlipKind::CommandPost {
            continue;
        }
        let (mut nx, mut nz) = (blip.rel_x / range, blip.rel_z / range);
        let len_sq = nx * nx + nz * nz;
        if len_sq > 0.8464 {
            let inv = 0.92 / len_sq.sqrt();
            nx *= inv;
            nz *= inv;
        }
        let (bx, by, col) = (cx + nx * r, cy + nz * r, faction_col(blip.faction));

        match blip.kind {
            RadarBlipKind::CommandPost => {
                b.diamond(bx, by, 4.0, col, 0.0, true);
                if any_contested_cp && blip.faction == Faction::Neutral {
                    b.circle(bx, by, 7.0 + b.pulse * 3.0, AMBER_ACCENT, 0.75);
                }
            }
            RadarBlipKind::CapitalShip | RadarBlipKind::Starfighter => {
                let is_cap = blip.kind == RadarBlipKind::CapitalShip;
                b.chevron(
                    bx,
                    by - if is_cap { 5.0 } else { 2.0 },
                    0.0,
                    -1.0,
                    if is_cap { 8.5 } else { 5.5 },
                    if is_cap { 2.0 } else { 1.5 },
                    col,
                );
            }
            RadarBlipKind::Subsystem => b.diamond(bx, by, 3.5, AMBER_ACCENT, 0.0, false),
            RadarBlipKind::HoverTank => b.rect(bx - 3.0, by - 3.0, 6.0, 6.0, col, 1.0),
            RadarBlipKind::Infantry => b.circle(bx, by, 2.5, col, 0.0),
        }

        if blip.rel_y.abs() > 90.0 {
            let dir = -blip.rel_y.signum();
            b.line(bx, by + dir * 4.0, bx, by + dir * 8.5, 1.0, col);
        }
    }

    // All 3..=9 Command Posts (A..I) with faction color + exact per-CP contested gold ring
    if show_labeled_cps {
        let (sin_y, cos_y) = hud.camera_yaw_rad.sin_cos();
        for cp in hud.command_posts.iter().take(9) {
            let (dx, dz) = (
                cp.world_pos.x - hud.radar_player_pos.x,
                cp.world_pos.z - hud.radar_player_pos.y,
            );
            let (mut nx, mut nz) = (
                (dx * cos_y + dz * sin_y) / range,
                (-dx * sin_y + dz * cos_y) / range,
            );
            let len_sq = nx * nx + nz * nz;
            if len_sq > 0.7744 {
                let inv = 0.88 / len_sq.sqrt();
                nx *= inv;
                nz *= inv;
            }
            let (bx, by, col) = (cx + nx * r, cy + nz * r, faction_col(cp.owner));
            if cp.contested {
                b.circle(bx, by, 7.6 + b.pulse * 2.4, AMBER_ACCENT, 0.76);
            }
            b.diamond(bx, by, 6.0, col, 0.0, true);
            b.tc1(bx, by - 3.5, DARK_PILL, CP_LABELS[cp.id.min(8)]);
        }
    }

    b.chevron(cx, cy - 4.5, 0.0, -1.0, 7.5, 2.0, TEXT_WHITE);
    let na = -hud.camera_yaw_rad;
    let (nx, ny) = (cx + na.sin() * 71.0, cy - na.cos() * 71.0);
    b.run_ops(nx, ny, 0, &NORTH_OPS);
    b.tc1(nx, ny - 3.5, AMBER_ACCENT, "N");

    // Range readout + crisp `[M] MAP` toggle hint directly beneath the corner minimap bezel
    b.fmt_buf("~00M", &[range], "");
    b.text_box(
        cx - 4.0,
        cy + 76.0,
        12.0,
        8.0,
        DARK_PILL,
        0,
        TEXT_MUTED,
        tb_meta(BOX_RECT, ALIGN_RIGHT, 8),
    );
    b.set_str(mode_str(
        hud,
        if hud.map_expanded { "HIDE" } else { "MAP" },
        if hud.map_expanded {
            "[VIEW] HIDE"
        } else {
            "[VIEW] MAP"
        },
        if hud.map_expanded {
            "[M] HIDE"
        } else {
            "[M] MAP"
        },
    ));
    b.text_box(
        cx + 4.0,
        cy + 76.0,
        12.0,
        8.0,
        GLASS_DARK,
        ca(CYAN_ACCENT, if hud.map_expanded { 215 } else { 130 }),
        if hud.map_expanded {
            CYAN_ACCENT
        } else {
            TEXT_MUTED
        },
        tb_meta(BOX_CHIP, ALIGN_LEFT, 8),
    );

    if !hud.in_ship
        && !hud.in_tank
        && let Some(dist) = hud.nearest_pad_dist
    {
        let pad_y = b.vh - 48.0;
        b.run_ops(180.0, pad_y, 0, &PAD_OPS);
        let (adx, ady) = (
            hud.nearest_pad_angle_rad.sin(),
            -hud.nearest_pad_angle_rad.cos(),
        );
        b.chevron(
            196.0 + adx * 5.0,
            pad_y + 15.0 + ady * 5.0,
            adx,
            ady,
            7.5,
            1.75,
            CYAN_ACCENT,
        );
        b.t1(211.0, pad_y + 5.0, CYAN_ACCENT, "STARFIGHTER PAD");
        b.num1(
            211.0,
            pad_y + 16.5,
            TEXT_WHITE,
            S10,
            mode_str(
                hud,
                "~00M  TAP LAUNCH",
                "~00M  [X] LAUNCH",
                "~00M  [E] LAUNCH",
            ),
            dist,
        );
    }
}

/// Shared north-up full-field Tactical Map renderer used by both `draw_respawn_overlay` and
/// the live `[M]` / `[Tab]` expandable `draw_expanded_map` overlay (zero duplicated floorplan code).
#[inline(never)]
pub(super) fn draw_tactical_map_contents(
    b: &mut HudBuilder<'_>,
    hud: &HudState,
    mc: respawn_layout::UiRect,
    selectable: bool,
    show_player: bool,
) {
    let pt = |n: Vec2| (mc.x + n.x * mc.w, mc.y + n.y * mc.h);

    b.rect(
        mc.x,
        mc.y,
        mc.w,
        mc.h,
        if show_player {
            0x030A_16D8
        } else {
            0x030A_16EB
        },
        2.5,
    );
    b.rbox(mc.x, mc.y, mc.w, mc.h, ca(CYAN_ACCENT, 110), 2.5, 1.0);

    // Subtle 4x4 tactical grid hairlines + faint holographic range ring + North tick
    let grid_col = ca(CYAN_ACCENT, 26);
    for step in 1..4u32 {
        let f = (step as f32) * 0.25;
        let (gx, gy) = (mc.x + mc.w * f, mc.y + mc.h * f);
        b.line(gx, mc.y + 2.0, gx, mc.y + mc.h - 2.0, 1.0, grid_col);
        b.line(mc.x + 2.0, gy, mc.x + mc.w - 2.0, gy, 1.0, grid_col);
    }
    b.circle(
        mc.x + mc.w * 0.5,
        mc.y + mc.h * 0.5,
        mc.h * 0.325,
        ca(CYAN_ACCENT, 24),
        0.985,
    );
    let ncx = mc.x + mc.w * 0.5;
    b.chevron(ncx, mc.y + 4.0, 0.0, -1.0, 3.8, 1.35, AMBER_ACCENT);
    b.tc1(ncx, mc.y + 11.5, AMBER_ACCENT, "N");

    // Procedural Floorplan Schematics + Outdoor Standalone Buildings & Corridor Routes
    if !hud.is_indoor_base {
        let cn = hud.respawn_corridor_count.min(hud.respawn_corridors.len());
        for &(a, b_pt) in &hud.respawn_corridors[..cn] {
            if (b_pt - a).length_squared() > 1e-4 {
                let ((ax, ay), (bx, by)) = (pt(a), pt(b_pt));
                b.line(ax, ay, bx, by, 4.5, ca(CYAN_ACCENT, 34));
                b.line(ax, ay, bx, by, 1.5, ca(CYAN_ACCENT, 102));
            }
        }
        for r in &hud.map_buildings {
            let ((x0, y0), (x1, y1)) = (
                pt(Vec2::new(r.min_x, r.min_z)),
                pt(Vec2::new(r.max_x, r.max_z)),
            );
            let (w, h) = ((x1 - x0).max(2.5), (y1 - y0).max(2.5));
            b.rect(x0, y0, w, h, 0x1632_4CA8, 0.8);
            b.rbox(x0, y0, w, h, ca(CYAN_ACCENT, 130), 0.8, 0.9);
        }
    }
    if !hud.respawn_floorplan.is_empty() {
        for r in &hud.respawn_floorplan {
            let ((x0, y0), (x1, y1)) = (
                pt(Vec2::new(r.min_x, r.min_z)),
                pt(Vec2::new(r.max_x, r.max_z)),
            );
            let (w, h) = ((x1 - x0).max(2.0), (y1 - y0).max(2.0));
            let (fill, col, a) = FLOOR_STYLES[(r.kind as usize).min(4)];
            b.rect(x0, y0, w, h, fill, 1.0);
            b.rbox(x0, y0, w, h, ca(col, a), 1.0, 1.0);
        }

        // Launch Hangar Bay mouths (glowing mag-con portal bars + launch direction chevron)
        if hud.is_indoor_base {
            for &(p0, p1, fac) in hud.hangar_mouths.iter().flatten() {
                let ((ax, ay), (bx, by)) = (pt(p0), pt(p1));
                let mcol = if fac == Faction::Vanguard {
                    CYAN_ACCENT
                } else {
                    DOMINION_RED
                };
                b.line(ax, ay, bx, by, 4.5, ca(mcol, 90));
                b.line(ax, ay, bx, by, 2.0, mcol);
                let dy = if p0.y < 0.5 { -1.0 } else { 1.0 };
                b.chevron(
                    (ax + bx) * 0.5,
                    (ay + by) * 0.5 + dy * 5.5,
                    0.0,
                    dy,
                    4.8,
                    1.5,
                    mcol,
                );
            }
        }

        // Live Timed Blast Doors: Red (closed), Amber (cycling), Cyan (open)
        let inv_ext = 0.5 / hud.map_extent.max(1.0);
        for d in &hud.blast_doors {
            let (x0, z0, x1, z1) = if d.axis_x {
                (d.x - d.half_w, d.z, d.x + d.half_w, d.z)
            } else {
                (d.x, d.z - d.half_w, d.x, d.z + d.half_w)
            };
            let norm = |wx: f32, wz: f32| {
                Vec2::new(
                    clamp(0.5 + wx * inv_ext, 0.04, 0.96),
                    clamp(0.5 + wz * inv_ext, 0.04, 0.96),
                )
            };
            let ((ax, ay), (bx, by)) = (pt(norm(x0, z0)), pt(norm(x1, z1)));
            b.line(
                ax,
                ay,
                bx,
                by,
                if d.status == 2 { 2.0 } else { 3.0 },
                blast_door_col(b, d.status),
            );
        }
    }

    // Live Battlefield Dots: Landing Pads/Starfighters (^), Troopers (dots), Hover Tanks (squares)
    for dot in &hud.respawn_dots {
        let (px, py) = pt(dot.map_pos);
        let col = faction_col(dot.faction);
        match dot.kind {
            RadarBlipKind::Starfighter => {
                let pcol = if is_friendly(hud, dot.faction) {
                    if hud.player_faction == Faction::Dominion {
                        DOMINION_LABEL
                    } else {
                        CYAN_ACCENT
                    }
                } else {
                    ca(col, 195)
                };
                b.chevron(px, py - 2.5, 0.0, -1.0, 5.2, 1.55, pcol);
            }
            RadarBlipKind::HoverTank => {
                b.rect(px - 4.0, py - 4.0, 8.0, 8.0, DARK_PILL, 1.0);
                b.rect(px - 3.0, py - 3.0, 6.0, 6.0, col, 1.0);
            }
            _ => {
                b.circle(px, py, 3.4, DARK_PILL, 0.0);
                b.circle(px, py, 2.4, col, 0.0);
            }
        }
    }

    // Active Command Post Nodes (3..=9, labeled A..I) at their true seeded normalized positions
    for cp in hud.command_posts.iter().take(9) {
        let idx = cp.id.min(8);
        let (px, py) = pt(hud.respawn_cp_map_pos[idx]);
        let is_friendly = cp.owner == hud.player_faction;
        let is_sel = selectable && hud.selected_spawn_cp == idx;
        let is_hov = selectable && hud.hovered_spawn_id == Some(idx);
        let col = faction_col(cp.owner);

        if cp.contested {
            b.circle(px, py, 14.5 + b.pulse * 3.0, AMBER_ACCENT, 0.84);
        }
        if is_hov && !is_sel {
            b.circle(px, py, 15.5, ca(TEXT_WHITE, 215), 0.86);
        }
        if is_sel {
            let sel_col = b.pulse_col(CYAN_ACCENT, false);
            b.circle(px, py, 17.5 + b.pulse * 2.5, sel_col, 0.85);
            b.box_ui(px - 16.0, py - 16.0, 32.0, 32.0, 0, sel_col, BOX_BRACKETS);
        }
        if selectable && is_friendly {
            b.diamond(
                px,
                py,
                13.0,
                ca(faction_label_col(hud.player_faction), 128),
                0.84,
                false,
            );
        }
        let rad = if is_sel {
            11.5
        } else if selectable && is_friendly {
            10.5
        } else {
            9.5
        };
        b.diamond(px, py, rad, col, 0.0, true);
        b.tc1(px, py - 3.5, DARK_PILL, CP_LABELS[idx]);
    }

    // Bright Player Chevron + Translucent Cyan FOV View Cone (live expanded tactical map)
    if show_player {
        let (px, py) = pt(hud.player_map_pos);
        let (yaw, half_fov, cone_r) = (hud.camera_yaw_rad, 0.55, 28.0);
        b.arc_at(
            px,
            py,
            cone_r,
            ca(CYAN_ACCENT, 62),
            0.0,
            yaw - half_fov,
            (half_fov * 2.0) / TAU,
        );
        for &ang in &[yaw - half_fov, yaw + half_fov] {
            b.line(
                px,
                py,
                px + ang.sin() * cone_r,
                py - ang.cos() * cone_r,
                1.0,
                ca(CYAN_ACCENT, 145),
            );
        }
        let (fx, fy) = (yaw.sin(), -yaw.cos());
        b.circle(px, py, 6.2, DARK_PILL, 0.0);
        b.chevron(px + fx * 5.2, py + fy * 5.2, fx, fy, 8.8, 2.2, TEXT_WHITE);
    }
}

/// Centered translucent holographic Full-Field Tactical Map Overlay (`[M]` / `[Tab]` in Playing).
#[inline(never)]
pub(super) fn draw_expanded_map(b: &mut HudBuilder<'_>, hud: &HudState, accent: u32) {
    let (mw, mh) = (456.0, 432.0);
    let (mx, my) = ((b.vw - mw) * 0.5, 110.0);
    b.box_ui(mx, my, mw, mh, 0x040A_16DE, accent, BOX_PANEL);
    b.rect(mx + 14.0, my + 2.0, mw - 28.0, 2.0, CYAN_ACCENT, 1.0);

    let map_name = if hud.is_indoor_base && !hud.layout_label.is_empty() {
        hud.layout_label
    } else {
        hud.archetype_label
    };
    b.buf.clear();
    b.buf.push_str("TACTICAL MAP // ");
    b.buf.push_str(map_name);
    b.buf.push_str(mode_str(
        hud,
        " // TAP MAP TO CLOSE",
        " // [VIEW] CLOSE",
        " // [M/TAB] CLOSE",
    ));
    b.flush(mx + mw * 0.5, my + 10.5, CYAN_ACCENT, S10 | ALIGN_CENTER);

    let mc = respawn_layout::UiRect::new(mx + 12.0, my + 26.0, mw - 24.0, mh - 50.0);
    draw_tactical_map_contents(b, hud, mc, false, true);

    b.tc1(
        mx + mw * 0.5,
        my + mh - 16.0,
        TEXT_MUTED,
        if hud.is_indoor_base {
            mode_str(
                hud,
                "BLUE:ALLY  RED:FOE  DOOR:R/A/C",
                "BLUE:ALLY  RED:FOE  DOOR:R/A/C  [VIEW] COLLAPSE",
                "BLUE:ALLY  RED:FOE  DOOR:R/A/C  [M/TAB] COLLAPSE",
            )
        } else {
            mode_str(
                hud,
                "BLUE:ALLY  RED:FOE  ^:PAD/SHIP",
                "BLUE:ALLY  RED:FOE  ^:PAD/SHIP  [VIEW] COLLAPSE",
                "BLUE:ALLY  RED:FOE  ^:PAD/SHIP  [M/TAB] COLLAPSE",
            )
        },
    );
}
