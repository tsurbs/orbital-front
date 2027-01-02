//! GPU-instanced 2D Dynamic Tactical HUD layout generator (PRD 007).
//!
//! Emits a flat list of `HudQuad` instances rendered in a single Metal instanced
//! draw call over the tonemapped scene. All layout coordinates operate in a clean
//! 720p logical coordinate space scaled uniformly by `s = clamp(height / 720, 0.75, 2.5)`
//! with zero per-frame heap allocations.

use crate::controls::{DEADZONE_MAX, DEADZONE_MIN, GameAction, SENS_MAX, SENS_MIN};
use crate::math::{PI, TAU, Vec3, clamp, lerp, saturate, smoothstep};
use crate::render::font::{GLYPH_ADVANCE, GLYPH_H, GLYPH_W, glyph_uv};
use crate::terrain_math::{
    BiomeId, BuildingDensity, IndoorLayoutKind, MapArchetype, MapSize, WeatherKind,
};
use crate::types::{
    ActiveCaptureHud, AlertSeverity, AltitudeRegime, AwardTier, Faction, GamePhase, HudState,
    InfantryClass, ORBITAL_SPAWN_ID, OffscreenMarkerKind, RadarBlipKind, SubsystemKind,
    TargetInfoHud, WeaponVariant, menu_layout, respawn_layout,
};

pub const HUD_MODE_RECT: f32 = 0.0;
pub const HUD_MODE_GLYPH: f32 = 1.0;
pub const HUD_MODE_CIRCLE: f32 = 2.0;
pub const HUD_MODE_DIAMOND: f32 = 3.0;
pub const HUD_MODE_LINE: f32 = 4.0;

const ALIGN_LEFT: u8 = 0;
const ALIGN_CENTER: u8 = 1;
const ALIGN_RIGHT: u8 = 2;

// Packed text (scale * 8) << 2 | align; avoids float scale loads at callsites.
const S10: u8 = 8 << 2; // 1.000
const S11: u8 = 9 << 2; // 1.125
const S12: u8 = 10 << 2; // 1.250
const S13: u8 = 11 << 2; // 1.375
const S15: u8 = 12 << 2; // 1.500
const S17: u8 = 14 << 2; // 1.750
const S18: u8 = 15 << 2; // 1.875
const S20: u8 = 16 << 2; // 2.000
const S45: u8 = 36 << 2; // 4.500
const S52: u8 = 42 << 2; // 5.250

const BOX_RECT: u8 = 0;
const BOX_CHIP: u8 = 1;
const BOX_PANEL: u8 = 2;
const BOX_BRACKETS: u8 = 3;

// Compact static-shape bytecode flags & opcodes for anchored HUD primitives.
const OP_RECT: u8 = 0;
const OP_PANEL: u8 = 1;
const OP_LINE: u8 = 2;
const OP_CIRC: u8 = 3;
const F_VH: u8 = 0x20;
const F_VW: u8 = 0x40;
const F_BOT: u8 = 0x80;

const CP_LABELS: [&str; 9] = ["A", "B", "C", "D", "E", "F", "G", "H", "I"];
const FLOOR_STYLES: [(u32, u32, u8); 5] = [
    (0x091A_3098, CYAN_ACCENT, 92),    // Corridor / default
    (0x1644_6ED0, CYAN_ACCENT, 210),   // Central Reactor Atrium
    (0x1232_5AC4, VANGUARD_BLUE, 185), // Launch Hangar Bays
    (0x102C_4EB8, CYAN_ACCENT, 165),   // Wing Command Rooms
    (0x0C22_3CA8, CYAN_ACCENT, 125),   // Auxiliary Chambers
];
const CARDINALS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
const ALT_BANDS: [(f32, f32, u32, &str); 5] = [
    (160.0, 0.14, 0x47E0_8FF5, "GND"),
    (900.0, 0.36, 0x52C7_FFF5, "ATMO"),
    (1700.0, 0.56, 0xFFD6_70F5, "CLD"),
    (3000.0, 0.78, 0xFF80_33FA, "ENT"),
    (4200.0, 1.00, 0xA38F_FFFA, "ORB"),
];
const REGIME_ACCENT: [u32; 5] = [
    0x3DD6_FFF5,
    0x52C7_FFF5,
    0xFFD1_61F5,
    0xFF85_33FA,
    0x999E_FFFA,
];

/// 64-byte GPU instance matching `HudQuad` in `shaders.rs`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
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

// 1-instruction ARM64 palette indices (`1..=15`); values `>= 16` are literal `0xRRGGBBAA`.
const GLASS_BG: u32 = 1;
const GLASS_DARK: u32 = 2;
const GLASS_BORDER: u32 = 3;
const TEXT_WHITE: u32 = 4;
const TEXT_MUTED: u32 = 5;
const CYAN_ACCENT: u32 = 6;
const AMBER_ACCENT: u32 = 7;
const RED_ACCENT: u32 = 8;
const GREEN_ACCENT: u32 = 9;
const VANGUARD_BLUE: u32 = 10;
const DOMINION_RED: u32 = 11;
const VANGUARD_LABEL: u32 = 12;
const DOMINION_LABEL: u32 = 13;
const DARK_PILL: u32 = 14;
const TRACK_BG: u32 = 15;
const HOSTILE_RED: u32 = 0xFF38_38FA; // [1.0, 0.22, 0.22, 0.98]
const ALLY_TEAL: u32 = 0x3DF5_ADF5; // [0.24, 0.96, 0.68, 0.96]
const ALLY_CHEVRON: u32 = 0x42D8_FFB8; // subtle cyan-blue upward chevron (~0.72 alpha)

const PALETTE: [u32; 16] = [
    0x0000_0000,
    0x050D_1AB3, // GLASS_BG
    0x0409_13D6, // GLASS_DARK
    0x57B3_F570, // GLASS_BORDER
    0xF2FA_FFFA, // TEXT_WHITE
    0xADCA_E6E0, // TEXT_MUTED
    0x3DD6_FFF5, // CYAN_ACCENT
    0xFFC2_3DFA, // AMBER_ACCENT
    0xFF47_47FA, // RED_ACCENT
    0x3DEB_8FF5, // GREEN_ACCENT
    0x38A3_FFF5, // VANGUARD_BLUE
    0xFF42_42F5, // DOMINION_RED
    0x94DB_FFFF, // VANGUARD_LABEL
    0xFF94_8FFF, // DOMINION_LABEL
    0x050A_14CC, // DARK_PILL
    0x0812_2199, // TRACK_BG
];

#[derive(Clone, Copy)]
struct Op(u8, u8, u8, u8, i16, i16, i16, i16);

const fn qpx(v: f32) -> i16 {
    (v * 4.0) as i16
}

#[allow(clippy::too_many_arguments)]
const fn op_rect(flags: u8, x: f32, y: f32, w: f32, h: f32, col: u32, a: u8, r: f32) -> Op {
    Op(
        OP_RECT | flags,
        col as u8,
        qpx(r) as u8,
        a,
        qpx(x),
        qpx(y),
        qpx(w),
        qpx(h),
    )
}

#[allow(clippy::too_many_arguments)]
const fn op_panel(x: f32, y: f32, w: f32, h: f32, bg: u32, bd: u32, a: u8, style: u8) -> Op {
    Op(
        OP_PANEL,
        bd as u8,
        ((bg as u8) << 2) | style,
        a,
        qpx(x),
        qpx(y),
        qpx(w),
        qpx(h),
    )
}

const fn op_line(x0: f32, y0: f32, x1: f32, y1: f32, th: f32, col: u32, a: u8) -> Op {
    Op(
        OP_LINE,
        col as u8,
        qpx(th) as u8,
        a,
        qpx(x0),
        qpx(y0),
        qpx(x1),
        qpx(y1),
    )
}

const fn op_circ(x: f32, y: f32, r: f32, col: u32, a: u8, inner_pct: u8) -> Op {
    Op(OP_CIRC, col as u8, inner_pct, a, qpx(x), qpx(y), qpx(r), 0)
}

const fn tb_meta(style: u8, align: u8, scale8: u8) -> u8 {
    style | (align << 2) | ((scale8 - 8) << 4)
}

const STR_BUF_CAP: usize = 128;

/// Zero-allocation fixed ASCII scratch buffer (no `Drop` glue, no unwind tables).
struct StrBuf {
    data: [u8; STR_BUF_CAP],
    len: usize,
}

impl StrBuf {
    const fn new() -> Self {
        Self {
            data: [0; STR_BUF_CAP],
            len: 0,
        }
    }

    fn push(&mut self, b: u8) {
        if self.len < STR_BUF_CAP {
            self.data[self.len] = b;
            self.len += 1;
        }
    }

    fn push_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.push(b);
        }
    }

    #[inline]
    fn as_bytes(&self) -> &[u8] {
        &self.data[..self.len.min(STR_BUF_CAP)]
    }
}

#[inline]
const fn resolve_col(c: u32) -> u32 {
    if c < 16 { PALETTE[c as usize] } else { c }
}

#[inline(never)]
fn ca(c: u32, alpha: u8) -> u32 {
    (resolve_col(c) & 0xFFFF_FF00) | (alpha as u32)
}

#[inline(never)]
fn scale_alpha(c: u32, factor: f32) -> u32 {
    let r = resolve_col(c);
    let a = (((r & 0xFF) as f32) * saturate(factor)).round() as u8;
    (r & 0xFFFF_FF00) | (a as u32)
}

#[inline]
fn marksman_scope_alpha(hud: &HudState) -> f32 {
    if hud.game_phase == GamePhase::Playing
        && !hud.in_ship
        && !hud.in_tank
        && !hud.map_expanded
        && hud.player_class == InfantryClass::Marksman
        && hud.ads_factor > 0.30
    {
        smoothstep(0.30, 0.80, hud.ads_factor)
    } else {
        0.0
    }
}

#[inline(never)]
fn dim_a(c: u32, alpha: u8, full: bool) -> u32 {
    ca(c, if full { alpha } else { alpha - (alpha >> 2) })
}

#[inline(never)]
fn unpack_rgba(c: u32) -> [f32; 4] {
    const INV: f32 = 1.0 / 255.0;
    let c = resolve_col(c);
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

#[inline]
fn is_friendly(hud: &HudState, faction: Faction) -> bool {
    faction == hud.player_faction
}

#[inline]
fn is_enemy(hud: &HudState, faction: Faction) -> bool {
    faction != Faction::Neutral && faction != hud.player_faction
}

fn regime_idx(regime: AltitudeRegime) -> usize {
    match regime {
        AltitudeRegime::Ground => 0,
        AltitudeRegime::LowAtmosphere => 1,
        AltitudeRegime::CloudDeck => 2,
        AltitudeRegime::UpperAtmosphere => 3,
        AltitudeRegime::LowOrbit => 4,
    }
}

#[inline(never)]
fn rate_col(v: f32) -> u32 {
    if v > 10.0 {
        GREEN_ACCENT
    } else if v < -40.0 {
        RED_ACCENT
    } else if v < -10.0 {
        AMBER_ACCENT
    } else {
        TEXT_MUTED
    }
}

/// Piecewise altitude-to-ribbon mapping `[0..=4200m]` -> `[0.0..=1.0]` so all 5 regimes read clearly.
fn altitude_to_ribbon_t(alt_m: f32) -> f32 {
    let a = clamp(alt_m, 0.0, 4200.0);
    let (mut m0, mut t0) = (0.0f32, 0.0f32);
    for &(m1, t1, _, _) in &ALT_BANDS {
        if a <= m1 {
            return lerp(t0, t1, (a - m0) / (m1 - m0));
        }
        m0 = m1;
        t0 = t1;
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
    const SCALES: [u32; 3] = [1, 10, 100];
    let dec = decimals.min(2) as usize;
    let clean = if val.is_finite() { val } else { 0.0 };
    let orig = (clean.abs() * (SCALES[dec] as f32)).round() as u32;
    let mut n = orig;
    let mut tmp = [b' '; 32];
    let mut i = 32usize;
    let mut digits = 0usize;
    loop {
        i -= 1;
        tmp[i & 31] = b'0' + (n % 10) as u8;
        n /= 10;
        digits += 1;
        if dec > 0 && digits == dec {
            i -= 1;
            tmp[i & 31] = b'.';
        }
        if (n == 0 && digits > dec) || i <= 4 {
            break;
        }
    }
    let start = 32 - min_width.min(20);
    if zero_pad {
        while i > start {
            i -= 1;
            tmp[i & 31] = b'0';
        }
    }
    if orig > 0 && (clean < 0.0 || force_plus) {
        i -= 1;
        tmp[i & 31] = if clean < 0.0 { b'-' } else { b'+' };
    }
    if !zero_pad && i > start {
        i = start;
    }
    out.push_bytes(&tmp[i.min(32)..]);
}

#[inline(never)]
fn snap_text_scale(scale: f32) -> f32 {
    if scale < 2.25 {
        scale.round().max(1.0)
    } else {
        (scale * 2.0).round() * 0.5
    }
}

/// Logical 720p HUD builder; emits unscaled shape quads and scales them in a single pass at the end.
struct HudBuilder<'a> {
    out: &'a mut Vec<HudQuad>,
    buf: StrBuf,
    s: f32,
    vw: f32,
    vh: f32,
    pulse: f32,
    fast_pulse: f32,
}

impl<'a> HudBuilder<'a> {
    fn new(out: &'a mut Vec<HudQuad>, width: f32, height: f32, time: f32) -> Self {
        let s = clamp(height / 720.0, 0.75, 2.5);
        Self {
            out,
            buf: StrBuf::new(),
            s,
            vw: width / s,
            vh: height / s,
            pulse: 0.5 + 0.5 * (time * 6.5).sin(),
            fast_pulse: 0.5 + 0.5 * (time * 15.0).sin(),
        }
    }

    #[inline(never)]
    fn on_screen(&self, x: f32, y: f32, mx: f32, my: f32) -> Option<(f32, f32)> {
        if x >= mx && x <= 1.0 - mx && y >= my && y <= 1.0 - my {
            Some((x * self.vw, y * self.vh))
        } else {
            None
        }
    }

    #[inline(never)]
    fn pulse_col(&self, col: u32, fast: bool) -> u32 {
        ca(
            col,
            (178.0 + 76.0 * if fast { self.fast_pulse } else { self.pulse }) as u8,
        )
    }

    #[inline(never)]
    fn boost_col(&self, hud: &HudState) -> u32 {
        if hud.is_boosting {
            self.pulse_col(AMBER_ACCENT, true)
        } else {
            ca(AMBER_ACCENT, 224)
        }
    }

    #[inline(never)]
    fn heat_col(&self, hud: &HudState) -> u32 {
        if hud.weapon_overheated {
            self.pulse_col(RED_ACCENT, true)
        } else if hud.weapon_heat > 0.70 {
            0xFF70_2EFF
        } else {
            AMBER_ACCENT
        }
    }

    #[inline(never)]
    fn hp_col(&self, hp_frac: f32) -> u32 {
        if hp_frac > 0.60 {
            GREEN_ACCENT
        } else if hp_frac > 0.30 {
            AMBER_ACCENT
        } else {
            self.pulse_col(HOSTILE_RED, true)
        }
    }

    #[inline(never)]
    fn measure_n(&self, len: usize, scale: f32) -> f32 {
        if len == 0 {
            0.0
        } else {
            ((len as f32) * GLYPH_ADVANCE - 1.0) * snap_text_scale(scale * self.s) / self.s
        }
    }

    #[inline(never)]
    fn push_quad(&mut self, rect: [f32; 4], col: u32, params: [f32; 4]) {
        if (col & 0xFF) != 0 {
            self.out.push(HudQuad {
                rect,
                uv_rect: [0.0; 4],
                color: unpack_rgba(col),
                params,
            });
        }
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn rbox(&mut self, x: f32, y: f32, w: f32, h: f32, col: u32, radius: f32, th: f32) {
        self.push_quad([x, y, w, h], col, [HUD_MODE_RECT, radius, th, 0.0]);
    }

    #[inline(never)]
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, col: u32, radius: f32) {
        self.rbox(x, y, w, h, col, radius, 0.0);
    }

    /// Unified styled box primitive: `BOX_RECT`, `BOX_CHIP`, `BOX_PANEL`, or `BOX_BRACKETS`.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn box_ui(&mut self, x: f32, y: f32, w: f32, h: f32, bg: u32, bd: u32, style: u8) {
        if style != BOX_BRACKETS {
            self.rbox(x, y, w, h, bg, 2.5, 0.0);
        }
        let a = (resolve_col(bd) & 0xFF) as u8;
        if style == BOX_CHIP || style == BOX_PANEL {
            self.rbox(
                x,
                y,
                w,
                h,
                if style == BOX_CHIP {
                    bd
                } else {
                    ca(bd, a >> 2)
                },
                2.5,
                1.0,
            );
        }
        if style >= BOX_PANEL {
            let (arm, th, bcol) = if style == BOX_PANEL {
                (8.0, 1.5, ca(bd, a - (a >> 3)))
            } else {
                (6.5, 2.0, bd)
            };
            for i in 0..4u32 {
                let (cx, dx) = if (i & 1) == 0 {
                    (x, arm)
                } else {
                    (x + w, -arm)
                };
                let (cy, dy) = if (i & 2) == 0 {
                    (y, arm)
                } else {
                    (y + h, -arm)
                };
                self.line(cx, cy, cx + dx, cy, th, bcol);
                self.line(cx, cy, cx, cy + dy, th, bcol);
            }
        }
    }

    /// Executes a compact anchored sequence of static shapes (rect, panel, line, circle).
    #[inline(never)]
    fn run_ops(&mut self, ox: f32, oy: f32, dyn_col: u32, ops: &[Op]) {
        for &Op(op, cid, p1, a, qa, qb, qc, qd) in ops {
            let base = if cid == 0 { dyn_col } else { cid as u32 };
            let col = if a == 0 { base } else { ca(base, a) };
            let (mut x, mut y, mut w, mut h) = (
                ox + qa as f32 * 0.25,
                oy + qb as f32 * 0.25,
                qc as f32 * 0.25,
                qd as f32 * 0.25,
            );
            if (op & F_BOT) != 0 {
                y += self.vh;
            }
            if (op & F_VW) != 0 {
                x = 0.0;
                w = self.vw;
            }
            if (op & F_VH) != 0 {
                y = 0.0;
                h = self.vh;
            }
            match op & 3 {
                OP_RECT => self.rect(x, y, w, h, col, p1 as f32 * 0.25),
                OP_PANEL => self.box_ui(x, y, w, h, (p1 >> 2) as u32, col, p1 & 3),
                OP_LINE => self.line(x, y, ox + w, oy + h, p1 as f32 * 0.25, col),
                _ => self.circle(x, y, w, col, p1 as f32 * 0.01),
            }
        }
    }

    /// Emits a circle/arc (`r > 0`) or diamond (`r < 0`, magnitude `|r|`).
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn circ(&mut self, cx: f32, cy: f32, r: f32, col: u32, inner: f32, start: f32, sweep: f32) {
        if !(0.0..=0.002).contains(&sweep) {
            let (mode, rad) = if r < 0.0 {
                (HUD_MODE_DIAMOND, -r)
            } else {
                (HUD_MODE_CIRCLE, r)
            };
            self.push_quad(
                [cx - rad, cy - rad, rad * 2.0, rad * 2.0],
                col,
                [mode, inner, saturate(sweep), start],
            );
        }
    }

    #[inline(never)]
    fn circle(&mut self, cx: f32, cy: f32, r: f32, col: u32, inner: f32) {
        self.circ(cx, cy, r, col, inner, 0.0, -1.0);
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn arc_at(&mut self, cx: f32, cy: f32, r: f32, col: u32, inner: f32, start: f32, sweep: f32) {
        self.circ(cx, cy, r, col, inner, start, sweep);
    }

    /// Curved reticle-flanking gauge centered at 9 o'clock (`!right`) or 3 o'clock (`right`).
    /// `alpha == 0` uses full `TRACK_BG` + `fill`; `> 0` scales both for dimmed/secondary arcs.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn flank_arc(&mut self, r: f32, inner: f32, right: bool, frac: f32, fill: u32, alpha: u8) {
        let (cx, cy) = (self.vw * 0.5, self.vh * 0.5);
        let span = if r > 55.0 { 0.25 } else { 70.0 / 360.0 };
        let start = if right { PI * 0.5 } else { PI * 1.5 } - span * PI;
        let (bg, fg) = if alpha == 0 {
            (TRACK_BG, fill)
        } else {
            (ca(TRACK_BG, alpha >> 1), ca(fill, alpha))
        };
        self.arc_at(cx, cy, r, bg, inner, start, span);
        let sw = span * saturate(frac);
        self.arc_at(
            cx,
            cy,
            r,
            fg,
            inner,
            if right {
                start + (span - sw) * TAU
            } else {
                start
            },
            sw,
        );
    }

    #[inline(never)]
    fn low_hp_badge(&mut self, ax: f32, y: f32, hp: f32, hp_frac: f32) {
        if hp_frac < 0.35 {
            let crit = hp_frac <= 0.30;
            let bd = self.pulse_col(if crit { HOSTILE_RED } else { AMBER_ACCENT }, true);
            let bg = if crit { 0x3D08_0AD6 } else { 0x331C_05CC };
            let tc = if crit { 0xFFDB_D6FA } else { 0xFFEB_B3FA };
            self.fmt_buf("HP ~00", &[hp.max(0.0)], "");
            self.text_box(
                ax,
                y,
                17.0,
                12.0,
                bg,
                bd,
                tc,
                tb_meta(BOX_CHIP, ALIGN_RIGHT, 10),
            );
        }
    }

    #[inline(never)]
    fn diamond(&mut self, cx: f32, cy: f32, r: f32, col: u32, inner: f32, backed: bool) {
        if backed {
            self.circle(cx, cy, -(r + 1.25), DARK_PILL, 0.0);
        }
        self.circle(cx, cy, -r, col, inner);
    }

    #[inline(never)]
    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, th: f32, col: u32) {
        self.push_quad([x0, y0, x1, y1], col, [HUD_MODE_LINE, th * 0.5, 0.0, 0.0]);
    }

    /// Draws segment `o + u * r0 .. o + u * r1` clipped cleanly to the center avionics aperture.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn clipped_seg(&mut self, ox: f32, oy: f32, ux: f32, uy: f32, r0: f32, r1: f32, col: u32) {
        let (x0, y0, x1, y1) = (ox + ux * r0, oy + uy * r0, ox + ux * r1, oy + uy * r1);
        let (cx, cy) = (self.vw * 0.5, self.vh * 0.5);
        let (ax, ay, dx, dy) = (x0 - cx, y0 - cy, x1 - x0, y1 - y0);
        let a = dx * dx + dy * dy;
        if a < 1e-4 {
            return;
        }
        let hb = ax * dx + ay * dy;
        let disc = hb * hb - a * (ax * ax + ay * ay - 8464.0);
        if disc <= 0.0 {
            return;
        }
        let sq = disc.sqrt();
        let (t0, t1) = (
            clamp((-hb - sq) / a, 0.0, 1.0),
            clamp((-hb + sq) / a, 0.0, 1.0),
        );
        if t1 - t0 >= 0.02 {
            self.line(
                x0 + dx * t0,
                y0 + dy * t0,
                x0 + dx * t1,
                y0 + dy * t1,
                if r1 > 50.0 { 1.5 } else { 1.25 },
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

    /// Unified ASCII glyph emitter using `s` when `Some` or `self.buf` when `None`.
    #[inline(never)]
    fn emit_text(&mut self, x: f32, y: f32, col: u32, s: Option<&str>, sa: u8) {
        let bytes = match s {
            Some(st) => st.as_bytes(),
            None => self.buf.as_bytes(),
        };
        if (col & 0xFF) == 0 || bytes.is_empty() {
            return;
        }
        let color = unpack_rgba(col);
        let snapped = snap_text_scale(((sa >> 2) as f32) * 0.125 * self.s);
        let w = ((bytes.len() as f32) * GLYPH_ADVANCE - 1.0) * snapped;
        let mut cursor = (x * self.s - w * ((sa & 3) as f32) * 0.5).round();
        let (gw, gh, adv, py) = (
            GLYPH_W * snapped,
            GLYPH_H * snapped,
            GLYPH_ADVANCE * snapped,
            (y * self.s).round(),
        );
        for &b in bytes {
            if b != b' ' {
                self.out.push(HudQuad {
                    rect: [cursor, py, gw, gh],
                    uv_rect: glyph_uv(b as char),
                    color,
                    params: [HUD_MODE_GLYPH, 0.85, 0.0, 0.0],
                });
            }
            cursor += adv;
        }
    }

    #[inline]
    fn txt(&mut self, x: f32, y: f32, col: u32, s: &str, sa: u8) {
        self.emit_text(x, y, col, Some(s), sa);
    }

    #[inline(never)]
    fn t1(&mut self, x: f32, y: f32, col: u32, s: &str) {
        self.emit_text(x, y, col, Some(s), S10);
    }

    #[inline(never)]
    fn tc1(&mut self, cx: f32, y: f32, col: u32, s: &str) {
        self.emit_text(cx, y, col, Some(s), S10 | ALIGN_CENTER);
    }

    #[inline(never)]
    fn flush(&mut self, x: f32, y: f32, col: u32, sa: u8) {
        self.emit_text(x, y, col, None, sa);
    }

    /// Formats a compact ASCII template into `self.buf` without pulling in `flt2dec`:
    /// - `~+` signed int (`+142`, `-265`), `~z` 3-digit zero-padded int (`045`),
    /// - `~s` `extra` string, `~<w><d>` fixed-point float with width `w` and decimals `d`.
    #[inline(never)]
    fn fmt_buf(&mut self, pat: &str, nums: &[f32], extra: &str) {
        self.buf.len = 0;
        let bytes = pat.as_bytes();
        let (mut i, mut ni) = (0usize, 0usize);
        while i < bytes.len() {
            if bytes[i] == b'~' && i + 1 < bytes.len() {
                let c = bytes[i + 1];
                if c == b's' {
                    self.buf.push_bytes(extra.as_bytes());
                    i += 2;
                    continue;
                }
                let v = if ni < nums.len() { nums[ni] } else { 0.0 };
                let (d, w, plus, zpad) = if c == b'+' || c == b'z' {
                    i += 2;
                    (0, if c == b'z' { 3 } else { 0 }, c == b'+', c == b'z')
                } else if i + 2 < bytes.len() {
                    let w = bytes[i + 1].saturating_sub(b'0') as usize;
                    let d = bytes[i + 2].saturating_sub(b'0');
                    i += 3;
                    (d, w, false, false)
                } else {
                    i += 1;
                    continue;
                };
                fmt_fixed_bytes(&mut self.buf, v, d, w, plus, zpad);
                ni += 1;
            } else {
                self.buf.push(bytes[i]);
                i += 1;
            }
        }
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn fmt_txt(&mut self, x: f32, y: f32, col: u32, sa: u8, pat: &str, nums: &[f32], extra: &str) {
        self.fmt_buf(pat, nums, extra);
        self.flush(x, y, col, sa);
    }

    #[inline(never)]
    fn num1(&mut self, x: f32, y: f32, col: u32, sa: u8, pat: &str, val: f32) {
        self.fmt_txt(x, y, col, sa, pat, &[val], "");
    }

    /// Draws an auto-sized pill/chip/panel around `self.buf`; `meta = tb_meta(style, align, scale8)`.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn text_box(
        &mut self,
        ax: f32,
        y: f32,
        h: f32,
        pad: f32,
        bg: u32,
        bd: u32,
        col: u32,
        meta: u8,
    ) -> f32 {
        let scale8 = (meta >> 4) + 8;
        let cs = snap_text_scale(((scale8 as f32) * 0.125) * self.s) / self.s;
        let tw = if self.buf.len == 0 {
            0.0
        } else {
            ((self.buf.len as f32) * GLYPH_ADVANCE - 1.0) * cs
        };
        let w = tw + pad;
        let x = ax - w * (((meta >> 2) & 3) as f32) * 0.5;
        self.box_ui(x, y, w, h, bg, bd, meta & 3);
        self.flush(
            x + w * 0.5,
            y + (h - GLYPH_H * cs) * 0.5,
            col,
            (scale8 << 2) | ALIGN_CENTER,
        );
        w
    }

    /// Draws a centered distance/tag pill (`dist >= 0` formats `"~00M"`, `< 0` uses `self.buf`).
    #[inline(never)]
    fn pill(&mut self, cx: f32, y: f32, col: u32, dist: f32) {
        if dist >= 0.0 {
            self.fmt_buf("~00M", &[dist], "");
        }
        self.text_box(
            cx,
            y,
            11.5,
            8.0,
            DARK_PILL,
            0,
            col,
            tb_meta(BOX_RECT, ALIGN_CENTER, 8),
        );
    }

    #[inline(never)]
    fn set_str(&mut self, s: &str) {
        self.buf.len = 0;
        self.buf.push_bytes(s.as_bytes());
    }

    #[inline(never)]
    fn draw_centered_rows(&mut self, base_y: f32, rows: &[(f32, u8, u32, &str)]) {
        let cx = self.vw * 0.5;
        for &(dy, sa, col, s) in rows {
            self.txt(
                cx,
                if dy < 0.0 { self.vh + dy } else { base_y + dy },
                col,
                s,
                sa | ALIGN_CENTER,
            );
        }
    }

    #[inline(never)]
    fn feed_card(&mut self, x: f32, y: f32, sa: u8, fade: f32, fcol: u32, right: bool) {
        let pw = (self.measure_n(self.buf.len, ((sa >> 2) as f32) * 0.125) + 18.0).min(330.0);
        let bx = if right { x - pw } else { x };
        let a = (saturate(fade) * 242.0) as u8;
        self.rect(bx, y, pw, 18.0, ca(DARK_PILL, a - (a >> 2)), 2.5);
        self.rect(
            if right { bx + pw - 3.0 } else { bx },
            y,
            3.0,
            18.0,
            ca(fcol, a),
            1.0,
        );
        self.flush(bx + 7.5, y + 5.0, ca(TEXT_WHITE, a), sa);
    }

    /// Draws a progress bar; `flags = (rtl as u8) | (segs << 1)`.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn bar(&mut self, x: f32, y: f32, w: f32, h: f32, frac: f32, fill: u32, flags: u8) {
        let rtl = (flags & 1) != 0;
        let segs = (flags >> 1) as u32;
        self.rect(x, y, w, h, TRACK_BG, 1.5);
        let fw = w * saturate(frac);
        if fw > 0.5 {
            self.rect(if rtl { x + (w - fw) } else { x }, y, fw, h, fill, 1.5);
        }
        if segs > 1 {
            let step = w / (segs as f32);
            for i in 1..segs {
                self.rect(x + step * (i as f32) - 0.5, y, 1.25, h, GLASS_DARK, 0.0);
            }
        }
    }
}

#[inline(never)]
fn gp_str<'a>(hud: &HudState, gp: &'a str, kb: &'a str) -> &'a str {
    if hud.using_gamepad { gp } else { kb }
}

/// 3-way input-mode prompt selector: clean mobile touch vs controller glyphs vs desktop KBM (PRD 064).
#[inline(never)]
fn mode_str<'a>(hud: &HudState, touch: &'a str, gp: &'a str, kbm: &'a str) -> &'a str {
    if hud.is_touch_only() {
        touch
    } else if hud.using_gamepad {
        gp
    } else {
        kbm
    }
}

/// Copies a combat alert string into `buf`, stripping desktop keyboard shortcut brackets
/// (`[E]`, `[5]`, `[6]`, `[F3]`, `[ESC]`, `[R]`, `[C]`, `[V]`) when in mobile touch-only mode.
#[inline(never)]
fn push_touch_clean_alert(buf: &mut StrBuf, text: &str) {
    buf.len = 0;
    if text == "HANGAR APPROACH - [E] LAND" {
        buf.push_bytes(b"HANGAR APPROACH - TAP LAND");
        return;
    }
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'['
            && let Some(rel_end) = bytes[i + 1..].iter().position(|&c| c == b']')
        {
            let tag = &bytes[i + 1..i + 1 + rel_end];
            let is_key_hint = matches!(
                tag,
                b"E" | b"Q"
                    | b"R"
                    | b"C"
                    | b"V"
                    | b"X"
                    | b"M"
                    | b"F"
                    | b"K"
                    | b"P"
                    | b"H"
                    | b"F3"
                    | b"ESC"
                    | b"1"
                    | b"2"
                    | b"3"
                    | b"4"
                    | b"5"
                    | b"6"
            );
            if is_key_hint {
                // Trim a single preceding space if this bracketed key hint sits at the end
                if i + 2 + rel_end >= bytes.len() && buf.len > 0 && buf.data[buf.len - 1] == b' ' {
                    buf.len -= 1;
                }
                i += rel_end + 2;
                if i < bytes.len()
                    && bytes[i] == b' '
                    && (buf.len == 0 || buf.data[buf.len - 1] == b' ')
                {
                    i += 1;
                }
                continue;
            }
        }
        buf.push(bytes[i]);
        i += 1;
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

    let accent = REGIME_ACCENT[regime_idx(hud.regime)];
    let mut b = HudBuilder::new(out, width, height, time);
    let s = b.s;

    let scope_alpha = marksman_scope_alpha(hud);
    if !matches!(hud.game_phase, GamePhase::Title | GamePhase::Lobby) && scope_alpha <= 0.001 {
        draw_top_conquest_bar(&mut b, hud, accent);
    }
    match hud.game_phase {
        GamePhase::Title => {
            if hud.controls_open {
                draw_controls_overlay(&mut b, hud);
            } else {
                draw_title_overlay(&mut b, hud);
            }
        }
        GamePhase::Lobby => draw_lobby_overlay(&mut b, hud),
        GamePhase::Playing => {
            draw_world_markers(&mut b, hud, camera_eye);
            draw_mp_nametags(&mut b, hud);
            if scope_alpha > 0.001 {
                draw_marksman_scope_overlay(&mut b, hud, accent, scope_alpha);
                draw_top_conquest_bar(&mut b, hud, accent);
            }
            draw_compass_tape(&mut b, hud, camera_eye, accent);
            draw_altitude_ribbon(&mut b, hud, accent);
            if !hud.map_expanded {
                draw_center_avionics(&mut b, hud, accent);
                let top_safe_y = draw_active_capture_and_alerts(&mut b, hud);
                draw_offscreen_markers(&mut b, hud, top_safe_y);
            }
            draw_score_popups(&mut b, hud);
            draw_radar_and_pad_cue(&mut b, hud, time, accent);
            draw_status_cluster(&mut b, hud, accent);
            draw_kill_feed(&mut b, hud);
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
                draw_mp_online_badge(&mut b, hud);
            }
            if hud.map_expanded {
                draw_expanded_map(&mut b, hud, accent);
            }
        }
        GamePhase::Paused => {
            if hud.controls_open {
                draw_controls_overlay(&mut b, hud);
            } else {
                draw_pause_overlay(&mut b, hud);
            }
        }
        GamePhase::Respawn => draw_respawn_overlay(&mut b, hud),
        GamePhase::Victory | GamePhase::Defeat => draw_endgame_overlay(&mut b, hud),
    }

    if hud.show_telemetry {
        draw_telemetry_card(&mut b, hud);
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

/// Top-center 360-degree scrolling dynamic compass tape with 15-deg ticks, cardinals, and CP pips.
fn draw_compass_tape(b: &mut HudBuilder<'_>, hud: &HudState, camera_eye: Vec3, accent: u32) {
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
fn draw_top_conquest_bar(b: &mut HudBuilder<'_>, hud: &HudState, accent: u32) {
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

    let cx = b.vw * 0.5;
    b.run_ops(cx, 0.0, accent, &OPS);

    let max_t = hud.max_tickets.max(1) as f32;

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
fn draw_altitude_ribbon(b: &mut HudBuilder<'_>, hud: &HudState, accent: u32) {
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

fn draw_world_markers(b: &mut HudBuilder<'_>, hud: &HudState, camera_eye: Vec3) {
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
    let lock_px = if manual_lock_active {
        hud.target_screen_pos.map(|tp| (tp.x * vw, tp.y * vh))
    } else {
        None
    };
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
                b.rect(
                    px - bw * 0.5 - 1.0,
                    by - 1.0,
                    bw + 2.0,
                    bh + 2.0,
                    DARK_PILL,
                    1.0,
                );
                b.bar(px - bw * 0.5, by, bw, bh, m.health_frac, HOSTILE_RED, 0);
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
    for side in 0..2u8 {
        let ship = if side == 0 {
            &hud.dominion_cruiser
        } else {
            &hud.vanguard_cruiser
        };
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
                b.pill(
                    px,
                    if cy0 < py { cy0 - 12.5 } else { cy0 + 13.5 },
                    TEXT_WHITE,
                    dist,
                );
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
                    b.pill(
                        px,
                        if cy0 < py { cy0 - 12.5 } else { cy0 + 13.5 },
                        TEXT_WHITE,
                        dist,
                    );
                }
            }
        }
    }
}

/// Center combat avionics: Starfighter horizon/pitch-ladder/prograde/arcs OR Infantry crosshair,
/// directional damage arcs, hit markers, lock-on box/lead-pip, target telemetry card, interact prompt.
fn draw_center_avionics(b: &mut HudBuilder<'_>, hud: &HudState, accent: u32) {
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

        // Compact reticle lock progression chip (strictly clear of pitch ladder, flank arcs & interact prompt)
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
        if hud.is_touch_only()
            && let Some(rest) = prompt.strip_prefix("[E] ")
        {
            b.buf.len = 0;
            b.buf.push_bytes(b"TAP ");
            b.buf.push_bytes(rest.as_bytes());
        } else if hud.using_gamepad
            && let Some(rest) = prompt.strip_prefix("[E] ")
        {
            b.buf.len = 0;
            b.buf.push_bytes(b"[X] ");
            b.buf.push_bytes(rest.as_bytes());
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

        for k in 0..2u8 {
            let side = if k == 0 { -1.0 } else { 1.0 };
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
            // Tuck pitch degree labels cleanly inside the inner radius of the flanking arcs (r=61).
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

    // Left vitality arcs: outer cyan Shield + bold Hull HP + cleanly tucked inner Boost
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
fn draw_marksman_scope_overlay(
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

    // 1. Single-quad seamless circular matte outer housing mask covering 100% of any viewport
    let outer_r = (cx * cx + cy * cy).sqrt() + 8.0;
    let mask_col = ca(0x0508_0DFF, ab(245.0));
    b.rbox(
        cx - outer_r,
        cy - outer_r,
        outer_r * 2.0,
        outer_r * 2.0,
        mask_col,
        outer_r,
        outer_r - r,
    );

    // 2. Subtle internal optical glass rim shadow (strictly contained inside radius r)
    b.circle(cx, cy, r * 0.98, ca(0x0204_08FF, ab(108.0)), 0.92);

    // 3. Crisp machined bezel ring, illuminated inner optical rim & faint rangefinder ring
    let bezel_r = r + 3.5;
    b.rbox(
        cx - bezel_r,
        cy - bezel_r,
        bezel_r * 2.0,
        bezel_r * 2.0,
        ca(0x1624_36FF, ab(235.0)),
        bezel_r,
        3.5,
    );
    b.rbox(
        cx - r,
        cy - r,
        r * 2.0,
        r * 2.0,
        ca(accent, ab(188.0)),
        r,
        1.5,
    );
    let r_mid = r * 0.48;
    b.rbox(
        cx - r_mid,
        cy - r_mid,
        r_mid * 2.0,
        r_mid * 2.0,
        ca(accent, ab(52.0)),
        r_mid,
        1.0,
    );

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

    // Outer thick stadia posts (left, right, bottom, shorter top)
    for k in 0..2u8 {
        let s = if k == 0 { -1.0 } else { 1.0 };
        b.line(cx + s * r, cy, cx + s * post_in, cy, 4.0, post_bg);
        b.line(cx + s * r, cy, cx + s * post_in, cy, 1.6, post_fg);
        // Razor-thin horizontal inner hairlines
        b.line(cx + s * post_in, cy, cx + s * gap, cy, 1.8, hair_bg);
        b.line(cx + s * post_in, cy, cx + s * gap, cy, 0.9, hair_fg);
    }
    // Bottom vertical post & hairline
    b.line(cx, cy + r, cx, cy + post_in, 4.0, post_bg);
    b.line(cx, cy + r, cx, cy + post_in, 1.6, post_fg);
    b.line(cx, cy + post_in, cx, cy + gap, 1.8, hair_bg);
    b.line(cx, cy + post_in, cx, cy + gap, 0.9, hair_fg);
    // Top vertical post & hairline
    b.line(cx, cy - r, cx, cy - top_in, 4.0, post_bg);
    b.line(cx, cy - r, cx, cy - top_in, 1.6, post_fg);
    b.line(cx, cy - top_in, cx, cy - gap, 1.8, hair_bg);
    b.line(cx, cy - top_in, cx, cy - gap, 0.9, hair_fg);

    // Horizontal windage / lead mil-dot ticks (4 per side)
    for i in 1..=4u32 {
        let dist = r * (0.04 + (i as f32) * 0.056);
        let h = if i.is_multiple_of(2) { 5.5 } else { 3.5 };
        for k in 0..2u8 {
            let x = cx + if k == 0 { -dist } else { dist };
            b.line(x, cy - h, x, cy + h, 1.8, hair_bg);
            b.line(x, cy - h, x, cy + h, 0.95, hair_fg);
        }
    }

    // Vertical BDC elevation drop stadia bars (4 lower progressive ticks + 2 upper mil ticks)
    for i in 1..=4u32 {
        let y = cy + r * (0.04 + (i as f32) * 0.056);
        let hw = 3.5 + (i as f32) * 2.2;
        b.line(cx - hw, y, cx + hw, y, 1.8, hair_bg);
        b.line(cx - hw, y, cx + hw, y, 0.95, hair_fg);
    }
    for i in 1..=2u32 {
        let y = cy - r * (0.09 * (i as f32));
        let hw = 4.0;
        b.line(cx - hw, y, cx + hw, y, 1.8, hair_bg);
        b.line(cx - hw, y, cx + hw, y, 0.95, hair_fg);
    }

    // Illuminated center micro-dot (shifts crimson on hostile aim, teal on friendly aim)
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

    // Left optical block: 3.0X OPTIC + weapon short label
    let wep_short =
        crate::sim::weapons::weapon_spec(InfantryClass::Marksman, hud.weapon_variant).short_name;
    let lw = b.measure_n(wep_short.len().max(10), 1.125) + 14.0;
    let lx0 = cx - 18.0 - lw;
    b.rbox(lx0, y1 - 4.5, lw, 30.5, chip_bg, 2.5, 0.0);
    b.rbox(lx0, y1 - 4.5, lw, 30.5, chip_bd, 2.5, 1.0);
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

    // Right optical block: live laser rangefinder + charge/heat/overcharge status
    let chg = saturate(hud.weapon_charge);
    let show_chg_bar = chg > 0.01 && !hud.weapon_charge_is_spool;
    let rw = 104.0;
    let rx0 = cx + 18.0;
    let rh = if show_chg_bar { 36.5 } else { 30.5 };
    b.rbox(rx0, y1 - 4.5, rw, rh, chip_bg, 2.5, 0.0);
    b.rbox(
        rx0,
        y1 - 4.5,
        rw,
        rh,
        if is_hostile {
            ca(HOSTILE_RED, ab(165.0))
        } else {
            chip_bd
        },
        2.5,
        1.0,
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
            scale_alpha(b.pulse_col(0xFFD2_4DFA, false), sa),
            "OVERCHARGE",
            S10 | ALIGN_LEFT,
        );
    } else if hud.weapon_overheated {
        b.txt(
            cx + 24.0,
            y2,
            scale_alpha(b.pulse_col(RED_ACCENT, true), sa),
            "OVERHEAT",
            S10 | ALIGN_LEFT,
        );
    } else if show_chg_bar && chg >= 0.85 {
        b.txt(
            cx + 24.0,
            y2,
            ca(0xFFD2_4DFA, ab(248.0)),
            "RAIL PIERCE",
            S10 | ALIGN_LEFT,
        );
    } else if show_chg_bar {
        b.num1(
            cx + 24.0,
            y2,
            ca(CYAN_ACCENT, ab(238.0)),
            S10 | ALIGN_LEFT,
            "CHARGE ~00%",
            chg * 100.0,
        );
    } else if hud.weapon_heat > 0.05 {
        b.num1(
            cx + 24.0,
            y2,
            scale_alpha(b.heat_col(hud), sa),
            S10 | ALIGN_LEFT,
            "HEAT ~00%",
            saturate(hud.weapon_heat) * 100.0,
        );
    } else {
        b.txt(
            cx + 24.0,
            y2,
            ca(GREEN_ACCENT, ab(235.0)),
            "READY",
            S10 | ALIGN_LEFT,
        );
    }

    if show_chg_bar {
        let bar_col = if chg >= 0.85 {
            ca(0xFFD2_4DFA, ab(245.0))
        } else {
            ca(CYAN_ACCENT, ab(235.0))
        };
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

    if hud.in_tank {
        let spread = saturate(hud.fire_bloom) * 8.0;
        let gx = 10.0 + spread;
        let bx = 26.0 + spread;
        let thick = if is_hostile { 2.4 } else { 2.0 };
        for k in 0..2u8 {
            let s = if k == 0 { -1.0 } else { 1.0 };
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
        let dot_col = if is_hostile {
            HOSTILE_RED
        } else if is_ally {
            ALLY_TEAL
        } else {
            TEXT_WHITE
        };
        b.circle(cx, cy, 2.25, dot_col, 0.0);
        if is_ally {
            b.diamond(cx, cy, 9.0, ALLY_TEAL, 0.76, false);
        }
    } else if hip_alpha > 0.02 {
        let (len, thick) = (
            lerp(9.0, 6.5, ads),
            lerp(2.0, 1.5, ads) + if is_hostile { 0.4 } else { 0.0 },
        );
        let rc = scale_alpha(ret_col, hip_alpha);

        for k in 0..2u8 {
            let s = if k == 0 { -1.0 } else { 1.0 };
            b.line(cx + s * gap, cy, cx + s * (gap + len), cy, thick, rc);
            b.line(cx, cy + s * gap, cx, cy + s * (gap + len), thick, rc);
        }
        let dot_col = scale_alpha(
            if is_hostile {
                HOSTILE_RED
            } else if is_ally {
                ALLY_TEAL
            } else {
                TEXT_WHITE
            },
            hip_alpha,
        );
        b.circle(cx, cy, lerp(2.0, 1.5, ads), dot_col, 0.0);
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

        // Compact reticle Spool / Charge arc for Rotary Chaingun & Charge Rail Rifle (PRD 033)
        let chg = saturate(hud.weapon_charge);
        if chg > 0.01 && scope_alpha <= 0.50 {
            let (arc_col, lbl) = if hud.weapon_charge_is_spool {
                (
                    if chg >= 0.99 {
                        0xFFD2_4DFA
                    } else {
                        AMBER_ACCENT
                    },
                    if chg >= 0.99 { "MAX RPM" } else { "SPOOL" },
                )
            } else if chg >= 0.85 {
                (0xFFD2_4DFA, "RAIL PIERCE")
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

    // Fade out reticle-flanking arcs cleanly while zoomed into the Marksman optical scope
    if hip_alpha <= 0.02 {
        return;
    }
    let arc_a = |base: u8| -> u8 {
        if hip_alpha >= 0.99 {
            base
        } else {
            let eff = if base == 0 { 245.0 } else { base as f32 };
            (eff * hip_alpha).max(1.0) as u8
        }
    };

    let hp_frac = saturate(hud.player_health / hud.player_max_health.max(1.0));
    let sh_frac = saturate(hud.player_shield / hud.player_max_shield.max(1.0));
    // Left dual vitality arcs: bold Health arc + sleek outer cyan Shield arc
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
        let cannon_frac = saturate(1.0 - hud.secondary_cooldown / 1.15);
        b.flank_arc(
            68.0,
            0.945,
            true,
            cannon_frac,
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
        let jcol = if jf > 0.25 { CYAN_ACCENT } else { AMBER_ACCENT };
        b.flank_arc(68.0, 0.945, true, jf, jcol, arc_a(225));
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
    // [w, h, pad, name_y, hp_y, hp_h, sh_y, sh_h, dist_x, dist_y] for infantry (0) vs ship (1).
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

    let (x, y, style, bd) = if is_ship {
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
        (cx0, cy0, BOX_PANEL, fcol)
    } else {
        let y_inf = if ty > 0.0 { ty } else { vh * 0.5 + 48.0 };
        (vw * 0.5 - 146.0, y_inf, BOX_PANEL, fcol)
    };

    let (w, h, pad) = (cfg[0], cfg[1], cfg[2]);
    let bw = w - pad * 2.0;
    b.box_ui(x, y, w, h, GLASS_DARK, bd, style);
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
fn draw_active_capture_and_alerts(b: &mut HudBuilder<'_>, hud: &HudState) -> f32 {
    const ALERT_CFG: [(u32, u32, u32); 4] = [
        (RED_ACCENT, 0x3D08_0AD6, 0xFFDB_D6FA),
        (AMBER_ACCENT, 0x331C_05CC, 0xFFEB_B3FA),
        (CYAN_ACCENT, 0x081A_2EC7, TEXT_WHITE),
        (0xFFD2_4DFA, 0x3828_04DC, 0xFFF2_B8FA),
    ];
    let cx = b.vw * 0.5;
    let mut alert_y = 108.0;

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
        for k in 0..2u8 {
            b.rect(
                px + if k == 0 { 3.0 } else { pw - 6.0 },
                alert_y + 4.0,
                3.0,
                13.0,
                border,
                1.0,
            );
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
    for side in 0..2u8 {
        let (cnt, sx, step, col) = if side == 0 {
            (cap.friendly_count, x + 14.0, 9.0, my_col)
        } else {
            (cap.enemy_count, x + 272.0, -9.0, foe_col)
        };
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
fn draw_offscreen_markers(b: &mut HudBuilder<'_>, hud: &HudState, top_safe_y: f32) {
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
fn draw_score_popups(b: &mut HudBuilder<'_>, hud: &HudState) {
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
        let hw = th * 0.5;
        let span = (hl - hw).max(0.15);
        for i in 0..n {
            let off = -hs + ((i as f32) + 0.5) * step;
            let bx = mx + sx * off;
            let by = my + sy * off;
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
        let ox = mb.rel_x * px_per_m;
        let oy = mb.rel_z * px_per_m;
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
            let hx = (mb.half_x * px_per_m).max(1.8);
            let hz = (mb.half_z * px_per_m).max(1.8);
            draw_radar_oriented_rect(
                b,
                cx,
                cy,
                clip_r,
                ox,
                oy,
                hx,
                hz,
                mb.ux,
                mb.uy,
                0x1632_4CA4,
                ca(CYAN_ACCENT, 138),
                1.0,
            );
        } else {
            let hx = mb.half_x * px_per_m;
            let hz = mb.half_z * px_per_m;
            let (fill, col, a) = FLOOR_STYLES[(mb.kind as usize).min(4)];
            draw_radar_oriented_rect(
                b,
                cx,
                cy,
                clip_r,
                ox,
                oy,
                hx,
                hz,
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
        let dx = d.x - hud.radar_player_pos.x;
        let dz = d.z - hud.radar_player_pos.y;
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
        let th = if d.status == 0 {
            2.6
        } else if d.status == 1 {
            2.3
        } else {
            1.75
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
fn draw_radar_and_pad_cue(b: &mut HudBuilder<'_>, hud: &HudState, time: f32, accent: u32) {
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
            let dx = cp.world_pos.x - hud.radar_player_pos.x;
            let dz = cp.world_pos.z - hud.radar_player_pos.y;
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

#[inline(never)]
fn class_unlocked(hud: &HudState, cls: InfantryClass) -> bool {
    match cls {
        InfantryClass::Jet => hud.unlocked_jet || hud.player_score >= cls.unlock_threshold(),
        InfantryClass::Infiltrator | InfantryClass::Aegis => {
            hud.unlocked_infiltrator || hud.player_score >= cls.unlock_threshold()
        }
        _ => true,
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

/// Sleek redesigned bottom-right Status & Loadout Cluster with prominent 2.0x HP headline,
/// separated cyan Shield bar, thick segmented HP gauge, ordnance, and contextual hints.
fn draw_status_cluster(b: &mut HudBuilder<'_>, hud: &HudState, accent: u32) {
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
        (0xFFD2_4DFA, 1.0, "PTS ~00 // ELITE")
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

    // Compact physical shield integrity gauges (`R-SHD` / `DOME`) stacked cleanly above Score strip
    let mut stack_y = sy - 20.0;
    if !hud.in_ship && !hud.in_tank && hud.riot_shield_max_hp > 0.0 {
        let r_frac = saturate(hud.riot_shield_hp / hud.riot_shield_max_hp.max(1.0));
        let r_col = if hud.riot_shield_hp <= 0.0 {
            RED_ACCENT
        } else if hud.riot_shield_active {
            CYAN_ACCENT
        } else {
            TEXT_MUTED
        };
        b.box_ui(
            px,
            stack_y,
            286.0,
            16.0,
            GLASS_DARK,
            ca(r_col, 185),
            BOX_CHIP,
        );
        b.t1(px + 10.0, stack_y + 2.5, r_col, "R-SHD");
        b.bar(px + 56.0, stack_y + 5.5, 162.0, 5.0, r_frac, r_col, 4 << 1);
        b.num1(
            px + 275.0,
            stack_y + 2.5,
            if hud.riot_shield_hp <= 0.0 {
                RED_ACCENT
            } else {
                TEXT_WHITE
            },
            S10 | ALIGN_RIGHT,
            if hud.riot_shield_hp <= 0.0 {
                "BRK"
            } else {
                "~00"
            },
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
        b.box_ui(
            px,
            stack_y,
            286.0,
            16.0,
            GLASS_DARK,
            ca(d_col, 185),
            BOX_CHIP,
        );
        b.t1(px + 10.0, stack_y + 2.5, d_col, "DOME");
        b.bar(px + 56.0, stack_y + 5.5, 162.0, 5.0, d_frac, d_col, 0);
        b.num1(
            px + 275.0,
            stack_y + 2.5,
            d_col,
            S10 | ALIGN_RIGHT,
            "~00S",
            hud.dome_shield_ttl.ceil(),
        );
    }

    b.run_ops(px, py, accent, &OPS);
    let tier_col = match hud.weapon_tier {
        AwardTier::Mk3 => 0xFFD2_4DFA,
        AwardTier::Mk2 => CYAN_ACCENT,
        AwardTier::Mk1 => TEXT_MUTED,
    };
    b.txt(
        px + 12.0,
        py + 8.0,
        accent,
        if hud.in_ship {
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
        },
        S13,
    );

    if !hud.in_ship && !hud.in_tank {
        let wname = if hud.weapon_name.is_empty() {
            "PULSE RIFLE"
        } else {
            hud.weapon_name
        };
        // Compact primary weapon name + MK I/II/III badge (gold highlight at MK III)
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

    // Cleanly separated cyan Shield bar directly above prominent HP strip
    draw_stat_row(
        b,
        24.5,
        "SHD",
        CYAN_ACCENT,
        hud.player_shield / hud.player_max_shield.max(1.0),
        hud.player_shield,
        "~00",
    );

    // Prominent 2.0x HP headline + thick high-contrast segmented bar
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

fn draw_kill_feed(b: &mut HudBuilder<'_>, hud: &HudState) {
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

fn draw_telemetry_card(b: &mut HudBuilder<'_>, hud: &HudState) {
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
        let row_pat = if i == 0 && hud.is_touch_only() {
            "TELEMETRY"
        } else {
            pat
        };
        b.fmt_txt(
            24.0,
            23.5 + (i as f32) * 16.5,
            if c == 0 {
                ALT_BANDS[regime_idx(t.regime)].2
            } else {
                c
            },
            if i == 0 { S12 } else { S11 },
            row_pat,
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

fn draw_title_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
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
        b.set_str("XBOX PAD");
        b.text_box(
            b.vw - 16.0,
            96.0,
            18.0,
            16.0,
            GLASS_DARK,
            GREEN_ACCENT,
            GREEN_ACCENT,
            tb_meta(BOX_CHIP, ALIGN_RIGHT, 8),
        );
    }

    // Top-right clickable ONLINE multiplayer action button (symmetric with top-left SIDE button)
    draw_menu_button(
        b,
        layout.online_btn,
        mode_str(hud, "ONLINE", "[P] ONLINE", "[P] ONLINE"),
        0x0C30_26E6,
        0x144E_3DF4,
        GREEN_ACCENT,
        GREEN_ACCENT,
        S13,
        hud.hovered_menu_btn == Some(menu_layout::TitleButton::Online.as_u8()),
    );
    b.txt(
        b.vw - 16.0,
        63.0,
        TEXT_MUTED,
        "GOOGLE CLOUD // MULTIPLAYER",
        S10 | ALIGN_RIGHT,
    );

    // Live Sector Identity & Seeded Map Preview Banner (shows mode, size, layout & dynamic CP count!)
    b.buf.len = 0;
    b.buf.push_bytes(b"SECTOR ");
    b.buf.push_bytes(hud.sector_code.as_bytes());
    b.buf.push(b'-');
    fmt_fixed_bytes(&mut b.buf, hud.sector_num as f32, 0, 0, false, false);
    b.buf.push_bytes(b" // ");
    b.buf.push_bytes(hud.biome_label.as_bytes());
    b.buf.push_bytes(b" // ");
    if hud.is_indoor_base {
        b.buf.push_bytes(hud.density_label.as_bytes());
        if !hud.layout_label.is_empty() {
            b.buf.push_bytes(b" // ");
            b.buf.push_bytes(hud.layout_label.as_bytes());
        }
    } else {
        b.buf.push_bytes(hud.archetype_label.as_bytes());
        b.buf.push_bytes(b" // ");
        b.buf.push_bytes(hud.density_label.as_bytes());
    }
    b.buf.push_bytes(b" // ");
    b.buf.push_bytes(hud.map_size_label.as_bytes());
    b.buf.push_bytes(b" // ");
    fmt_fixed_bytes(
        &mut b.buf,
        hud.command_posts.len().max(hud.respawn_cp_count) as f32,
        0,
        0,
        false,
        false,
    );
    b.buf.push_bytes(b" CPS");
    if !hud.is_indoor_base {
        b.buf.push_bytes(b" // ");
        b.buf.push_bytes(hud.weather_label.as_bytes());
    }
    b.buf.push_bytes(b" // SEED ");
    fmt_fixed_bytes(
        &mut b.buf,
        (hud.map_seed % 1_000_000) as f32,
        0,
        0,
        false,
        false,
    );
    b.flush(cx, 76.0, CYAN_ACCENT, S12 | ALIGN_CENTER);

    // Top-left interactive SIDE: VANGUARD / DOMINION button (symmetric with [P] ONLINE)
    let is_dom = hud.player_faction == Faction::Dominion;
    draw_menu_button(
        b,
        layout.side_btn,
        if is_dom {
            "SIDE: DOMINION"
        } else {
            "SIDE: VANGUARD"
        },
        if is_dom { 0x360C_0EE6 } else { 0x0B24_42E6 },
        if is_dom { 0x5218_1CF4 } else { 0x1642_72F4 },
        faction_col(hud.player_faction),
        faction_label_col(hud.player_faction),
        S13,
        hud.hovered_menu_btn == Some(menu_layout::TitleButton::SwitchSide.as_u8()),
    );
    b.t1(
        16.0,
        63.0,
        TEXT_MUTED,
        mode_str(hud, "TAP TO SWITCH", "[LB] SWITCH SIDE", "[F] SWITCH SIDE"),
    );

    // Top-left clickable CONTROLS button (strictly below SIDE button & Sector Summary Banner)
    draw_menu_button(
        b,
        layout.controls_btn,
        mode_str(hud, "CONTROLS", "[VIEW] CONTROLS", "[K] CONTROLS"),
        0x0A20_38E6,
        0x153D_66F4,
        CYAN_ACCENT,
        CYAN_ACCENT,
        S12,
        hud.hovered_menu_btn == Some(menu_layout::TitleButton::Controls.as_u8()),
    );

    // Shared 1x6 interactive Map Config tile strip (same renderer as Multiplayer Intermission!)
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
        menu_layout::TitleButton::hovered_map_field(hud.hovered_menu_btn),
    );

    // Primary clickable/tappable DEPLOY TO BATTLE CTA
    let deploy_hovered = hud.hovered_menu_btn == Some(menu_layout::TitleButton::Deploy.as_u8());
    draw_menu_button(
        b,
        layout.deploy_btn,
        mode_str(
            hud,
            "TAP TO DEPLOY",
            "[A] DEPLOY TO BATTLE",
            "[ENTER / CLICK] DEPLOY TO BATTLE",
        ),
        0x0A24_42E8,
        0x1644_74F5,
        b.pulse_col(CYAN_ACCENT, false),
        TEXT_WHITE,
        S13,
        deploy_hovered,
    );
    if !deploy_hovered {
        let d = layout.deploy_btn;
        b.rbox(
            d.x,
            d.y,
            d.w,
            d.h,
            b.pulse_col(CYAN_ACCENT, false),
            4.0,
            1.5,
        );
    }
}

/// Draws a crisp clickable holographic menu button with distinct hover highlight.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn draw_menu_button(
    b: &mut HudBuilder<'_>,
    r: menu_layout::UiRect,
    label: &str,
    fill: u32,
    hover_fill: u32,
    border: u32,
    text_col: u32,
    sa: u8,
    hovered: bool,
) {
    let bg = if hovered { hover_fill } else { fill };
    let bd = if hovered {
        b.pulse_col(border, false)
    } else {
        border
    };
    b.box_ui(r.x, r.y, r.w, r.h, bg, bd, BOX_PANEL);
    if hovered {
        b.rbox(r.x, r.y, r.w, r.h, bd, 3.0, 1.75);
    }
    let scale = (sa >> 2) as f32 * 0.125;
    let ty = r.y + (r.h - GLYPH_H * scale) * 0.5;
    b.txt(
        r.x + r.w * 0.5,
        ty,
        if hovered { TEXT_WHITE } else { text_col },
        label,
        sa | ALIGN_CENTER,
    );
}

fn draw_pause_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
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

    const BTN_SPEC: [([&str; 3], [u32; 4]); 6] = [
        (
            ["[ESC / P] RESUME", "[MENU / A / B] RESUME", "RESUME"],
            [0x143D_6BE6, 0x1D58_96F2, CYAN_ACCENT, TEXT_WHITE],
        ),
        (
            ["[K] CONTROLS", "[VIEW] CONTROLS", "CONTROLS"],
            [0x0A24_3EE6, 0x1541_6CF2, CYAN_ACCENT, CYAN_ACCENT],
        ),
        (
            ["[H] HAPTICS: ON", "[LB] HAPTICS: ON", "HAPTICS: ON"],
            [0x0C30_26E0, 0x144A_3AF0, GREEN_ACCENT, GREEN_ACCENT],
        ),
        (
            ["[H] HAPTICS: OFF", "[LB] HAPTICS: OFF", "HAPTICS: OFF"],
            [0x1018_26E0, 0x1A26_3CF0, GLASS_BORDER, TEXT_MUTED],
        ),
        (
            ["[R] RESTART MATCH", "[X] RESTART MATCH", "RESTART MATCH"],
            [0x2B21_0DE0, 0x4433_12F0, AMBER_ACCENT, AMBER_ACCENT],
        ),
        (
            ["[M] MAIN MENU", "[Y] MAIN MENU", "MAIN MENU"],
            [0x0C1C_30E0, 0x1735_57F0, GLASS_BORDER, VANGUARD_LABEL],
        ),
    ];
    let hov = hud.hovered_menu_btn;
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
    let spec_idx = [0usize, 1, if hud.haptics_enabled { 2 } else { 3 }, 4, 5];
    for i in 0..5 {
        let (lbls, c) = BTN_SPEC[spec_idx[i]];
        draw_menu_button(
            b,
            rects[i],
            lbls[mode_idx],
            c[0],
            c[1],
            c[2],
            c[3],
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

/// Interactive GPU Controls Remapping & Input Tuning Modal (PRD 055 & PRD 064).
/// Works identically across native macOS Metal, WebGL2, and native Android GLES3 builds.
#[inline(never)]
fn draw_controls_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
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
    let gp = hud.using_gamepad;

    // Dim backdrop + crisp holographic modal panel
    b.rect(0.0, 0.0, b.vw, b.vh, ca(DARK_PILL, 185), 0.0);
    b.box_ui(m.x, m.y, m.w, m.h, GLASS_DARK, CYAN_ACCENT, BOX_PANEL);
    b.rect(
        m.x + 22.0,
        m.y + 52.0,
        m.w - 44.0,
        1.5,
        ca(CYAN_ACCENT, 165),
        0.5,
    );
    b.rect(
        m.x + 22.0,
        m.y + 480.0,
        m.w - 44.0,
        1.0,
        ca(GLASS_BORDER, 120),
        0.0,
    );

    // Header title + controller connection / status notice badge
    b.txt(
        m.x + 22.0,
        m.y + 18.0,
        TEXT_WHITE,
        "CONTROLS & BINDINGS",
        S20,
    );
    if !hud.controls_notice.is_empty() {
        b.set_str(hud.controls_notice);
        b.text_box(
            m.x + m.w - 22.0,
            m.y + 17.0,
            24.0,
            18.0,
            0x2B20_0AE6,
            AMBER_ACCENT,
            AMBER_ACCENT,
            tb_meta(BOX_CHIP, ALIGN_RIGHT, 9),
        );
    } else if hud.gamepad_connected {
        b.set_str("CONTROLLER CONNECTED");
        b.text_box(
            m.x + m.w - 22.0,
            m.y + 17.0,
            24.0,
            18.0,
            0x082A_20E6,
            GREEN_ACCENT,
            GREEN_ACCENT,
            tb_meta(BOX_CHIP, ALIGN_RIGHT, 9),
        );
    } else if !show_kbm {
        b.set_str("TOUCH CONTROLS");
        b.text_box(
            m.x + m.w - 22.0,
            m.y + 17.0,
            24.0,
            18.0,
            0x0A1D_33E6,
            ca(CYAN_ACCENT, 180),
            CYAN_ACCENT,
            tb_meta(BOX_CHIP, ALIGN_RIGHT, 9),
        );
    } else {
        b.set_str("KEYBOARD & MOUSE");
        b.text_box(
            m.x + m.w - 22.0,
            m.y + 17.0,
            24.0,
            18.0,
            0x0A1D_33E6,
            ca(CYAN_ACCENT, 180),
            TEXT_MUTED,
            tb_meta(BOX_CHIP, ALIGN_RIGHT, 9),
        );
    }

    // Header Tabs: 3 tabs when keyboard UI is active, or 2 clean touch tabs (CONTROLLER | TUNING)
    const TAB_LABELS_FULL: [&str; 3] = ["[1] CONTROLLER", "[2] KEYBOARD & MOUSE", "[3] TUNING"];
    const TAB_LABELS_TOUCH: [&str; 3] = ["CONTROLLER", "KEYBOARD & MOUSE", "TUNING"];
    let labels = if touch_only {
        &TAB_LABELS_TOUCH
    } else {
        &TAB_LABELS_FULL
    };
    for (i, &label) in labels.iter().enumerate() {
        if i == 1 && !show_kbm {
            continue;
        }
        let r = layout.tabs[i];
        let active = tab == i as u8;
        let is_hov = hov == Some(ControlsHit::Tab(i as u8).as_u8());
        let (fill, hover_fill, bd, txt) = if active {
            (0x1440_6EE8, 0x1A52_8BF4, CYAN_ACCENT, TEXT_WHITE)
        } else {
            (0x0713_24E0, 0x1027_45EC, GLASS_BORDER, TEXT_MUTED)
        };
        draw_menu_button(
            b,
            r,
            label,
            fill,
            hover_fill,
            bd,
            txt,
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
        // Tab 3: Input Tuning (Look Sensitivity, Stick Deadzone, Invert Y, Aim Assist)
        let sel = hud.controls_selected_row;
        let card0 = layout.tuning_cards[0];
        let card1 = layout.tuning_cards[1];
        let card2 = layout.tuning_cards[2];
        let card3 = layout.tuning_cards[3];

        // 1. Look Sensitivity (0.40..=2.50)
        b.box_ui(
            card0.x,
            card0.y,
            card0.w,
            card0.h,
            if sel == 0 { 0x0B20_38E6 } else { 0x0610_1EE0 },
            if sel == 0 { CYAN_ACCENT } else { GLASS_BORDER },
            BOX_PANEL,
        );
        b.txt(
            card0.x + 18.0,
            card0.y + 14.0,
            TEXT_WHITE,
            "LOOK SENSITIVITY",
            S13,
        );
        b.t1(
            card0.x + 18.0,
            card0.y + 34.0,
            TEXT_MUTED,
            if !show_kbm {
                "TOUCH DRAG & RIGHT STICK AIM SPEED"
            } else {
                "MOUSE, TRACKPAD & RIGHT STICK AIM SPEED"
            },
        );
        let sens_frac = clamp(
            (hud.controls.look_sensitivity - SENS_MIN) / (SENS_MAX - SENS_MIN),
            0.0,
            1.0,
        );
        b.bar(
            card0.x + 18.0,
            card0.y + 52.0,
            440.0,
            6.0,
            sens_frac,
            CYAN_ACCENT,
            0,
        );
        draw_menu_button(
            b,
            layout.sens_minus,
            "-",
            0x0B22_3CE6,
            0x1540_6EF2,
            CYAN_ACCENT,
            TEXT_WHITE,
            S15,
            hov == Some(ControlsHit::SensMinus.as_u8()),
        );
        draw_menu_button(
            b,
            layout.sens_plus,
            "+",
            0x0B22_3CE6,
            0x1540_6EF2,
            CYAN_ACCENT,
            TEXT_WHITE,
            S15,
            hov == Some(ControlsHit::SensPlus.as_u8()),
        );
        let sens_val_x = layout.sens_minus.x + layout.sens_minus.w + 6.0;
        let sens_val_w = layout.sens_plus.x - sens_val_x - 6.0;
        b.box_ui(
            sens_val_x,
            layout.sens_minus.y,
            sens_val_w,
            36.0,
            DARK_PILL,
            GLASS_BORDER,
            BOX_CHIP,
        );
        b.buf.len = 0;
        fmt_fixed_bytes(
            &mut b.buf,
            hud.controls.look_sensitivity,
            2,
            0,
            false,
            false,
        );
        b.buf.push(b'X');
        b.flush(
            sens_val_x + sens_val_w * 0.5,
            layout.sens_minus.y + 13.0,
            CYAN_ACCENT,
            S13 | ALIGN_CENTER,
        );

        // 2. Stick Deadzone (0.05..=0.35)
        b.box_ui(
            card1.x,
            card1.y,
            card1.w,
            card1.h,
            if sel == 1 { 0x0B20_38E6 } else { 0x0610_1EE0 },
            if sel == 1 { CYAN_ACCENT } else { GLASS_BORDER },
            BOX_PANEL,
        );
        b.txt(
            card1.x + 18.0,
            card1.y + 14.0,
            TEXT_WHITE,
            "STICK DEADZONE",
            S13,
        );
        b.t1(
            card1.x + 18.0,
            card1.y + 34.0,
            TEXT_MUTED,
            "CONTROLLER RADIAL INNER DEADZONE",
        );
        let dz_frac = clamp(
            (hud.controls.deadzone - DEADZONE_MIN) / (DEADZONE_MAX - DEADZONE_MIN),
            0.0,
            1.0,
        );
        b.bar(
            card1.x + 18.0,
            card1.y + 52.0,
            440.0,
            6.0,
            dz_frac,
            AMBER_ACCENT,
            0,
        );
        draw_menu_button(
            b,
            layout.deadzone_minus,
            "-",
            0x0B22_3CE6,
            0x1540_6EF2,
            CYAN_ACCENT,
            TEXT_WHITE,
            S15,
            hov == Some(ControlsHit::DeadzoneMinus.as_u8()),
        );
        draw_menu_button(
            b,
            layout.deadzone_plus,
            "+",
            0x0B22_3CE6,
            0x1540_6EF2,
            CYAN_ACCENT,
            TEXT_WHITE,
            S15,
            hov == Some(ControlsHit::DeadzonePlus.as_u8()),
        );
        let dz_val_x = layout.deadzone_minus.x + layout.deadzone_minus.w + 6.0;
        let dz_val_w = layout.deadzone_plus.x - dz_val_x - 6.0;
        b.box_ui(
            dz_val_x,
            layout.deadzone_minus.y,
            dz_val_w,
            36.0,
            DARK_PILL,
            GLASS_BORDER,
            BOX_CHIP,
        );
        b.buf.len = 0;
        fmt_fixed_bytes(
            &mut b.buf,
            (hud.controls.deadzone * 100.0).round(),
            0,
            0,
            false,
            false,
        );
        b.buf.push(b'%');
        b.flush(
            dz_val_x + dz_val_w * 0.5,
            layout.deadzone_minus.y + 13.0,
            AMBER_ACCENT,
            S13 | ALIGN_CENTER,
        );

        // 3. Invert Y Toggle
        b.box_ui(
            card2.x,
            card2.y,
            card2.w,
            card2.h,
            if sel == 2 { 0x0B20_38E6 } else { 0x0610_1EE0 },
            if sel == 2 { CYAN_ACCENT } else { GLASS_BORDER },
            BOX_PANEL,
        );
        b.txt(
            card2.x + 18.0,
            card2.y + 15.0,
            TEXT_WHITE,
            "INVERT Y-AXIS",
            S13,
        );
        b.t1(
            card2.x + 18.0,
            card2.y + 37.0,
            TEXT_MUTED,
            "INVERTS VERTICAL PITCH ON FOOT, TANK & FLIGHT",
        );
        let inv = hud.controls.invert_y;
        draw_menu_button(
            b,
            layout.invert_toggle,
            if inv { "INVERT Y: ON" } else { "INVERT Y: OFF" },
            if inv { 0x0C30_26E6 } else { 0x1018_26E6 },
            if inv { 0x144A_3AF2 } else { 0x1A26_3CF2 },
            if inv { GREEN_ACCENT } else { GLASS_BORDER },
            if inv { GREEN_ACCENT } else { TEXT_MUTED },
            S12,
            hov == Some(ControlsHit::InvertYToggle.as_u8()),
        );

        // 4. Aim Assist (Controller & Mobile Touch only; Mouse & KB always pure)
        let aa = hud.controls.aim_assist;
        b.box_ui(
            card3.x,
            card3.y,
            card3.w,
            card3.h,
            if sel == 3 { 0x0B20_38E6 } else { 0x0610_1EE0 },
            if sel == 3 { CYAN_ACCENT } else { GLASS_BORDER },
            BOX_PANEL,
        );
        b.txt(
            card3.x + 18.0,
            card3.y + 13.0,
            TEXT_WHITE,
            if !show_kbm {
                "AIM ASSIST"
            } else {
                "AIM ASSIST (CTRL/TOUCH)"
            },
            S13,
        );
        b.t1(
            card3.x + 18.0,
            card3.y + 33.0,
            TEXT_MUTED,
            if !show_kbm {
                "TOUCH & CONTROLLER TARGET ASSIST"
            } else {
                "CONTROLLER & TOUCH ONLY // MOUSE & KB ALWAYS PURE"
            },
        );
        let aa_frac = (aa as u8 as f32) / 3.0;
        let aa_col = match aa {
            crate::controls::AimAssistLevel::Off => TEXT_MUTED,
            crate::controls::AimAssistLevel::Light => CYAN_ACCENT,
            crate::controls::AimAssistLevel::Standard => GREEN_ACCENT,
            crate::controls::AimAssistLevel::Strong => AMBER_ACCENT,
        };
        b.bar(
            card3.x + 18.0,
            card3.y + 53.0,
            440.0,
            6.0,
            aa_frac,
            aa_col,
            0,
        );
        draw_menu_button(
            b,
            layout.aim_assist_minus,
            "-",
            0x0B22_3CE6,
            0x1540_6EF2,
            CYAN_ACCENT,
            TEXT_WHITE,
            S15,
            hov == Some(ControlsHit::AimAssistMinus.as_u8()),
        );
        draw_menu_button(
            b,
            layout.aim_assist_plus,
            "+",
            0x0B22_3CE6,
            0x1540_6EF2,
            CYAN_ACCENT,
            TEXT_WHITE,
            S15,
            hov == Some(ControlsHit::AimAssistPlus.as_u8()),
        );
        draw_menu_button(
            b,
            layout.aim_assist_value,
            aa.label(),
            if aa == crate::controls::AimAssistLevel::Off {
                0x1018_26E6
            } else {
                0x0A24_36E6
            },
            0x1438_52F2,
            if aa == crate::controls::AimAssistLevel::Off {
                GLASS_BORDER
            } else {
                aa_col
            },
            aa_col,
            S12,
            hov == Some(ControlsHit::AimAssistCycle.as_u8()),
        );

        if !touch_only {
            b.box_ui(
                card3.x,
                m.y + 432.0,
                card3.w,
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
        // Tab 0 (Controller) or Tab 1 (Keyboard & Mouse): 10 Remappable Action Rows
        for (i, action) in GameAction::ALL.iter().copied().enumerate() {
            let r = layout.action_rows[i];
            let listening = hud.controls_listening == Some(i as u8);
            let hovered = hov == Some(ControlsHit::Row(i as u8).as_u8());
            let selected = hud.controls_selected_row == i as u8;
            let row_bg = if listening {
                0x3624_0AE8
            } else if hovered || selected {
                0x0F2B_48E6
            } else if i % 2 == 0 {
                0x0713_22C8
            } else {
                0x050E_1AA8
            };
            let row_bd = if listening {
                b.pulse_col(AMBER_ACCENT, false)
            } else if hovered || selected {
                CYAN_ACCENT
            } else {
                ca(GLASS_BORDER, 95)
            };
            b.box_ui(r.x, r.y, r.w, r.h, row_bg, row_bd, BOX_CHIP);
            if listening {
                b.rbox(r.x, r.y, r.w, r.h, row_bd, 2.5, 1.75);
            }

            // Left accent indicator + Action name
            if selected || hovered || listening {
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
                } else if selected || hovered {
                    TEXT_WHITE
                } else {
                    0xDCEB_F8F5
                },
                action.label(),
                S12,
            );

            // Subtle trackpad fallback tag on KBM tab (e.g. ALT: F, ALT: Z / ALT)
            let badge_w = 216.0;
            let badge_x = r.x + r.w - badge_w - 8.0;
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

            // Right binding badge OR pulsing live listen prompt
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
                    if hovered || selected {
                        0x1030_52EC
                    } else {
                        0x0718_2BE0
                    },
                    if hovered || selected {
                        CYAN_ACCENT
                    } else {
                        ca(CYAN_ACCENT, 150)
                    },
                    if hovered || selected {
                        TEXT_WHITE
                    } else {
                        CYAN_ACCENT
                    },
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

    // Footer buttons & context hint
    draw_menu_button(
        b,
        layout.reset_btn,
        mode_str(
            hud,
            "RESET DEFAULTS",
            "[Y] RESET DEFAULTS",
            "[R] RESET DEFAULTS",
        ),
        0x2B21_0DE0,
        0x4433_12F0,
        AMBER_ACCENT,
        AMBER_ACCENT,
        S12,
        hov == Some(ControlsHit::ResetDefaults.as_u8()),
    );
    draw_menu_button(
        b,
        layout.back_btn,
        mode_str(hud, "BACK", "[B] BACK", "[ESC] BACK"),
        0x143D_6BE6,
        0x1D58_96F2,
        CYAN_ACCENT,
        TEXT_WHITE,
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
    } else if gp {
        "CLICK OR [A] TO REBIND // AUTO-SWAPS"
    } else {
        "CLICK OR [ENTER] TO REBIND // AUTO-SWAPS"
    };
    let hint_cx = (layout.reset_btn.x + layout.reset_btn.w + layout.back_btn.x) * 0.5;
    b.txt(
        hint_cx,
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

#[inline(never)]
fn push_fixed_ascii(buf: &mut StrBuf, raw: &[u8]) {
    for &c in raw {
        if c == 0 {
            break;
        }
        if (32..=95).contains(&c) {
            buf.push(c);
        }
    }
}

/// Compact top-left live multiplayer status badge (`ONLINE // ROOM XXXX // 2P // 88MS`).
#[inline(never)]
fn draw_mp_online_badge(b: &mut HudBuilder<'_>, hud: &HudState) {
    let y = if hud.show_telemetry {
        168.0
    } else if !hud.cursor_locked {
        38.0
    } else {
        14.0
    };
    b.buf.len = 0;
    b.buf.push_bytes(b"ONLINE // ROOM ");
    if hud.mp_room_code[0] != 0 {
        push_fixed_ascii(&mut b.buf, &hud.mp_room_code);
    } else {
        b.buf.push_bytes(b"----");
    }
    b.buf.push_bytes(b" // ");
    fmt_fixed_bytes(
        &mut b.buf,
        hud.mp_player_count.max(1) as f32,
        0,
        0,
        false,
        false,
    );
    b.buf.push_bytes(b"P // ");
    fmt_fixed_bytes(&mut b.buf, hud.mp_ping_ms as f32, 0, 0, false, false);
    b.buf.push_bytes(b"MS");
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
fn draw_mp_nametags(b: &mut HudBuilder<'_>, hud: &HudState) {
    let cx = b.vw * 0.5;
    for tag in &hud.mp_nametags {
        let Some((px, py)) = b.on_screen(tag.screen_pos.x, tag.screen_pos.y, 0.03, 0.14) else {
            continue;
        };
        // Keep floating nametags cleanly below the top Conquest bar (`y <= 102` in center band)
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
        b.buf.len = 0;
        push_fixed_ascii(&mut b.buf, &tag.callsign);
        if b.buf.len == 0 {
            b.buf.push_bytes(b"PILOT");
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
            let bh = 3.5;
            let by = pill_y + 16.0;
            b.rect(
                px - bw * 0.5 - 1.0,
                by - 1.0,
                bw + 2.0,
                bh + 2.0,
                DARK_PILL,
                1.0,
            );
            b.bar(px - bw * 0.5, by, bw, bh, tag.health_frac, HOSTILE_RED, 0);
            b.chevron(px, by + 7.5, 0.0, 1.0, 4.5, 1.6, HOSTILE_RED);
        } else {
            b.chevron(px, pill_y + 18.0, 0.0, 1.0, 4.0, 1.5, CYAN_ACCENT);
        }
    }
}

/// Shared live human player roster panel rendered in Online Pause & Intermission (PRD 048 & 053).
#[inline(never)]
fn draw_mp_roster_panel(
    b: &mut HudBuilder<'_>,
    rp: menu_layout::UiRect,
    hud: &HudState,
    max_rows: usize,
) {
    b.box_ui(
        rp.x,
        rp.y,
        rp.w,
        rp.h,
        0x050E_1CE0,
        ca(CYAN_ACCENT, 130),
        BOX_PANEL,
    );
    let mut van_cnt = 0usize;
    let mut dom_cnt = 0usize;
    for r in &hud.mp_roster {
        if r.faction == 1 {
            dom_cnt += 1;
        } else {
            van_cnt += 1;
        }
    }
    b.buf.len = 0;
    b.buf.push_bytes(b"LIVE TEAM ROSTER (");
    fmt_fixed_bytes(
        &mut b.buf,
        hud.mp_roster.len().max(1) as f32,
        0,
        0,
        false,
        false,
    );
    b.buf.push(b')');
    b.flush(rp.x + 12.0, rp.y + 10.0, CYAN_ACCENT, S12);

    b.buf.len = 0;
    b.buf.push_bytes(b"VAN ");
    fmt_fixed_bytes(&mut b.buf, van_cnt as f32, 0, 0, false, false);
    b.buf.push_bytes(b" // DOM ");
    fmt_fixed_bytes(&mut b.buf, dom_cnt as f32, 0, 0, false, false);
    b.flush(
        rp.x + rp.w - 12.0,
        rp.y + 12.0,
        TEXT_MUTED,
        S10 | ALIGN_RIGHT,
    );

    let side_x = rp.x + rp.w - 196.0;
    let kd_x = rp.x + rp.w - 76.0;
    let ping_x = rp.x + rp.w - 14.0;
    let hy = rp.y + 32.0;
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

        b.buf.len = 0;
        push_fixed_ascii(&mut b.buf, &row.callsign);
        if b.buf.len == 0 {
            b.buf.push_bytes(b"PILOT");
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

        b.buf.len = 0;
        fmt_fixed_bytes(&mut b.buf, row.kills as f32, 0, 0, false, false);
        b.buf.push(b'/');
        fmt_fixed_bytes(&mut b.buf, row.deaths as f32, 0, 0, false, false);
        b.flush(kd_x, ry + 2.0, TEXT_WHITE, S11 | ALIGN_RIGHT);

        b.buf.len = 0;
        fmt_fixed_bytes(&mut b.buf, row.ping_ms as f32, 0, 0, false, false);
        b.buf.push_bytes(b"MS");
        b.flush(ping_x, ry + 2.0, GREEN_ACCENT, S11 | ALIGN_RIGHT);
    }
}

/// Online Pause Menu with Room Code, `[F] SWITCH SIDE`, map-lock status, `[L] LEAVE MATCH`,
/// and live human Player Roster (PRD 048 & PRD 053).
#[inline(never)]
fn draw_online_pause_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    let layout = menu_layout::OnlinePauseLayout::from_logical(b.vw, b.vh, b.s);
    let card = layout.card;
    b.rect(0.0, 0.0, b.vw, b.vh, ca(DARK_PILL, 145), 0.0);
    b.box_ui(
        card.x,
        card.y,
        card.w,
        card.h,
        GLASS_DARK,
        CYAN_ACCENT,
        BOX_PANEL,
    );
    b.rect(
        card.x + 24.0,
        card.y + 62.0,
        card.w - 48.0,
        1.5,
        ca(CYAN_ACCENT, 160),
        0.5,
    );
    b.rect(
        card.x + 24.0,
        card.y + card.h - 38.0,
        card.w - 48.0,
        1.0,
        ca(GLASS_BORDER, 120),
        0.0,
    );

    b.txt(card.x + 24.0, card.y + 20.0, TEXT_WHITE, "PAUSED", S20);

    // Room code + live RTT chip on top right of card
    b.buf.len = 0;
    b.buf.push_bytes(b"ROOM CODE: ");
    if hud.mp_room_code[0] != 0 {
        push_fixed_ascii(&mut b.buf, &hud.mp_room_code);
    } else {
        b.buf.push_bytes(b"----");
    }
    b.buf.push_bytes(b"  //  ONLINE ");
    fmt_fixed_bytes(&mut b.buf, hud.mp_ping_ms as f32, 0, 0, false, false);
    b.buf.push_bytes(b" MS");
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
    draw_menu_button(
        b,
        layout.resume_btn,
        mode_str(hud, "RESUME", "[ESC / P] RESUME", "[ESC / P] RESUME"),
        0x143D_6BE6,
        0x1D58_96F2,
        CYAN_ACCENT,
        TEXT_WHITE,
        S13,
        hov == Some(menu_layout::OnlinePauseButton::Resume as u8),
    );

    let target_is_dom = hud.player_faction != Faction::Dominion;
    draw_menu_button(
        b,
        layout.switch_side_btn,
        if hud.is_touch_only() {
            if target_is_dom {
                "SWITCH TO DOMINION"
            } else {
                "SWITCH TO VANGUARD"
            }
        } else if target_is_dom {
            "[F] SWITCH TO DOMINION"
        } else {
            "[F] SWITCH TO VANGUARD"
        },
        if target_is_dom {
            0x3012_18E6
        } else {
            0x0B24_42E6
        },
        if target_is_dom {
            0x4A1B_24F2
        } else {
            0x1540_70F2
        },
        if target_is_dom {
            DOMINION_RED
        } else {
            VANGUARD_BLUE
        },
        if target_is_dom {
            DOMINION_LABEL
        } else {
            VANGUARD_LABEL
        },
        S12,
        hov == Some(menu_layout::OnlinePauseButton::SwitchSide as u8),
    );

    draw_menu_button(
        b,
        layout.controls_btn,
        mode_str(hud, "CONTROLS", "[VIEW] CONTROLS", "[K] CONTROLS"),
        0x0A24_3EE6,
        0x1541_6CF2,
        CYAN_ACCENT,
        CYAN_ACCENT,
        S13,
        hov == Some(menu_layout::OnlinePauseButton::Controls as u8),
    );

    draw_menu_button(
        b,
        layout.haptics_btn,
        if hud.is_touch_only() {
            if hud.haptics_enabled {
                "HAPTICS: ON"
            } else {
                "HAPTICS: OFF"
            }
        } else if hud.haptics_enabled {
            "[H] HAPTICS: ON"
        } else {
            "[H] HAPTICS: OFF"
        },
        if hud.haptics_enabled {
            0x0C30_26E0
        } else {
            0x1018_26E0
        },
        if hud.haptics_enabled {
            0x144A_3AF0
        } else {
            0x1A26_3CF0
        },
        if hud.haptics_enabled {
            GREEN_ACCENT
        } else {
            GLASS_BORDER
        },
        if hud.haptics_enabled {
            GREEN_ACCENT
        } else {
            TEXT_MUTED
        },
        S13,
        hov == Some(menu_layout::OnlinePauseButton::Haptics as u8),
    );
    draw_menu_button(
        b,
        layout.leave_btn,
        mode_str(hud, "LEAVE MATCH", "[L] LEAVE MATCH", "[L] LEAVE MATCH"),
        0x3610_14E6,
        0x5218_1DF2,
        RED_ACCENT,
        DOMINION_LABEL,
        S13,
        hov == Some(menu_layout::OnlinePauseButton::LeaveMatch as u8),
    );

    // Subtle map-lock info card + live side-switch / error feedback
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
    b.box_ui(note.x, note.y, note.w, note.h, n_bg, n_bd, BOX_CHIP);
    if hud.mp_notice_active {
        b.buf.len = 0;
        push_fixed_ascii(&mut b.buf, &hud.mp_notice_text);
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
fn draw_lobby_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    const BIOME_SHORT: [&str; 5] = ["CANYON", "CRYO", "VOLCANIC", "HIGHLAND", "DUSK"];
    const MODE_SHORT: [&str; 3] = ["OUTDOOR", "MIXED", "INDOOR"];

    let layout = menu_layout::LobbyLayout::from_logical(b.vw, b.vh, b.s);
    let m = layout.modal;
    let l = &hud.lobby;

    b.rect(0.0, 0.0, b.vw, b.vh, ca(DARK_PILL, 150), 0.0);
    b.box_ui(m.x, m.y, m.w, m.h, GLASS_DARK, CYAN_ACCENT, BOX_PANEL);
    b.rect(
        m.x + 20.0,
        m.y + 50.0,
        m.w - 40.0,
        1.5,
        ca(CYAN_ACCENT, 165),
        0.5,
    );
    b.rect(
        m.x + 20.0,
        m.y + m.h - 40.0,
        m.w - 40.0,
        1.0,
        ca(GLASS_BORDER, 110),
        0.0,
    );

    // Header: Title + live Google Cloud Run health badge
    b.txt(
        m.x + 20.0,
        m.y + 16.0,
        TEXT_WHITE,
        "ONLINE MULTIPLAYER LOBBY",
        S18,
    );
    b.buf.len = 0;
    let (h_bg, h_bd, h_col) = if l.server_online {
        b.buf.push_bytes(b"GOOGLE CLOUD // ONLINE // ");
        fmt_fixed_bytes(&mut b.buf, l.server_rtt_ms as f32, 0, 0, false, false);
        b.buf.push_bytes(b" MS");
        (0x092C_22E6, GREEN_ACCENT, GREEN_ACCENT)
    } else if l.server_checking {
        b.buf.push_bytes(b"GOOGLE CLOUD // CONNECTING...");
        (0x2B21_0DE6, AMBER_ACCENT, AMBER_ACCENT)
    } else {
        b.buf.push_bytes(b"GOOGLE CLOUD // OFFLINE");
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

    // Identity + Faction preference + Host Map Summary strip
    let touch_only = hud.is_touch_only();
    let side_lbl = if touch_only {
        match l.faction_pref {
            0 => "SIDE: VANGUARD",
            1 => "SIDE: DOMINION",
            _ => "SIDE: AUTO",
        }
    } else {
        match l.faction_pref {
            0 => "[F] SIDE: VANGUARD",
            1 => "[F] SIDE: DOMINION",
            _ => "[F] SIDE: AUTO",
        }
    };
    let (s_fill, s_hov, s_bd, s_txt) = match l.faction_pref {
        0 => (0x0B24_42E6, 0x143D_6BF2, VANGUARD_BLUE, VANGUARD_LABEL),
        1 => (0x360C_0EE6, 0x5216_1AF2, DOMINION_RED, DOMINION_LABEL),
        _ => (0x0B20_32E6, 0x1436_52F2, CYAN_ACCENT, CYAN_ACCENT),
    };
    draw_menu_button(
        b,
        layout.faction_btn,
        side_lbl,
        s_fill,
        s_hov,
        s_bd,
        s_txt,
        S11,
        l.hovered_btn == Some(menu_layout::LobbyButton::Faction as u8),
    );

    b.buf.len = 0;
    b.buf.push_bytes(b"CALLSIGN: ");
    push_fixed_ascii(&mut b.buf, &l.callsign);
    b.buf.push_bytes(b"  //  HOST: ");
    b.buf.push_bytes(hud.biome_label.as_bytes());
    b.buf.push_bytes(b" / ");
    b.buf.push_bytes(hud.density_label.as_bytes());
    b.buf.push_bytes(b" / ");
    b.buf.push_bytes(hud.map_size_label.as_bytes());
    b.flush(m.x + 286.0, m.y + 68.0, TEXT_MUTED, S11);

    // Left panel: Quick Play, Host Room, Join Code input, Back to Solo
    draw_menu_button(
        b,
        layout.quick_play_btn,
        if touch_only {
            "QUICK PLAY"
        } else {
            "[1] QUICK PLAY"
        },
        0x0C34_56E8,
        0x1652_84F5,
        CYAN_ACCENT,
        TEXT_WHITE,
        S15,
        l.hovered_btn == Some(menu_layout::LobbyButton::QuickPlay as u8),
    );
    draw_menu_button(
        b,
        layout.host_room_btn,
        if touch_only {
            "HOST ROOM"
        } else {
            "[2] HOST ROOM"
        },
        0x2D22_0CE8,
        0x4835_12F5,
        AMBER_ACCENT,
        AMBER_ACCENT,
        S15,
        l.hovered_btn == Some(menu_layout::LobbyButton::HostRoom as u8),
    );

    b.txt(
        layout.code_input_rect.x,
        layout.code_input_rect.y - 18.0,
        if l.code_focused {
            CYAN_ACCENT
        } else {
            TEXT_MUTED
        },
        if touch_only {
            if l.code_focused {
                "TYPE ROOM CODE"
            } else {
                "JOIN BY ROOM CODE"
            }
        } else if l.code_focused {
            "[3] TYPE ROOM CODE + [ENTER]"
        } else {
            "[3] JOIN BY ROOM CODE"
        },
        S11,
    );
    let cr = layout.code_input_rect;
    let code_bd = if l.code_focused {
        b.pulse_col(CYAN_ACCENT, false)
    } else if l.hovered_btn == Some(menu_layout::LobbyButton::CodeInput as u8) {
        CYAN_ACCENT
    } else {
        GLASS_BORDER
    };
    b.box_ui(cr.x, cr.y, cr.w, cr.h, 0x030B_18F0, code_bd, BOX_PANEL);
    b.buf.len = 0;
    let clen = (l.code_len as usize).min(l.code_input.len());
    if clen > 0 {
        push_fixed_ascii(&mut b.buf, &l.code_input[..clen]);
    }
    if l.code_focused && b.pulse >= 0.5 {
        b.buf.push(b'_');
    } else if clen == 0 && !l.code_focused {
        b.buf.push_bytes(b"CODE...");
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
        0x0D30_26E8,
        0x164E_3DF4,
        GREEN_ACCENT,
        GREEN_ACCENT,
        S13,
        l.hovered_btn == Some(menu_layout::LobbyButton::JoinCode as u8),
    );

    b.t1(
        layout.code_input_rect.x,
        layout.code_input_rect.y + 48.0,
        TEXT_MUTED,
        "REGION: GCP US-EAST1 // 20 HZ",
    );
    b.t1(
        layout.code_input_rect.x,
        layout.code_input_rect.y + 64.0,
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
        0x101A_2BE4,
        0x1B2D_4AF2,
        GLASS_BORDER,
        VANGUARD_LABEL,
        S12,
        l.hovered_btn == Some(menu_layout::LobbyButton::Back as u8),
    );

    // Right panel: Live Room Browser
    let bp = layout.browser_panel;
    b.box_ui(
        bp.x,
        bp.y,
        bp.w,
        bp.h,
        0x050E_1CE0,
        ca(CYAN_ACCENT, 130),
        BOX_PANEL,
    );
    b.buf.len = 0;
    b.buf.push_bytes(b"LIVE ROOM BROWSER (");
    fmt_fixed_bytes(&mut b.buf, l.rooms.len() as f32, 0, 0, false, false);
    b.buf.push(b')');
    b.flush(bp.x + 12.0, bp.y + 11.0, CYAN_ACCENT, S12);

    draw_menu_button(
        b,
        layout.refresh_btn,
        if touch_only { "REFRESH" } else { "[R] REFRESH" },
        0x0B24_3AE6,
        0x1540_62F2,
        CYAN_ACCENT,
        TEXT_WHITE,
        S10,
        l.hovered_btn == Some(menu_layout::LobbyButton::Refresh as u8),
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
            b.rect(rr.x, rr.y, rr.w, rr.h, bg, 2.5);
            b.rbox(
                rr.x,
                rr.y,
                rr.w,
                rr.h,
                if is_hov {
                    CYAN_ACCENT
                } else {
                    ca(GLASS_BORDER, 90)
                },
                2.5,
                if is_hov { 1.4 } else { 0.8 },
            );

            let ty = rr.y + 9.0;
            b.buf.len = 0;
            push_fixed_ascii(&mut b.buf, &room.code);
            b.flush(rr.x + 8.0, ty, CYAN_ACCENT, S12);

            let biome = BIOME_SHORT[(room.biome as usize).min(4)];
            let mode = MODE_SHORT[(room.density as usize).min(2)];
            b.txt(rr.x + 82.0, ty, TEXT_WHITE, biome, S11);
            b.txt(rr.x + 208.0, ty, TEXT_MUTED, mode, S11);

            b.buf.len = 0;
            fmt_fixed_bytes(&mut b.buf, room.players as f32, 0, 0, false, false);
            b.buf.push(b'/');
            fmt_fixed_bytes(
                &mut b.buf,
                room.max_players.max(1) as f32,
                0,
                0,
                false,
                false,
            );
            b.flush(rr.x + 308.0, ty, GREEN_ACCENT, S11);

            b.buf.len = 0;
            fmt_fixed_bytes(&mut b.buf, room.vanguard_tickets as f32, 0, 0, false, false);
            b.buf.push(b'-');
            fmt_fixed_bytes(&mut b.buf, room.dominion_tickets as f32, 0, 0, false, false);
            b.flush(rr.x + rr.w - 8.0, ty, AMBER_ACCENT, S11 | ALIGN_RIGHT);
        }
    }

    // Bottom status bar
    let st_col = if l.is_error {
        RED_ACCENT
    } else if l.connecting {
        AMBER_ACCENT
    } else if l.server_online {
        GREEN_ACCENT
    } else {
        TEXT_MUTED
    };
    b.buf.len = 0;
    push_fixed_ascii(&mut b.buf, &l.status_text);
    if b.buf.len == 0 {
        b.buf.push_bytes(b"READY");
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

/// Shared north-up full-field Tactical Map renderer used by both `draw_respawn_overlay` and
/// the live `[M]` / `[Tab]` expandable `draw_expanded_map` overlay (zero duplicated floorplan code).
#[inline(never)]
fn draw_tactical_map_contents(
    b: &mut HudBuilder<'_>,
    hud: &HudState,
    mc: respawn_layout::UiRect,
    selectable: bool,
    show_player: bool,
) {
    let pt = |n: crate::math::Vec2| (mc.x + n.x * mc.w, mc.y + n.y * mc.h);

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
        let gx = mc.x + mc.w * f;
        let gy = mc.y + mc.h * f;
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

    // Procedural Floorplan Schematics (Indoor Base OR Outdoor/Mixed Enterable Compounds)
    // + Outdoor Standalone Buildings & Corridor Routes
    if !hud.is_indoor_base {
        let cn = hud.respawn_corridor_count.min(hud.respawn_corridors.len());
        for &(a, b_pt) in &hud.respawn_corridors[..cn] {
            if (b_pt - a).length_squared() > 1e-4 {
                let (ax, ay) = pt(a);
                let (bx, by) = pt(b_pt);
                b.line(ax, ay, bx, by, 4.5, ca(CYAN_ACCENT, 34));
                b.line(ax, ay, bx, by, 1.5, ca(CYAN_ACCENT, 102));
            }
        }
        for r in &hud.map_buildings {
            let (x0, y0) = pt(crate::math::Vec2::new(r.min_x, r.min_z));
            let (x1, y1) = pt(crate::math::Vec2::new(r.max_x, r.max_z));
            let (w, h) = ((x1 - x0).max(2.5), (y1 - y0).max(2.5));
            b.rect(x0, y0, w, h, 0x1632_4CA8, 0.8);
            b.rbox(x0, y0, w, h, ca(CYAN_ACCENT, 130), 0.8, 0.9);
        }
    }
    if !hud.respawn_floorplan.is_empty() {
        for r in &hud.respawn_floorplan {
            let (x0, y0) = pt(crate::math::Vec2::new(r.min_x, r.min_z));
            let (x1, y1) = pt(crate::math::Vec2::new(r.max_x, r.max_z));
            let (w, h) = ((x1 - x0).max(2.0), (y1 - y0).max(2.0));
            let (fill, col, a) = FLOOR_STYLES[(r.kind as usize).min(4)];
            b.rect(x0, y0, w, h, fill, 1.0);
            b.rbox(x0, y0, w, h, ca(col, a), 1.0, 1.0);
        }

        // Launch Hangar Bay mouths (glowing mag-con portal bars + launch direction chevron)
        if hud.is_indoor_base {
            for &(p0, p1, fac) in hud.hangar_mouths.iter().flatten() {
                let (ax, ay) = pt(p0);
                let (bx, by) = pt(p1);
                let mcol = if fac == Faction::Vanguard {
                    CYAN_ACCENT
                } else {
                    DOMINION_RED
                };
                b.line(ax, ay, bx, by, 4.5, ca(mcol, 90));
                b.line(ax, ay, bx, by, 2.0, mcol);
                let dy = if p0.y < 0.5 { -1.0 } else { 1.0 };
                let (mx, my) = ((ax + bx) * 0.5, (ay + by) * 0.5);
                b.chevron(mx, my + dy * 5.5, 0.0, dy, 4.8, 1.5, mcol);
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
            let n0 = crate::math::Vec2::new(
                clamp(0.5 + x0 * inv_ext, 0.04, 0.96),
                clamp(0.5 + z0 * inv_ext, 0.04, 0.96),
            );
            let n1 = crate::math::Vec2::new(
                clamp(0.5 + x1 * inv_ext, 0.04, 0.96),
                clamp(0.5 + z1 * inv_ext, 0.04, 0.96),
            );
            let (ax, ay) = pt(n0);
            let (bx, by) = pt(n1);
            let col = blast_door_col(b, d.status);
            b.line(ax, ay, bx, by, if d.status == 2 { 2.0 } else { 3.0 }, col);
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
        let yaw = hud.camera_yaw_rad;
        let half_fov = 0.55;
        let cone_r = 28.0;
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
fn draw_expanded_map(b: &mut HudBuilder<'_>, hud: &HudState, accent: u32) {
    let (mw, mh) = (456.0, 432.0);
    let mx = (b.vw - mw) * 0.5;
    let my = 110.0;
    b.box_ui(mx, my, mw, mh, 0x040A_16DE, accent, BOX_PANEL);
    b.rect(mx + 14.0, my + 2.0, mw - 28.0, 2.0, CYAN_ACCENT, 1.0);

    let map_name = if hud.is_indoor_base && !hud.layout_label.is_empty() {
        hud.layout_label
    } else {
        hud.archetype_label
    };
    b.buf.len = 0;
    b.buf.push_bytes(b"TACTICAL MAP // ");
    b.buf.push_bytes(map_name.as_bytes());
    b.buf.push_bytes(
        mode_str(
            hud,
            " // TAP MAP TO CLOSE",
            " // [VIEW] CLOSE",
            " // [M/TAB] CLOSE",
        )
        .as_bytes(),
    );
    b.flush(mx + mw * 0.5, my + 10.5, CYAN_ACCENT, S10 | ALIGN_CENTER);

    let mc = respawn_layout::UiRect::new(mx + 12.0, my + 26.0, mw - 24.0, mh - 50.0);
    draw_tactical_map_contents(b, hud, mc, false, true);

    b.tc1(
        mx + mw * 0.5,
        my + mh - 16.0,
        TEXT_MUTED,
        if hud.is_touch_only() {
            if hud.is_indoor_base {
                "BLUE:ALLY  RED:FOE  DOOR:R/A/C"
            } else {
                "BLUE:ALLY  RED:FOE  ^:PAD/SHIP"
            }
        } else if hud.using_gamepad {
            if hud.is_indoor_base {
                "BLUE:ALLY  RED:FOE  DOOR:R/A/C  [VIEW] COLLAPSE"
            } else {
                "BLUE:ALLY  RED:FOE  ^:PAD/SHIP  [VIEW] COLLAPSE"
            }
        } else if hud.is_indoor_base {
            "BLUE:ALLY  RED:FOE  DOOR:R/A/C  [M/TAB] COLLAPSE"
        } else {
            "BLUE:ALLY  RED:FOE  ^:PAD/SHIP  [M/TAB] COLLAPSE"
        },
    );
}

#[inline(never)]
fn draw_death_attribution_card(
    b: &mut HudBuilder<'_>,
    kc: respawn_layout::UiRect,
    di: &crate::types::DeathAttribution,
) {
    const ELITE_GOLD: u32 = 0xFFD2_4DFA;
    const KILL_BG_DOM: u32 = 0x2B09_0CE8;
    const KILL_BG_VAN: u32 = 0x081F_38E8;
    const KILL_BG_HAZ: u32 = 0x291B_06E8;

    let (bg, accent, label_col) = match di.killer_faction {
        Faction::Dominion => (KILL_BG_DOM, DOMINION_RED, DOMINION_LABEL),
        Faction::Vanguard => (KILL_BG_VAN, CYAN_ACCENT, VANGUARD_LABEL),
        Faction::Neutral => (KILL_BG_HAZ, AMBER_ACCENT, AMBER_ACCENT),
    };

    b.box_ui(kc.x, kc.y, kc.w, kc.h, bg, accent, BOX_PANEL);
    b.rect(kc.x + 2.0, kc.y + 3.0, 4.5, kc.h - 6.0, accent, 1.0);
    b.rect(
        kc.x + kc.w - 5.0,
        kc.y + 6.0,
        2.0,
        kc.h - 12.0,
        ca(accent, 145),
        1.0,
    );

    let em_x = kc.x + 21.0;
    let em_y = kc.y + kc.h * 0.5;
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
    let pill_h = 22.0;
    let pill_y = kc.y + (kc.h - pill_h) * 0.5;
    if di.headshot {
        b.set_str("[HEADSHOT]");
        let bd = b.pulse_col(AMBER_ACCENT, false);
        let pw = b.text_box(
            badge_right,
            pill_y,
            pill_h,
            14.0,
            0x440D_0BEB,
            bd,
            AMBER_ACCENT,
            tb_meta(BOX_CHIP, ALIGN_RIGHT, 8),
        );
        badge_right -= pw + 8.0;
    }
    if di.is_human_player {
        b.set_str("[PLAYER]");
        let pw = b.text_box(
            badge_right,
            pill_y,
            pill_h,
            14.0,
            0x0C24_3EEB,
            CYAN_ACCENT,
            ELITE_GOLD,
            tb_meta(BOX_CHIP, ALIGN_RIGHT, 8),
        );
        badge_right -= pw + 8.0;
    }

    let text_x = kc.x + 38.0;
    let killer_bytes = if di.killer_len > 0 {
        di.killer_bytes()
    } else {
        b"UNKNOWN"
    };
    let avail_w = (badge_right - text_x - 10.0).max(120.0);
    let total_chars = 14 + killer_bytes.len();
    let use_s15 = b.measure_n(total_chars, 1.5) <= avail_w;
    let (head_sa, head_scale, head_y) = if use_s15 {
        (S15, 1.5, kc.y + 7.0)
    } else {
        (S13, 1.375, kc.y + 9.0)
    };
    b.txt(text_x, head_y, label_col, "ELIMINATED BY ", head_sa);
    let snapped = snap_text_scale(head_scale * b.s) / b.s;
    let prefix_adv = 14.0 * GLYPH_ADVANCE * snapped;
    b.buf.len = 0;
    b.buf.push_bytes(killer_bytes);
    b.flush(text_x + prefix_adv, head_y, TEXT_WHITE, head_sa);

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
    b.buf.len = 0;
    b.buf.push_bytes(cause_bytes);
    b.flush(
        text_x + (prefix.len() as f32) * GLYPH_ADVANCE * sub_snapped,
        sub_y,
        label_col,
        S10,
    );
}

#[inline(never)]
fn draw_respawn_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    let layout =
        respawn_layout::RespawnLayout::from_logical_for(b.vw, b.vh, b.s, hud.death_info.active);
    let m = layout.modal;

    // Translucent backdrop keeping live preview battle clearly visible behind the map modal
    b.rect(0.0, 0.0, b.vw, b.vh, ca(DARK_PILL, 116), 0.0);
    b.box_ui(m.x, m.y, m.w, m.h, GLASS_DARK, CYAN_ACCENT, BOX_PANEL);
    b.rect(m.x + 16.0, m.y + 2.0, m.w - 32.0, 2.0, CYAN_ACCENT, 1.0);
    b.txt(m.x + 18.0, m.y + 12.0, TEXT_WHITE, "REDEPLOYMENT", S20);

    // Header metadata (offline sector/archetype vs online room/side + [F] SWITCH SIDE pill)
    if hud.mp_online {
        if hud.mp_notice_active {
            b.buf.len = 0;
            push_fixed_ascii(&mut b.buf, &hud.mp_notice_text);
            b.flush(
                m.x + 178.0,
                m.y + 17.0,
                if hud.mp_notice_is_error {
                    AMBER_ACCENT
                } else {
                    GREEN_ACCENT
                },
                S10,
            );
        } else {
            b.buf.len = 0;
            b.buf.push_bytes(b"ROOM ");
            if hud.mp_room_code[0] != 0 {
                push_fixed_ascii(&mut b.buf, &hud.mp_room_code);
            } else {
                b.buf.push_bytes(b"----");
            }
            b.buf.push_bytes(b" // SIDE: ");
            b.buf.push_bytes(hud.player_faction.name().as_bytes());
            b.flush(
                m.x + 178.0,
                m.y + 17.0,
                faction_label_col(hud.player_faction),
                S10,
            );
        }
        let target_is_dom = hud.player_faction != Faction::Dominion;
        draw_menu_button(
            b,
            layout.switch_side_btn,
            if hud.is_touch_only() {
                if target_is_dom {
                    "SWITCH TO DOMINION"
                } else {
                    "SWITCH TO VANGUARD"
                }
            } else if target_is_dom {
                "[F] SWITCH TO DOMINION"
            } else {
                "[F] SWITCH TO VANGUARD"
            },
            if target_is_dom {
                0x3012_18E6
            } else {
                0x0B24_42E6
            },
            if target_is_dom {
                0x4A1B_24F2
            } else {
                0x1540_70F2
            },
            if target_is_dom {
                DOMINION_RED
            } else {
                VANGUARD_BLUE
            },
            if target_is_dom {
                DOMINION_LABEL
            } else {
                VANGUARD_LABEL
            },
            S11,
            hud.hovered_menu_btn == Some(1),
        );
    } else {
        b.buf.len = 0;
        b.buf.push_bytes(b"SECTOR ");
        b.buf.push_bytes(hud.sector_code.as_bytes());
        b.buf.push(b'-');
        fmt_fixed_bytes(&mut b.buf, hud.sector_num as f32, 0, 0, false, false);
        b.buf.push_bytes(b" // ");
        b.buf.push_bytes(hud.archetype_label.as_bytes());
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

    // -------------------------------------------------------------------------
    // Left Column: Interactive Holographic Tactical Battlefield Map
    // -------------------------------------------------------------------------
    let mp = layout.map_panel;
    let mc = layout.map_canvas;
    b.box_ui(
        mp.x,
        mp.y,
        mp.w,
        mp.h,
        GLASS_BG,
        ca(CYAN_ACCENT, 145),
        BOX_CHIP,
    );
    b.t1(mp.x + 10.0, mp.y + 8.0, CYAN_ACCENT, "TACTICAL MAP");
    b.txt(
        mp.x + mp.w - 10.0,
        mp.y + 8.0,
        TEXT_MUTED,
        hud.biome_label,
        S10 | ALIGN_RIGHT,
    );

    draw_tactical_map_contents(b, hud, mc, true, false);

    // Friendly Flagship [ORBIT] Selectable Orbital Hangar Badge (top-right inside map canvas)
    let ob = layout.orbital_badge;
    let orb_sel = hud.selected_spawn_cp == ORBITAL_SPAWN_ID;
    let orb_hov = hud.hovered_spawn_id == Some(ORBITAL_SPAWN_ID);
    let my_ship_name = crate::world::flagship_name(hud.player_faction);
    let my_fcol = faction_col(hud.player_faction);
    let my_lcol = faction_label_col(hud.player_faction);
    let my_accent = if hud.player_faction == Faction::Dominion {
        DOMINION_LABEL
    } else {
        CYAN_ACCENT
    };
    if hud.orbital_spawn_available {
        let (ob_bg, ob_bd, ob_style) = if orb_sel {
            (
                if hud.player_faction == Faction::Dominion {
                    0x4A14_1AEB
                } else {
                    0x1642_74EB
                },
                b.pulse_col(my_accent, false),
                BOX_PANEL,
            )
        } else if orb_hov {
            (
                if hud.player_faction == Faction::Dominion {
                    0x3610_14EB
                } else {
                    0x102E_54EB
                },
                TEXT_WHITE,
                BOX_CHIP,
            )
        } else {
            (
                if hud.player_faction == Faction::Dominion {
                    0x2409_0CE0
                } else {
                    0x0817_2CE0
                },
                my_fcol,
                BOX_CHIP,
            )
        };
        b.box_ui(ob.x, ob.y, ob.w, ob.h, ob_bg, ob_bd, ob_style);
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
        b.box_ui(
            ob.x,
            ob.y,
            ob.w,
            ob.h,
            GLASS_DARK,
            ca(DOMINION_RED, 110),
            BOX_CHIP,
        );
        b.t1(ob.x + 12.0, ob.y + 6.5, TEXT_MUTED, my_ship_name);
        b.t1(ob.x + 12.0, ob.y + 19.5, DOMINION_RED, "[ORBIT LOST]");
    }

    // Bottom Map Legend
    b.tc1(
        mp.x + mp.w * 0.5,
        mp.y + mp.h - 17.5,
        TEXT_MUTED,
        if hud.is_touch_only() {
            if hud.player_faction == Faction::Dominion {
                "RED:SPAWN  BLUE:FOE  TAP ZONE TO SELECT"
            } else {
                "BLUE:SPAWN  RED:FOE  TAP ZONE TO SELECT"
            }
        } else if hud.using_gamepad {
            if hud.player_faction == Faction::Dominion {
                "RED:SPAWN  BLUE:FOE  [DPAD/LS] ZONE  [LB/RB] CLASS"
            } else {
                "BLUE:SPAWN  RED:FOE  [DPAD/LS] ZONE  [LB/RB] CLASS"
            }
        } else if hud.mp_online {
            if hud.player_faction == Faction::Dominion {
                "RED:SPAWN  BLUE:FOE  CLICK/ARROWS  [F] SWITCH SIDE"
            } else {
                "BLUE:SPAWN  RED:FOE  CLICK/ARROWS  [F] SWITCH SIDE"
            }
        } else if hud.is_indoor_base {
            if hud.player_faction == Faction::Dominion {
                "FLOORPLAN  RED:SPAWN  BLUE:FOE  CLICK / A-I / ARROWS"
            } else {
                "FLOORPLAN  BLUE:SPAWN  RED:FOE  CLICK / A-I / ARROWS"
            }
        } else if hud.player_faction == Faction::Dominion {
            "RED:SPAWN  BLUE:FOE  ^:PAD  CLICK / A-I / ARROWS"
        } else {
            "BLUE:SPAWN  RED:FOE  ^:PAD  CLICK / A-I / ARROWS"
        },
    );

    // -------------------------------------------------------------------------
    // Right Column: Selected Zone Info + 6 Clickable Class Cards + Deploy CTA
    // -------------------------------------------------------------------------
    let zi = layout.zone_info;
    let is_orbital_sel = hud.selected_spawn_cp == ORBITAL_SPAWN_ID && hud.orbital_spawn_available;
    let sel_cp = hud.command_posts.get(hud.selected_spawn_cp);
    let (badge_txt, badge_col, zone_name) = if is_orbital_sel {
        if hud.player_faction == Faction::Dominion {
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
    } else if hud.player_faction == Faction::Dominion {
        ("READY", GREEN_ACCENT, "DOMINION FORWARD BASE")
    } else {
        ("READY", GREEN_ACCENT, "VANGUARD FORWARD BASE")
    };

    b.box_ui(zi.x, zi.y, zi.w, zi.h, GLASS_BG, badge_col, BOX_PANEL);
    b.t1(zi.x + 10.0, zi.y + 9.0, TEXT_MUTED, "DEPLOY ZONE");
    b.set_str(badge_txt);
    b.text_box(
        zi.x + zi.w - 10.0,
        zi.y + 6.0,
        14.0,
        12.0,
        GLASS_DARK,
        badge_col,
        badge_col,
        tb_meta(BOX_CHIP, ALIGN_RIGHT, 8),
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
        let cp_letter = CP_LABELS[hud.selected_spawn_cp.min(8)];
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
            cp_letter,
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

    const ELITE_GOLD: u32 = 0xFFD2_4DFA;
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
        b.box_ui(card.x, card.y, card.w, card.h, bg, bd, style);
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
        let role = crate::sim::shields::class_role_label(cls);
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
            role,
        );
        let bar_x = card.x + 8.0;
        let bar_y = card.y + 58.0;
        let bar_w = card.w - 16.0;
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
            let fprof = crate::world::FactionProfile::for_faction(hud.player_faction);
            let cls_hp = cls.max_health() * fprof.hp_mul;
            let cls_sh = cls.max_shield() * fprof.shield_mul;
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
            let hp_w = bar_w * saturate(cls_hp / 230.0);
            let sh_w = bar_w * saturate(cls_sh / 230.0);
            b.rect(bar_x, bar_y, bar_w, 4.0, TRACK_BG, 1.5);
            b.rect(bar_x, bar_y, hp_w, 4.0, GREEN_ACCENT, 1.5);
            b.rect(bar_x + hp_w + 1.0, bar_y, sh_w, 4.0, CYAN_ACCENT, 1.5);
        }
    }

    // Compact 2-Primary Loadout Selector Strip (clickable halves + [R] toggle)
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
        if sel_tier == AwardTier::Mk3 {
            ELITE_GOLD
        } else if sel_tier == AwardTier::Mk2 {
            CYAN_ACCENT
        } else {
            TEXT_MUTED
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
        let bg = if is_sel { 0x163A_66E6 } else { GLASS_DARK };
        b.box_ui(
            btn.x,
            btn.y,
            btn.w,
            btn.h,
            bg,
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

    // Bottom Deploy CTA Button
    let db = layout.deploy_btn;
    if hud.respawn_timer > 0.05 {
        b.box_ui(db.x, db.y, db.w, db.h, GLASS_DARK, AMBER_ACCENT, BOX_PANEL);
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
        b.box_ui(db.x, db.y, db.w, db.h, 0x123C_6AE8, cta_col, BOX_PANEL);
        b.rbox(db.x, db.y, db.w, db.h, cta_col, 3.0, 1.5);
        b.txt(
            db.x + db.w * 0.5,
            db.y + 20.5,
            TEXT_WHITE,
            mode_str(hud, "DEPLOY", "[A] DEPLOY", "[ENTER / CLICK] DEPLOY"),
            S13 | ALIGN_CENTER,
        );
    }
}

/// Borrowed view of the 6 active map configuration fields rendered by `draw_map_config_grid`
/// across both Single-Player Title and Multiplayer Intermission (PRD 063).
struct MapConfigView<'a> {
    density_label: &'a str,
    size_label: &'a str,
    terrain_label: &'a str,
    biome_label: &'a str,
    weather_label: &'a str,
    seed: u64,
    is_indoor: bool,
    locked: bool,
    touch: bool,
    gamepad: bool,
    mp_keys: bool,
}

const MAP_TILE_OPEN: u8 = 0;
const MAP_TILE_NA: u8 = 1;
const MAP_TILE_LOCKED: u8 = 2;

/// Draws a crisp 2-line interactive map configuration tile shared by Single-Player Title
/// and Multiplayer Intermission (PRD 053 & PRD 063).
#[inline(never)]
fn draw_map_config_tile(
    b: &mut HudBuilder<'_>,
    r: menu_layout::UiRect,
    key_lbl: &str,
    val_lbl: &str,
    tile_state: u8,
    hovered: bool,
) {
    let open = tile_state == MAP_TILE_OPEN;
    let (bg, bd, style) = if tile_state == MAP_TILE_LOCKED {
        (0x1612_0EE0, ca(AMBER_ACCENT, 115), BOX_CHIP)
    } else if tile_state == MAP_TILE_NA {
        (0x0712_22D6, ca(GLASS_BORDER, 115), BOX_CHIP)
    } else if hovered {
        (0x1642_6CF2, b.pulse_col(CYAN_ACCENT, false), BOX_PANEL)
    } else {
        (0x091A_30E6, ca(CYAN_ACCENT, 160), BOX_PANEL)
    };
    b.box_ui(r.x, r.y, r.w, r.h, bg, bd, style);
    if hovered && open {
        b.rbox(r.x, r.y, r.w, r.h, bd, 3.0, 1.5);
    }
    let compact = r.w < 168.0;
    let pad_x = if compact { 8.0 } else { 12.0 };
    let val_sa = if compact { S11 } else { S12 };
    let key_col = if tile_state == MAP_TILE_LOCKED {
        AMBER_ACCENT
    } else if tile_state == MAP_TILE_NA {
        TEXT_MUTED
    } else {
        CYAN_ACCENT
    };
    let val_col = if open { TEXT_WHITE } else { TEXT_MUTED };
    b.t1(r.x + pad_x, r.y + 7.0, key_col, key_lbl);
    if !val_lbl.is_empty() {
        b.txt(r.x + pad_x, r.y + 22.0, val_col, val_lbl, val_sa);
    }
    if open {
        let chev_x = r.x + r.w - if compact { 11.0 } else { 14.0 };
        b.chevron(
            chev_x,
            r.y + r.h * 0.5,
            1.0,
            0.0,
            if compact { 4.0 } else { 4.5 },
            1.6,
            if hovered { TEXT_WHITE } else { CYAN_ACCENT },
        );
    }
}

/// Renders all 6 map configuration tiles (`Mode`, `Size`, `Terrain/Layout`, `Biome`, `Weather`, `Seed`)
/// using the shared `MapConfigGrid` geometry for both Single-Player Title and Multiplayer Intermission.
#[inline(never)]
fn draw_map_config_grid(
    b: &mut HudBuilder<'_>,
    grid: &menu_layout::MapConfigGrid,
    view: &MapConfigView<'_>,
    hovered_field: Option<menu_layout::MapConfigField>,
) {
    let base_state = if view.locked {
        MAP_TILE_LOCKED
    } else {
        MAP_TILE_OPEN
    };
    let weather_state = if view.locked {
        MAP_TILE_LOCKED
    } else if view.is_indoor {
        MAP_TILE_NA
    } else {
        MAP_TILE_OPEN
    };
    let terrain_key = if view.touch {
        if view.is_indoor { "LAYOUT" } else { "TERRAIN" }
    } else if view.gamepad {
        if view.is_indoor {
            if view.mp_keys {
                "[DPAD U] LAYOUT"
            } else {
                "[DPAD D] LAYOUT"
            }
        } else {
            "[DPAD U] TERRAIN"
        }
    } else if view.is_indoor {
        if view.mp_keys {
            "[M] LAYOUT"
        } else {
            "[L] LAYOUT"
        }
    } else {
        "[M] TERRAIN"
    };
    let fields: [(menu_layout::MapConfigField, &str, &str, u8); 5] = [
        (
            menu_layout::MapConfigField::Mode,
            if view.touch {
                "MODE"
            } else if view.gamepad {
                "[DPAD R] MODE"
            } else {
                "[D] MODE"
            },
            view.density_label,
            base_state,
        ),
        (
            menu_layout::MapConfigField::Size,
            if view.touch {
                "SIZE"
            } else if view.gamepad {
                "[DPAD L] SIZE"
            } else {
                "[S] SIZE"
            },
            view.size_label,
            base_state,
        ),
        (
            menu_layout::MapConfigField::Terrain,
            terrain_key,
            view.terrain_label,
            base_state,
        ),
        (
            menu_layout::MapConfigField::Biome,
            if view.touch {
                "BIOME"
            } else if view.gamepad {
                "[Y] BIOME"
            } else {
                "[B] BIOME"
            },
            view.biome_label,
            base_state,
        ),
        (
            menu_layout::MapConfigField::Weather,
            if view.touch {
                "WEATHER"
            } else if view.gamepad {
                "[RB] WEATHER"
            } else {
                "[W] WEATHER"
            },
            if view.is_indoor {
                "INDOOR (N/A)"
            } else {
                view.weather_label
            },
            weather_state,
        ),
    ];
    for (field, key_lbl, val_lbl, state) in fields {
        draw_map_config_tile(
            b,
            grid.rect(field),
            key_lbl,
            val_lbl,
            state,
            hovered_field == Some(field),
        );
    }

    // Seed tile (formatted with zero heap allocation)
    let sr = grid.rect(menu_layout::MapConfigField::Seed);
    let s_hov = hovered_field == Some(menu_layout::MapConfigField::Seed);
    let seed_key = if view.touch {
        "SEED"
    } else if view.gamepad {
        "[X] SEED"
    } else {
        "[N] SEED"
    };
    draw_map_config_tile(b, sr, seed_key, "", base_state, s_hov);
    let compact = sr.w < 168.0;
    let pad_x = if compact { 8.0 } else { 12.0 };
    let val_sa = if compact { S11 } else { S12 };
    b.buf.len = 0;
    b.buf.push_bytes(b"SEED ");
    fmt_fixed_bytes(
        &mut b.buf,
        (view.seed % 1_000_000) as f32,
        0,
        0,
        false,
        false,
    );
    b.flush(
        sr.x + pad_x,
        sr.y + 22.0,
        if view.locked { TEXT_MUTED } else { TEXT_WHITE },
        val_sa,
    );
}

/// Online Between-Rounds Intermission Menu with live map/side customization, lock badge,
/// ready counter, and team roster (PRD 053).
#[inline(never)]
fn draw_online_intermission_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    let layout = menu_layout::IntermissionLayout::from_logical(b.vw, b.vh, b.s);
    let m = layout.modal;
    let cfg = hud.mp_room_config;
    let is_victory = hud.game_phase == GamePhase::Victory;
    let winning_fac = if is_victory {
        hud.player_faction
    } else {
        hud.player_faction.enemy()
    };
    let accent = faction_col(winning_fac);

    b.rect(0.0, 0.0, b.vw, b.vh, ca(DARK_PILL, 150), 0.0);
    b.box_ui(m.x, m.y, m.w, m.h, GLASS_DARK, accent, BOX_PANEL);
    b.rect(m.x + 18.0, m.y + 2.0, m.w - 36.0, 2.0, accent, 1.0);
    b.rect(
        m.x + 20.0,
        m.y + 72.0,
        m.w - 40.0,
        1.5,
        ca(CYAN_ACCENT, 155),
        0.5,
    );
    b.rect(
        m.x + 20.0,
        m.y + m.h - 46.0,
        m.w - 40.0,
        1.0,
        ca(GLASS_BORDER, 115),
        0.0,
    );

    // Header Left: Outcome + Subtitle + Match Stats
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

    // Header Right: Live Countdown & Ready Counter + Map Lock Status Badge
    let total_p = cfg.total_players.max(hud.mp_player_count).max(1);
    b.buf.len = 0;
    b.buf.push_bytes(b"NEXT ROUND IN ");
    fmt_fixed_bytes(&mut b.buf, cfg.intermission_secs as f32, 0, 0, false, false);
    b.buf.push_bytes(b"S // READY ");
    fmt_fixed_bytes(&mut b.buf, cfg.ready_count as f32, 0, 0, false, false);
    b.buf.push(b'/');
    fmt_fixed_bytes(&mut b.buf, total_p as f32, 0, 0, false, false);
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
    b.set_str(lk_txt);
    b.text_box(
        m.x + m.w - 20.0,
        m.y + 42.0,
        20.0,
        14.0,
        lk_bg,
        lk_bd,
        lk_col,
        tb_meta(BOX_CHIP, ALIGN_RIGHT, 8),
    );

    // Live Synced Next-Round Map Summary Strip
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
    b.box_ui(
        sb.x,
        sb.y,
        sb.w,
        sb.h,
        0x0715_28E8,
        ca(CYAN_ACCENT, 145),
        BOX_CHIP,
    );
    b.buf.len = 0;
    b.buf.push_bytes(biome_lbl.as_bytes());
    b.buf.push_bytes(b" // ");
    b.buf.push_bytes(terrain_lbl.as_bytes());
    b.buf.push_bytes(b" // ");
    b.buf.push_bytes(dens.label().as_bytes());
    b.buf.push_bytes(b" // ");
    b.buf.push_bytes(size_lbl.as_bytes());
    if !is_indoor {
        b.buf.push_bytes(b" // ");
        b.buf.push_bytes(weather_lbl.as_bytes());
    }
    b.buf.push_bytes(b" // SEED ");
    fmt_fixed_bytes(
        &mut b.buf,
        (cfg.seed % 1_000_000) as f32,
        0,
        0,
        false,
        false,
    );
    b.flush(
        sb.x + sb.w * 0.5,
        sb.y + 10.5,
        CYAN_ACCENT,
        S11 | ALIGN_CENTER,
    );

    // Left Column Header + shared 2x3 Map Customization Grid
    let lx = layout.map_grid.rect(menu_layout::MapConfigField::Mode).x;
    b.t1(lx, m.y + 125.0, CYAN_ACCENT, "NEXT ROUND MAP CONFIG");
    b.buf.len = 0;
    b.buf.push_bytes(b"ROOM ");
    if hud.mp_room_code[0] != 0 {
        push_fixed_ascii(&mut b.buf, &hud.mp_room_code);
    } else {
        b.buf.push_bytes(b"----");
    }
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
    draw_map_config_grid(
        b,
        &layout.map_grid,
        &cfg_view,
        menu_layout::IntermissionButton::hovered_map_field(hov),
    );

    // SWITCH SIDE button (always available!)
    let target_is_dom = hud.player_faction != Faction::Dominion;
    draw_menu_button(
        b,
        layout.switch_side_btn,
        if hud.is_touch_only() {
            if target_is_dom {
                "SWITCH SIDE: VANGUARD -> DOMINION"
            } else {
                "SWITCH SIDE: DOMINION -> VANGUARD"
            }
        } else if target_is_dom {
            "[F] SWITCH SIDE: VANGUARD -> DOMINION"
        } else {
            "[F] SWITCH SIDE: DOMINION -> VANGUARD"
        },
        if target_is_dom {
            0x2C11_18E6
        } else {
            0x0B24_42E6
        },
        if target_is_dom {
            0x481A_24F4
        } else {
            0x1642_72F4
        },
        if target_is_dom {
            DOMINION_RED
        } else {
            VANGUARD_BLUE
        },
        if target_is_dom {
            DOMINION_LABEL
        } else {
            VANGUARD_LABEL
        },
        S12,
        hov == Some(menu_layout::IntermissionButton::SwitchSide as u8),
    );

    // READY UP & LEAVE MATCH
    draw_menu_button(
        b,
        layout.ready_btn,
        if hud.is_touch_only() {
            if cfg.local_ready {
                "READY // WAITING"
            } else {
                "READY UP"
            }
        } else if cfg.local_ready {
            "[ENTER] READY // WAITING"
        } else {
            "[ENTER] READY UP"
        },
        if cfg.local_ready {
            0x0E3A_2CE8
        } else {
            0x143D_6BE8
        },
        if cfg.local_ready {
            0x165A_42F5
        } else {
            0x1D58_96F5
        },
        if cfg.local_ready {
            GREEN_ACCENT
        } else {
            CYAN_ACCENT
        },
        if cfg.local_ready {
            GREEN_ACCENT
        } else {
            TEXT_WHITE
        },
        S13,
        hov == Some(menu_layout::IntermissionButton::Ready as u8),
    );
    draw_menu_button(
        b,
        layout.leave_btn,
        mode_str(hud, "LEAVE MATCH", "[L] LEAVE MATCH", "[L] LEAVE MATCH"),
        0x3610_14E6,
        0x5218_1DF2,
        RED_ACCENT,
        DOMINION_LABEL,
        S12,
        hov == Some(menu_layout::IntermissionButton::LeaveMatch as u8),
    );

    // Right Column: Live Team Roster
    draw_mp_roster_panel(b, layout.roster_panel, hud, 10);

    // Live Notice / Sync Bar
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
    b.box_ui(nb.x, nb.y, nb.w, nb.h, nb_bg, nb_bd, BOX_CHIP);
    if hud.mp_notice_active {
        b.buf.len = 0;
        push_fixed_ascii(&mut b.buf, &hud.mp_notice_text);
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

fn draw_endgame_overlay(b: &mut HudBuilder<'_>, hud: &HudState) {
    if hud.mp_online {
        draw_online_intermission_overlay(b, hud);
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
    let winning_fac = if is_victory {
        hud.player_faction
    } else {
        hud.player_faction.enemy()
    };
    let accent = faction_col(winning_fac);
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
        0x143D_6BE6,
        0x1E5A_96F4,
        AMBER_ACCENT,
        AMBER_ACCENT,
        S13,
        hov == Some(menu_layout::EndgameButton::Rematch as u8),
    );
    draw_menu_button(
        b,
        layout.main_menu_btn,
        mode_str(hud, "MAIN MENU", "[B / Y] MAIN MENU", "[M / ESC] MAIN MENU"),
        0x0C1C_30E4,
        0x1735_57F4,
        CYAN_ACCENT,
        TEXT_WHITE,
        S13,
        hov == Some(menu_layout::EndgameButton::MainMenu as u8),
    );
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
            GamePhase::Paused,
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
    fn pause_overlay_emits_valid_centered_card_without_overflow() {
        for &(w, h) in &[(1280.0f32, 720.0f32), (1920.0f32, 1080.0f32)] {
            let s = clamp(h / 720.0, 0.75, 2.5);
            let hud = HudState {
                game_phase: GamePhase::Paused,
                show_telemetry: false,
                ..HudState::default()
            };
            let mut quads = Vec::new();
            build_hud_quads(&hud, Vec3::ZERO, w, h, 3.0, &mut quads);
            assert!(
                quads.len() > 80 && quads.len() < 800,
                "unexpected pause HUD quad count {} at {w}x{h}",
                quads.len()
            );
            for q in &quads {
                assert!(q.rect.iter().all(|v| v.is_finite()));
                assert!(q.color.iter().all(|v| v.is_finite()));
                assert!(q.params.iter().all(|v| v.is_finite()));
            }

            // Locate the centered 620x274 pause card via shared layout and verify all card glyphs sit cleanly inside
            let layout = menu_layout::PauseMenuLayout::from_screen(w, h);
            let card_x = layout.card.x * s;
            let card_y = layout.card.y * s;
            let card_w = layout.card.w * s;
            let card_h = layout.card.h * s;
            let mut card_glyphs = 0usize;
            for q in &quads {
                if q.params[0] == HUD_MODE_GLYPH && q.rect[1] >= card_y - 1.0 {
                    card_glyphs += 1;
                    assert!(
                        q.rect[0] >= card_x + 8.0 * s,
                        "pause glyph x={} overflowed left edge {} at {w}x{h}",
                        q.rect[0],
                        card_x
                    );
                    assert!(
                        q.rect[0] + q.rect[2] <= card_x + card_w - 8.0 * s,
                        "pause glyph right={} overflowed right edge {} at {w}x{h}",
                        q.rect[0] + q.rect[2],
                        card_x + card_w
                    );
                    assert!(
                        q.rect[1] + q.rect[3] <= card_y + card_h - 8.0 * s,
                        "pause glyph bottom={} overflowed card bottom {} at {w}x{h}",
                        q.rect[1] + q.rect[3],
                        card_y + card_h
                    );
                }
            }
            assert!(
                card_glyphs >= 105,
                "expected PAUSED title + 4 buttons + controls glyphs, got {card_glyphs}"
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
            assert!(
                label.bytes().all(|b| (32..=95).contains(&b)),
                "pause haptics label {label:?} must be pure uppercase ASCII 32..=95"
            );
        }

        for &(w, h) in &[(1280.0f32, 720.0f32), (1920.0f32, 1080.0f32)] {
            let s = clamp(h / 720.0, 0.75, 2.5);
            let layout = menu_layout::PauseMenuLayout::from_screen(w, h);
            let mut q_on = Vec::new();
            let mut q_off = Vec::new();
            build_hud_quads(
                &HudState {
                    game_phase: GamePhase::Paused,
                    haptics_enabled: true,
                    hovered_menu_btn: Some(menu_layout::PauseButton::Haptics as u8),
                    ..HudState::default()
                },
                Vec3::ZERO,
                w,
                h,
                1.0,
                &mut q_on,
            );
            build_hud_quads(
                &HudState {
                    game_phase: GamePhase::Paused,
                    haptics_enabled: false,
                    ..HudState::default()
                },
                Vec3::ZERO,
                w,
                h,
                1.0,
                &mut q_off,
            );
            // OFF label has 1 more glyph ("OFF" vs "ON") and no hover outline box
            let hb_x0 = layout.haptics_btn.x * s;
            let hb_y0 = layout.haptics_btn.y * s;
            let hb_x1 = (layout.haptics_btn.x + layout.haptics_btn.w) * s;
            let hb_y1 = (layout.haptics_btn.y + layout.haptics_btn.h) * s;
            let count_btn_glyphs = |qs: &[HudQuad]| {
                qs.iter()
                    .filter(|q| {
                        q.params[0] == HUD_MODE_GLYPH
                            && q.rect[0] >= hb_x0
                            && q.rect[0] + q.rect[2] <= hb_x1
                            && q.rect[1] >= hb_y0
                            && q.rect[1] + q.rect[3] <= hb_y1
                    })
                    .count()
            };
            let g_on = count_btn_glyphs(&q_on);
            let g_off = count_btn_glyphs(&q_off);
            assert!(
                g_on >= 12,
                "expected HAPTICS: ON glyphs inside button, got {g_on}"
            );
            assert_eq!(g_off, g_on + 1, "HAPTICS: OFF should render 1 extra glyph");
        }
    }

    #[test]
    fn endgame_overlay_renders_side_by_side_buttons_and_hover_cleanly() {
        for phase in [GamePhase::Victory, GamePhase::Defeat] {
            for hovered in [None, Some(0), Some(1)] {
                for &(w, h) in &[(1280.0f32, 720.0f32), (2560.0f32, 1440.0f32)] {
                    let s = clamp(h / 720.0, 0.75, 2.5);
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
                    let mut quads = Vec::new();
                    build_hud_quads(&hud, Vec3::ZERO, w, h, 4.0, &mut quads);
                    assert!(quads.len() > 80 && quads.len() < 1000);
                    let layout = menu_layout::EndgameLayout::from_screen(w, h);
                    let by = layout.banner.y * s;
                    let bh = layout.banner.h * s;
                    let mut rematch_glyphs = 0usize;
                    let mut menu_glyphs = 0usize;
                    let rb = layout.rematch_btn;
                    let mb = layout.main_menu_btn;
                    for q in &quads {
                        assert!(q.rect.iter().all(|v| v.is_finite()));
                        if q.params[0] == HUD_MODE_GLYPH && q.rect[1] >= by - 1.0 {
                            assert!(q.rect[1] + q.rect[3] <= by + bh - 4.0 * s);
                            if q.rect[0] >= rb.x * s
                                && q.rect[0] + q.rect[2] <= (rb.x + rb.w) * s
                                && q.rect[1] >= rb.y * s
                                && q.rect[1] + q.rect[3] <= (rb.y + rb.h) * s
                            {
                                rematch_glyphs += 1;
                            }
                            if q.rect[0] >= mb.x * s
                                && q.rect[0] + q.rect[2] <= (mb.x + mb.w) * s
                                && q.rect[1] >= mb.y * s
                                && q.rect[1] + q.rect[3] <= (mb.y + mb.h) * s
                            {
                                menu_glyphs += 1;
                            }
                        }
                    }
                    assert!(
                        rematch_glyphs >= 14,
                        "expected REMATCH button glyphs inside rect, got {rematch_glyphs}"
                    );
                    assert!(
                        menu_glyphs >= 14,
                        "expected MAIN MENU button glyphs inside rect, got {menu_glyphs}"
                    );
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
        use crate::types::IffMarker;
        let is_center_crosshair = |q: &HudQuad| {
            q.params[0] == HUD_MODE_LINE
                && ((q.rect[0] - 640.0).abs() < 30.0 && (q.rect[1] - 360.0).abs() < 30.0)
                && ((q.rect[2] - 640.0).abs() < 30.0 && (q.rect[3] - 360.0).abs() < 30.0)
        };

        // 1. Hostile target -> bright hostile red center crosshair
        let mut foe_hud = HudState {
            game_phase: GamePhase::Playing,
            in_ship: false,
            target_info: Some(TargetInfoHud {
                name: "DOMINION TROOPER",
                faction: Faction::Dominion,
                health_frac: 0.65,
                shield_frac: 0.25,
                distance_m: 38.0,
                closing_speed: 2.0,
                is_subsystem: false,
            }),
            ..HudState::default()
        };
        foe_hud.iff_markers.push(IffMarker {
            screen_pos: Vec2::new(0.42, 0.44),
            faction: Faction::Dominion,
            health_frac: 0.55,
            distance_m: 35.0,
            is_vehicle: false,
            is_aimed: false,
        });
        foe_hud.iff_markers.push(IffMarker {
            screen_pos: Vec2::new(0.32, 0.48),
            faction: Faction::Vanguard,
            health_frac: 0.90,
            distance_m: 24.0,
            is_vehicle: false,
            is_aimed: false,
        });
        let mut q_foe = Vec::new();
        build_hud_quads(&foe_hud, Vec3::ZERO, 1280.0, 720.0, 1.0, &mut q_foe);
        let hostile_lines = q_foe
            .iter()
            .filter(|q| {
                is_center_crosshair(q)
                    && q.color[0] > 0.95
                    && q.color[1] < 0.30
                    && q.color[2] < 0.30
            })
            .count();
        assert!(
            hostile_lines >= 4,
            "expected >= 4 bright hostile red crosshair arms, got {hostile_lines}"
        );

        // Overhead enemy red chevron + ally cyan chevron emitted near marker positions
        let has_enemy_chev = q_foe.iter().any(|q| {
            q.params[0] == HUD_MODE_LINE
                && (q.rect[2] - 0.42 * 1280.0).abs() < 3.0
                && (q.rect[3] - 0.44 * 720.0).abs() < 3.0
                && q.color[0] > 0.95
                && q.color[1] < 0.30
        });
        assert!(
            has_enemy_chev,
            "expected red downward overhead enemy chevron"
        );
        let has_ally_chev = q_foe.iter().any(|q| {
            q.params[0] == HUD_MODE_LINE
                && (q.rect[2] - 0.32 * 1280.0).abs() < 3.0
                && (q.rect[3] - (0.48 * 720.0 - 5.0)).abs() < 3.0
                && q.color[2] > 0.90
        });
        assert!(has_ally_chev, "expected cyan upward overhead ally chevron");

        // 2. Friendly ally target -> crisp allied blue-green crosshair + friendly diamond ring
        let ally_hud = HudState {
            game_phase: GamePhase::Playing,
            in_ship: false,
            target_info: Some(TargetInfoHud {
                name: "VANGUARD TROOPER",
                faction: Faction::Vanguard,
                health_frac: 0.90,
                shield_frac: 1.0,
                distance_m: 22.0,
                closing_speed: 0.0,
                is_subsystem: false,
            }),
            ..HudState::default()
        };
        let mut q_ally = Vec::new();
        build_hud_quads(&ally_hud, Vec3::ZERO, 1280.0, 720.0, 1.0, &mut q_ally);
        let ally_lines = q_ally
            .iter()
            .filter(|q| {
                is_center_crosshair(q)
                    && q.color[0] < 0.35
                    && q.color[1] > 0.90
                    && q.color[2] > 0.60
            })
            .count();
        assert!(
            ally_lines >= 4,
            "expected >= 4 allied blue-green crosshair arms, got {ally_lines}"
        );
        let has_ally_diamond = q_ally.iter().any(|q| {
            q.params[0] == HUD_MODE_DIAMOND
                && (q.rect[0] + q.rect[2] * 0.5 - 640.0).abs() < 1.0
                && (q.rect[1] + q.rect[3] * 0.5 - 360.0).abs() < 1.0
                && q.color[1] > 0.90
        });
        assert!(
            has_ally_diamond,
            "expected friendly blue-green diamond ring around center dot"
        );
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
                        && q.params[3] > 3.0 // left side (~1.25*PI = 3.93 rad)
                        && (q.color[0] > 0.15 || q.color[1] > 0.15) // fill, not dark track
                })
                .copied()
        };

        let mut hud = HudState {
            game_phase: GamePhase::Playing,
            in_ship: false,
            player_health: 85.0,
            player_max_health: 100.0,
            player_shield: 0.0,
            player_max_shield: 40.0,
            ..HudState::default()
        };
        let mut q_green = Vec::new();
        build_hud_quads(&hud, Vec3::ZERO, 1280.0, 720.0, 0.25, &mut q_green);
        let arc_g = find_hp_arc(&q_green, 60.0).expect("emerald HP arc at 85%");
        assert!(arc_g.color[1] > 0.85 && arc_g.color[0] < 0.35);

        // 2.0x bottom-right HP numeric headline (height ~ 14 px at 720p)
        assert!(
            q_green.iter().any(|q| {
                q.params[0] == HUD_MODE_GLYPH
                    && q.rect[0] > 1100.0
                    && q.rect[1] > 580.0
                    && q.rect[3] >= 13.5
                    && q.color[1] > 0.85
            }),
            "expected prominent 2.0x emerald HP headline in bottom-right cluster"
        );

        // Mid health (45%) -> Bright Amber HP arc
        hud.player_health = 45.0;
        let mut q_amber = Vec::new();
        build_hud_quads(&hud, Vec3::ZERO, 1280.0, 720.0, 0.25, &mut q_amber);
        let arc_a = find_hp_arc(&q_amber, 60.0).expect("amber HP arc at 45%");
        assert!(arc_a.color[0] > 0.90 && arc_a.color[1] > 0.65 && arc_a.color[2] < 0.35);

        // Critical health (20%) -> Pulsing Crimson HP arc + extra low-HP label beside left arc
        hud.player_health = 20.0;
        let mut q_red = Vec::new();
        build_hud_quads(&hud, Vec3::ZERO, 1280.0, 720.0, 0.25, &mut q_red);
        let arc_r = find_hp_arc(&q_red, 60.0).expect("crimson HP arc at 20%");
        assert!(arc_r.color[0] > 0.95 && arc_r.color[1] < 0.30 && arc_r.color[2] < 0.30);
        assert!(
            q_red.len() > q_green.len() + 4,
            "low health (< 35%) should emit pulsing HP numeric chip beside left vitality arc"
        );

        // Starfighter at 20% hull & 0 shields -> bold crimson hull HP arc at r = 69.5
        hud.in_ship = true;
        hud.player_health = 40.0;
        hud.player_max_health = 200.0;
        hud.player_shield = 0.0;
        let mut q_ship = Vec::new();
        build_hud_quads(&hud, Vec3::ZERO, 1280.0, 720.0, 0.25, &mut q_ship);
        let arc_ship = find_hp_arc(&q_ship, 69.5).expect("crimson starfighter hull HP arc");
        assert!(arc_ship.color[0] > 0.95 && arc_ship.color[1] < 0.30);
    }

    #[test]
    fn hover_tank_hud_emits_armor_reticle_cannon_arc_and_status_card() {
        let mut hud = HudState {
            game_phase: GamePhase::Playing,
            in_ship: false,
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
            target_info: Some(TargetInfoHud {
                name: "DOMINION HOVER TANK",
                faction: Faction::Dominion,
                health_frac: 0.62,
                shield_frac: 0.20,
                distance_m: 64.0,
                closing_speed: 8.0,
                is_subsystem: false,
            }),
            ..HudState::default()
        };
        let mut q_reloading = Vec::new();
        build_hud_quads(&hud, Vec3::ZERO, 1280.0, 720.0, 1.5, &mut q_reloading);
        assert!(q_reloading.len() > 140 && q_reloading.len() < 1800);
        for q in &q_reloading {
            assert!(q.rect.iter().all(|v| v.is_finite()));
            assert!(q.color.iter().all(|v| v.is_finite()));
            assert!(q.params.iter().all(|v| v.is_finite()));
        }

        // Armor bracket crosshair snaps HOSTILE RED when aiming at Dominion tank
        let hostile_reticle_lines = q_reloading
            .iter()
            .filter(|q| {
                q.params[0] == HUD_MODE_LINE
                    && (q.rect[0] - 640.0).abs() < 42.0
                    && (q.rect[1] - 360.0).abs() < 24.0
                    && q.color[0] > 0.95
                    && q.color[1] < 0.30
            })
            .count();
        assert!(
            hostile_reticle_lines >= 8,
            "expected >= 8 hostile-red armor bracket lines, got {hostile_reticle_lines}"
        );

        // Right-reticle outer Cannon reload arc at r = 68.0
        let has_cannon_arc = q_reloading.iter().any(|q| {
            q.params[0] == HUD_MODE_CIRCLE
                && (q.rect[2] - 136.0).abs() < 1.0
                && q.params[2] > 0.01
                && q.params[3] < 2.5
        });
        assert!(has_cannon_arc, "expected right-reticle Cannon reload arc");

        // Ready state also emits cleanly without NaN or overflow
        hud.secondary_cooldown = 0.0;
        let mut q_ready = Vec::new();
        build_hud_quads(&hud, Vec3::ZERO, 1280.0, 720.0, 1.5, &mut q_ready);
        assert!(q_ready.len() > 140 && q_ready.len() < 1800);
    }

    #[test]
    fn respawn_tactical_map_overlay_renders_cleanly_for_ground_and_orbital_selection() {
        use crate::types::RespawnMapDot;

        let mut cp_pos = [Vec2::ZERO; crate::terrain_math::MAX_CPS];
        cp_pos[..5].copy_from_slice(&[
            Vec2::new(0.50, 0.18),
            Vec2::new(0.22, 0.42),
            Vec2::new(0.50, 0.50),
            Vec2::new(0.78, 0.58),
            Vec2::new(0.50, 0.82),
        ]);
        let mut corrs = [(Vec2::ZERO, Vec2::ZERO); crate::terrain_math::MAX_CORRIDORS];
        corrs[..6].copy_from_slice(&[
            (cp_pos[0], cp_pos[2]),
            (cp_pos[2], cp_pos[4]),
            (cp_pos[0], cp_pos[1]),
            (cp_pos[1], cp_pos[2]),
            (cp_pos[4], cp_pos[3]),
            (cp_pos[3], cp_pos[2]),
        ]);
        let mut hud = HudState {
            game_phase: GamePhase::Respawn,
            selected_spawn_cp: 2,
            hovered_spawn_id: Some(1),
            orbital_spawn_available: true,
            respawn_timer: 1.6,
            respawn_cp_map_pos: cp_pos,
            respawn_cp_count: 5,
            respawn_corridors: corrs,
            respawn_corridor_count: 6,
            ..HudState::default()
        };
        let owners = [
            Faction::Vanguard,
            Faction::Vanguard,
            Faction::Vanguard,
            Faction::Dominion,
            Faction::Dominion,
        ];
        for (i, &owner) in owners.iter().enumerate() {
            hud.command_posts.push(CommandPostHud {
                id: i,
                name: "CENTRAL CITADEL",
                world_pos: Vec3::ZERO,
                screen_pos: None,
                owner,
                capture_progress: 0.0,
                contested: i == 2,
            });
        }
        hud.respawn_dots = vec![
            RespawnMapDot {
                map_pos: Vec2::new(0.46, 0.48),
                faction: Faction::Vanguard,
                kind: RadarBlipKind::Infantry,
            },
            RespawnMapDot {
                map_pos: Vec2::new(0.54, 0.52),
                faction: Faction::Dominion,
                kind: RadarBlipKind::HoverTank,
            },
            RespawnMapDot {
                map_pos: Vec2::new(0.42, 0.15),
                faction: Faction::Vanguard,
                kind: RadarBlipKind::Starfighter,
            },
        ];

        for &(w, h) in &[(1280.0f32, 720.0f32), (1920.0, 1080.0)] {
            let layout = respawn_layout::RespawnLayout::from_screen(w, h);
            let s = layout.scale;
            let mut q_ground = Vec::new();
            build_hud_quads(&hud, Vec3::ZERO, w, h, 2.0, &mut q_ground);
            assert!(
                q_ground.len() > 260 && q_ground.len() < 1800,
                "unexpected respawn quad count {} at {w}x{h}",
                q_ground.len()
            );
            for q in &q_ground {
                assert!(q.rect.iter().all(|v| v.is_finite()));
                assert!(q.color.iter().all(|v| v.is_finite()));
                assert!(q.params.iter().all(|v| v.is_finite()));
            }
            // Verify every modal glyph fits cleanly inside modal bounds without horizontal/vertical overflow
            let mx0 = layout.modal.x * s;
            let my0 = layout.modal.y * s;
            let mx1 = (layout.modal.x + layout.modal.w) * s;
            let my1 = (layout.modal.y + layout.modal.h) * s;
            let mut modal_glyphs = 0usize;
            for q in &q_ground {
                if q.params[0] == HUD_MODE_GLYPH && q.rect[1] >= my0 - 1.0 {
                    modal_glyphs += 1;
                    assert!(
                        q.rect[0] >= mx0 + 4.0 * s && q.rect[0] + q.rect[2] <= mx1 - 4.0 * s,
                        "respawn modal glyph X {:?} overflowed [{mx0}..{mx1}] at {w}x{h}",
                        q.rect
                    );
                    assert!(
                        q.rect[1] + q.rect[3] <= my1 - 4.0 * s,
                        "respawn modal glyph Y {:?} overflowed bottom {my1} at {w}x{h}",
                        q.rect
                    );
                }
            }
            assert!(modal_glyphs >= 180);

            // Orbital selection with timer == 0 and destroyed cruiser fallback also render cleanly
            let mut hud_orb = hud.clone();
            hud_orb.selected_spawn_cp = ORBITAL_SPAWN_ID;
            hud_orb.hovered_spawn_id = Some(ORBITAL_SPAWN_ID);
            hud_orb.respawn_timer = 0.0;
            let mut q_orb = Vec::new();
            build_hud_quads(&hud_orb, Vec3::ZERO, w, h, 2.5, &mut q_orb);
            assert!(q_orb.len() > 260 && q_orb.len() < 1800);

            hud_orb.orbital_spawn_available = false;
            hud_orb.selected_spawn_cp = 0;
            let mut q_lost = Vec::new();
            build_hud_quads(&hud_orb, Vec3::ZERO, w, h, 2.5, &mut q_lost);
            assert!(q_lost.len() > 240 && q_lost.len() < 1800);
        }
    }

    #[test]
    fn bonus_class_hud_redeployment_six_cards_and_playing_score_cloak_jet_indicators() {
        // 1. 2x3 six-class Redeployment screen: locked vs unlocked bonus states + zero overflow
        for &(score, u_jet, u_inf, cls) in &[
            (200u32, false, false, InfantryClass::Trooper),
            (450u32, true, false, InfantryClass::Jet),
            (820u32, true, true, InfantryClass::Infiltrator),
        ] {
            let mut hud = HudState {
                game_phase: GamePhase::Respawn,
                player_class: cls,
                player_score: score,
                unlocked_jet: u_jet,
                unlocked_infiltrator: u_inf,
                orbital_spawn_available: true,
                ..HudState::default()
            };
            hud.command_posts.push(CommandPostHud {
                id: 0,
                name: "VANGUARD FORWARD BASE",
                world_pos: Vec3::ZERO,
                screen_pos: None,
                owner: Faction::Vanguard,
                capture_progress: 1.0,
                contested: false,
            });
            for &(w, h) in &[(1280.0f32, 720.0f32), (1920.0, 1080.0)] {
                let layout = respawn_layout::RespawnLayout::from_screen(w, h);
                let s = layout.scale;
                let mut quads = Vec::new();
                build_hud_quads(&hud, Vec3::ZERO, w, h, 1.5, &mut quads);
                assert!(quads.len() > 260 && quads.len() < 2000);
                let mx0 = layout.modal.x * s;
                let my0 = layout.modal.y * s;
                let mx1 = (layout.modal.x + layout.modal.w) * s;
                let my1 = (layout.modal.y + layout.modal.h) * s;
                for q in &quads {
                    assert!(q.rect.iter().all(|v| v.is_finite()));
                    if q.params[0] == HUD_MODE_GLYPH && q.rect[1] >= my0 - 1.0 {
                        assert!(
                            q.rect[0] >= mx0 + 4.0 * s && q.rect[0] + q.rect[2] <= mx1 - 4.0 * s,
                            "6-card modal glyph X {:?} overflowed at {w}x{h} score={score}",
                            q.rect
                        );
                        assert!(q.rect[1] + q.rect[3] <= my1 - 4.0 * s);
                    }
                }
            }
        }

        // 2. Playing HUD: Score/Next Unlock readout, 6-slot CP footer, active CLOAK bar, and JET fuel arc
        let base_hud = HudState {
            game_phase: GamePhase::Playing,
            player_class: InfantryClass::Trooper,
            player_score: 320,
            jet_fuel: 1.0,
            cloak_frac: 0.0,
            can_switch_class: true,
            ..HudState::default()
        };
        let mut q_base = Vec::new();
        build_hud_quads(&base_hud, Vec3::ZERO, 1280.0, 720.0, 1.0, &mut q_base);

        // Active Infiltrator Cloak emits extra center CLOAK bar + outer right arc
        let cloak_hud = HudState {
            player_class: InfantryClass::Infiltrator,
            player_score: 800,
            unlocked_jet: true,
            unlocked_infiltrator: true,
            cloak_frac: 0.72,
            ..base_hud.clone()
        };
        let mut q_cloak = Vec::new();
        build_hud_quads(&cloak_hud, Vec3::ZERO, 1280.0, 720.0, 1.0, &mut q_cloak);
        assert!(
            q_cloak.len() > q_base.len() + 6,
            "active cloak must emit CLOAK reticle bar & arc"
        );
        assert!(
            q_cloak.iter().any(|q| {
                q.params[0] == HUD_MODE_CIRCLE
                    && (q.rect[2] - 136.0).abs() < 1.0
                    && q.params[2] > 0.01
                    && q.params[3] < 2.5
            }),
            "active cloak must emit right flanking arc at r=68"
        );

        // Jet Specialist emits readable JET fuel flanking arc & status bar
        let jet_hud = HudState {
            player_class: InfantryClass::Jet,
            player_score: 520,
            unlocked_jet: true,
            jet_fuel: 0.65,
            cloak_frac: 0.0,
            ..base_hud
        };
        let mut q_jet = Vec::new();
        build_hud_quads(&jet_hud, Vec3::ZERO, 1280.0, 720.0, 1.0, &mut q_jet);
        assert!(
            q_jet.iter().any(|q| {
                q.params[0] == HUD_MODE_CIRCLE
                    && (q.rect[2] - 136.0).abs() < 1.0
                    && q.params[2] > 0.01
                    && q.params[3] < 2.5
            }),
            "Jet Specialist must emit right flanking JET fuel arc at r=68"
        );
    }

    #[test]
    fn hud_and_respawn_scale_cleanly_for_3_6_and_9_command_posts_without_overlap() {
        for cp_n in [3usize, 6, 9] {
            let mut cp_pos = [Vec2::ZERO; crate::terrain_math::MAX_CPS];
            let mut cps = Vec::with_capacity(cp_n);
            for (i, slot) in cp_pos.iter_mut().enumerate().take(cp_n) {
                let frac = (i as f32) / ((cp_n - 1) as f32);
                *slot = Vec2::new(0.18 + (i % 3) as f32 * 0.30, 0.16 + frac * 0.68);
                cps.push(CommandPostHud {
                    id: i,
                    name: "NORTH VAULT",
                    world_pos: Vec3::new((i as f32 - 4.0) * 40.0, 24.0, 0.0),
                    screen_pos: Some(Vec3::new(0.15 + frac * 0.70, 0.45, 0.5)),
                    owner: if i == 0 {
                        Faction::Vanguard
                    } else if i == cp_n - 1 {
                        Faction::Dominion
                    } else {
                        Faction::Neutral
                    },
                    capture_progress: 0.0,
                    contested: i == cp_n / 2,
                });
            }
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
                    selected_spawn_cp: 0,
                    ..HudState::default()
                };
                for &(w, h) in &[(1280.0f32, 720.0f32), (1920.0, 1080.0)] {
                    let mut quads = Vec::new();
                    build_hud_quads(&hud, Vec3::ZERO, w, h, 1.5, &mut quads);
                    assert!(!quads.is_empty());
                    for q in &quads {
                        assert!(q.rect.iter().all(|v| v.is_finite()));
                        assert!(q.color.iter().all(|v| v.is_finite()));
                        assert!(q.params.iter().all(|v| v.is_finite()));
                    }
                    // On Playing/Respawn top bar, all CP diamonds must stay cleanly inside [-92..+92]
                    // logical offset from screen center so they NEVER overlap score counters at +-98!
                    if phase != GamePhase::Title {
                        let s = clamp(h / 720.0, 0.75, 2.5);
                        let cx = w * 0.5;
                        for q in &quads {
                            if q.params[0] == HUD_MODE_DIAMOND
                                && (q.rect[1] + q.rect[3] * 0.5 - 56.0 * s).abs() < 4.0 * s
                                && q.params[1] < 0.01
                            {
                                let left = q.rect[0];
                                let right = q.rect[0] + q.rect[2];
                                assert!(
                                    left >= cx - 94.0 * s && right <= cx + 94.0 * s,
                                    "{cp_n} CPs top-bar diamond [{left}..{right}] overlaps score counters (cx={cx}, s={s})"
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
        use crate::math::Vec2;
        use crate::types::{BlastDoorHud, FloorplanRect, MinimapBox};

        // Indoor Base with rooms & corridors extending well past the 110m radar radius + doors
        let mut indoor_hud = HudState {
            game_phase: GamePhase::Playing,
            is_indoor_base: true,
            radar_range: 110.0,
            radar_player_pos: Vec2::new(12.0, -8.0),
            floorplan_rects: vec![
                FloorplanRect {
                    min_x: -18.0,
                    min_z: -18.0,
                    max_x: 18.0,
                    max_z: 18.0,
                    kind: 1,
                },
                FloorplanRect {
                    min_x: -140.0,
                    min_z: -6.0,
                    max_x: 140.0,
                    max_z: 6.0,
                    kind: 0,
                },
                FloorplanRect {
                    min_x: -6.0,
                    min_z: -150.0,
                    max_x: 6.0,
                    max_z: 150.0,
                    kind: 0,
                },
                FloorplanRect {
                    min_x: 60.0,
                    min_z: 40.0,
                    max_x: 135.0,
                    max_z: 115.0,
                    kind: 3,
                },
            ],
            blast_doors: vec![
                BlastDoorHud {
                    x: 18.0,
                    z: 0.0,
                    half_w: 4.0,
                    axis_x: false,
                    status: 0,
                    open_frac: 0.0,
                },
                BlastDoorHud {
                    x: 12.0,
                    z: 96.0,
                    half_w: 8.0,
                    axis_x: true,
                    status: 1,
                    open_frac: 0.5,
                },
                BlastDoorHud {
                    x: -95.0,
                    z: -8.0,
                    half_w: 8.0,
                    axis_x: false,
                    status: 2,
                    open_frac: 1.0,
                },
            ],
            ..HudState::default()
        };

        // Outdoor with rotated building footprints extending across the rim
        let mut outdoor_hud = HudState {
            game_phase: GamePhase::Playing,
            is_indoor_base: false,
            radar_range: 360.0,
            minimap_boxes: vec![
                MinimapBox {
                    rel_x: 240.0,
                    rel_z: -240.0,
                    half_x: 60.0,
                    half_z: 45.0,
                    ux: 0.8,
                    uy: 0.6,
                    kind: 5,
                },
                MinimapBox {
                    rel_x: 10.0,
                    rel_z: -340.0,
                    half_x: 40.0,
                    half_z: 40.0,
                    ux: core::f32::consts::FRAC_1_SQRT_2,
                    uy: -core::f32::consts::FRAC_1_SQRT_2,
                    kind: 5,
                },
                MinimapBox {
                    rel_x: 40.0,
                    rel_z: -60.0,
                    half_x: 10.0,
                    half_z: 10.0,
                    ux: 1.0,
                    uy: 0.0,
                    kind: 6,
                },
            ],
            ..HudState::default()
        };

        let yaws = [0.0f32, 0.41, 1.13, PI * 0.5, 2.35, PI, PI * 1.5, 5.89];
        for &(w, h) in &[(1280.0f32, 720.0f32), (1920.0, 1080.0)] {
            let s = clamp(h / 720.0, 0.75, 2.5);
            let (rcx, rcy, rr) = (92.0 * s, (h / s - 98.0) * s, 72.0 * s);

            for &yaw in &yaws {
                indoor_hud.camera_yaw_rad = yaw;
                outdoor_hud.camera_yaw_rad = yaw;

                for (label, hud_ref) in [("indoor", &indoor_hud), ("outdoor", &outdoor_hud)] {
                    let mut quads = Vec::new();
                    build_hud_quads(hud_ref, Vec3::ZERO, w, h, 1.0, &mut quads);

                    let mut radar_lines = 0usize;
                    for q in &quads {
                        if q.params[0] != HUD_MODE_LINE {
                            continue;
                        }
                        let (x0, y0, x1, y1) = (q.rect[0], q.rect[1], q.rect[2], q.rect[3]);
                        let mx = (x0 + x1) * 0.5;
                        let my = (y0 + y1) * 0.5;
                        // Filter to lines in the bottom-left radar zone
                        if mx < 185.0 * s && my > (h - 190.0 * s) {
                            radar_lines += 1;
                            let hw = q.params[1];
                            let d0 = ((x0 - rcx).powi(2) + (y0 - rcy).powi(2)).sqrt() + hw;
                            let d1 = ((x1 - rcx).powi(2) + (y1 - rcy).powi(2)).sqrt() + hw;
                            assert!(
                                d0 <= rr + 0.5 * s && d1 <= rr + 0.5 * s,
                                "{label} radar line leaked outside circle (r={rr}) at yaw={yaw} {w}x{h}: d0={d0}, d1={d1}"
                            );
                        }
                    }
                    assert!(
                        radar_lines >= 12,
                        "{label} radar must emit clipped geometry lines (got {radar_lines})"
                    );
                }
            }
        }
    }

    #[test]
    fn expanded_tactical_map_renders_cleanly_in_indoor_7cp_9cp_and_outdoor_without_overflow() {
        use crate::math::Vec2;
        use crate::types::{BlastDoorHud, FloorplanRect, RespawnMapDot};

        for (is_indoor, cp_n, layout_lbl) in [
            (true, 7usize, "RING COMPLEX"),
            (true, 9usize, "RESEARCH LABYRINTH"),
            (false, 5usize, ""),
        ] {
            let mut cp_pos = [Vec2::ZERO; crate::terrain_math::MAX_CPS];
            let mut cps = Vec::with_capacity(cp_n);
            for (i, slot) in cp_pos.iter_mut().enumerate().take(cp_n) {
                let frac = (i as f32) / ((cp_n - 1) as f32);
                *slot = Vec2::new(0.18 + (i % 3) as f32 * 0.30, 0.14 + frac * 0.72);
                cps.push(CommandPostHud {
                    id: i,
                    name: "CENTRAL ATRIUM",
                    world_pos: Vec3::new((i as f32 - 3.0) * 28.0, 24.0, 0.0),
                    screen_pos: None,
                    owner: if i == 0 {
                        Faction::Vanguard
                    } else if i == cp_n - 1 {
                        Faction::Dominion
                    } else {
                        Faction::Neutral
                    },
                    capture_progress: 0.0,
                    contested: i == cp_n / 2,
                });
            }

            let base_hud = HudState {
                game_phase: GamePhase::Playing,
                map_expanded: false,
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
                        FloorplanRect {
                            min_x: 0.35,
                            min_z: 0.35,
                            max_x: 0.65,
                            max_z: 0.65,
                            kind: 1,
                        },
                        FloorplanRect {
                            min_x: 0.38,
                            min_z: 0.08,
                            max_x: 0.62,
                            max_z: 0.24,
                            kind: 2,
                        },
                    ]
                } else {
                    Vec::new()
                },
                map_buildings: if !is_indoor {
                    vec![FloorplanRect {
                        min_x: 0.42,
                        min_z: 0.44,
                        max_x: 0.52,
                        max_z: 0.54,
                        kind: 5,
                    }]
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
                        BlastDoorHud {
                            x: 0.0,
                            z: -24.0,
                            half_w: 3.2,
                            axis_x: true,
                            status: 0,
                            open_frac: 0.0,
                        },
                        BlastDoorHud {
                            x: 24.0,
                            z: 0.0,
                            half_w: 3.2,
                            axis_x: false,
                            status: 1,
                            open_frac: 0.5,
                        },
                        BlastDoorHud {
                            x: 0.0,
                            z: 24.0,
                            half_w: 3.2,
                            axis_x: true,
                            status: 2,
                            open_frac: 1.0,
                        },
                    ]
                } else {
                    Vec::new()
                },
                respawn_dots: vec![
                    RespawnMapDot {
                        map_pos: Vec2::new(0.42, 0.48),
                        faction: Faction::Vanguard,
                        kind: RadarBlipKind::Infantry,
                    },
                    RespawnMapDot {
                        map_pos: Vec2::new(0.58, 0.52),
                        faction: Faction::Dominion,
                        kind: RadarBlipKind::Infantry,
                    },
                ],
                ..HudState::default()
            };

            let mut exp_hud = base_hud.clone();
            exp_hud.map_expanded = true;

            for &(w, h) in &[(1280.0f32, 720.0f32), (1920.0, 1080.0)] {
                let s = clamp(h / 720.0, 0.75, 2.5);
                let mut q_base = Vec::new();
                let mut q_exp = Vec::new();
                build_hud_quads(&base_hud, Vec3::ZERO, w, h, 1.5, &mut q_base);
                build_hud_quads(&exp_hud, Vec3::ZERO, w, h, 1.5, &mut q_exp);

                assert!(
                    q_exp.len() > q_base.len() + 80,
                    "expanded tactical map must emit rich overlay quads ({} vs {})",
                    q_exp.len(),
                    q_base.len()
                );

                // Every quad inside the centered [mx..mx+mw, 110..542] expanded overlay must stay
                // strictly within panel bounds and never overlap the top Conquest bar (y <= 99)!
                let vw = w / s;
                let mx0 = ((vw - 456.0) * 0.5) * s;
                let mx1 = ((vw + 456.0) * 0.5) * s;
                let my0 = 110.0 * s;
                let my1 = (110.0 + 432.0) * s;
                let mut has_fov_arc = false;
                let mut panel_glyphs = 0usize;
                for q in &q_exp {
                    assert!(q.rect.iter().all(|v| v.is_finite()));
                    assert!(q.color.iter().all(|v| v.is_finite()));
                    assert!(q.params.iter().all(|v| v.is_finite()));
                    if q.params[0] == HUD_MODE_CIRCLE
                        && (q.rect[2] - 56.0 * s).abs() < 1.5 * s
                        && q.params[2] > 0.10
                    {
                        has_fov_arc = true;
                    }
                    if q.params[0] == HUD_MODE_GLYPH
                        && q.rect[1] >= my0 - 1.0
                        && q.rect[1] <= my1 + 1.0
                        && q.rect[0] >= mx0 - 24.0 * s
                        && q.rect[0] <= mx1 + 24.0 * s
                    {
                        panel_glyphs += 1;
                        assert!(
                            q.rect[0] >= mx0 + 4.0 * s && q.rect[0] + q.rect[2] <= mx1 - 4.0 * s,
                            "expanded map glyph X {:?} overflowed [{mx0}..{mx1}] at {w}x{h}",
                            q.rect
                        );
                        assert!(
                            q.rect[1] >= my0 + 2.0 * s && q.rect[1] + q.rect[3] <= my1 - 2.0 * s,
                            "expanded map glyph Y {:?} overflowed [{my0}..{my1}] at {w}x{h}",
                            q.rect
                        );
                    }
                }
                assert!(
                    panel_glyphs >= 60,
                    "expanded map must emit header, CP labels, and legend glyphs (got {panel_glyphs})"
                );
                assert!(
                    has_fov_arc,
                    "expanded tactical map must emit player FOV cone arc at {w}x{h}"
                );
            }
        }
    }

    #[test]
    fn hud_gamepad_prompts_are_pure_ascii_non_overlapping_and_preserve_keyboard_mode() {
        let phases = [
            (GamePhase::Title, false, false),
            (GamePhase::Playing, false, false),
            (GamePhase::Playing, true, false),
            (GamePhase::Playing, false, true),
            (GamePhase::Paused, false, false),
            (GamePhase::Respawn, false, false),
            (GamePhase::Victory, false, false),
            (GamePhase::Defeat, false, false),
        ];

        for (phase, in_ship, in_tank) in phases {
            let mut kb_hud = HudState {
                game_phase: phase,
                in_ship,
                in_tank,
                interact_prompt: Some("[E] BOARD STARFIGHTER".to_string()),
                orbital_spawn_available: true,
                gamepad_connected: false,
                using_gamepad: false,
                ..HudState::default()
            };
            kb_hud.command_posts.push(CommandPostHud {
                id: 0,
                name: "VANGUARD FORWARD BASE",
                world_pos: Vec3::ZERO,
                screen_pos: None,
                owner: Faction::Vanguard,
                capture_progress: 1.0,
                contested: false,
            });
            let mut gp_hud = kb_hud.clone();
            gp_hud.gamepad_connected = true;
            gp_hud.using_gamepad = true;

            for &(w, h) in &[(1280.0f32, 720.0f32), (1920.0, 1080.0)] {
                let mut q_kb = Vec::new();
                let mut q_gp = Vec::new();
                build_hud_quads(&kb_hud, Vec3::ZERO, w, h, 1.5, &mut q_kb);
                build_hud_quads(&gp_hud, Vec3::ZERO, w, h, 1.5, &mut q_gp);

                assert!(!q_kb.is_empty() && !q_gp.is_empty());
                assert!(
                    q_gp.len() != q_kb.len()
                        || q_gp
                            .iter()
                            .zip(q_kb.iter())
                            .any(|(a, b)| a.uv_rect != b.uv_rect),
                    "using_gamepad == true must change HUD prompts in phase {phase:?} (ship={in_ship}, tank={in_tank})"
                );

                // Every glyph/quad in gamepad mode must stay finite and within screen bounds
                let s = clamp(h / 720.0, 0.75, 2.5);
                for q in &q_gp {
                    assert!(q.rect.iter().all(|v| v.is_finite()));
                    assert!(q.color.iter().all(|v| v.is_finite()));
                    assert!(q.params.iter().all(|v| v.is_finite()));
                    if q.params[0] == HUD_MODE_GLYPH {
                        assert!(
                            q.rect[0] >= -1.0 && q.rect[0] + q.rect[2] <= w + 1.0,
                            "gamepad glyph X {:?} overflowed width {w} in {phase:?}",
                            q.rect
                        );
                        assert!(
                            q.rect[1] >= -1.0 && q.rect[1] + q.rect[3] <= h + 1.0,
                            "gamepad glyph Y {:?} overflowed height {h} in {phase:?}",
                            q.rect
                        );
                    }
                }

                // Status cluster footer glyphs must stay strictly inside the 286-logical-px panel
                if phase == GamePhase::Playing {
                    let px0 = (w / s - 302.0) * s;
                    let px1 = px0 + 286.0 * s;
                    let py0 = (h / s - 164.0) * s;
                    for q in &q_gp {
                        if q.params[0] == HUD_MODE_GLYPH
                            && q.rect[0] >= px0 - 2.0
                            && q.rect[1] >= py0 - 2.0
                        {
                            assert!(
                                q.rect[0] + q.rect[2] <= px1 - 4.0 * s,
                                "status cluster glyph {:?} overflowed panel right {px1} at {w}x{h}",
                                q.rect
                            );
                        }
                    }
                }

                // Pause card glyphs must still sit cleanly inside the 620x274 Pause card
                if phase == GamePhase::Paused {
                    let p_layout = menu_layout::PauseMenuLayout::from_screen(w, h);
                    let card_x = p_layout.card.x * s;
                    let card_y = p_layout.card.y * s;
                    let card_w = p_layout.card.w * s;
                    let card_h = p_layout.card.h * s;
                    for q in &q_gp {
                        if q.params[0] == HUD_MODE_GLYPH && q.rect[1] >= card_y - 1.0 {
                            assert!(q.rect[0] >= card_x + 8.0 * s);
                            assert!(q.rect[0] + q.rect[2] <= card_x + card_w - 8.0 * s);
                            assert!(q.rect[1] + q.rect[3] <= card_y + card_h - 8.0 * s);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn prd033_hud_weapon_badge_spool_charge_arc_and_redeploy_selector_fit_cleanly() {
        for &(w, h) in &[(1280.0f32, 720.0f32), (1920.0, 1080.0), (2560.0, 1440.0)] {
            // 1. Playing HUD with MK III Rotary Chaingun + active spool arc + Award alert
            let mut hud = HudState {
                game_phase: GamePhase::Playing,
                player_class: InfantryClass::Heavy,
                weapon_variant: WeaponVariant::PrimaryA,
                weapon_name: "ROTARY CHAINGUN",
                weapon_tier: AwardTier::Mk3,
                weapon_mastery_pts: 640,
                weapon_charge: 0.72,
                weapon_charge_is_spool: true,
                class_mastery: [0, 640, 0, 0, 0, 0],
                ..HudState::default()
            };
            hud.combat_alerts.push(CombatAlert {
                text: "ELITE AWARD // MK III ROTARY CHAINGUN",
                severity: AlertSeverity::Award,
                pulse: 0.9,
            });
            let mut quads = Vec::new();
            build_hud_quads(&hud, Vec3::ZERO, w, h, 2.5, &mut quads);
            assert!(!quads.is_empty());
            let mut has_gold_quad = false;
            for q in &quads {
                assert!(q.rect.iter().all(|v| v.is_finite()));
                assert!(q.color.iter().all(|v| v.is_finite()));
                if q.color[0] > 0.95 && q.color[1] > 0.75 && q.color[2] < 0.45 {
                    has_gold_quad = true;
                }
            }
            assert!(
                has_gold_quad,
                "MK III badge and Award alert must emit gold accent quads at {w}x{h}"
            );

            // 2. Playing HUD with Charge Rail Rifle ADS charge arc (100% pierce ready)
            hud.player_class = InfantryClass::Marksman;
            hud.weapon_name = "CHARGE RAIL RIFLE";
            hud.weapon_charge = 0.95;
            hud.weapon_charge_is_spool = false;
            quads.clear();
            build_hud_quads(&hud, Vec3::ZERO, w, h, 3.0, &mut quads);
            assert!(quads.len() > 80);

            // 3. Redeployment overlay with 2-primary toggle strip across all 6 classes
            let layout = respawn_layout::RespawnLayout::from_screen(w, h);
            let s = layout.scale;
            let (wx0, wy0) = (layout.weapon_strip.x * s, layout.weapon_strip.y * s);
            let (wx1, wy1) = (
                (layout.weapon_strip.x + layout.weapon_strip.w) * s,
                (layout.weapon_strip.y + layout.weapon_strip.h) * s,
            );
            for cls in InfantryClass::ALL {
                let mut rhud = HudState {
                    game_phase: GamePhase::Respawn,
                    player_class: cls,
                    player_score: 800,
                    unlocked_jet: true,
                    unlocked_infiltrator: true,
                    class_weapon_variants: [WeaponVariant::PrimaryB; 6],
                    class_mastery: [620, 300, 620, 120, 650, 280],
                    ..HudState::default()
                };
                rhud.weapon_name =
                    crate::sim::weapons::weapon_spec(cls, WeaponVariant::PrimaryB).name;
                quads.clear();
                build_hud_quads(&rhud, Vec3::ZERO, w, h, 4.0, &mut quads);
                let mut strip_glyphs = 0usize;
                for q in &quads {
                    assert!(q.rect.iter().all(|v| v.is_finite()));
                    if q.params[0] == HUD_MODE_GLYPH
                        && q.rect[0] >= wx0 - 2.0 * s
                        && q.rect[0] + q.rect[2] <= wx1 + 2.0 * s
                        && q.rect[1] >= wy0 - 1.0 * s
                        && q.rect[1] + q.rect[3] <= wy1 + 2.0 * s
                    {
                        strip_glyphs += 1;
                    }
                }
                assert!(
                    strip_glyphs >= 20,
                    "Redeploy weapon strip must render PRIMARY [R] and both weapon names for {cls:?} (got {strip_glyphs})"
                );
            }
        }
    }

    #[test]
    fn manual_target_lock_hud_distinguishes_none_acquiring_and_locked_states_across_modes() {
        let tgt_info = TargetInfoHud {
            name: "DOMINION HOVER TANK",
            faction: Faction::Dominion,
            health_frac: 0.72,
            shield_frac: 0.45,
            distance_m: 118.0,
            closing_speed: 14.0,
            is_subsystem: false,
        };
        for (in_ship, in_tank) in [(true, false), (false, true), (false, false)] {
            let base = HudState {
                game_phase: GamePhase::Playing,
                in_ship,
                in_tank,
                player_class: InfantryClass::Heavy,
                has_manual_lock: false,
                missile_lock: 0.0,
                target_screen_pos: None,
                lead_pip_screen_pos: None,
                target_info: None,
                ..HudState::default()
            };
            let mut acq = base.clone();
            acq.has_manual_lock = true;
            acq.missile_lock = 0.48;
            acq.target_screen_pos = Some(Vec2::new(0.54, 0.46));
            acq.lead_pip_screen_pos = Some(Vec2::new(0.57, 0.45));
            acq.target_info = Some(tgt_info);

            let mut locked = acq.clone();
            locked.missile_lock = 1.0;

            for &(w, h) in &[(1280.0f32, 720.0f32), (1920.0, 1080.0)] {
                let mut q_base = Vec::new();
                let mut q_acq = Vec::new();
                let mut q_locked = Vec::new();
                build_hud_quads(&base, Vec3::ZERO, w, h, 1.0, &mut q_base);
                build_hud_quads(&acq, Vec3::ZERO, w, h, 1.0, &mut q_acq);
                build_hud_quads(&locked, Vec3::ZERO, w, h, 1.0, &mut q_locked);

                assert!(
                    q_acq.len() > q_base.len() + 30,
                    "Acquiring manual lock must emit diamond, chip, lead pip & card ({} vs {})",
                    q_acq.len(),
                    q_base.len()
                );
                assert!(
                    q_locked.len() > q_base.len() + 30,
                    "Full manual lock must emit locked diamond, LOCKED [Q] badge & card ({} vs {})",
                    q_locked.len(),
                    q_base.len()
                );
                for q in q_base.iter().chain(q_acq.iter()).chain(q_locked.iter()) {
                    assert!(q.rect.iter().all(|v| v.is_finite()));
                    assert!(q.color.iter().all(|v| v.is_finite()));
                    assert!(q.params.iter().all(|v| v.is_finite()));
                }
            }
        }
    }

    #[test]
    fn mp_lobby_badge_nametags_and_online_pause_render_cleanly_without_overlap() {
        use crate::net::protocol::encode_ascii_fixed;
        use crate::types::{LobbyHudState, LobbyRoomRow, MpRosterRow, RemoteNametag};

        // 1. Online Lobby with live health + room rows + focused room code input
        let mut lobby_hud = HudState {
            game_phase: GamePhase::Lobby,
            lobby: LobbyHudState {
                server_online: true,
                server_checking: false,
                server_rtt_ms: 84,
                server_rooms: 2,
                server_players: 5,
                callsign: encode_ascii_fixed("ACE_PILOT"),
                faction_pref: 2,
                code_input: encode_ascii_fixed("XK42"),
                code_len: 4,
                code_focused: true,
                status_text: encode_ascii_fixed("GOOGLE CLOUD RUN READY"),
                is_error: false,
                connecting: false,
                rooms: vec![
                    LobbyRoomRow {
                        code: encode_ascii_fixed("XK42"),
                        biome: 0,
                        density: 1,
                        map_size: 1,
                        players: 3,
                        max_players: 16,
                        vanguard_tickets: 184,
                        dominion_tickets: 172,
                        phase: 0,
                    },
                    LobbyRoomRow {
                        code: encode_ascii_fixed("CR77"),
                        biome: 1,
                        density: 2,
                        map_size: 0,
                        players: 2,
                        max_players: 16,
                        vanguard_tickets: 148,
                        dominion_tickets: 150,
                        phase: 0,
                    },
                ],
                hovered_btn: Some(0),
                hovered_room: Some(0),
            },
            ..HudState::default()
        };
        let mut quads = Vec::new();
        for &(w, h) in &[(1280.0f32, 720.0f32), (1920.0, 1080.0)] {
            build_hud_quads(&lobby_hud, Vec3::ZERO, w, h, 1.0, &mut quads);
            assert!(quads.len() > 200, "lobby must render full interactive HUD");
            for q in &quads {
                assert!(q.rect.iter().all(|v| v.is_finite()));
                assert!(q.color.iter().all(|v| v.is_finite()));
            }
        }
        lobby_hud.lobby.rooms.clear();
        build_hud_quads(&lobby_hud, Vec3::ZERO, 1280.0, 720.0, 1.0, &mut quads);
        assert!(
            quads.len() > 140,
            "empty lobby must render empty-state hint"
        );

        // 2. Playing phase with Online Badge + floating nametags (unlocked cursor -> badge below lock chip!)
        let play_hud = HudState {
            game_phase: GamePhase::Playing,
            cursor_locked: false,
            show_telemetry: false,
            mp_online: true,
            mp_room_code: encode_ascii_fixed("XK42"),
            mp_player_count: 4,
            mp_ping_ms: 88,
            mp_nametags: vec![
                RemoteNametag {
                    screen_pos: crate::math::Vec2::new(0.42, 0.45),
                    callsign: encode_ascii_fixed("ALLY_ONE"),
                    faction: Faction::Vanguard,
                    health_frac: 1.0,
                    distance_m: 24.0,
                    is_vehicle: false,
                },
                RemoteNametag {
                    screen_pos: crate::math::Vec2::new(0.60, 0.44),
                    callsign: encode_ascii_fixed("DOM_ACE"),
                    faction: Faction::Dominion,
                    health_frac: 0.65,
                    distance_m: 38.0,
                    is_vehicle: true,
                },
            ],
            ..HudState::default()
        };
        build_hud_quads(&play_hud, Vec3::ZERO, 1280.0, 720.0, 1.0, &mut quads);
        // Verify top-left [CLICK] LOCK chip (y=14..32) and ONLINE badge (y=38..57) NEVER overlap!
        let top_left_chips: Vec<&HudQuad> = quads
            .iter()
            .filter(|q| {
                q.params[0] == HUD_MODE_RECT
                    && q.params[2] <= 0.01
                    && q.rect[0] >= 10.0
                    && q.rect[0] <= 20.0
                    && q.rect[1] >= 10.0
                    && q.rect[1] <= 60.0
                    && q.rect[2] > 120.0
                    && q.rect[3] >= 16.0
                    && q.rect[3] <= 24.0
            })
            .collect();
        assert!(
            top_left_chips.len() >= 2,
            "both lock chip and online badge expected at top-left"
        );
        for i in 0..top_left_chips.len() {
            for j in (i + 1)..top_left_chips.len() {
                let a = top_left_chips[i].rect;
                let b = top_left_chips[j].rect;
                let overlap_y = a[1] < b[1] + b[3] && a[1] + a[3] > b[1];
                assert!(!overlap_y, "top-left chips must not overlap vertically");
            }
        }

        // 3. Online Pause Menu with Room Code + [L] LEAVE MATCH + live human roster
        let pause_hud = HudState {
            game_phase: GamePhase::Paused,
            mp_online: true,
            mp_room_code: encode_ascii_fixed("XK42"),
            mp_player_count: 3,
            mp_ping_ms: 88,
            mp_roster: vec![
                MpRosterRow {
                    callsign: encode_ascii_fixed("ACE_PILOT"),
                    faction: 0,
                    kills: 7,
                    deaths: 2,
                    ping_ms: 88,
                    is_local: true,
                },
                MpRosterRow {
                    callsign: encode_ascii_fixed("DOM_ACE"),
                    faction: 1,
                    kills: 5,
                    deaths: 4,
                    ping_ms: 94,
                    is_local: false,
                },
            ],
            ..HudState::default()
        };
        build_hud_quads(&pause_hud, Vec3::ZERO, 1920.0, 1080.0, 1.0, &mut quads);
        assert!(
            quads.len() > 160,
            "online pause must render roster & actions"
        );
        for q in &quads {
            assert!(q.rect.iter().all(|v| v.is_finite()));
        }
    }

    #[test]
    fn respawn_overlay_killer_attribution_card_has_zero_overlap_and_pure_ascii() {
        use crate::types::DeathAttribution;

        let cases = [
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
        ];

        for di in cases {
            assert!(di.killer_bytes().iter().all(|b| (32..=95).contains(b)));
            assert!(di.cause_bytes().iter().all(|b| (32..=95).contains(b)));

            let mut hud = HudState {
                game_phase: GamePhase::Respawn,
                respawn_timer: 1.8,
                selected_spawn_cp: 0,
                orbital_spawn_available: true,
                death_info: di,
                ..HudState::default()
            };
            hud.command_posts.push(CommandPostHud {
                id: 0,
                name: "VANGUARD FORWARD BASE",
                world_pos: Vec3::ZERO,
                screen_pos: None,
                owner: Faction::Vanguard,
                capture_progress: 1.0,
                contested: false,
            });

            for &(w, h) in &[
                (1280.0f32, 720.0f32),
                (1920.0, 1080.0),
                (2560.0, 1440.0),
                (3024.0, 1964.0),
            ] {
                let layout = respawn_layout::RespawnLayout::from_screen_for(w, h, true);
                let s = layout.scale;
                let kc = layout.killer_card.expect("killer card rect");
                let mut quads = Vec::new();
                build_hud_quads(&hud, Vec3::ZERO, w, h, 2.0, &mut quads);
                assert!(quads.len() > 300 && quads.len() < 2200);

                let mx0 = layout.modal.x * s;
                let my0 = layout.modal.y * s;
                let mx1 = (layout.modal.x + layout.modal.w) * s;
                let my1 = (layout.modal.y + layout.modal.h) * s;
                let kc_x0 = kc.x * s;
                let kc_y0 = kc.y * s;
                let kc_x1 = (kc.x + kc.w) * s;
                let kc_y1 = (kc.y + kc.h) * s;

                // Locate right-side badge pill rects inside killer card
                let badge_rects: Vec<[f32; 4]> = quads
                    .iter()
                    .filter(|q| {
                        q.params[0] == HUD_MODE_RECT
                            && q.params[2] <= 0.01
                            && q.rect[0] > kc_x0 + kc.w * 0.5 * s
                            && q.rect[1] >= kc_y0
                            && q.rect[1] + q.rect[3] <= kc_y1
                            && q.rect[3] >= 18.0 * s
                            && q.rect[3] <= 26.0 * s
                            && q.rect[2] >= 40.0 * s
                    })
                    .map(|q| q.rect)
                    .collect();
                let expected_badges = usize::from(di.is_human_player) + usize::from(di.headshot);
                assert_eq!(
                    badge_rects.len(),
                    expected_badges,
                    "expected {expected_badges} right-side badge pills for {} at {w}x{h}",
                    di.killer_str()
                );
                let badge_min_x = badge_rects.iter().map(|r| r[0]).fold(kc_x1, f32::min);

                // Every modal glyph stays inside modal; every killer-card left-text glyph clears badges!
                let mut card_glyphs = 0usize;
                for q in &quads {
                    assert!(q.rect.iter().all(|v| v.is_finite()));
                    assert!(q.color.iter().all(|v| v.is_finite()));
                    assert!(q.params.iter().all(|v| v.is_finite()));
                    if q.params[0] == HUD_MODE_GLYPH && q.rect[1] >= my0 - 1.0 {
                        assert!(
                            q.rect[0] >= mx0 + 4.0 * s && q.rect[0] + q.rect[2] <= mx1 - 4.0 * s,
                            "modal glyph X {:?} overflowed [{mx0}..{mx1}] at {w}x{h}",
                            q.rect
                        );
                        assert!(
                            q.rect[1] + q.rect[3] <= my1 - 4.0 * s,
                            "modal glyph Y {:?} overflowed bottom {my1} at {w}x{h}",
                            q.rect
                        );
                        if q.rect[1] >= kc_y0 - 0.5 && q.rect[1] + q.rect[3] <= kc_y1 + 0.5 {
                            card_glyphs += 1;
                            assert!(
                                q.rect[0] >= kc_x0 && q.rect[0] + q.rect[2] <= kc_x1,
                                "killer card glyph {:?} overflowed card X at {w}x{h}",
                                q.rect
                            );
                            let in_badge = badge_rects.iter().any(|br| {
                                q.rect[0] >= br[0] && q.rect[0] + q.rect[2] <= br[0] + br[2]
                            });
                            if !in_badge {
                                assert!(
                                    q.rect[0] + q.rect[2] <= badge_min_x - 2.0 * s,
                                    "killer text glyph {:?} collided with badge edge {badge_min_x} for {} at {w}x{h}",
                                    q.rect,
                                    di.killer_str()
                                );
                            }
                        }
                    }
                }
                assert!(
                    card_glyphs >= 28,
                    "expected >= 28 glyphs inside killer card, got {card_glyphs}"
                );
            }
        }
    }

    #[test]
    fn online_intermission_pause_and_respawn_side_switch_hud_no_overlap_and_pure_ascii() {
        use crate::net::protocol::encode_ascii_fixed;
        use crate::types::{DeathAttribution, MpRoomConfig, MpRosterRow};

        let roster = vec![
            MpRosterRow {
                callsign: encode_ascii_fixed("ORBITAL_ACE"),
                faction: 0,
                kills: 11,
                deaths: 3,
                ping_ms: 42,
                is_local: true,
            },
            MpRosterRow {
                callsign: encode_ascii_fixed("IRON_VEX"),
                faction: 1,
                kills: 8,
                deaths: 5,
                ping_ms: 68,
                is_local: false,
            },
            MpRosterRow {
                callsign: encode_ascii_fixed("RED_BARON"),
                faction: 1,
                kills: 7,
                deaths: 4,
                ping_ms: 74,
                is_local: false,
            },
        ];

        let mut quads = Vec::new();
        for &(w, h) in &[
            (1280.0f32, 720.0f32),
            (1920.0, 1080.0),
            (2560.0, 1440.0),
            (3024.0, 1964.0),
        ] {
            // 1. Online Intermission (both unlocked outdoor/mixed and locked indoor variants)
            for &(phase, locked, density, notice_on) in &[
                (GamePhase::Victory, false, 1u8, false),
                (GamePhase::Defeat, true, 2u8, true),
            ] {
                let hud = HudState {
                    game_phase: phase,
                    vanguard_tickets: 142,
                    dominion_tickets: 0,
                    player_faction: Faction::Vanguard,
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
                build_hud_quads(&hud, Vec3::ZERO, w, h, 2.0, &mut quads);
                let layout = menu_layout::IntermissionLayout::from_screen(w, h);
                let s = layout.scale;
                let mx0 = layout.modal.x * s;
                let my0 = layout.modal.y * s;
                let mx1 = (layout.modal.x + layout.modal.w) * s;
                let my1 = (layout.modal.y + layout.modal.h) * s;
                assert!(quads.len() > 350, "intermission overlay must emit rich HUD");
                for q in &quads {
                    assert!(q.rect.iter().all(|v| v.is_finite()));
                    assert!(q.color.iter().all(|v| v.is_finite()));
                    if q.params[0] == HUD_MODE_GLYPH && q.rect[1] >= my0 - 1.0 {
                        assert!(
                            q.rect[0] >= mx0 + 4.0 * s && q.rect[0] + q.rect[2] <= mx1 - 4.0 * s,
                            "intermission glyph X {:?} overflowed [{mx0}..{mx1}] at {w}x{h}",
                            q.rect
                        );
                        assert!(
                            q.rect[1] + q.rect[3] <= my1 - 2.0 * s,
                            "intermission glyph Y {:?} overflowed bottom {my1} at {w}x{h}",
                            q.rect
                        );
                    }
                }
            }

            // 2. Online Pause Menu with [F] SWITCH TO DOMINION + MAP LOCKED IN MATCH
            let pause_hud = HudState {
                game_phase: GamePhase::Paused,
                player_faction: Faction::Vanguard,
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
            build_hud_quads(&pause_hud, Vec3::ZERO, w, h, 2.0, &mut quads);
            let pl = menu_layout::OnlinePauseLayout::from_screen(w, h);
            let ps = pl.scale;
            let px0 = pl.card.x * ps;
            let py0 = pl.card.y * ps;
            let px1 = (pl.card.x + pl.card.w) * ps;
            let py1 = (pl.card.y + pl.card.h) * ps;
            for q in &quads {
                assert!(q.rect.iter().all(|v| v.is_finite()));
                if q.params[0] == HUD_MODE_GLYPH && q.rect[1] >= py0 - 1.0 {
                    assert!(
                        q.rect[0] >= px0 + 4.0 * ps && q.rect[0] + q.rect[2] <= px1 - 4.0 * ps,
                        "online pause glyph X {:?} overflowed at {w}x{h}",
                        q.rect
                    );
                    assert!(
                        q.rect[1] + q.rect[3] <= py1 - 2.0 * ps,
                        "online pause glyph Y {:?} overflowed at {w}x{h}",
                        q.rect
                    );
                }
            }

            // 3. Online Redeployment with [F] SWITCH TO DOMINION + active killer card
            let mut respawn_hud = HudState {
                game_phase: GamePhase::Respawn,
                respawn_timer: 1.4,
                selected_spawn_cp: 0,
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
                ..HudState::default()
            };
            respawn_hud.command_posts.push(CommandPostHud {
                id: 0,
                name: "VANGUARD FORWARD BASE",
                world_pos: Vec3::ZERO,
                screen_pos: None,
                owner: Faction::Vanguard,
                capture_progress: 1.0,
                contested: false,
            });
            build_hud_quads(&respawn_hud, Vec3::ZERO, w, h, 2.0, &mut quads);
            let rl = respawn_layout::RespawnLayout::from_screen_for(w, h, true);
            let rs = rl.scale;
            let sw = rl.switch_side_btn;
            let kc = rl.killer_card.expect("killer card");
            let header_div_y = (rl.modal.y + 42.0) * rs;
            let sw_x0 = sw.x * rs;
            let sw_y0 = sw.y * rs;
            let sw_x1 = (sw.x + sw.w) * rs;
            let sw_y1 = (sw.y + sw.h) * rs;
            let mut sw_glyphs = 0usize;
            for q in &quads {
                assert!(q.rect.iter().all(|v| v.is_finite()));
                if q.params[0] == HUD_MODE_GLYPH
                    && q.rect[1] >= rl.modal.y * rs
                    && q.rect[1] + q.rect[3] <= header_div_y
                {
                    // Glyphs inside the switch_side_btn stay inside its rect; center status glyphs stay left of it
                    if q.rect[0] >= sw_x0 - 0.5 {
                        sw_glyphs += 1;
                        assert!(
                            q.rect[0] + q.rect[2] <= sw_x1 + 0.5
                                && q.rect[1] >= sw_y0 - 0.5
                                && q.rect[1] + q.rect[3] <= sw_y1 + 0.5,
                            "respawn switch-side glyph {:?} overflowed button at {w}x{h}",
                            q.rect
                        );
                    } else {
                        assert!(
                            q.rect[0] + q.rect[2] <= sw_x0 - 4.0 * rs,
                            "respawn header glyph {:?} collided with switch_side_btn at {w}x{h}",
                            q.rect
                        );
                    }
                }
            }
            assert!(
                sw_glyphs >= 18,
                "expected [F] SWITCH TO DOMINION glyphs in header pill, got {sw_glyphs}"
            );
            assert!(sw.y + sw.h + 10.0 <= kc.y);
        }
    }

    #[test]
    fn prd054_marksman_scope_hud_overlay_parity_bounds_and_gating() {
        let mut quads = Vec::new();
        let has_scope_mask = |qs: &[HudQuad], w: f32, h: f32| -> bool {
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

        for &(w, h) in &[
            (1280.0f32, 720.0f32),
            (1920.0, 1080.0),
            (2560.0, 1440.0),
            (3024.0, 1964.0),
        ] {
            let s = clamp(h / 720.0, 0.75, 2.5);
            let lens_r_px = h * 0.415;
            let (cx_px, cy_px) = (w * 0.5, h * 0.5);

            // 1. Marksman scoped (ads_factor = 1.0) across multiple telemetry states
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
                    target_info: hostile.then_some(TargetInfoHud {
                        name: "DOMINION TROOPER",
                        faction: Faction::Dominion,
                        health_frac: 0.85,
                        shield_frac: 0.50,
                        distance_m: range_m,
                        closing_speed: 0.0,
                        is_subsystem: false,
                    }),
                    ..HudState::default()
                };
                build_hud_quads(&hud, Vec3::ZERO, w, h, 2.0, &mut quads);
                assert!(
                    has_scope_mask(&quads, w, h),
                    "Marksman ads=1.0 must emit seamless circular scope mask at {w}x{h}"
                );
                // Every quad finite; all non-mask quads stay strictly within viewport bounds
                let mut has_crimson_center = false;
                let mut lower_lens_glyphs = 0usize;
                for q in &quads {
                    assert!(q.rect.iter().all(|v| v.is_finite()));
                    assert!(q.uv_rect.iter().all(|v| v.is_finite()));
                    assert!(q.color.iter().all(|v| v.is_finite()));
                    assert!(q.params.iter().all(|v| v.is_finite()));
                    let is_outer_mask = q.params[0] == HUD_MODE_RECT
                        && q.rect[2] > w
                        && q.params[1] >= q.rect[2] * 0.49;
                    if !is_outer_mask && q.params[0] != HUD_MODE_LINE {
                        assert!(
                            q.rect[0] >= -4.0 * s
                                && q.rect[1] >= -4.0 * s
                                && q.rect[0] + q.rect[2] <= w + 4.0 * s
                                && q.rect[1] + q.rect[3] <= h + 4.0 * s,
                            "non-mask HUD quad {:?} out of viewport {w}x{h}",
                            q.rect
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
                if hostile {
                    assert!(
                        has_crimson_center,
                        "hostile aim in scope must illuminate crimson center dot at {w}x{h}"
                    );
                }
                assert!(
                    lower_lens_glyphs >= 24,
                    "expected >= 24 optical telemetry glyphs inside lower lens bezel, got {lower_lens_glyphs}"
                );
            }

            // 2. Hipfire (ads_factor = 0.0) emits ZERO scope mask quads
            let hip = HudState {
                game_phase: GamePhase::Playing,
                player_class: InfantryClass::Marksman,
                ads_factor: 0.0,
                ..HudState::default()
            };
            build_hud_quads(&hip, Vec3::ZERO, w, h, 2.0, &mut quads);
            assert!(
                !has_scope_mask(&quads, w, h),
                "Marksman hipfire must NOT emit scope mask at {w}x{h}"
            );

            // 3. Non-Marksman classes at ads_factor = 1.0 emit ZERO scope mask quads
            for cls in [
                InfantryClass::Trooper,
                InfantryClass::Heavy,
                InfantryClass::Engineer,
                InfantryClass::Jet,
                InfantryClass::Infiltrator,
                InfantryClass::Aegis,
            ] {
                let other = HudState {
                    game_phase: GamePhase::Playing,
                    player_class: cls,
                    ads_factor: 1.0,
                    ..HudState::default()
                };
                build_hud_quads(&other, Vec3::ZERO, w, h, 2.0, &mut quads);
                assert!(
                    !has_scope_mask(&quads, w, h),
                    "{cls:?} must NOT emit Marksman scope mask at {w}x{h}"
                );
            }

            // 4. Marksman inside Starfighter, HoverTank, or Expanded Map emits ZERO scope mask
            for (in_ship, in_tank, map_exp) in [
                (true, false, false),
                (false, true, false),
                (false, false, true),
            ] {
                let gated = HudState {
                    game_phase: GamePhase::Playing,
                    player_class: InfantryClass::Marksman,
                    ads_factor: 1.0,
                    in_ship,
                    in_tank,
                    map_expanded: map_exp,
                    ..HudState::default()
                };
                build_hud_quads(&gated, Vec3::ZERO, w, h, 2.0, &mut quads);
                assert!(
                    !has_scope_mask(&quads, w, h),
                    "scope mask must be suppressed for ship={in_ship}/tank={in_tank}/map={map_exp}"
                );
            }
        }
    }

    #[test]
    fn controls_overlay_layout_has_zero_overlap_and_pure_ascii_across_tabs_and_resolutions() {
        use crate::controls::{ControlBindings, GameAction};

        // Verify all static labels in Controls overlay are pure uppercase ASCII 32..=95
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
            assert!(
                lbl.bytes().all(|b| (32..=95).contains(&b)),
                "controls label {lbl:?} must be pure uppercase ASCII 32..=95"
            );
        }

        let rects_overlap = |a: menu_layout::UiRect, b: menu_layout::UiRect| {
            a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y
        };

        for &(w, h) in &[
            (1280.0f32, 720.0f32),
            (1920.0, 1080.0),
            (2560.0, 1440.0),
            (2880.0, 1800.0),
            (3024.0, 1964.0),
        ] {
            let cl = menu_layout::ControlsLayout::from_screen(w, h);
            let s = cl.scale;
            let mx0 = cl.modal.x * s;
            let my0 = cl.modal.y * s;
            let mx1 = (cl.modal.x + cl.modal.w) * s;
            let my1 = (cl.modal.y + cl.modal.h) * s;

            // Structural non-overlap across tabs, action rows, tuning controls, and footer buttons
            for i in 0..3 {
                for j in (i + 1)..3 {
                    assert!(!rects_overlap(cl.tabs[i], cl.tabs[j]));
                }
                assert!(!rects_overlap(cl.tabs[i], cl.action_rows[0]));
                assert!(!rects_overlap(cl.tabs[i], cl.tuning_cards[0]));
            }
            for i in 0..GameAction::COUNT {
                for j in (i + 1)..GameAction::COUNT {
                    assert!(!rects_overlap(cl.action_rows[i], cl.action_rows[j]));
                }
                assert!(!rects_overlap(cl.action_rows[i], cl.reset_btn));
                assert!(!rects_overlap(cl.action_rows[i], cl.back_btn));
            }
            let tuning_btns = [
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
            ];
            for i in 0..cl.tuning_cards.len() {
                for j in (i + 1)..cl.tuning_cards.len() {
                    assert!(!rects_overlap(cl.tuning_cards[i], cl.tuning_cards[j]));
                }
                assert!(!rects_overlap(cl.tuning_cards[i], cl.reset_btn));
                assert!(!rects_overlap(cl.tuning_cards[i], cl.back_btn));
            }
            for i in 0..tuning_btns.len() {
                for j in (i + 1)..tuning_btns.len() {
                    assert!(!rects_overlap(tuning_btns[i], tuning_btns[j]));
                }
            }

            // Render Controller tab (normal + listen mode), KBM tab, and Tuning tab over Pause & Title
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
                let mut quads = Vec::new();
                build_hud_quads(&hud, Vec3::ZERO, w, h, 2.5, &mut quads);
                assert!(
                    quads.len() > 200,
                    "expected rich Controls overlay quads at {w}x{h} tab={tab}"
                );

                // Every modal glyph rendered after the full-screen dim backdrop sits strictly inside modal
                let dim_idx = quads
                    .iter()
                    .rposition(|q| {
                        q.params[0] == HUD_MODE_RECT
                            && (q.rect[2] - w).abs() < 2.0
                            && (q.rect[3] - h).abs() < 2.0
                    })
                    .expect("controls modal backdrop quad");
                let mut modal_glyphs = 0usize;
                for q in &quads[dim_idx..] {
                    assert!(q.rect.iter().all(|v| v.is_finite()));
                    assert!(q.color.iter().all(|v| v.is_finite()));
                    assert!(q.params.iter().all(|v| v.is_finite()));
                    if q.params[0] == HUD_MODE_GLYPH {
                        modal_glyphs += 1;
                        assert!(
                            q.rect[0] >= mx0 + 4.0 * s && q.rect[0] + q.rect[2] <= mx1 - 4.0 * s,
                            "controls glyph X {:?} overflowed modal [{mx0}..{mx1}] at {w}x{h} tab={tab}",
                            q.rect
                        );
                        assert!(
                            q.rect[1] >= my0 + 4.0 * s && q.rect[1] + q.rect[3] <= my1 - 4.0 * s,
                            "controls glyph Y {:?} overflowed modal [{my0}..{my1}] at {w}x{h} tab={tab}",
                            q.rect
                        );
                        // Verify footer hint glyphs strictly clear both Reset Defaults and Back buttons
                        let fy0 = cl.reset_btn.y * s;
                        let fy1 = (cl.reset_btn.y + cl.reset_btn.h) * s;
                        let rx1 = (cl.reset_btn.x + cl.reset_btn.w) * s;
                        let bx0 = cl.back_btn.x * s;
                        if q.rect[1] >= fy0 && q.rect[1] + q.rect[3] <= fy1 {
                            let gx0 = q.rect[0];
                            let gx1 = q.rect[0] + q.rect[2];
                            let in_reset =
                                gx0 >= cl.reset_btn.x * s + 4.0 * s && gx1 <= rx1 - 4.0 * s;
                            let in_back = gx0 >= bx0 + 4.0 * s
                                && gx1 <= (cl.back_btn.x + cl.back_btn.w) * s - 4.0 * s;
                            let in_center = gx0 >= rx1 + 8.0 * s && gx1 <= bx0 - 8.0 * s;
                            assert!(
                                in_reset || in_back || in_center,
                                "footer glyph X [{gx0}..{gx1}] collided with Reset/Back buttons [{rx1}..{bx0}] at {w}x{h} tab={tab}"
                            );
                        }
                    }
                }
                assert!(
                    modal_glyphs >= 120,
                    "expected controls modal glyphs >= 120 for tab={tab}, got {modal_glyphs}"
                );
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
                        menu_layout::TitleButton::MapField(menu_layout::MapConfigField::Biome)
                            .as_u8(),
                    ),
                    ..HudState::default()
                };
                let mut quads = Vec::new();
                build_hud_quads(&hud, Vec3::ZERO, w, h, 1.5, &mut quads);
                assert!(
                    quads.len() > 260,
                    "title overlay must emit rich HUD quads at {w}x{h}"
                );
                let strip_y0 = tl.map_grid.rect(menu_layout::MapConfigField::Mode).y * s;
                let strip_y1 = (tl.map_grid.rect(menu_layout::MapConfigField::Mode).y
                    + tl.map_grid.rect(menu_layout::MapConfigField::Mode).h)
                    * s;
                let mut tile_glyph_counts = [0usize; menu_layout::MapConfigField::COUNT];
                for q in &quads {
                    assert!(q.rect.iter().all(|v| v.is_finite()));
                    assert!(q.color.iter().all(|v| v.is_finite()));
                    if q.params[0] == HUD_MODE_GLYPH
                        && q.rect[1] >= strip_y0 - 1.0
                        && q.rect[1] + q.rect[3] <= strip_y1 + 1.0
                    {
                        let gx0 = q.rect[0];
                        let gx1 = q.rect[0] + q.rect[2];
                        let mut matched = false;
                        for field in menu_layout::MapConfigField::ALL {
                            let r = tl.map_grid.rect(field);
                            let rx0 = r.x * s;
                            let rx1 = (r.x + r.w) * s;
                            if gx0 >= rx0 + 4.0 * s && gx1 <= rx1 - 4.0 * s {
                                tile_glyph_counts[field.index()] += 1;
                                matched = true;
                                break;
                            }
                        }
                        assert!(
                            matched,
                            "title map tile glyph X [{gx0}..{gx1}] overflowed tile bounds at {w}x{h} (indoor={is_indoor}, gp={using_gp})"
                        );
                    }
                }
                for field in menu_layout::MapConfigField::ALL {
                    assert!(
                        tile_glyph_counts[field.index()] >= 8,
                        "title map tile {field:?} emitted too few glyphs ({}) at {w}x{h}",
                        tile_glyph_counts[field.index()]
                    );
                }
            }
        }
    }

    /// Decodes every rendered `HUD_MODE_GLYPH` quad back into ASCII text lines ordered top-to-bottom,
    /// left-to-right so tests can verify exact rendered strings with zero false positives.
    fn decode_hud_text(quads: &[HudQuad]) -> String {
        use crate::render::font::{ATLAS_COLS, ATLAS_HEIGHT, ATLAS_WIDTH, CELL_SIZE};
        let mut glyphs: Vec<(i32, i32, f32, char)> = Vec::new();
        for q in quads {
            if q.params[0] == HUD_MODE_GLYPH {
                let col = (q.uv_rect[0] * (ATLAS_WIDTH as f32) / (CELL_SIZE as f32)).floor() as u32;
                let row =
                    (q.uv_rect[1] * (ATLAS_HEIGHT as f32) / (CELL_SIZE as f32)).floor() as u32;
                let code = 32 + row * ATLAS_COLS + col;
                if (32..=95).contains(&code) {
                    let ch = char::from(code as u8);
                    let y_bin = (q.rect[1] / 6.0).round() as i32;
                    let x_px = q.rect[0].round() as i32;
                    glyphs.push((y_bin, x_px, q.rect[2], ch));
                }
            }
        }
        glyphs.sort_by_key(|&(y, x, _, _)| (y, x));
        let mut out = String::with_capacity(glyphs.len() + 64);
        let mut last_y = i32::MIN;
        let mut last_end = 0.0f32;
        let mut last_w = 5.0f32;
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
        // 1. Mobile Touch only (Android / Mobile Web without physical keyboard)
        let touch_only = HudState {
            using_touch: true,
            using_gamepad: false,
            has_hardware_keyboard: false,
            ..HudState::default()
        };
        assert!(touch_only.is_touch_only());
        assert!(!touch_only.show_keyboard_ui());

        // 2. Mobile Touch + physical hardware keyboard attached (still tapping)
        let touch_plus_kb = HudState {
            using_touch: true,
            using_gamepad: false,
            has_hardware_keyboard: true,
            ..HudState::default()
        };
        assert!(touch_plus_kb.is_touch_only());
        assert!(touch_plus_kb.show_keyboard_ui());

        // 3. Hardware keyboard active (using_touch flipped false on keypress)
        let hw_kb_active = HudState {
            using_touch: false,
            using_gamepad: false,
            has_hardware_keyboard: true,
            ..HudState::default()
        };
        assert!(!hw_kb_active.is_touch_only());
        assert!(hw_kb_active.show_keyboard_ui());

        // 4. Gamepad active
        let gp = HudState {
            using_touch: false,
            using_gamepad: true,
            has_hardware_keyboard: false,
            ..HudState::default()
        };
        assert!(!gp.is_touch_only());
        assert!(gp.show_keyboard_ui());

        // 5. Desktop KBM default
        let desktop = HudState::default();
        assert!(!desktop.is_touch_only());
        assert!(desktop.show_keyboard_ui());
    }

    #[test]
    fn touch_only_hud_has_zero_keyboard_clutter_across_all_screens_and_hardware_kb_restores_it() {
        use crate::types::{LobbyHudState, MpRoomConfig, MpRosterRow};

        const FORBIDDEN_TOUCH_TOKENS: &[&str] = &[
            "[D]",
            "[S]",
            "[M]",
            "[B]",
            "[W]",
            "[N]",
            "[F]",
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

        let mut base_touch = HudState {
            using_touch: true,
            using_gamepad: false,
            has_hardware_keyboard: false,
            ..HudState::default()
        };
        base_touch.mp_room_code = *b"XK4200";
        base_touch.mp_player_count = 4;
        base_touch.mp_ping_ms = 42;
        base_touch.mp_roster.push(MpRosterRow {
            callsign: *b"PILOT1\0\0\0\0\0\0\0\0\0\0",
            faction: 0,
            kills: 5,
            deaths: 2,
            ping_ms: 42,
            is_local: true,
        });

        let mut cases: Vec<(&str, HudState)> = Vec::new();

        // 1. Title Outdoor & Indoor
        cases.push((
            "Title Outdoor",
            HudState {
                game_phase: GamePhase::Title,
                ..base_touch.clone()
            },
        ));
        cases.push((
            "Title Indoor",
            HudState {
                game_phase: GamePhase::Title,
                is_indoor_base: true,
                density_label: "INDOOR",
                layout_label: "RING",
                ..base_touch.clone()
            },
        ));

        // 2. Gameplay Infantry (can_switch_class + interact + lock + combat alerts + telemetry + unlocked cursor)
        let mut gp_inf = rich_playing_hud();
        gp_inf.using_touch = true;
        gp_inf.using_gamepad = false;
        gp_inf.has_hardware_keyboard = false;
        gp_inf.in_ship = false;
        gp_inf.in_tank = false;
        gp_inf.can_switch_class = true;
        gp_inf.cursor_locked = false;
        gp_inf.has_manual_lock = true;
        gp_inf.missile_lock = 1.0;
        gp_inf.nearest_pad_dist = Some(48.0);
        gp_inf.interact_prompt = Some("[E] BOARD STRIKER".to_string());
        gp_inf.secondary_name = "THERMAL FRAG";
        gp_inf.combat_alerts = vec![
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
        ];
        cases.push(("Gameplay Infantry", gp_inf.clone()));

        // 3. Gameplay Hover Tank
        let mut gp_tank = gp_inf.clone();
        gp_tank.in_tank = true;
        gp_tank.can_switch_class = false;
        gp_tank.interact_prompt = Some("[E] CYCLE BLAST DOOR".to_string());
        cases.push(("Gameplay Hover Tank", gp_tank));

        // 4. Gameplay Starfighter + Expanded Tactical Map
        let mut gp_ship = rich_playing_hud();
        gp_ship.using_touch = true;
        gp_ship.using_gamepad = false;
        gp_ship.has_hardware_keyboard = false;
        gp_ship.has_manual_lock = true;
        gp_ship.missile_lock = 1.0;
        gp_ship.map_expanded = true;
        cases.push(("Gameplay Starfighter + Map", gp_ship));

        // 5. Pause (Solo & Online)
        cases.push((
            "Pause Solo",
            HudState {
                game_phase: GamePhase::Paused,
                ..base_touch.clone()
            },
        ));
        cases.push((
            "Pause Online",
            HudState {
                game_phase: GamePhase::Paused,
                mp_online: true,
                ..base_touch.clone()
            },
        ));

        // 6. Controls (Tab 0 Controller, Tab 2 Tuning, and forced-redirected Tab 1)
        for &(name, tab) in &[
            ("Controls Controller Tab", 0u8),
            ("Controls Redirected Tab1", 1u8),
            ("Controls Tuning Tab", 2u8),
        ] {
            cases.push((
                name,
                HudState {
                    game_phase: GamePhase::Title,
                    controls_open: true,
                    controls_tab: tab,
                    ..base_touch.clone()
                },
            ));
        }

        // 7. Online Lobby
        cases.push((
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
        ));

        // 8. Redeployment (Online)
        cases.push((
            "Redeployment Online",
            HudState {
                game_phase: GamePhase::Respawn,
                mp_online: true,
                orbital_spawn_available: true,
                ..base_touch.clone()
            },
        ));

        // 9. Online Intermission (Outdoor & Indoor) & Solo Victory
        cases.push((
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
        ));
        cases.push((
            "Solo Victory",
            HudState {
                game_phase: GamePhase::Victory,
                ..base_touch.clone()
            },
        ));

        let mut quads = Vec::new();
        for (name, hud) in &cases {
            build_hud_quads(hud, Vec3::ZERO, 2400.0, 1080.0, 1.5, &mut quads);
            let text = decode_hud_text(&quads);
            assert!(
                !text.is_empty(),
                "touch screen {name} must render readable HUD text"
            );
            for forbidden in FORBIDDEN_TOUCH_TOKENS {
                assert!(
                    !text.contains(forbidden),
                    "touch-only screen `{name}` leaked forbidden keyboard token `{forbidden}`!\nRendered text:\n{text}"
                );
            }
        }

        // Verify positive clean touch copy on Title & Controls
        build_hud_quads(&cases[0].1, Vec3::ZERO, 2400.0, 1080.0, 1.5, &mut quads);
        let title_touch_text = decode_hud_text(&quads);
        assert!(title_touch_text.contains("TAP TO DEPLOY"));
        assert!(title_touch_text.contains("TAP TO SWITCH"));
        assert!(title_touch_text.contains("LEFT STICK MOVE"));

        build_hud_quads(&cases[8].1, Vec3::ZERO, 2400.0, 1080.0, 1.5, &mut quads);
        let ctrl_touch_text = decode_hud_text(&quads);
        assert!(ctrl_touch_text.contains("CONTROLLER"));
        assert!(ctrl_touch_text.contains("TUNING"));
        assert!(ctrl_touch_text.contains("TOUCH CONTROLS"));
        assert!(!ctrl_touch_text.contains("KEYBOARD & MOUSE"));

        // Verify connecting a hardware keyboard restores keyboard prompts & all 3 Controls tabs!
        let hw_title = HudState {
            game_phase: GamePhase::Title,
            using_touch: false,
            using_gamepad: false,
            has_hardware_keyboard: true,
            ..HudState::default()
        };
        build_hud_quads(&hw_title, Vec3::ZERO, 1280.0, 720.0, 1.5, &mut quads);
        let title_kb_text = decode_hud_text(&quads);
        assert!(title_kb_text.contains("[D] MODE"));
        assert!(title_kb_text.contains("[ENTER / CLICK] DEPLOY TO BATTLE"));
        assert!(title_kb_text.contains("WASD MOVE/FLY"));

        let hw_ctrl = HudState {
            game_phase: GamePhase::Title,
            controls_open: true,
            controls_tab: 1,
            using_touch: false,
            using_gamepad: false,
            has_hardware_keyboard: true,
            ..HudState::default()
        };
        build_hud_quads(&hw_ctrl, Vec3::ZERO, 1280.0, 720.0, 1.5, &mut quads);
        let ctrl_kb_text = decode_hud_text(&quads);
        assert!(ctrl_kb_text.contains("[1] CONTROLLER"));
        assert!(ctrl_kb_text.contains("[2] KEYBOARD & MOUSE"));
        assert!(ctrl_kb_text.contains("[3] TUNING"));
    }

    #[test]
    fn controls_layout_2tab_and_3tab_hit_testing_and_non_overlap() {
        let rects_overlap = |a: menu_layout::UiRect, b: menu_layout::UiRect| {
            a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y
        };
        for &(w, h) in &[(1280.0f32, 720.0f32), (2400.0, 1080.0), (800.0, 600.0)] {
            // 2-tab (touch, no hardware keyboard)
            let c2 = menu_layout::ControlsLayout::from_screen_for(w, h, false);
            assert!(!c2.show_kbm_tab);
            assert!(!rects_overlap(c2.tabs[0], c2.tabs[2]));
            assert!(!rects_overlap(c2.tabs[0], c2.tuning_cards[0]));
            assert!(!rects_overlap(c2.tabs[2], c2.tuning_cards[0]));
            assert_eq!(c2.tabs[1].w, 0.0);
            assert_eq!(
                c2.hit_test(c2.tabs[0].center(), 2),
                Some(menu_layout::ControlsHit::Tab(0))
            );
            assert_eq!(
                c2.hit_test(c2.tabs[2].center(), 0),
                Some(menu_layout::ControlsHit::Tab(2))
            );
            // Midpoint gap between Controller and Tuning tabs never hits hidden Tab(1)
            let gap_mid = Vec2::new(
                (c2.tabs[0].x + c2.tabs[0].w + c2.tabs[2].x) * 0.5,
                c2.tabs[0].center().y,
            );
            assert_eq!(c2.hit_test(gap_mid, 2), None);

            // 3-tab (desktop / hardware keyboard connected)
            let c3 = menu_layout::ControlsLayout::from_screen_for(w, h, true);
            assert!(c3.show_kbm_tab);
            for i in 0..3 {
                for j in (i + 1)..3 {
                    assert!(!rects_overlap(c3.tabs[i], c3.tabs[j]));
                }
                assert_eq!(
                    c3.hit_test(c3.tabs[i].center(), 2),
                    Some(menu_layout::ControlsHit::Tab(i as u8))
                );
            }
        }
    }
}
