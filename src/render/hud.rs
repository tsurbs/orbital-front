//! GPU-instanced 2D Dynamic Tactical HUD layout generator (PRD 007).
//!
//! Emits a flat list of `HudQuad` instances rendered in a single Metal instanced
//! draw call over the tonemapped scene. All layout coordinates operate in a clean
//! 720p logical coordinate space scaled uniformly by `s = clamp(height / 720, 0.75, 2.5)`
//! inside `HudBuilder` primitives with zero per-frame heap allocations.

use crate::math::{PI, TAU, Vec3, clamp, deg_to_rad, lerp, saturate};
use crate::render::font::{GLYPH_ADVANCE, GLYPH_H, GLYPH_W, glyph_uv};
use crate::types::{
    ActiveCaptureHud, AlertSeverity, AltitudeRegime, Faction, GamePhase, HudState, InfantryClass,
    OffscreenMarkerKind, RadarBlipKind, SubsystemKind, TargetInfoHud,
};

pub const HUD_MODE_RECT: f32 = 0.0;
pub const HUD_MODE_GLYPH: f32 = 1.0;
pub const HUD_MODE_CIRCLE: f32 = 2.0;
pub const HUD_MODE_DIAMOND: f32 = 3.0;
pub const HUD_MODE_LINE: f32 = 4.0;

const ALIGN_LEFT: u8 = 0;
const ALIGN_CENTER: u8 = 1;
const ALIGN_RIGHT: u8 = 2;
const NUM_PLUS: u8 = 4;
const NUM_PAD3: u8 = 24;
const CP_LABELS: [&str; 5] = ["A", "B", "C", "D", "E"];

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
    /// - `CIRCLE`: `param1` = inner radius ratio (`0` = filled disc),
    ///   `param2` = arc sweep fraction (`0..1`, `<=0` = full circle),
    ///   `param3` = start angle radians clockwise from 12 o'clock (`0.0` = top)
    /// - `DIAMOND`: `param1` = inner ratio (`0` = filled, `0.65` = hollow ring)
    /// - `LINE`: `param1` = line half-width in pixels
    pub params: [f32; 4],
}

// Compact packed 0xRRGGBBAA palette keeps ARM64 callsites register-lean.
const GLASS_BG: u32 = 0x050D_1AB3;
const GLASS_DARK: u32 = 0x0409_13D6;
const GLASS_BORDER: u32 = 0x57B3_F570;
const TEXT_WHITE: u32 = 0xF2FA_FFFA;
const TEXT_MUTED: u32 = 0xADCA_E6E0;
const CYAN_ACCENT: u32 = 0x3DD6_FFF5;
const AMBER_ACCENT: u32 = 0xFFC2_3DFA;
const RED_ACCENT: u32 = 0xFF47_47FA;
const GREEN_ACCENT: u32 = 0x3DEB_8FF5;
const VANGUARD_BLUE: u32 = 0x38A3_FFF5;
const DOMINION_RED: u32 = 0xFF42_42F5;
const VANGUARD_LABEL: u32 = 0x94DB_FFFF;
const DOMINION_LABEL: u32 = 0xFF94_8FFF;

/// Zero-allocation fixed ASCII scratch buffer (no `Drop` glue, no unwind tables).
struct StrBuf {
    data: [u8; 96],
    len: usize,
}

impl StrBuf {
    const fn new() -> Self {
        Self {
            data: [0; 96],
            len: 0,
        }
    }

    fn push_bytes(&mut self, bytes: &[u8]) {
        for (dst, &src) in self.data[self.len..].iter_mut().zip(bytes) {
            *dst = src;
            self.len += 1;
        }
    }

    #[inline]
    fn as_bytes(&self) -> &[u8] {
        &self.data[..self.len]
    }
}

#[inline]
fn snap_text_scale(scale: f32) -> f32 {
    if scale < 2.25 {
        scale.round().max(1.0)
    } else {
        (scale * 2.0).round() * 0.5
    }
}

#[inline(never)]
fn with_a(c: u32, alpha: f32) -> u32 {
    (c & 0xFFFF_FF00) | ((saturate(alpha) * 255.0).round() as u32)
}

fn unpack_rgba(c: u32) -> [f32; 4] {
    const INV: f32 = 1.0 / 255.0;
    [
        ((c >> 24) & 0xFF) as f32 * INV,
        ((c >> 16) & 0xFF) as f32 * INV,
        ((c >> 8) & 0xFF) as f32 * INV,
        (c & 0xFF) as f32 * INV,
    ]
}

fn wrap_pi(mut a: f32) -> f32 {
    while a > PI {
        a -= TAU;
    }
    while a < -PI {
        a += TAU;
    }
    a
}

fn faction_col(faction: Faction) -> u32 {
    match faction {
        Faction::Vanguard => VANGUARD_BLUE,
        Faction::Dominion => DOMINION_RED,
        Faction::Neutral => 0xEBDB_9EFF,
    }
}

fn faction_label_col(faction: Faction) -> u32 {
    match faction {
        Faction::Vanguard => VANGUARD_LABEL,
        Faction::Dominion => DOMINION_LABEL,
        Faction::Neutral => TEXT_WHITE,
    }
}

fn regime_accent(regime: AltitudeRegime) -> u32 {
    match regime {
        AltitudeRegime::Ground => 0x3DD6_FFF5,
        AltitudeRegime::LowAtmosphere => 0x52C7_FFF5,
        AltitudeRegime::CloudDeck => 0xFFD1_61F5,
        AltitudeRegime::UpperAtmosphere => 0xFF85_33FA,
        AltitudeRegime::LowOrbit => 0x999E_FFFA,
    }
}

fn regime_badge_col(regime: AltitudeRegime) -> u32 {
    match regime {
        AltitudeRegime::Ground => 0x47E0_8FF5,
        AltitudeRegime::LowAtmosphere => 0x52C7_FFF5,
        AltitudeRegime::CloudDeck => 0xFFD6_70F5,
        AltitudeRegime::UpperAtmosphere => 0xFF80_33FA,
        AltitudeRegime::LowOrbit => 0xA38F_FFFA,
    }
}

/// Piecewise altitude-to-ribbon mapping `[0..=4200m]` -> `[0.0..=1.0]` so all 5 regimes read clearly.
fn altitude_to_ribbon_t(alt_m: f32) -> f32 {
    const KNOTS: [(f32, f32); 6] = [
        (0.0, 0.00),
        (160.0, 0.14),
        (900.0, 0.36),
        (1700.0, 0.56),
        (3000.0, 0.78),
        (4200.0, 1.00),
    ];
    let a = clamp(alt_m, 0.0, 4200.0);
    for w in KNOTS.windows(2) {
        if a <= w[1].0 {
            return lerp(w[0].1, w[1].1, (a - w[0].0) / (w[1].0 - w[0].0));
        }
    }
    1.0
}

/// Formats a finite `f32` with 0, 1, or 2 decimal places into ASCII bytes without `core::num::flt2dec`.
#[inline(never)]
fn fmt_fixed_bytes(
    out: &mut StrBuf,
    val: f32,
    decimals: u8,
    min_width: usize,
    force_plus: bool,
    zero_pad: bool,
) {
    let mut tmp = [b' '; 24];
    let mut i = tmp.len();
    let scale: u32 = match decimals {
        0 => 1,
        1 => 10,
        _ => 100,
    };
    let clean = if val.is_finite() { val } else { 0.0 };
    let scaled = (clean.abs() * (scale as f32)).round() as u32;
    let mut int_part = scaled / scale;
    let mut frac = scaled % scale;

    if decimals > 0 {
        for _ in 0..decimals.min(2) {
            i -= 1;
            tmp[i] = b'0' + (frac % 10) as u8;
            frac /= 10;
        }
        i -= 1;
        tmp[i] = b'.';
    }

    loop {
        i -= 1;
        tmp[i] = b'0' + (int_part % 10) as u8;
        int_part /= 10;
        if int_part == 0 || i <= 2 {
            break;
        }
    }
    let start = tmp.len() - min_width.min(20);
    if zero_pad {
        while i > start {
            i -= 1;
            tmp[i] = b'0';
        }
    }
    if scaled > 0 && (clean < 0.0 || force_plus) {
        i -= 1;
        tmp[i] = if clean < 0.0 { b'-' } else { b'+' };
    }
    if !zero_pad && i > start {
        i = start;
    }
    out.push_bytes(&tmp[i..]);
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn emit_ascii(
    out: &mut Vec<HudQuad>,
    s: f32,
    x: f32,
    y: f32,
    scale: f32,
    col: u32,
    bytes: &[u8],
    align: u8,
) {
    if (col & 0xFF) == 0 || bytes.is_empty() {
        return;
    }
    let color = unpack_rgba(col);
    let snapped = snap_text_scale(scale * s);
    let w = if align == ALIGN_LEFT {
        0.0
    } else {
        ((bytes.len() as f32) * GLYPH_ADVANCE - 1.0) * snapped
    };
    let px = x * s;
    let mut cursor = match align {
        ALIGN_CENTER => (px - w * 0.5).round(),
        ALIGN_RIGHT => (px - w).round(),
        _ => px.round(),
    };
    let (gw, gh, adv, py) = (
        GLYPH_W * snapped,
        GLYPH_H * snapped,
        GLYPH_ADVANCE * snapped,
        (y * s).round(),
    );
    for &b in bytes {
        if b != b' ' {
            out.push(HudQuad {
                rect: [cursor, py, gw, gh],
                uv_rect: glyph_uv(b as char),
                color,
                params: [HUD_MODE_GLYPH, 0.85, 0.0, 0.0],
            });
        }
        cursor += adv;
    }
}

/// Logical 720p HUD builder; multiplies coordinates by `s` inside primitive emitters.
struct HudBuilder<'a> {
    out: &'a mut Vec<HudQuad>,
    buf: StrBuf,
    s: f32,
    vw: f32,
    vh: f32,
}

impl<'a> HudBuilder<'a> {
    fn new(out: &'a mut Vec<HudQuad>, width: f32, height: f32) -> Self {
        let s = clamp(height / 720.0, 0.75, 2.5);
        Self {
            out,
            buf: StrBuf::new(),
            s,
            vw: width / s,
            vh: height / s,
        }
    }

    fn measure_n(&self, len: usize, scale: f32) -> f32 {
        if len == 0 {
            0.0
        } else {
            ((len as f32) * GLYPH_ADVANCE - 1.0) * snap_text_scale(scale * self.s) / self.s
        }
    }

    fn glyph_h(&self, scale: f32) -> f32 {
        GLYPH_H * snap_text_scale(scale * self.s) / self.s
    }

    #[inline(never)]
    fn push_quad(&mut self, rect: [f32; 4], col: u32, params: [f32; 4]) {
        if (col & 0xFF) == 0 {
            return;
        }
        let s = self.s;
        self.out.push(HudQuad {
            rect: [rect[0] * s, rect[1] * s, rect[2] * s, rect[3] * s],
            uv_rect: [0.0; 4],
            color: unpack_rgba(col),
            params,
        });
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn rbox(&mut self, x: f32, y: f32, w: f32, h: f32, col: u32, radius: f32, th: f32) {
        if w > 0.1 && h > 0.1 {
            let bw = if th > 0.0 {
                (th * self.s).max(1.0)
            } else {
                0.0
            };
            self.push_quad([x, y, w, h], col, [HUD_MODE_RECT, radius * self.s, bw, 0.0]);
        }
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, col: u32, radius: f32) {
        self.rbox(x, y, w, h, col, radius, 0.0);
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn chip(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, bg: u32, border: u32) {
        self.rbox(x, y, w, h, bg, r, 0.0);
        self.rbox(x, y, w, h, border, r, 1.0);
    }

    #[allow(clippy::too_many_arguments)]
    fn corner_brackets(&mut self, x: f32, y: f32, w: f32, h: f32, arm: f32, th: f32, col: u32) {
        for (cx, sx) in [(x, 1.0), (x + w, -1.0)] {
            for (cy, sy) in [(y, 1.0), (y + h, -1.0)] {
                self.line(cx, cy, cx + sx * arm, cy, th, col);
                self.line(cx, cy, cx, cy + sy * arm, th, col);
            }
        }
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn bracket_panel(&mut self, x: f32, y: f32, w: f32, h: f32, accent: u32, bg: u32) {
        let a = ((accent & 0xFF) as f32) / 255.0;
        self.chip(x, y, w, h, 3.0, bg, with_a(accent, a * 0.24));
        let arm = 8.0f32.min(w * 0.25).min(h * 0.35);
        self.corner_brackets(x, y, w, h, arm, 1.6, with_a(accent, a * 0.90));
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn circ(&mut self, cx: f32, cy: f32, r: f32, col: u32, inner: f32, start: f32, sweep: f32) {
        if r > 0.5 && !(0.0..=0.002).contains(&sweep) {
            self.push_quad(
                [cx - r, cy - r, r * 2.0, r * 2.0],
                col,
                [HUD_MODE_CIRCLE, inner, saturate(sweep), start],
            );
        }
    }

    fn circle(&mut self, cx: f32, cy: f32, r: f32, col: u32, inner: f32) {
        self.circ(cx, cy, r, col, inner, 0.0, -1.0);
    }

    #[allow(clippy::too_many_arguments)]
    fn arc_at(&mut self, cx: f32, cy: f32, r: f32, col: u32, inner: f32, start: f32, sweep: f32) {
        self.circ(cx, cy, r, col, inner, start, sweep);
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn arc_gauge(
        &mut self,
        cx: f32,
        cy: f32,
        r: f32,
        start: f32,
        span: f32,
        frac: f32,
        bg: u32,
        fill: u32,
        rev: bool,
    ) {
        self.arc_at(cx, cy, r, bg, 0.91, start, span);
        let sw = span * saturate(frac);
        self.arc_at(
            cx,
            cy,
            r,
            fill,
            0.91,
            if rev {
                start + (span - sw) * TAU
            } else {
                start
            },
            sw,
        );
    }

    #[inline(never)]
    fn diamond(&mut self, cx: f32, cy: f32, r: f32, col: u32, inner: f32) {
        if r > 0.5 {
            self.push_quad(
                [cx - r, cy - r, r * 2.0, r * 2.0],
                col,
                [HUD_MODE_DIAMOND, inner, 0.0, 0.0],
            );
        }
    }

    fn backed_diamond(&mut self, cx: f32, cy: f32, r: f32, col: u32, inner: f32) {
        self.diamond(cx, cy, r + 1.2, 0x050A_14D9, 0.0);
        self.diamond(cx, cy, r, col, inner);
    }

    #[inline(never)]
    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, th: f32, col: u32) {
        self.push_quad(
            [x0, y0, x1, y1],
            col,
            [HUD_MODE_LINE, (th * self.s * 0.5).max(0.6), 0.0, 0.0],
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn clipped_line(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        cx: f32,
        cy: f32,
        max_r: f32,
        th: f32,
        col: u32,
    ) {
        let (ax, ay, dx, dy) = (x0 - cx, y0 - cy, x1 - x0, y1 - y0);
        let a = dx * dx + dy * dy;
        if a < 1e-4 {
            return;
        }
        let b = 2.0 * (ax * dx + ay * dy);
        let disc = b * b - 4.0 * a * (ax * ax + ay * ay - max_r * max_r);
        if disc <= 0.0 {
            return;
        }
        let sq = disc.sqrt();
        let (t0, t1) = (
            clamp((-b - sq) / (2.0 * a), 0.0, 1.0),
            clamp((-b + sq) / (2.0 * a), 0.0, 1.0),
        );
        if t1 - t0 >= 0.02 {
            self.line(
                x0 + dx * t0,
                y0 + dy * t0,
                x0 + dx * t1,
                y0 + dy * t1,
                th,
                col,
            );
        }
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn chevron(&mut self, tip_x: f32, tip_y: f32, dx: f32, dy: f32, size: f32, th: f32, col: u32) {
        let (px, py) = (-dy, dx);
        let (bx, by, w) = (tip_x - dx * size, tip_y - dy * size, size * 0.68);
        self.line(bx + px * w, by + py * w, tip_x, tip_y, th, col);
        self.line(bx - px * w, by - py * w, tip_x, tip_y, th, col);
    }

    fn txt(&mut self, x: f32, y: f32, scale: f32, col: u32, s: &str, align: u8) {
        emit_ascii(self.out, self.s, x, y, scale, col, s.as_bytes(), align);
    }

    fn text(&mut self, x: f32, y: f32, scale: f32, col: u32, s: &str) {
        self.txt(x, y, scale, col, s, ALIGN_LEFT);
    }

    fn text_c(&mut self, cx: f32, y: f32, scale: f32, col: u32, s: &str) {
        self.txt(cx, y, scale, col, s, ALIGN_CENTER);
    }

    fn text_r(&mut self, rx: f32, y: f32, scale: f32, col: u32, s: &str) {
        self.txt(rx, y, scale, col, s, ALIGN_RIGHT);
    }

    #[inline(never)]
    fn flush(&mut self, x: f32, y: f32, scale: f32, col: u32, align: u8) {
        emit_ascii(
            self.out,
            self.s,
            x,
            y,
            scale,
            col,
            self.buf.as_bytes(),
            align,
        );
    }

    fn t_flush(&mut self, y: f32, col: u32) {
        self.flush(24.0, y, 1.1, col, ALIGN_LEFT);
        self.clr();
    }

    fn clr(&mut self) {
        self.buf.len = 0;
    }

    fn ps(&mut self, s: &str) {
        self.buf.push_bytes(s.as_bytes());
    }

    #[inline(never)]
    fn spf(&mut self, pre: &str, val: f32, dec: u8, w: usize) {
        self.buf.push_bytes(pre.as_bytes());
        fmt_fixed_bytes(&mut self.buf, val, dec, w, false, false);
    }

    #[inline(never)]
    fn spi(&mut self, pre: &str, val: i32, flags: u8) {
        self.buf.push_bytes(pre.as_bytes());
        self.pi(val, flags);
    }

    fn pi(&mut self, val: i32, flags: u8) {
        let zpad = (flags >> 3) as usize;
        fmt_fixed_bytes(
            &mut self.buf,
            val as f32,
            0,
            zpad,
            (flags & NUM_PLUS) != 0,
            zpad > 0,
        );
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn int(&mut self, x: f32, y: f32, scale: f32, col: u32, val: i32, flags: u8, suf: &str) {
        self.clr();
        self.pi(val, flags);
        self.ps(suf);
        self.flush(x, y, scale, col, flags & 3);
    }

    fn dist_pill(&mut self, cx: f32, y: f32, h: f32, dist: f32, bg: u32, col: u32) {
        self.clr();
        self.pi(dist.round() as i32, 0);
        self.ps("M");
        let dw = self.measure_n(self.buf.len, 1.0) + 8.0;
        self.rect(cx - dw * 0.5, y, dw, h, bg, 2.0);
        self.flush(cx, y + (h - 7.0) * 0.5, 1.0, col, ALIGN_CENTER);
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn bar(&mut self, x: f32, y: f32, w: f32, h: f32, frac: f32, fill: u32, rtl: bool) {
        self.rect(x, y, w, h, 0x0D17_26D9, 1.5);
        let fw = w * saturate(frac);
        if fw > 0.5 {
            self.rect(if rtl { x + (w - fw) } else { x }, y, fw, h, fill, 1.5);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn seg_bar(&mut self, x: f32, y: f32, w: f32, h: f32, frac: f32, fill: u32, segs: u32) {
        self.bar(x, y, w, h, frac, fill, false);
        if segs > 1 {
            let step = w / (segs as f32);
            for i in 1..segs {
                self.rect(x + step * (i as f32) - 0.6, y, 1.2, h, 0x0409_12EB, 0.0);
            }
        }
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

    let accent = regime_accent(hud.regime);
    let mut b = HudBuilder::new(out, width, height);

    match hud.game_phase {
        GamePhase::Title => draw_title_overlay(&mut b, time),
        GamePhase::Playing => {
            draw_world_markers(&mut b, hud, camera_eye, time);
            draw_compass_tape(&mut b, hud, camera_eye, time, accent);
            draw_top_conquest_bar(&mut b, hud, time, accent);
            draw_altitude_ribbon(&mut b, hud, accent);
            draw_center_avionics(&mut b, hud, time, accent);
            let top_safe_y = draw_active_capture_and_alerts(&mut b, hud, time);
            draw_offscreen_markers(&mut b, hud, time, top_safe_y);
            draw_score_popups(&mut b, hud);
            draw_radar_and_pad_cue(&mut b, hud, time, accent);
            draw_status_cluster(&mut b, hud, time, accent);
            draw_kill_feed(&mut b, hud);
            if !hud.show_telemetry && !hud.cursor_locked {
                let txt = "[CLICK] LOCK AIM  [ESC] CURSOR";
                let pw = b.measure_n(txt.len(), 1.0) + 18.0;
                b.chip(14.0, 14.0, pw, 18.0, 3.0, GLASS_DARK, with_a(accent, 0.55));
                b.text(23.0, 19.5, 1.0, TEXT_MUTED, txt);
            }
        }
        GamePhase::Respawn => {
            draw_top_conquest_bar(&mut b, hud, time, accent);
            draw_respawn_overlay(&mut b, hud);
        }
        GamePhase::Victory | GamePhase::Defeat => {
            draw_top_conquest_bar(&mut b, hud, time, accent);
            draw_endgame_overlay(&mut b, hud);
        }
    }

    if hud.show_telemetry {
        draw_telemetry_card(&mut b, hud);
    }
}

/// Top-center 360-degree scrolling dynamic compass tape with 15-deg ticks, cardinals, and CP pips.
fn draw_compass_tape(
    b: &mut HudBuilder<'_>,
    hud: &HudState,
    camera_eye: Vec3,
    time: f32,
    accent: u32,
) {
    let cx = b.vw * 0.5;
    let (tape_w, tape_h, ty) = (396.0, 23.0, 8.0);
    let tx = cx - tape_w * 0.5;
    let half_fov = deg_to_rad(60.0);
    let px_per_rad = (tape_w * 0.5) / half_fov;

    b.rect(tx, ty, tape_w, tape_h, 0x040A_14AD, 3.0);
    b.line(
        tx + 6.0,
        ty + tape_h,
        tx + tape_w - 6.0,
        ty + tape_h,
        1.1,
        with_a(accent, 0.42),
    );

    const CARDINALS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    for step in 0..24u32 {
        let delta = wrap_pi(deg_to_rad((step * 15) as f32) - hud.camera_yaw_rad);
        if delta.abs() > half_fov * 0.96 {
            continue;
        }
        let x = cx + delta * px_per_rad;
        let t = delta.abs() / (half_fov * 0.96);
        let ef = saturate(1.0 - t * t * t);
        let is_card = step.is_multiple_of(3);
        let (tc, ta) = if step == 0 {
            (AMBER_ACCENT, 0.95)
        } else if is_card {
            (accent, 0.85)
        } else {
            (TEXT_MUTED, 0.45)
        };
        b.line(
            x,
            ty + tape_h - if is_card { 6.5 } else { 3.5 },
            x,
            ty + tape_h,
            1.2,
            with_a(tc, ta * ef),
        );
        if is_card && (x - cx).abs() > 22.0 {
            let (lc, la) = if step == 0 {
                (AMBER_ACCENT, 0.98)
            } else {
                (TEXT_WHITE, 0.88)
            };
            b.text_c(
                x,
                ty + 4.5,
                1.0,
                with_a(lc, la * ef),
                CARDINALS[(step / 3) as usize],
            );
        }
    }

    let pulse = 0.55 + 0.45 * (time * 6.0).sin();
    for cp in &hud.command_posts {
        let (dx, dz) = (cp.world_pos.x - camera_eye.x, cp.world_pos.z - camera_eye.z);
        if dx * dx + dz * dz < 16.0 {
            continue;
        }
        let delta = wrap_pi(dx.atan2(-dz) - hud.camera_yaw_rad);
        if delta.abs() > half_fov * 0.94 {
            continue;
        }
        let (px, py) = (cx + delta * px_per_rad, ty + tape_h - 1.5);
        b.backed_diamond(px, py, 2.8, faction_col(cp.owner), 0.0);
        if cp.contested {
            b.diamond(px, py, 5.2 + pulse * 1.4, 0xFFC2_3DD9, 0.76);
        }
    }

    let hdg = ((hud.camera_yaw_rad * (180.0 / PI)).round() as i32).rem_euclid(360);
    b.chip(
        cx - 17.0,
        ty + 1.5,
        34.0,
        15.0,
        2.5,
        GLASS_DARK,
        with_a(accent, 0.78),
    );
    b.int(
        cx,
        ty + 5.0,
        1.0,
        TEXT_WHITE,
        hdg,
        ALIGN_CENTER | NUM_PAD3,
        "",
    );
    b.chevron(cx, ty + tape_h + 1.5, 0.0, 1.0, 4.5, 1.5, accent);
}

#[inline(never)]
fn draw_conquest_side(
    b: &mut HudBuilder<'_>,
    hud: &HudState,
    is_left: bool,
    cruiser_h: f32,
    bleed_pulse: f32,
) {
    let cx = b.vw * 0.5;
    let sign = if is_left { -1.0 } else { 1.0 };
    let max_t = hud.max_tickets.max(1) as f32;
    let (tickets, bleed, cruiser, name, lcol, fcol, bcol, arrows, align_edge, align_in) = if is_left
    {
        (
            hud.vanguard_tickets.max(0),
            hud.vanguard_ticket_bleed,
            &hud.vanguard_cruiser,
            "VANGUARD",
            VANGUARD_LABEL,
            VANGUARD_BLUE,
            RED_ACCENT,
            "<<<",
            ALIGN_LEFT,
            ALIGN_RIGHT,
        )
    } else {
        (
            hud.dominion_tickets.max(0),
            hud.dominion_ticket_bleed,
            &hud.dominion_cruiser,
            "DOMINION",
            DOMINION_LABEL,
            DOMINION_RED,
            AMBER_ACCENT,
            ">>>",
            ALIGN_RIGHT,
            ALIGN_LEFT,
        )
    };
    b.rect(cx + sign * 162.0 - 76.0, 37.0, 152.0, 2.0, fcol, 1.0);
    b.txt(cx + sign * 236.0, 43.0, 1.2, lcol, name, align_edge);
    b.int(
        cx + sign * 78.0,
        42.0,
        1.85,
        TEXT_WHITE,
        tickets,
        align_in,
        "",
    );
    if bleed {
        b.txt(
            cx + sign * 118.0,
            45.0,
            1.0,
            with_a(bcol, bleed_pulse),
            arrows,
            align_in,
        );
    }
    b.bar(
        cx + sign * 158.0 - 78.0,
        60.5,
        156.0,
        8.5,
        tickets as f32 / max_t,
        fcol,
        is_left,
    );

    let (x, y, w, h) = (cx + sign * 108.0 - 100.0, 81.5, 200.0, cruiser_h - 5.0);
    let cname = if cruiser.name.is_empty() {
        cruiser.faction.name()
    } else {
        cruiser.name
    };
    b.txt(
        cx + sign * 208.0,
        y,
        1.0,
        faction_label_col(cruiser.faction),
        cname,
        align_edge,
    );
    let ccol = faction_col(cruiser.faction);
    let pip_count = cruiser.subsystems.len().min(4);
    for (i, sub) in cruiser.subsystems.iter().take(pip_count).enumerate() {
        let sub_x = if is_left {
            x + w - ((pip_count - i) as f32) * 7.5
        } else {
            x + (i as f32) * 7.5
        };
        b.rect(
            sub_x,
            y + 1.0,
            5.0,
            5.0,
            if sub.destroyed { 0x3D3D_4D80 } else { ccol },
            1.0,
        );
    }
    let bar_y = y + (h - 6.8).max(7.5);
    b.bar(
        x,
        bar_y,
        w,
        3.6,
        cruiser.hull / cruiser.max_hull.max(1.0),
        ccol,
        is_left,
    );
    b.bar(
        x,
        bar_y + 4.2,
        w,
        2.2,
        cruiser.shield / cruiser.max_shield.max(1.0),
        CYAN_ACCENT,
        is_left,
    );
}

#[inline(never)]
fn draw_top_conquest_bar(b: &mut HudBuilder<'_>, hud: &HudState, time: f32, accent: u32) {
    let cx = b.vw * 0.5;
    let (panel_w, panel_h, py) = (496.0, 40.0, 36.0);
    let px = cx - panel_w * 0.5;
    b.bracket_panel(px, py, panel_w, panel_h, accent, GLASS_BG);

    let bleed_pulse = 0.68 + 0.32 * (time * 7.5).sin();
    let cruiser_h: f32 = if hud.in_ship || hud.altitude > 400.0 {
        22.0
    } else {
        18.0
    };
    b.chip(
        cx - 216.0,
        py + panel_h + 3.0,
        432.0,
        cruiser_h,
        3.0,
        0x0409_13C2,
        with_a(accent, 0.32),
    );

    draw_conquest_side(b, hud, true, cruiser_h, bleed_pulse);
    draw_conquest_side(b, hud, false, cruiser_h, bleed_pulse);

    let cp_count = hud.command_posts.len().min(5);
    let start_x = cx - ((cp_count.saturating_sub(1) as f32) * 26.0) * 0.5;
    let cp_y = py + 20.0;
    let pulse = 0.55 + 0.45 * (time * 6.0).sin();

    for (i, cp) in hud.command_posts.iter().take(5).enumerate() {
        let dx = start_x + (i as f32) * 26.0;
        let col = faction_col(cp.owner);
        b.backed_diamond(dx, cp_y, 9.2, with_a(col, 0.88), 0.0);
        b.diamond(dx, cp_y, 11.0, col, 0.78);
        if cp.contested {
            b.diamond(
                dx,
                cp_y,
                13.0 + pulse * 2.2,
                with_a(AMBER_ACCENT, 0.55 + 0.40 * pulse),
                0.80,
            );
        }
        b.text_c(dx, cp_y - 3.5, 1.0, 0x050A_14FA, CP_LABELS[cp.id.min(4)]);
    }
}

/// Vertical 5-band Space-to-Ground Altitude Ribbon along the right flank.
fn draw_altitude_ribbon(b: &mut HudBuilder<'_>, hud: &HudState, accent: u32) {
    const BANDS: [(f32, f32, u32, &str); 5] = [
        (0.00, 0.14, 0x3DDB_8FF2, "GND"),
        (0.14, 0.36, 0x47BD_FFF2, "ATMO"),
        (0.36, 0.56, 0xFFD9_70F2, "CLD"),
        (0.56, 0.78, 0xFF7A_2EFA, "ENT"),
        (0.78, 1.00, 0x9E94_FFFA, "ORB"),
    ];

    let full = hud.in_ship;
    let ribbon_h = if full { 244.0 } else { 148.0 };
    let y_mid = b.vh * 0.46;
    let (y_top, y_bot) = (y_mid - ribbon_h * 0.5, y_mid + ribbon_h * 0.5);
    let panel_w = if full { 52.0 } else { 40.0 };
    let px = b.vw - panel_w - 14.0;
    let (rail_x, rail_w) = (px + 8.0, if full { 8.0 } else { 5.0 });
    let am = if full { 1.0 } else { 0.76 };

    b.bracket_panel(
        px,
        y_top - 16.0,
        panel_w,
        ribbon_h + if full { 24.0 } else { 35.0 },
        with_a(accent, am),
        with_a(GLASS_BG, 0.66 * am),
    );
    b.text_c(
        px + panel_w * 0.5,
        y_top - 12.0,
        1.0,
        with_a(accent, 0.92 * am),
        "ALT",
    );

    for (i, &(t0, t1, col, name)) in BANDS.iter().enumerate() {
        let (by1, by0) = (lerp(y_bot, y_top, t0), lerp(y_bot, y_top, t1));
        let bh = (by1 - by0 - 1.6).max(1.0);
        b.rect(
            rail_x,
            by0 + 0.8,
            rail_w,
            bh,
            with_a(col, if i == 2 || i == 3 { 0.34 } else { 0.22 } * am),
            1.0,
        );
        b.rect(rail_x, by0 + 0.8, 2.2, bh, with_a(col, 0.90 * am), 0.5);
        b.line(
            rail_x - 2.0,
            by0,
            rail_x + rail_w + 3.0,
            by0,
            1.0,
            with_a(col, 0.45 * am),
        );
        if full || i.is_multiple_of(2) {
            b.text(
                rail_x + rail_w + 4.0,
                (by0 + by1) * 0.5 - 3.5,
                1.0,
                with_a(col, 0.88 * am),
                name,
            );
        }
    }

    let cr_y = lerp(y_bot, y_top, altitude_to_ribbon_t(3600.0));
    b.diamond(
        rail_x + rail_w * 0.5,
        cr_y,
        3.2,
        with_a(CYAN_ACCENT, 0.88 * am),
        0.0,
    );

    let ptr_y = lerp(y_bot, y_top, altitude_to_ribbon_t(hud.altitude));
    let reg_col = regime_badge_col(hud.regime);
    b.line(
        rail_x - 4.0,
        ptr_y,
        rail_x + rail_w + 4.0,
        ptr_y,
        2.0,
        TEXT_WHITE,
    );
    b.chevron(rail_x - 2.0, ptr_y, 1.0, 0.0, 5.5, 1.8, reg_col);

    if full {
        let (cw, ch) = (72.0, 31.0);
        let cx0 = px - cw - 6.0;
        let cy0 = clamp(ptr_y - ch * 0.5, y_top - 10.0, y_bot - ch + 6.0);
        b.chip(cx0, cy0, cw, ch, 3.0, GLASS_DARK, with_a(reg_col, 0.82));
        b.int(
            cx0 + cw - 6.0,
            cy0 + 4.5,
            1.25,
            TEXT_WHITE,
            hud.altitude.round() as i32,
            ALIGN_RIGHT,
            "M",
        );

        let vsi = hud.vertical_speed.round() as i32;
        let vsi_col = if vsi > 12 {
            GREEN_ACCENT
        } else if vsi < -40 {
            RED_ACCENT
        } else if vsi < -12 {
            AMBER_ACCENT
        } else {
            TEXT_MUTED
        };
        b.int(
            cx0 + cw - 6.0,
            cy0 + 18.5,
            1.0,
            vsi_col,
            vsi,
            ALIGN_RIGHT | NUM_PLUS,
            " M/S",
        );
    } else {
        b.int(
            px + panel_w * 0.5,
            y_bot + 6.5,
            1.0,
            0xF2FA_FFE6,
            hud.altitude.round() as i32,
            ALIGN_CENTER,
            "M",
        );
    }
}

fn sub_screen_xy(sub: &crate::types::SubsystemHud, vw: f32, vh: f32) -> Option<(f32, f32)> {
    if sub.destroyed {
        return None;
    }
    let sp = sub.screen_pos?;
    if (0.04..=0.96).contains(&sp.x) && (0.14..=0.86).contains(&sp.y) {
        Some((sp.x * vw, sp.y * vh))
    } else {
        None
    }
}

fn draw_world_markers(b: &mut HudBuilder<'_>, hud: &HudState, camera_eye: Vec3, time: f32) {
    let pulse = 0.5 + 0.5 * (time * 5.0).sin();
    let (vw, vh) = (b.vw, b.vh);

    for cp in &hud.command_posts {
        let Some(sp) = cp.screen_pos else { continue };
        if !(0.03..=0.97).contains(&sp.x) || !(0.14..=0.86).contains(&sp.y) {
            continue;
        }
        let (px, py, col) = (sp.x * vw, sp.y * vh, faction_col(cp.owner));
        b.backed_diamond(px, py, 8.6, col, 0.62);
        if cp.contested {
            b.diamond(px, py, 12.0 + pulse * 2.8, 0xFFC2_3DC7, 0.80);
        }
        b.text_c(px, py - 3.5, 1.0, TEXT_WHITE, CP_LABELS[cp.id.min(4)]);
        b.dist_pill(
            px,
            py + 11.5,
            11.5,
            (cp.world_pos - camera_eye).length(),
            0x050A_14B8,
            col,
        );
    }

    let focus_px = hud
        .target_screen_pos
        .map(|tp| (tp.x * vw, tp.y * vh))
        .unwrap_or((vw * 0.5, vh * 0.5));
    let locked_is_sub = hud.target_info.is_some_and(|ti| ti.is_subsystem);

    let ships = [&hud.dominion_cruiser, &hud.vanguard_cruiser];
    let mut best_key = usize::MAX;
    let mut best_d2 = f32::MAX;
    let mut idx = 0usize;
    for ship in ships {
        for sub in &ship.subsystems {
            if let Some((px, py)) = sub_screen_xy(sub, vw, vh) {
                let (dx, dy) = (px - focus_px.0, py - focus_px.1);
                let fd2 = dx * dx + dy * dy;
                if fd2 < best_d2 && (hud.target_screen_pos.is_some() || fd2 < 32400.0) {
                    best_d2 = fd2;
                    best_key = idx;
                }
            }
            idx += 1;
        }
    }

    let mut placed = [[0.0f32; 4]; 8];
    let mut pcount = 0usize;
    idx = 0;
    for ship in ships {
        for sub in &ship.subsystems {
            let is_primary = best_key == idx;
            idx += 1;
            let Some((px, py)) = sub_screen_xy(sub, vw, vh) else {
                continue;
            };
            let col = faction_col(sub.faction);
            b.backed_diamond(px, py, 6.2, col, 0.62);
            b.bar(
                px - 14.0,
                py + 8.5,
                28.0,
                2.8,
                sub.health / sub.max_health.max(1.0),
                col,
                false,
            );

            let (dx, dy) = (px - focus_px.0, py - focus_px.1);
            if is_primary && locked_is_sub && dx * dx + dy * dy < 784.0 {
                continue;
            }

            let lbl = if is_primary {
                sub.kind.label()
            } else {
                match sub.kind {
                    SubsystemKind::ShieldGenerator => "SHD",
                    SubsystemKind::Bridge => "BRG",
                    SubsystemKind::Engines => "ENG",
                    SubsystemKind::Turrets => "TUR",
                }
            };
            let (lw, lh) = (b.measure_n(lbl.len(), 1.0) + 8.0, 11.5);
            let cands = if is_primary {
                [-36.0, -48.0, 24.0, 36.0]
            } else {
                [-20.0, 15.0, -34.0, 29.0]
            };
            let mut cy0 = py + cands[0];
            for &dy in &cands {
                let y0 = py + dy;
                let r = [px - lw * 0.5, y0, px + lw * 0.5, y0 + lh];
                if !placed[..pcount].iter().any(|p| {
                    r[0] < p[2] + 3.0 && r[2] + 3.0 > p[0] && r[1] < p[3] + 2.0 && r[3] + 2.0 > p[1]
                }) {
                    cy0 = y0;
                    break;
                }
            }
            if pcount < placed.len() {
                placed[pcount] = [px - lw * 0.5, cy0, px + lw * 0.5, cy0 + lh];
                pcount += 1;
            }
            if (cy0 + lh * 0.5 - py).abs() > 22.0 {
                b.line(
                    px,
                    py,
                    px,
                    if cy0 < py { cy0 + lh } else { cy0 },
                    1.0,
                    with_a(col, 0.55),
                );
            }
            b.rect(px - lw * 0.5, cy0, lw, lh, 0x050A_14CC, 2.0);
            b.text_c(px, cy0 + 2.2, 1.0, faction_label_col(sub.faction), lbl);
            if is_primary {
                b.dist_pill(
                    px,
                    if cy0 < py { cy0 - 12.5 } else { cy0 + lh + 2.0 },
                    11.0,
                    (sub.world_pos - camera_eye).length(),
                    0x050A_14C7,
                    TEXT_WHITE,
                );
            }
        }
    }
}

/// Center combat avionics: Starfighter horizon/pitch-ladder/prograde/arcs OR Infantry crosshair,
/// directional damage arcs, hit markers, lock-on box/lead-pip, target telemetry card, interact prompt.
fn draw_center_avionics(b: &mut HudBuilder<'_>, hud: &HudState, time: f32, accent: u32) {
    let (vw, vh) = (b.vw, b.vh);
    let (cx, cy) = (vw * 0.5, vh * 0.5);
    let ret_col = if hud.weapon_overheated {
        RED_ACCENT
    } else {
        with_a(accent, 0.90)
    };

    if hud.in_ship {
        draw_starfighter_horizon_and_arcs(b, hud, cx, cy, time, accent, ret_col);
    } else {
        draw_infantry_reticle_and_arcs(b, hud, cx, cy, accent, ret_col);
    }

    let dmg_r = if hud.in_ship { 96.0 } else { 86.0 };
    for di in &hud.damage_indicators {
        let inten = saturate(di.intensity);
        if inten > 0.02 {
            b.arc_at(
                cx,
                cy,
                dmg_r,
                with_a(0xFF24_1FFF, 0.88 * inten),
                0.84,
                di.rel_angle_rad - 0.108 * PI,
                0.108,
            );
            b.arc_at(
                cx,
                cy,
                dmg_r - 3.0,
                with_a(0xFF94_6BFF, 0.72 * inten),
                0.90,
                di.rel_angle_rad - 0.062 * PI,
                0.062,
            );
        }
    }

    let hm = hud.hit_marker.max(hud.kill_marker);
    if hm > 0.02 {
        let col = with_a(
            if hud.kill_marker > 0.05 {
                0xFF4D_38FF
            } else {
                0xFFFA_EBFF
            },
            hm,
        );
        for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
            b.line(
                cx + sx * 6.0,
                cy + sy * 6.0,
                cx + sx * 14.5,
                cy + sy * 14.5,
                2.2,
                col,
            );
        }
    }

    let mut target_px = None;
    let lead_px = hud.lead_pip_screen_pos.and_then(|lp| {
        if (0.02..=0.98).contains(&lp.x) && (0.04..=0.96).contains(&lp.y) {
            Some((lp.x * vw, lp.y * vh))
        } else {
            None
        }
    });

    if let Some(tp) = hud.target_screen_pos
        && (0.02..=0.98).contains(&tp.x)
        && (0.04..=0.96).contains(&tp.y)
    {
        let (tx, ty) = (tp.x * vw, tp.y * vh);
        target_px = Some((tx, ty));
        let lf = saturate(hud.missile_lock);
        let half = lerp(20.0, 14.5, lf);
        b.corner_brackets(
            tx - half,
            ty - half,
            half * 2.0,
            half * 2.0,
            6.5,
            1.9,
            if lf >= 0.95 { RED_ACCENT } else { 0xFF8C_38F5 },
        );

        if lf > 0.02 {
            let ring_col = if lf >= 0.95 {
                with_a(RED_ACCENT, 0.65 + 0.35 * (time * 16.0).sin())
            } else {
                AMBER_ACCENT
            };
            b.arc_at(tx, ty, lerp(27.0, 20.5, lf), ring_col, 0.85, 0.0, lf);
            if lf >= 0.95 {
                b.text_c(tx, ty + half + 6.0, 1.05, RED_ACCENT, "LOCK");
            }
        }
        if let Some(ti) = hud.target_info {
            draw_target_telemetry_card(b, ti, tx, ty, lead_px);
        }
    } else if !hud.in_ship
        && let Some(ti) = hud.target_info
    {
        draw_infantry_target_strip(b, ti, cx, cy + 44.0);
    }

    if let Some((lx, ly)) = lead_px {
        if let Some((tx, ty)) = target_px {
            for i in [0u32, 2, 4] {
                let (f0, f1) = ((i as f32 + 0.35) * 0.2, (i as f32 + 0.90) * 0.2);
                b.line(
                    lerp(tx, lx, f0),
                    lerp(ty, ly, f0),
                    lerp(tx, lx, f1),
                    lerp(ty, ly, f1),
                    1.1,
                    0xFFD6_578C,
                );
            }
        }
        b.circle(lx, ly, 8.0, 0xFFDB_4DF0, 0.72);
        b.circle(lx, ly, 2.0, TEXT_WHITE, 0.0);
    }

    if let Some(prompt) = &hud.interact_prompt
        && !prompt.is_empty()
    {
        let pw = b.measure_n(prompt.len(), 1.45) + 26.0;
        let py = cy + 146.0;
        b.bracket_panel(cx - pw * 0.5, py, pw, 26.0, accent, GLASS_DARK);
        b.text_c(
            cx,
            py + (26.0 - b.glyph_h(1.45)) * 0.5,
            1.45,
            TEXT_WHITE,
            prompt,
        );
    }
}

fn draw_starfighter_horizon_and_arcs(
    b: &mut HudBuilder<'_>,
    hud: &HudState,
    cx: f32,
    cy: f32,
    time: f32,
    accent: u32,
    ret_col: u32,
) {
    let ap_r = 92.0;
    let roll = hud.ship_roll_rad;
    let (tx, ty) = (roll.cos(), roll.sin());
    let (nx, ny) = (-ty, tx);

    for deg in (-75..=75).step_by(15) {
        let shift = (hud.camera_pitch_rad - deg_to_rad(deg as f32)) * 240.0;
        if shift.abs() > ap_r * 0.86 {
            continue;
        }
        let (rcx, rcy) = (cx + nx * shift, cy + ny * shift);
        let u = shift / (ap_r * 0.92);
        let fade = saturate(1.0 - u * u);
        let col = with_a(accent, (if deg == 0 { 0.58 } else { 0.42 }) * fade);
        let outer = if deg == 0 { 54.0 } else { 44.0 };
        let hook = if deg > 0 { 4.5 } else { -4.5 };
        let segs: &[(f32, f32)] = if deg < 0 {
            &[(20.0, 29.5), (34.5, 44.0)]
        } else if deg == 0 {
            &[(22.0, 54.0)]
        } else {
            &[(20.0, 44.0)]
        };
        let th = if deg == 0 { 1.6 } else { 1.2 };

        for side in [-1.0f32, 1.0] {
            for &(a0, a1) in segs {
                b.clipped_line(
                    rcx + tx * (side * a0),
                    rcy + ty * (side * a0),
                    rcx + tx * (side * a1),
                    rcy + ty * (side * a1),
                    cx,
                    cy,
                    ap_r,
                    th,
                    col,
                );
            }
            let (ex, ey) = (rcx + tx * (side * outer), rcy + ty * (side * outer));
            b.clipped_line(
                ex,
                ey,
                ex + nx * hook,
                ey + ny * hook,
                cx,
                cy,
                ap_r,
                1.2,
                col,
            );
        }

        if deg != 0 && fade > 0.35 {
            let (lx, ly) = (
                rcx + tx * (outer - 6.0) - nx * 8.5,
                rcy + ty * (outer - 6.0) - ny * 8.5,
            );
            let (dx, dy) = (lx - cx, ly - cy);
            if dx * dx + dy * dy < (ap_r - 12.0) * (ap_r - 12.0) {
                b.int(
                    lx,
                    ly - 3.5,
                    1.0,
                    with_a(TEXT_WHITE, 0.68 * fade),
                    deg,
                    ALIGN_CENTER | NUM_PLUS,
                    "",
                );
            }
        }
    }

    let roll_r = 104.0;
    b.arc_at(
        cx,
        cy,
        roll_r,
        with_a(accent, 0.30),
        0.985,
        -deg_to_rad(45.0),
        0.25,
    );
    for deg in (-45..=45).step_by(15) {
        let a = deg_to_rad(deg as f32);
        let (sx, sy, len) = (a.sin(), -a.cos(), if deg == 0 { 7.0 } else { 4.5 });
        b.line(
            cx + sx * roll_r,
            cy + sy * roll_r,
            cx + sx * (roll_r + len),
            cy + sy * (roll_r + len),
            1.2,
            with_a(accent, if deg == 0 { 0.78 } else { 0.44 }),
        );
    }
    let bank_a = clamp(roll, -deg_to_rad(45.0), deg_to_rad(45.0));
    let (bsx, bsy) = (bank_a.sin(), -bank_a.cos());
    b.chevron(
        cx + bsx * (roll_r - 2.0),
        cy + bsy * (roll_r - 2.0),
        bsx,
        bsy,
        5.0,
        1.6,
        TEXT_WHITE,
    );

    for side in [-1.0f32, 1.0] {
        b.line(cx + side * 16.0, cy, cx + side * 6.5, cy, 1.8, ret_col);
        b.line(cx + side * 6.5, cy, cx + side * 3.0, cy + 3.5, 1.8, ret_col);
    }
    b.circle(cx, cy, 2.2, TEXT_WHITE, 0.0);

    if let Some(vp) = hud.velocity_screen_pos
        && (0.06..=0.94).contains(&vp.x)
        && (0.12..=0.88).contains(&vp.y)
    {
        let (vx, vy, fpm) = (vp.x * b.vw, vp.y * b.vh, 0x5CF5_C2E6);
        b.circle(vx, vy, 6.2, fpm, 0.72);
        for &(x0, y0, x1, y1) in &[
            (-12.7, 0.0, -6.2, 0.0),
            (6.2, 0.0, 12.7, 0.0),
            (0.0, -6.2, 0.0, -11.2),
        ] {
            b.line(vx + x0, vy + y0, vx + x1, vy + y1, 1.5, fpm);
        }
    }

    let (l_start, r_start, rail_bg) = (deg_to_rad(225.0), deg_to_rad(45.0), 0x0812_2199);
    let boost_col = if hud.is_boosting {
        with_a(0xFFE0_6BFF, 0.72 + 0.28 * (time * 14.0).sin())
    } else {
        with_a(AMBER_ACCENT, 0.88)
    };
    let heat_col = if hud.weapon_overheated {
        with_a(RED_ACCENT, 0.65 + 0.35 * (time * 16.0).sin())
    } else if hud.weapon_heat > 0.72 {
        0xFF6B_2EF5
    } else {
        AMBER_ACCENT
    };

    b.arc_gauge(
        cx,
        cy,
        76.0,
        l_start,
        0.25,
        hud.player_shield / hud.player_max_shield.max(1.0),
        rail_bg,
        CYAN_ACCENT,
        false,
    );
    b.arc_gauge(
        cx, cy, 67.0, l_start, 0.25, hud.boost, rail_bg, boost_col, false,
    );
    b.arc_gauge(
        cx,
        cy,
        76.0,
        r_start,
        0.25,
        hud.throttle,
        rail_bg,
        accent,
        true,
    );
    b.arc_gauge(
        cx,
        cy,
        67.0,
        r_start,
        0.25,
        hud.weapon_heat,
        rail_bg,
        heat_col,
        true,
    );

    draw_flight_pill(
        b,
        true,
        cy,
        hud.speed.round() as i32,
        hud.is_boosting,
        boost_col,
    );
    draw_flight_pill(
        b,
        false,
        cy,
        (saturate(hud.throttle) * 100.0).round() as i32,
        hud.weapon_overheated,
        RED_ACCENT,
    );
}

#[inline(never)]
fn draw_flight_pill(
    b: &mut HudBuilder<'_>,
    is_left: bool,
    cy: f32,
    val: i32,
    warn: bool,
    wcol: u32,
) {
    let cx = b.vw * 0.5;
    let (bx, bw, tx_x, align, lbl, suf, vscale, wtxt) = if is_left {
        (
            cx - 128.0,
            46.0,
            cx - 86.0,
            ALIGN_RIGHT,
            "SPD",
            "",
            1.45,
            "BOOST",
        )
    } else {
        (
            cx + 82.0,
            44.0,
            cx + 86.0,
            ALIGN_LEFT,
            "THR",
            "%",
            1.3,
            "HEAT",
        )
    };
    b.rect(
        bx,
        cy - 15.0,
        bw,
        if warn { 34.0 } else { 24.0 },
        0x040A_149E,
        2.5,
    );
    b.txt(tx_x, cy - 12.5, 1.0, TEXT_MUTED, lbl, align);
    b.int(tx_x, cy - 2.0, vscale, TEXT_WHITE, val, align, suf);
    if warn {
        b.txt(tx_x, cy + 10.5, 1.0, wcol, wtxt, align);
    }
}

fn draw_infantry_reticle_and_arcs(
    b: &mut HudBuilder<'_>,
    hud: &HudState,
    cx: f32,
    cy: f32,
    accent: u32,
    ret_col: u32,
) {
    let ads = saturate(hud.ads_factor);
    let gap = lerp(8.0, 2.8, ads) + saturate(hud.fire_bloom) * 13.0 + hud.weapon_heat * 6.0;
    let (len, thick) = (lerp(9.0, 6.5, ads), lerp(1.9, 1.4, ads));

    for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
        b.line(
            cx + dx * gap,
            cy + dy * gap,
            cx + dx * (gap + len),
            cy + dy * (gap + len),
            thick,
            ret_col,
        );
    }
    b.circle(cx, cy, lerp(1.9, 1.5, ads), TEXT_WHITE, 0.0);

    if hud.player_class == InfantryClass::Marksman && ads > 0.25 {
        let mc = with_a(accent, 0.65 * ads);
        for sx in [-24.0, 24.0] {
            b.line(cx + sx, cy - 7.0, cx + sx, cy + 7.0, 1.3, mc);
        }
    }

    let span = 70.0 / 360.0;
    let sh_frac = saturate(hud.player_shield / hud.player_max_shield.max(1.0));
    let sh_a = if sh_frac < 0.95 { 0.88 } else { 0.26 };
    b.arc_gauge(
        cx,
        cy,
        46.0,
        deg_to_rad(235.0),
        span,
        sh_frac,
        with_a(0x0A14_24FF, sh_a * 0.48),
        with_a(CYAN_ACCENT, sh_a),
        false,
    );

    let heat = saturate(hud.weapon_heat);
    let ha = if hud.weapon_overheated || heat > 0.08 {
        0.92
    } else {
        0.22
    };
    let hcol = with_a(
        if hud.weapon_overheated {
            RED_ACCENT
        } else if heat > 0.70 {
            0xFF73_2EFF
        } else {
            AMBER_ACCENT
        },
        ha,
    );
    b.arc_gauge(
        cx,
        cy,
        46.0,
        deg_to_rad(55.0),
        span,
        heat,
        with_a(0x0A14_24FF, ha * 0.48),
        hcol,
        true,
    );
}

fn draw_target_telemetry_card(
    b: &mut HudBuilder<'_>,
    ti: TargetInfoHud,
    tx: f32,
    ty: f32,
    lead_px: Option<(f32, f32)>,
) {
    let (cw, ch, vw, vh) = (164.0, 42.0, b.vw, b.vh);
    let place_left =
        tx > vw - 300.0 || (lead_px.is_some_and(|(lx, _)| lx > tx + 6.0) && tx > 260.0);
    let cx0 = clamp(
        if place_left {
            tx - cw - 30.0
        } else {
            tx + 30.0
        },
        120.0,
        vw - cw - 138.0,
    );
    let mut cy0 = clamp(ty - ch * 0.5, 114.0, vh - ch - 154.0);

    let (scx, scy) = (vw * 0.5, vh * 0.5);
    if cx0 < scx + 132.0 && cx0 + cw > scx - 132.0 && cy0 + ch > scy - 22.0 && cy0 < scy + 26.0 {
        cy0 = (scy - ch - 26.0).max(114.0);
    }

    let fcol = faction_col(ti.faction);
    b.bracket_panel(cx0, cy0, cw, ch, fcol, GLASS_DARK);
    let (ex, tex) = if place_left {
        (cx0 + cw, tx - 21.0)
    } else {
        (cx0, tx + 21.0)
    };
    if (ex - tex).abs() < 42.0 {
        b.line(ex, cy0 + ch * 0.5, tex, ty, 1.0, with_a(fcol, 0.55));
    }

    emit_ascii(
        b.out,
        b.s,
        cx0 + 7.0,
        cy0 + 5.0,
        1.0,
        faction_label_col(ti.faction),
        &ti.name.as_bytes()[..ti.name.len().min(24)],
        ALIGN_LEFT,
    );
    b.bar(
        cx0 + 7.0,
        cy0 + 16.0,
        cw - 14.0,
        4.5,
        ti.health_frac,
        fcol,
        false,
    );
    b.bar(
        cx0 + 7.0,
        cy0 + 22.0,
        cw - 14.0,
        3.0,
        ti.shield_frac,
        CYAN_ACCENT,
        false,
    );
    b.int(
        cx0 + 7.0,
        cy0 + 29.0,
        1.0,
        TEXT_WHITE,
        ti.distance_m.round() as i32,
        ALIGN_LEFT,
        "M",
    );

    let cs = ti.closing_speed.round() as i32;
    let cs_col = if cs >= 10 {
        GREEN_ACCENT
    } else if cs <= -10 {
        AMBER_ACCENT
    } else {
        TEXT_MUTED
    };
    b.int(
        cx0 + cw - 7.0,
        cy0 + 29.0,
        1.0,
        cs_col,
        cs,
        ALIGN_RIGHT | NUM_PLUS,
        " M/S",
    );
}

fn draw_infantry_target_strip(b: &mut HudBuilder<'_>, ti: TargetInfoHud, cx: f32, y: f32) {
    let (w, h) = (152.0, 25.0);
    let x = cx - w * 0.5;
    let fcol = faction_col(ti.faction);
    b.chip(x, y, w, h, 3.0, GLASS_DARK, with_a(fcol, 0.72));
    b.text(
        x + 6.0,
        y + 4.0,
        1.0,
        faction_label_col(ti.faction),
        ti.name,
    );
    b.int(
        x + w - 6.0,
        y + 4.0,
        1.0,
        TEXT_MUTED,
        ti.distance_m.round() as i32,
        ALIGN_RIGHT,
        "M",
    );
    b.bar(
        x + 6.0,
        y + 14.5,
        w - 12.0,
        3.5,
        ti.health_frac,
        fcol,
        false,
    );
    if ti.shield_frac > 0.01 {
        b.bar(
            x + 6.0,
            y + 19.0,
            w - 12.0,
            2.2,
            ti.shield_frac,
            CYAN_ACCENT,
            false,
        );
    }
}

/// Active Command Post Capture Widget (on foot) + Contextual Combat Alerts Stack.
fn draw_active_capture_and_alerts(b: &mut HudBuilder<'_>, hud: &HudState, time: f32) -> f32 {
    let cx = b.vw * 0.5;
    let mut alert_y = 108.0;

    if let Some(cap) = hud.active_capture {
        draw_active_capture_widget(b, cap, cx, alert_y, time);
        alert_y += 50.0;
    }

    for alert in hud.combat_alerts.iter().take(3) {
        let wave = 0.65 + 0.35 * (time * 9.0 + alert.pulse * 3.0).sin();
        let (bc, a0, a1, bg, txt_col) = match alert.severity {
            AlertSeverity::Critical => (RED_ACCENT, 0.72, 0.28, 0x3D08_0AD6, 0xFFDB_D6FA),
            AlertSeverity::Warning => (AMBER_ACCENT, 0.68, 0.32, 0x331C_05CC, 0xFFEB_B3FA),
            AlertSeverity::Info => (CYAN_ACCENT, 0.75, 0.20, 0x081A_2EC7, TEXT_WHITE),
        };
        let border = with_a(bc, a0 + a1 * wave);
        let (pw, ph) = (b.measure_n(alert.text.len(), 1.2) + 34.0, 21.0);
        let px = cx - pw * 0.5;
        b.chip(px, alert_y, pw, ph, 3.0, bg, border);
        for hx in [px + 3.0, px + pw - 6.0] {
            b.rect(hx, alert_y + 4.0, 3.0, ph - 8.0, border, 1.0);
        }
        b.text_c(
            cx,
            alert_y + (ph - b.glyph_h(1.2)) * 0.5,
            1.2,
            txt_col,
            alert.text,
        );
        alert_y += ph + 4.0;
    }

    alert_y
}

fn draw_active_capture_widget(
    b: &mut HudBuilder<'_>,
    cap: ActiveCaptureHud,
    cx: f32,
    y: f32,
    time: f32,
) {
    let (w, h) = (286.0, 44.0);
    let x = cx - w * 0.5;
    let pulse = 0.55 + 0.45 * (time * 7.0).sin();

    let (status, fill_col, border_col) = if cap.contested {
        (
            "CONTESTED ",
            if cap.progress >= 0.0 {
                VANGUARD_BLUE
            } else {
                DOMINION_RED
            },
            with_a(AMBER_ACCENT, 0.75 + 0.25 * pulse),
        )
    } else if cap.progress >= 0.99 {
        ("SECURED ", VANGUARD_BLUE, VANGUARD_BLUE)
    } else if cap.progress > 0.0 {
        ("CAPTURING ", VANGUARD_BLUE, CYAN_ACCENT)
    } else if cap.progress <= -0.99 {
        ("HOSTILE ", DOMINION_RED, DOMINION_RED)
    } else {
        ("NEUTRALIZING ", AMBER_ACCENT, AMBER_ACCENT)
    };

    b.bracket_panel(x, y, w, h, border_col, GLASS_DARK);
    b.clr();
    b.ps(status);
    b.ps(cap.name);
    b.flush(x + 10.0, y + 6.0, 1.0, border_col, ALIGN_LEFT);
    b.int(
        x + w - 10.0,
        y + 6.0,
        1.15,
        TEXT_WHITE,
        (cap.progress.abs() * 100.0).round() as i32,
        ALIGN_RIGHT,
        "%",
    );
    b.seg_bar(
        x + 10.0,
        y + 18.5,
        w - 20.0,
        8.0,
        cap.progress.abs(),
        fill_col,
        8,
    );

    let py = y + 32.0;
    for i in 0..cap.friendly_count.min(6) {
        b.circle(
            x + 14.0 + (i as f32) * 9.0,
            py + 3.0,
            3.0,
            VANGUARD_BLUE,
            0.0,
        );
    }
    for i in 0..cap.enemy_count.min(6) {
        b.circle(
            x + w - 14.0 - (i as f32) * 9.0,
            py + 3.0,
            3.0,
            DOMINION_RED,
            0.0,
        );
    }
    b.clr();
    b.pi(cap.friendly_count as i32, 0);
    b.spi(" VS ", cap.enemy_count as i32, 0);
    b.flush(cx, py, 1.0, TEXT_MUTED, ALIGN_CENTER);
}

/// Sleek glowing off-screen directional edge chevrons clamped safely within viewport margins.
fn draw_offscreen_markers(b: &mut HudBuilder<'_>, hud: &HudState, time: f32, top_safe_y: f32) {
    let (vw, vh) = (b.vw, b.vh);
    let (cx, cy) = (vw * 0.5, vh * 0.5);
    let right_pad = if hud.in_ship { 142.0 } else { 82.0 };
    let pulse = 0.70 + 0.30 * (time * 6.5).sin();

    for m in hud.offscreen_markers.iter().take(4) {
        let (dx, dy) = (m.angle_rad.sin(), -m.angle_rad.cos());
        let px = clamp(cx + dx * vw * 0.43, 34.0, vw - right_pad);
        let min_y = if (px - cx).abs() < 185.0 {
            top_safe_y + 12.0
        } else {
            114.0
        };
        let py = clamp(cy + dy * vh * 0.37, min_y, vh - 168.0);

        let (mc, ma) = match m.kind {
            OffscreenMarkerKind::NearestPad => (CYAN_ACCENT, 0.96),
            OffscreenMarkerKind::ContestedCp => (AMBER_ACCENT, 0.72 + 0.28 * pulse),
            OffscreenMarkerKind::LockedTarget | OffscreenMarkerKind::CapitalCruiser => {
                (faction_col(m.faction), 0.78 + 0.22 * pulse)
            }
        };
        let col = with_a(mc, ma);

        b.chevron(px, py, dx, dy, 10.0, 2.2, col);
        b.chevron(
            px - dx * 5.0,
            py - dy * 5.0,
            dx,
            dy,
            7.0,
            1.4,
            with_a(col, 0.55),
        );

        b.clr();
        if !m.label.is_empty() {
            b.ps(m.label);
            b.ps(" ");
        }
        b.pi(m.distance_m.round() as i32, 0);
        b.ps("M");
        let (lw, lh) = (b.measure_n(b.buf.len, 1.0) + 10.0, 13.0);

        let raw_lx = if dx > 0.35 {
            px - lw - 14.0
        } else if dx < -0.35 {
            px + 14.0
        } else {
            px - lw * 0.5
        };
        let raw_ly = if dy > 0.55 {
            py - lh - 12.0
        } else if dy < -0.55 {
            py + 12.0
        } else {
            py - lh * 0.5
        };
        let lx = clamp(raw_lx, 14.0, vw - right_pad - lw + 4.0);
        let ly = clamp(raw_ly, min_y, vh - 164.0);
        b.chip(lx, ly, lw, lh, 2.5, GLASS_DARK, with_a(col, 0.65));
        b.flush(lx + lw * 0.5, ly + 3.0, 1.0, col, ALIGN_CENTER);
    }
}

/// Rising, fading floating combat score popups offset cleanly right of center reticle.
fn draw_score_popups(b: &mut HudBuilder<'_>, hud: &HudState) {
    let (x, base_y, gh) = (b.vw * 0.5 + 132.0, b.vh * 0.5 - 24.0, b.glyph_h(1.1));
    for (idx, sp) in hud.score_popups.iter().take(4).enumerate() {
        let fade = saturate(1.0 - (sp.age_sec - 1.45) / 0.95);
        if fade <= 0.02 {
            continue;
        }
        let y = base_y - sp.age_sec * 16.0 + (idx as f32) * 21.0;
        b.clr();
        b.pi(sp.points, NUM_PLUS);
        b.ps(" ");
        b.ps(sp.text);
        let pw = b.measure_n(b.buf.len, 1.1) + 18.0;
        b.rect(x, y, pw, 17.5, with_a(0x040A_14FF, 0.72 * fade), 2.5);
        b.rect(x, y, 3.0, 17.5, with_a(faction_col(sp.faction), fade), 1.0);
        b.flush(
            x + 8.0,
            y + (17.5 - gh) * 0.5,
            1.1,
            with_a(TEXT_WHITE, 0.96 * fade),
            ALIGN_LEFT,
        );
    }
}

/// Upgraded animated Tactical Radar (bottom-left) + Nearest Starfighter Pad directional cue.
fn draw_radar_and_pad_cue(b: &mut HudBuilder<'_>, hud: &HudState, time: f32, accent: u32) {
    let r = 72.0;
    let (cx, cy) = (20.0 + r, b.vh - 26.0 - r);

    b.circle(cx, cy, r, GLASS_BG, 0.0);
    let sweep = (time * 1.45) % TAU;
    for &(sw, alpha) in &[(0.14f32, 0.05f32), (0.07, 0.09), (0.025, 0.15)] {
        b.arc_at(
            cx,
            cy,
            r * 0.97,
            with_a(accent, alpha),
            0.0,
            sweep - sw * TAU,
            sw,
        );
    }
    b.line(
        cx,
        cy,
        cx + sweep.sin() * r * 0.96,
        cy - sweep.cos() * r * 0.96,
        1.2,
        with_a(accent, 0.55),
    );
    b.circle(cx, cy, r, with_a(accent, 0.58), 0.96);
    b.circle(cx, cy, r * 0.50, with_a(accent, 0.20), 0.96);

    let grid = with_a(accent, 0.16);
    let fov = with_a(accent, 0.28);
    b.line(cx - r * 0.92, cy, cx + r * 0.92, cy, 1.0, grid);
    b.line(cx, cy - r * 0.92, cx, cy + r * 0.92, 1.0, grid);
    b.line(cx, cy, cx - r * 0.4576, cy - r * 0.7392, 1.1, fov);
    b.line(cx, cy, cx + r * 0.4576, cy - r * 0.7392, 1.1, fov);

    let range = hud.radar_range.max(50.0);
    let pulse = 0.55 + 0.45 * (time * 6.0).sin();
    let any_contested_cp = hud.command_posts.iter().any(|cp| cp.contested);

    for blip in &hud.radar_blips {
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
                b.backed_diamond(bx, by, 4.0, col, 0.0);
                if any_contested_cp && blip.faction == Faction::Neutral {
                    b.circle(bx, by, 7.0 + pulse * 3.0, 0xFFC2_3DB8, 0.76);
                }
            }
            RadarBlipKind::CapitalShip => b.chevron(bx, by - 5.0, 0.0, -1.0, 8.5, 2.1, col),
            RadarBlipKind::Subsystem => b.diamond(bx, by, 3.4, AMBER_ACCENT, 0.0),
            RadarBlipKind::Starfighter => b.chevron(bx, by - 2.0, 0.0, -1.0, 5.5, 1.6, col),
            RadarBlipKind::HoverTank => b.rect(bx - 3.0, by - 3.0, 6.0, 6.0, col, 1.0),
            RadarBlipKind::Infantry => b.circle(bx, by, 2.6, col, 0.0),
        }

        if blip.rel_y.abs() > 90.0 {
            let dir = if blip.rel_y > 0.0 { -1.0 } else { 1.0 };
            b.line(
                bx,
                by + dir * 4.0,
                bx,
                by + dir * 8.5,
                1.1,
                with_a(col, 0.65),
            );
        }
    }

    b.chevron(cx, cy - 4.5, 0.0, -1.0, 7.5, 2.0, TEXT_WHITE);
    let na = -hud.camera_yaw_rad;
    let (nx, ny) = (cx + na.sin() * (r - 1.0), cy - na.cos() * (r - 1.0));
    b.circle(nx, ny, 7.5, GLASS_DARK, 0.0);
    b.circle(nx, ny, 7.5, 0xFFC2_3DD9, 0.80);
    b.text_c(nx, ny - 3.5, 1.0, AMBER_ACCENT, "N");

    b.rect(cx - 24.0, cy + r + 4.0, 48.0, 13.5, GLASS_DARK, 2.5);
    b.int(
        cx,
        cy + r + 7.2,
        1.0,
        TEXT_MUTED,
        range.round() as i32,
        ALIGN_CENTER,
        "M",
    );

    if !hud.in_ship
        && let Some(dist) = hud.nearest_pad_dist
    {
        let (pad_x, pad_y) = (cx + r + 16.0, b.vh - 48.0);
        b.bracket_panel(pad_x, pad_y, 152.0, 30.0, CYAN_ACCENT, GLASS_DARK);
        let (acx, acy) = (pad_x + 16.0, pad_y + 15.0);
        let (adx, ady) = (
            hud.nearest_pad_angle_rad.sin(),
            -hud.nearest_pad_angle_rad.cos(),
        );
        b.circle(acx, acy, 9.5, 0x0A1A_2ED9, 0.0);
        b.circle(acx, acy, 9.5, 0x3DD6_FF73, 0.86);
        b.chevron(
            acx + adx * 5.0,
            acy + ady * 5.0,
            adx,
            ady,
            7.5,
            1.8,
            CYAN_ACCENT,
        );
        b.text(
            pad_x + 31.0,
            pad_y + 5.0,
            1.0,
            CYAN_ACCENT,
            "STARFIGHTER PAD",
        );
        b.int(
            pad_x + 31.0,
            pad_y + 16.5,
            1.0,
            TEXT_WHITE,
            dist.round() as i32,
            ALIGN_LEFT,
            "M  [E] LAUNCH",
        );
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn draw_stat_row(
    b: &mut HudBuilder<'_>,
    dy: f32,
    bh: f32,
    lbl: &str,
    col: u32,
    frac: f32,
    val: i32,
    suf: &str,
) {
    let (px, y) = (b.vw - 298.0, b.vh - 148.0 + dy);
    let is_seg = bh > 7.5;
    b.text(px + 12.0, y, 1.0, col, lbl);
    b.seg_bar(
        px + 42.0,
        y - 0.5,
        186.0,
        bh,
        frac,
        col,
        if is_seg { 5 } else { 1 },
    );
    b.clr();
    if lbl.as_bytes().first() == Some(&b'B') {
        b.ps("MSL ");
    }
    b.pi(val, 0);
    b.ps(suf);
    b.flush(
        px + 271.0,
        y,
        1.0,
        if is_seg { TEXT_WHITE } else { TEXT_MUTED },
        ALIGN_RIGHT,
    );
}

/// Sleek redesigned bottom-right Status & Loadout Cluster with segmented bars, ordnance, and contextual hints.
fn draw_status_cluster(b: &mut HudBuilder<'_>, hud: &HudState, time: f32, accent: u32) {
    let (pw, ph) = (282.0, 132.0);
    let (px, py) = (b.vw - pw - 16.0, b.vh - ph - 16.0);

    b.bracket_panel(px, py, pw, ph, accent, GLASS_BG);
    b.text(
        px + 12.0,
        py + 9.0,
        1.35,
        accent,
        if hud.in_ship {
            "STARFIGHTER"
        } else {
            hud.player_class.name()
        },
    );

    let reg_col = regime_badge_col(hud.regime);
    let reg_label = hud.regime.label();
    let badge_w = b.measure_n(reg_label.len(), 1.0) + 12.0;
    let badge_x = px + pw - badge_w - 10.0;
    b.chip(badge_x, py + 7.0, badge_w, 14.0, 2.5, GLASS_DARK, reg_col);
    b.text_c(badge_x + badge_w * 0.5, py + 10.2, 1.0, reg_col, reg_label);

    draw_stat_row(
        b,
        28.0,
        8.0,
        "SHD",
        CYAN_ACCENT,
        hud.player_shield / hud.player_max_shield.max(1.0),
        hud.player_shield.round() as i32,
        "",
    );
    let hp_frac = saturate(hud.player_health / hud.player_max_health.max(1.0));
    let hp_col = if hp_frac > 0.5 {
        GREEN_ACCENT
    } else if hp_frac > 0.25 {
        AMBER_ACCENT
    } else {
        RED_ACCENT
    };
    draw_stat_row(
        b,
        43.0,
        9.5,
        "HP",
        hp_col,
        hp_frac,
        hud.player_health.round() as i32,
        "",
    );
    draw_stat_row(
        b,
        59.0,
        6.5,
        "WPN",
        if hud.weapon_overheated {
            RED_ACCENT
        } else {
            AMBER_ACCENT
        },
        hud.weapon_heat,
        (saturate(hud.weapon_heat) * 100.0).round() as i32,
        "%",
    );
    if hud.in_ship {
        let bcol = if hud.is_boosting {
            with_a(0xFFE0_6BFF, 0.72 + 0.28 * (time * 14.0).sin())
        } else {
            0xFAB8_42F2
        };
        draw_stat_row(b, 72.5, 6.5, "BST", bcol, hud.boost, hud.ammo.max(0), "");
    } else {
        draw_stat_row(
            b,
            72.5,
            6.5,
            "STM",
            0x57EB_C7F0,
            hud.stamina,
            (saturate(hud.stamina) * 100.0).round() as i32,
            "%",
        );
    }

    let ord_y = py + 87.0;
    let ready = hud.secondary_cooldown <= 0.05;
    let cd_frac = if ready {
        1.0
    } else {
        saturate(1.0 - hud.secondary_cooldown / 8.0)
    };
    let ord_col = if ready { accent } else { TEXT_MUTED };
    b.rect(px + 10.0, ord_y, pw - 20.0, 19.0, 0x040A_14C2, 2.5);
    b.clr();
    b.ps(if hud.in_ship { "[RMB] " } else { "[Q] " });
    b.ps(if hud.secondary_name.is_empty() {
        "ORDNANCE"
    } else {
        hud.secondary_name
    });
    b.flush(px + 15.0, ord_y + 3.5, 1.0, ord_col, ALIGN_LEFT);
    if ready {
        b.text_r(px + pw - 14.0, ord_y + 3.5, 1.0, GREEN_ACCENT, "RDY");
    } else {
        b.int(
            px + pw - 14.0,
            ord_y + 3.5,
            1.0,
            AMBER_ACCENT,
            hud.secondary_cooldown.ceil() as i32,
            ALIGN_RIGHT,
            "S",
        );
    }
    b.bar(
        px + 15.0,
        ord_y + 13.5,
        pw - 30.0,
        3.0,
        cd_frac,
        ord_col,
        false,
    );

    let foot_y = py + 113.0;
    if !hud.in_ship && hud.can_switch_class {
        const SHORT: [&str; 4] = ["[1]TRP", "[2]HVY", "[3]MRK", "[4]ENG"];
        let cw = (pw - 24.0) * 0.25;
        for (i, cls) in InfantryClass::ALL.iter().enumerate() {
            b.text_c(
                px + 12.0 + (i as f32) * cw + cw * 0.5,
                foot_y,
                1.0,
                if *cls == hud.player_class {
                    CYAN_ACCENT
                } else {
                    TEXT_MUTED
                },
                SHORT[i],
            );
        }
    } else {
        b.text(
            px + 12.0,
            foot_y,
            1.0,
            0xADCA_E6CC,
            if hud.in_ship {
                "[V] CAM  [SHF] BST  [F3] STAT"
            } else {
                "[V] CAM  [E] BOARD  [F3] STAT"
            },
        );
        b.clr();
        b.spi("K ", hud.player_kills as i32, 0);
        b.flush(px + 271.0, foot_y, 1.0, accent, ALIGN_RIGHT);
    }
}

fn draw_kill_feed(b: &mut HudBuilder<'_>, hud: &HudState) {
    let right_edge = b.vw - 14.0;
    let mut y = 14.0;
    for entry in hud.kill_feed.iter().rev().take(4) {
        let fade = clamp(1.0 - (entry.age_sec - 4.5) * 0.5, 0.0, 1.0);
        if fade <= 0.02 {
            continue;
        }
        let bw = (b.measure_n(entry.text.len(), 1.0) + 18.0).min(330.0);
        let bx = right_edge - bw;
        b.rect(bx, y, bw, 18.0, with_a(0x040A_14FF, 0.64 * fade), 2.5);
        b.rect(
            bx + bw - 3.0,
            y,
            3.0,
            18.0,
            with_a(faction_col(entry.faction), 0.95 * fade),
            1.0,
        );
        b.text(
            bx + 7.0,
            y + 5.2,
            1.0,
            with_a(TEXT_WHITE, 0.94 * fade),
            &entry.text,
        );
        y += 21.5;
    }
}

fn draw_telemetry_card(b: &mut HudBuilder<'_>, hud: &HudState) {
    let t = &hud.telemetry_snapshot;
    let (x, y, w, h) = (14.0, 14.0, 264.0, 130.0);
    b.bracket_panel(x, y, w, h, GREEN_ACCENT, GLASS_DARK);
    b.rect(x + 10.0, y + 1.0, w - 20.0, 2.0, GREEN_ACCENT, 1.0);
    b.text(x + 10.0, y + 9.0, 1.2, GREEN_ACCENT, "TELEMETRY [F3]");

    b.clr();
    b.spf("FPS ", t.fps, 1, 5);
    b.spf("   FRAME ", t.frame_ms, 2, 5);
    b.ps(" MS");
    b.t_flush(40.0, TEXT_WHITE);

    b.spf("P50 ", t.p50_ms, 1, 4);
    b.spf("  P95 ", t.p95_ms, 1, 4);
    b.spf("  P99 ", t.p99_ms, 1, 4);
    b.t_flush(56.5, TEXT_MUTED);

    b.spf("SIM ", t.sim_ms, 2, 4);
    b.spf(" MS   RND ", t.render_ms, 2, 4);
    b.ps(" MS");
    b.t_flush(73.0, TEXT_MUTED);

    b.spf("DRAWS ", t.draw_calls as f32, 0, 3);
    b.spf("    INST ", t.instances as f32, 0, 5);
    b.t_flush(89.5, CYAN_ACCENT);

    b.spf("ALT ", t.altitude_m, 0, 5);
    b.ps("M   [");
    b.ps(t.regime.label());
    b.ps("]");
    b.t_flush(106.0, regime_badge_col(t.regime));

    b.spf("POS ", t.player_pos.x, 0, 0);
    b.spf(", ", t.player_pos.y, 0, 0);
    b.spf(", ", t.player_pos.z, 0, 0);
    b.t_flush(122.5, TEXT_MUTED);
}

fn draw_title_overlay(b: &mut HudBuilder<'_>, time: f32) {
    let (vw, vh) = (b.vw, b.vh);
    let cx = vw * 0.5;
    b.rect(0.0, 0.0, vw, 126.0, 0x0305_0DBD, 0.0);
    b.rect(0.0, vh - 130.0, vw, 130.0, 0x0305_0DC7, 0.0);
    for ly in [126.0, vh - 131.5] {
        b.rect(0.0, ly, vw, 1.5, 0x3DCC_FF61, 0.0);
    }

    b.text_c(cx, 24.0, 5.2, TEXT_WHITE, "ORBITAL FRONT");
    b.rect(cx - 230.0, 68.0, 460.0, 2.2, CYAN_ACCENT, 1.0);
    b.text_c(
        cx,
        78.0,
        1.5,
        0xC7E6_FFF2,
        "CONTINUOUS SPACE-TO-GROUND COMBINED ARMS",
    );

    let pulse = 0.65 + 0.35 * (time * 3.5).sin();
    let cta_text = "[ENTER / CLICK] DEPLOY TO BATTLE";
    let (cta_w, cta_h) = (b.measure_n(cta_text.len(), 1.8) + 48.0, 40.0);
    let (cta_x, cta_y) = (cx - cta_w * 0.5, vh - 106.0);
    let cta_col = with_a(0x52DB_FFFF, 0.70 + 0.30 * pulse);
    b.bracket_panel(cta_x, cta_y, cta_w, cta_h, cta_col, 0x0A24_42E0);
    b.rbox(cta_x, cta_y, cta_w, cta_h, cta_col, 5.0, 1.8);
    b.text_c(
        cx,
        cta_y + (cta_h - b.glyph_h(1.8)) * 0.5,
        1.8,
        TEXT_WHITE,
        cta_text,
    );

    b.text_c(cx, vh - 46.0, 1.2, TEXT_MUTED, "WASD MOVE/FLY   MOUSE AIM   LMB FIRE   RMB MISSILE   Q ORDNANCE   E BOARD/EXIT   V CAM   F3 STATS");
    b.text_c(
        cx,
        vh - 24.0,
        1.05,
        0x73BD_F5D1,
        "VANGUARD COALITION VS IRON DOMINION  //  SEAMLESS CANYON TO LOW ORBIT",
    );
}

fn draw_respawn_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    let (vw, vh) = (b.vw, b.vh);
    let (cx, cy) = (vw * 0.5, vh * 0.5);
    let (px, py) = (cx - 280.0, cy - 109.0);

    b.rect(0.0, 0.0, vw, vh, 0x0305_0D7A, 0.0);
    b.bracket_panel(px, py, 560.0, 254.0, CYAN_ACCENT, GLASS_DARK);
    b.text_c(cx, py + 18.0, 2.4, TEXT_WHITE, "REDEPLOYMENT");
    b.text_c(
        cx,
        py + 52.0,
        1.2,
        TEXT_MUTED,
        "SELECT INFANTRY CLASS [1-4]",
    );

    const LABELS: [&str; 4] = ["[1] TROOPER", "[2] HEAVY", "[3] MARKSMAN", "[4] ENGINEER"];
    let (row_x, row_y) = (cx - 259.0, py + 72.0);
    for (i, cls) in InfantryClass::ALL.iter().enumerate() {
        let x = row_x + (i as f32) * 132.0;
        let sel = *cls == hud.player_class;
        b.bracket_panel(
            x,
            row_y,
            122.0,
            54.0,
            if sel { CYAN_ACCENT } else { GLASS_BORDER },
            if sel { 0x1A42_70E6 } else { 0x0812_21C7 },
        );
        b.text_c(
            x + 61.0,
            row_y + 12.0,
            1.2,
            if sel { TEXT_WHITE } else { TEXT_MUTED },
            LABELS[i],
        );
        b.clr();
        b.spi("HP ", cls.max_health() as i32, 0);
        b.spi(" SHD ", cls.max_shield() as i32, 0);
        b.flush(x + 61.0, row_y + 32.0, 1.0, CYAN_ACCENT, ALIGN_CENTER);
    }

    let cp_name = hud
        .command_posts
        .get(hud.selected_spawn_cp)
        .map(|cp| cp.name)
        .unwrap_or("VANGUARD FORWARD BASE");
    b.clr();
    b.ps("SPAWN ZONE [LEFT/RIGHT]: ");
    b.ps(cp_name);
    b.flush(cx, py + 146.0, 1.3, VANGUARD_BLUE, ALIGN_CENTER);

    let cta_y = py + 186.0;
    if hud.respawn_timer > 0.05 {
        b.clr();
        b.spf("REDEPLOY READY IN ", hud.respawn_timer, 1, 0);
        b.ps("S");
        b.flush(cx, cta_y + 8.0, 1.7, AMBER_ACCENT, ALIGN_CENTER);
    } else {
        b.bracket_panel(cx - 140.0, cta_y, 280.0, 36.0, CYAN_ACCENT, 0x143D_6BE6);
        b.text_c(cx, cta_y + 11.0, 1.6, TEXT_WHITE, "[ENTER / SPACE] DEPLOY");
    }
}

fn draw_endgame_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    let (vw, vh) = (b.vw, b.vh);
    let (cx, cy) = (vw * 0.5, vh * 0.5);
    let victory = hud.game_phase == GamePhase::Victory;
    let accent = if victory { VANGUARD_BLUE } else { DOMINION_RED };

    b.rect(0.0, 0.0, vw, vh, 0x0305_0D8C, 0.0);
    let by = cy - 105.0;
    b.rect(0.0, by, vw, 210.0, GLASS_DARK, 0.0);
    for ay in [by, by + 207.0] {
        b.rect(0.0, ay, vw, 3.0, accent, 0.0);
    }

    b.text_c(
        cx,
        by + 22.0,
        4.4,
        accent,
        if victory { "VICTORY" } else { "DEFEAT" },
    );
    b.text_c(
        cx,
        by + 64.0,
        1.5,
        TEXT_WHITE,
        if victory {
            "VANGUARD COALITION SECURED THE ORBITAL FRONT"
        } else {
            "IRON DOMINION OVERRAN THE SECTOR"
        },
    );

    b.clr();
    b.spi("VANGUARD ", hud.vanguard_tickets.max(0), 0);
    b.spi("  -  ", hud.dominion_tickets.max(0), 0);
    b.ps(" DOMINION");
    b.flush(cx, by + 96.0, 1.8, TEXT_WHITE, ALIGN_CENTER);

    b.clr();
    b.spi("KILLS: ", hud.player_kills as i32, 0);
    b.spi("    CAPTURES: ", hud.player_captures as i32, 0);
    b.spi(
        "    SUBSYSTEMS: ",
        hud.player_subsystems_destroyed as i32,
        0,
    );
    b.flush(cx, by + 130.0, 1.4, CYAN_ACCENT, ALIGN_CENTER);

    b.text_c(cx, by + 168.0, 1.65, AMBER_ACCENT, "[R / ENTER] PLAY AGAIN");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{FRAC_PI_2, Vec2};
    use crate::types::{
        CombatAlert, CommandPostHud, DamageIndicator, KillFeedEntry, OffscreenMarker, RadarBlip,
        ScorePopup, SubsystemHud,
    };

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
            vanguard_ticket_bleed: false,
            dominion_ticket_bleed: true,
            velocity_screen_pos: Some(Vec2::new(0.48, 0.53)),
            target_screen_pos: Some(Vec2::new(0.54, 0.46)),
            lead_pip_screen_pos: Some(Vec2::new(0.57, 0.44)),
            target_info: Some(TargetInfoHud {
                name: "DOMINION INTERCEPTOR",
                faction: Faction::Dominion,
                health_frac: 0.72,
                shield_frac: 0.40,
                distance_m: 318.0,
                closing_speed: 142.0,
                is_subsystem: false,
            }),
            interact_prompt: Some("[E] LAND IN HANGAR".to_string()),
            show_telemetry: true,
            radar_range: 1800.0,
            secondary_name: "CONCUSSION MISSILE",
            cursor_locked: true,
            ..HudState::default()
        };
        hud.command_posts.push(CommandPostHud {
            id: 2,
            name: "CENTRAL CITADEL",
            world_pos: Vec3::new(120.0, 58.0, -180.0),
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
        hud.damage_indicators.push(DamageIndicator {
            rel_angle_rad: FRAC_PI_2,
            intensity: 0.85,
        });
        hud.offscreen_markers.push(OffscreenMarker {
            angle_rad: 1.2,
            faction: Faction::Dominion,
            kind: OffscreenMarkerKind::LockedTarget,
            label: "HOSTILE FIGHTER",
            distance_m: 410.0,
        });
        hud.combat_alerts.push(CombatAlert {
            text: "ATMOSPHERIC RE-ENTRY",
            severity: AlertSeverity::Warning,
            pulse: 0.8,
        });
        hud.score_popups.push(ScorePopup {
            text: "ELIMINATION",
            points: 100,
            age_sec: 0.4,
            faction: Faction::Vanguard,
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
            assert!(quads.len() > 20 && quads.len() < 1800);
            for q in &quads {
                assert!(q.rect.iter().all(|v| v.is_finite()));
                assert!(q.color.iter().all(|v| v.is_finite()));
                assert!(q.params.iter().all(|v| v.is_finite()));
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
    fn dynamic_starfighter_elements_emit_arcs_horizon_and_target_card() {
        let hud = rich_playing_hud();
        let mut quads = Vec::new();
        build_hud_quads(&hud, Vec3::ZERO, 1280.0, 720.0, 2.5, &mut quads);

        let angled_arcs = quads
            .iter()
            .filter(|q| {
                q.params[0] == HUD_MODE_CIRCLE && q.params[2] > 0.002 && q.params[3].abs() > 0.01
            })
            .count();
        assert!(
            angled_arcs >= 8,
            "expected >= 8 angled arcs, got {angled_arcs}"
        );

        let lines = quads
            .iter()
            .filter(|q| q.params[0] == HUD_MODE_LINE)
            .count();
        assert!(lines >= 50, "expected >= 50 lines, got {lines}");
    }

    #[test]
    fn infantry_capture_widget_pad_cue_and_damage_arcs_emit_cleanly() {
        let mut hud = HudState {
            game_phase: GamePhase::Playing,
            in_ship: false,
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
            target_info: Some(TargetInfoHud {
                name: "DOMINION HEAVY",
                faction: Faction::Dominion,
                health_frac: 0.65,
                shield_frac: 0.30,
                distance_m: 44.0,
                closing_speed: 6.0,
                is_subsystem: false,
            }),
            ..HudState::default()
        };
        hud.damage_indicators.push(DamageIndicator {
            rel_angle_rad: 1.1,
            intensity: 0.9,
        });
        hud.score_popups.push(ScorePopup {
            text: "ELIMINATION",
            points: 100,
            age_sec: 0.3,
            faction: Faction::Vanguard,
        });

        let mut base = HudState {
            game_phase: GamePhase::Playing,
            in_ship: false,
            ..HudState::default()
        };
        let mut q_base = Vec::new();
        let mut q_rich = Vec::new();
        build_hud_quads(&base, Vec3::ZERO, 1280.0, 720.0, 1.5, &mut q_base);
        build_hud_quads(&hud, Vec3::ZERO, 1280.0, 720.0, 1.5, &mut q_rich);
        assert!(q_rich.len() > q_base.len() + 60);
        assert!(q_rich.len() < 1800);

        let alts = [0.0, 160.0, 900.0, 1700.0, 3000.0, 4200.0];
        for w in alts.windows(2) {
            assert!(altitude_to_ribbon_t(w[1]) > altitude_to_ribbon_t(w[0]));
        }

        base.dominion_ticket_bleed = true;
        let mut q_bleed = Vec::new();
        build_hud_quads(&base, Vec3::ZERO, 1280.0, 720.0, 1.5, &mut q_bleed);
        assert!(q_bleed.len() > q_base.len());
    }

    #[test]
    fn offscreen_top_marker_avoids_overlapping_active_combat_alert() {
        let mut hud = HudState {
            game_phase: GamePhase::Playing,
            in_ship: true,
            ..HudState::default()
        };
        hud.combat_alerts.push(CombatAlert {
            text: "ATMOSPHERIC RE-ENTRY",
            severity: AlertSeverity::Warning,
            pulse: 0.8,
        });
        hud.offscreen_markers.push(OffscreenMarker {
            angle_rad: 0.0,
            faction: Faction::Dominion,
            kind: OffscreenMarkerKind::CapitalCruiser,
            label: "IDS SOVEREIGN",
            distance_m: 2700.0,
        });
        let mut quads = Vec::new();
        build_hud_quads(&hud, Vec3::ZERO, 1280.0, 720.0, 1.0, &mut quads);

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
        assert!(
            marker_top >= alert_bottom + 8.0,
            "offscreen marker ({marker_top}) must sit cleanly below combat alert ({alert_bottom})"
        );
    }

    #[test]
    fn title_cta_box_contains_all_glyphs_without_overflow() {
        let hud = HudState {
            game_phase: GamePhase::Title,
            ..HudState::default()
        };
        let mut quads = Vec::new();
        build_hud_quads(&hud, Vec3::ZERO, 1280.0, 720.0, 1.0, &mut quads);

        let cta = quads
            .iter()
            .find(|q| {
                q.params[0] == HUD_MODE_RECT
                    && q.params[2] >= 1.5
                    && q.rect[1] > 550.0
                    && q.rect[3] >= 35.0
            })
            .expect("title CTA button outline");

        let mut inside_glyphs = 0usize;
        for q in &quads {
            if q.params[0] == HUD_MODE_GLYPH
                && q.rect[1] >= cta.rect[1]
                && q.rect[1] + q.rect[3] <= cta.rect[1] + cta.rect[3]
            {
                inside_glyphs += 1;
                assert!(q.rect[0] >= cta.rect[0] + 8.0);
                assert!(q.rect[0] + q.rect[2] <= cta.rect[0] + cta.rect[2] - 8.0);
            }
        }
        assert!(inside_glyphs >= 20, "expected CTA button glyphs");
    }

    #[test]
    fn fmt_fixed_bytes_formats_floats_and_integers_accurately() {
        let fmt = |v: f32, d: u8, w: usize, plus: bool, zpad: bool| {
            let mut b = StrBuf::new();
            fmt_fixed_bytes(&mut b, v, d, w, plus, zpad);
            core::str::from_utf8(b.as_bytes()).unwrap().to_string()
        };
        assert_eq!(fmt(451.4, 1, 5, false, false), "451.4");
        assert_eq!(fmt(2.202, 2, 5, false, false), " 2.20");
        assert_eq!(fmt(0.05, 2, 4, false, false), "0.05");
        assert_eq!(fmt(128.0, 0, 5, false, false), "  128");
        assert_eq!(fmt(-42.4, 0, 0, false, false), "-42");
        assert_eq!(fmt(f32::NAN, 1, 4, false, false), " 0.0");
        assert_eq!(fmt(45.0, 0, 3, false, true), "045");
        assert_eq!(fmt(142.0, 0, 0, true, false), "+142");
        assert_eq!(fmt(-265.0, 0, 0, true, false), "-265");
        assert_eq!(fmt(0.0, 0, 0, true, false), "0");
    }
}
