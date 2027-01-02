//! Shared 2D HUD builder, color palette, zero-alloc ASCII formatting, static shape bytecode,
//! and reusable holographic menu/panel/bar/tile widgets.

use crate::math::{PI, TAU, clamp, saturate, smoothstep};
use crate::render::font::{GLYPH_ADVANCE, GLYPH_H, GLYPH_W, glyph_uv};
use crate::types::{
    AltitudeRegime, Faction, GamePhase, HudState, InfantryClass, menu_layout, respawn_layout,
};

pub const HUD_MODE_RECT: f32 = 0.0;
pub const HUD_MODE_GLYPH: f32 = 1.0;
pub const HUD_MODE_CIRCLE: f32 = 2.0;
pub const HUD_MODE_DIAMOND: f32 = 3.0;
pub const HUD_MODE_LINE: f32 = 4.0;

pub(super) const ALIGN_LEFT: u8 = 0;
pub(super) const ALIGN_CENTER: u8 = 1;
pub(super) const ALIGN_RIGHT: u8 = 2;

// Packed text (scale * 8) << 2 | align; avoids float scale loads at callsites.
pub(super) const S10: u8 = 8 << 2; // 1.000
pub(super) const S11: u8 = 9 << 2; // 1.125
pub(super) const S12: u8 = 10 << 2; // 1.250
pub(super) const S13: u8 = 11 << 2; // 1.375
pub(super) const S15: u8 = 12 << 2; // 1.500
pub(super) const S17: u8 = 14 << 2; // 1.750
pub(super) const S18: u8 = 15 << 2; // 1.875
pub(super) const S20: u8 = 16 << 2; // 2.000
pub(super) const S45: u8 = 36 << 2; // 4.500
pub(super) const S52: u8 = 42 << 2; // 5.250

pub(super) const BOX_RECT: u8 = 0;
pub(super) const BOX_CHIP: u8 = 1;
pub(super) const BOX_PANEL: u8 = 2;
pub(super) const BOX_BRACKETS: u8 = 3;

// Compact static-shape bytecode flags & opcodes for anchored HUD primitives.
const OP_RECT: u8 = 0;
const OP_PANEL: u8 = 1;
const OP_LINE: u8 = 2;
const OP_CIRC: u8 = 3;
pub(super) const F_VH: u8 = 0x20;
pub(super) const F_VW: u8 = 0x40;
pub(super) const F_BOT: u8 = 0x80;

pub(super) const CP_LABELS: [&str; 9] = ["A", "B", "C", "D", "E", "F", "G", "H", "I"];
pub(super) const FLOOR_STYLES: [(u32, u32, u8); 5] = [
    (0x091A_3098, CYAN_ACCENT, 92),    // Corridor / default
    (0x1644_6ED0, CYAN_ACCENT, 210),   // Central Reactor Atrium
    (0x1232_5AC4, VANGUARD_BLUE, 185), // Launch Hangar Bays
    (0x102C_4EB8, CYAN_ACCENT, 165),   // Wing Command Rooms
    (0x0C22_3CA8, CYAN_ACCENT, 125),   // Auxiliary Chambers
];
pub(super) const CARDINALS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
pub(super) const ALT_BANDS: [(f32, f32, u32, &str); 5] = [
    (160.0, 0.14, 0x47E0_8FF5, "GND"),
    (900.0, 0.36, 0x52C7_FFF5, "ATMO"),
    (1700.0, 0.56, 0xFFD6_70F5, "CLD"),
    (3000.0, 0.78, 0xFF80_33FA, "ENT"),
    (4200.0, 1.00, 0xA38F_FFFA, "ORB"),
];
pub(super) const REGIME_ACCENT: [u32; 5] = [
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
pub(super) const GLASS_BG: u32 = 1;
pub(super) const GLASS_DARK: u32 = 2;
pub(super) const GLASS_BORDER: u32 = 3;
pub(super) const TEXT_WHITE: u32 = 4;
pub(super) const TEXT_MUTED: u32 = 5;
pub(super) const CYAN_ACCENT: u32 = 6;
pub(super) const AMBER_ACCENT: u32 = 7;
pub(super) const RED_ACCENT: u32 = 8;
pub(super) const GREEN_ACCENT: u32 = 9;
pub(super) const VANGUARD_BLUE: u32 = 10;
pub(super) const DOMINION_RED: u32 = 11;
pub(super) const VANGUARD_LABEL: u32 = 12;
pub(super) const DOMINION_LABEL: u32 = 13;
pub(super) const DARK_PILL: u32 = 14;
pub(super) const TRACK_BG: u32 = 15;
pub(super) const HOSTILE_RED: u32 = 0xFF38_38FA; // [1.0, 0.22, 0.22, 0.98]
pub(super) const ALLY_TEAL: u32 = 0x3DF5_ADF5; // [0.24, 0.96, 0.68, 0.96]
pub(super) const ALLY_CHEVRON: u32 = 0x42D8_FFB8; // subtle cyan-blue upward chevron (~0.72 alpha)
pub(super) const ELITE_GOLD: u32 = 0xFFD2_4DFA;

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
pub(super) struct Op(u8, u8, u8, u8, i16, i16, i16, i16);

const fn qpx(v: f32) -> i16 {
    (v * 4.0) as i16
}

#[allow(clippy::too_many_arguments)]
pub(super) const fn op_rect(
    flags: u8,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    col: u32,
    a: u8,
    r: f32,
) -> Op {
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
pub(super) const fn op_panel(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    bg: u32,
    bd: u32,
    a: u8,
    style: u8,
) -> Op {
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

pub(super) const fn op_line(x0: f32, y0: f32, x1: f32, y1: f32, th: f32, col: u32, a: u8) -> Op {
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

pub(super) const fn op_circ(x: f32, y: f32, r: f32, col: u32, a: u8, inner_pct: u8) -> Op {
    Op(OP_CIRC, col as u8, inner_pct, a, qpx(x), qpx(y), qpx(r), 0)
}

pub(super) const fn tb_meta(style: u8, align: u8, scale8: u8) -> u8 {
    style | (align << 2) | ((scale8 - 8) << 4)
}

const STR_BUF_CAP: usize = 128;

/// Zero-allocation fixed ASCII scratch buffer (no `Drop` glue, no unwind tables).
pub(super) struct StrBuf {
    pub(super) data: [u8; STR_BUF_CAP],
    pub(super) len: usize,
}

impl StrBuf {
    pub(super) const fn new() -> Self {
        Self {
            data: [0; STR_BUF_CAP],
            len: 0,
        }
    }

    #[inline]
    pub(super) fn clear(&mut self) {
        self.len = 0;
    }

    pub(super) fn push(&mut self, b: u8) {
        if self.len < STR_BUF_CAP {
            self.data[self.len] = b;
            self.len += 1;
        }
    }

    pub(super) fn push_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.push(b);
        }
    }

    #[inline]
    pub(super) fn push_str(&mut self, s: &str) {
        self.push_bytes(s.as_bytes());
    }

    #[inline]
    pub(super) fn push_sep(&mut self, s: &str) {
        self.push_bytes(b" // ");
        self.push_bytes(s.as_bytes());
    }

    #[inline]
    pub(super) fn push_int(&mut self, val: f32) {
        fmt_fixed_bytes(self, val, 0, 0, false, false);
    }

    #[inline(never)]
    pub(super) fn push_fixed_ascii(&mut self, raw: &[u8]) {
        for &c in raw {
            if c == 0 {
                break;
            }
            if (32..=95).contains(&c) {
                self.push(c);
            }
        }
    }

    #[inline(never)]
    pub(super) fn push_room_code(&mut self, code: &[u8]) {
        if code.first().copied().unwrap_or(0) != 0 {
            self.push_fixed_ascii(code);
        } else {
            self.push_bytes(b"----");
        }
    }

    #[inline]
    pub(super) fn as_bytes(&self) -> &[u8] {
        &self.data[..self.len.min(STR_BUF_CAP)]
    }
}

#[inline]
const fn resolve_col(c: u32) -> u32 {
    if c < 16 { PALETTE[c as usize] } else { c }
}

#[inline(never)]
pub(super) fn ca(c: u32, alpha: u8) -> u32 {
    (resolve_col(c) & 0xFFFF_FF00) | (alpha as u32)
}

#[inline(never)]
pub(super) fn scale_alpha(c: u32, factor: f32) -> u32 {
    let r = resolve_col(c);
    let a = (((r & 0xFF) as f32) * saturate(factor)).round() as u8;
    (r & 0xFFFF_FF00) | (a as u32)
}

#[inline]
pub(super) fn marksman_scope_alpha(hud: &HudState) -> f32 {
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
pub(super) fn dim_a(c: u32, alpha: u8, full: bool) -> u32 {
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

pub(super) fn wrap_pi(mut a: f32) -> f32 {
    while a > PI {
        a -= TAU;
    }
    while a < -PI {
        a += TAU;
    }
    a
}

pub(super) fn faction_col(faction: Faction) -> u32 {
    match faction {
        Faction::Vanguard => VANGUARD_BLUE,
        Faction::Dominion => DOMINION_RED,
        Faction::Neutral => 0xEBDB_9EFF,
    }
}

pub(super) fn faction_label_col(faction: Faction) -> u32 {
    match faction {
        Faction::Vanguard => VANGUARD_LABEL,
        Faction::Dominion => DOMINION_LABEL,
        Faction::Neutral => TEXT_WHITE,
    }
}

#[inline]
pub(super) fn is_friendly(hud: &HudState, faction: Faction) -> bool {
    faction == hud.player_faction
}

#[inline]
pub(super) fn is_enemy(hud: &HudState, faction: Faction) -> bool {
    faction != Faction::Neutral && faction != hud.player_faction
}

pub(super) fn regime_idx(regime: AltitudeRegime) -> usize {
    match regime {
        AltitudeRegime::Ground => 0,
        AltitudeRegime::LowAtmosphere => 1,
        AltitudeRegime::CloudDeck => 2,
        AltitudeRegime::UpperAtmosphere => 3,
        AltitudeRegime::LowOrbit => 4,
    }
}

#[inline(never)]
pub(super) fn rate_col(v: f32) -> u32 {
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
pub(super) fn altitude_to_ribbon_t(alt_m: f32) -> f32 {
    let a = clamp(alt_m, 0.0, 4200.0);
    let (mut m0, mut t0) = (0.0f32, 0.0f32);
    for &(m1, t1, _, _) in &ALT_BANDS {
        if a <= m1 {
            return crate::math::lerp(t0, t1, (a - m0) / (m1 - m0));
        }
        m0 = m1;
        t0 = t1;
    }
    1.0
}

#[inline(never)]
pub(super) fn class_unlocked(hud: &HudState, cls: InfantryClass) -> bool {
    match cls {
        InfantryClass::Jet => hud.unlocked_jet || hud.player_score >= cls.unlock_threshold(),
        InfantryClass::Infiltrator | InfantryClass::Aegis => {
            hud.unlocked_infiltrator || hud.player_score >= cls.unlock_threshold()
        }
        _ => true,
    }
}

/// Formats a finite `f32` with 0, 1, or 2 decimal places into ASCII bytes without `core::num::flt2dec`.
#[inline(never)]
pub(super) fn fmt_fixed_bytes(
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
pub(super) fn snap_text_scale(scale: f32) -> f32 {
    if scale < 2.25 {
        scale.round().max(1.0)
    } else {
        (scale * 2.0).round() * 0.5
    }
}

#[inline(never)]
pub(super) fn gp_str<'a>(hud: &HudState, gp: &'a str, kb: &'a str) -> &'a str {
    if hud.using_gamepad { gp } else { kb }
}

/// 3-way input-mode prompt selector: clean mobile touch vs controller glyphs vs desktop KBM (PRD 064).
#[inline(never)]
pub(super) fn mode_str<'a>(hud: &HudState, touch: &'a str, gp: &'a str, kbm: &'a str) -> &'a str {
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
pub(super) fn push_touch_clean_alert(buf: &mut StrBuf, text: &str) {
    buf.clear();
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

/// Logical 720p HUD builder; emits unscaled shape quads and scales them in a single pass at the end.
pub(super) struct HudBuilder<'a> {
    out: &'a mut Vec<HudQuad>,
    pub(super) buf: StrBuf,
    pub(super) s: f32,
    pub(super) vw: f32,
    pub(super) vh: f32,
    pub(super) pulse: f32,
    pub(super) fast_pulse: f32,
}

impl<'a> HudBuilder<'a> {
    pub(super) fn new(out: &'a mut Vec<HudQuad>, width: f32, height: f32, time: f32) -> Self {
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
    pub(super) fn on_screen(&self, x: f32, y: f32, mx: f32, my: f32) -> Option<(f32, f32)> {
        if x >= mx && x <= 1.0 - mx && y >= my && y <= 1.0 - my {
            Some((x * self.vw, y * self.vh))
        } else {
            None
        }
    }

    #[inline(never)]
    pub(super) fn pulse_col(&self, col: u32, fast: bool) -> u32 {
        ca(
            col,
            (178.0 + 76.0 * if fast { self.fast_pulse } else { self.pulse }) as u8,
        )
    }

    #[inline(never)]
    pub(super) fn boost_col(&self, hud: &HudState) -> u32 {
        if hud.is_boosting {
            self.pulse_col(AMBER_ACCENT, true)
        } else {
            ca(AMBER_ACCENT, 224)
        }
    }

    #[inline(never)]
    pub(super) fn heat_col(&self, hud: &HudState) -> u32 {
        if hud.weapon_overheated {
            self.pulse_col(RED_ACCENT, true)
        } else if hud.weapon_heat > 0.70 {
            0xFF70_2EFF
        } else {
            AMBER_ACCENT
        }
    }

    #[inline(never)]
    pub(super) fn hp_col(&self, hp_frac: f32) -> u32 {
        if hp_frac > 0.60 {
            GREEN_ACCENT
        } else if hp_frac > 0.30 {
            AMBER_ACCENT
        } else {
            self.pulse_col(HOSTILE_RED, true)
        }
    }

    #[inline(never)]
    pub(super) fn measure_n(&self, len: usize, scale: f32) -> f32 {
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
    pub(super) fn rbox(&mut self, x: f32, y: f32, w: f32, h: f32, col: u32, radius: f32, th: f32) {
        self.push_quad([x, y, w, h], col, [HUD_MODE_RECT, radius, th, 0.0]);
    }

    #[inline(never)]
    pub(super) fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, col: u32, radius: f32) {
        self.rbox(x, y, w, h, col, radius, 0.0);
    }

    /// Unified styled box primitive: `BOX_RECT`, `BOX_CHIP`, `BOX_PANEL`, or `BOX_BRACKETS`.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn box_ui(&mut self, x: f32, y: f32, w: f32, h: f32, bg: u32, bd: u32, style: u8) {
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
    pub(super) fn run_ops(&mut self, ox: f32, oy: f32, dyn_col: u32, ops: &[Op]) {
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
    pub(super) fn circle(&mut self, cx: f32, cy: f32, r: f32, col: u32, inner: f32) {
        self.circ(cx, cy, r, col, inner, 0.0, -1.0);
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn arc_at(
        &mut self,
        cx: f32,
        cy: f32,
        r: f32,
        col: u32,
        inner: f32,
        start: f32,
        sweep: f32,
    ) {
        self.circ(cx, cy, r, col, inner, start, sweep);
    }

    /// Curved reticle-flanking gauge centered at 9 o'clock (`!right`) or 3 o'clock (`right`).
    /// `alpha == 0` uses full `TRACK_BG` + `fill`; `> 0` scales both for dimmed/secondary arcs.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn flank_arc(
        &mut self,
        r: f32,
        inner: f32,
        right: bool,
        frac: f32,
        fill: u32,
        alpha: u8,
    ) {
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
    pub(super) fn low_hp_badge(&mut self, ax: f32, y: f32, hp: f32, hp_frac: f32) {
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
    pub(super) fn diamond(&mut self, cx: f32, cy: f32, r: f32, col: u32, inner: f32, backed: bool) {
        if backed {
            self.circle(cx, cy, -(r + 1.25), DARK_PILL, 0.0);
        }
        self.circle(cx, cy, -r, col, inner);
    }

    #[inline(never)]
    pub(super) fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, th: f32, col: u32) {
        self.push_quad([x0, y0, x1, y1], col, [HUD_MODE_LINE, th * 0.5, 0.0, 0.0]);
    }

    /// Emits a dark-backed / dual-stroke crisp reticle line (bg outline + fg hairline).
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn dual_line(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        bg_th: f32,
        bg_col: u32,
        fg_th: f32,
        fg_col: u32,
    ) {
        self.line(x0, y0, x1, y1, bg_th, bg_col);
        self.line(x0, y0, x1, y1, fg_th, fg_col);
    }

    #[inline(never)]
    pub(super) fn box_rect(&mut self, r: respawn_layout::UiRect, bg: u32, bd: u32, style: u8) {
        self.box_ui(r.x, r.y, r.w, r.h, bg, bd, style);
    }

    #[inline(never)]
    pub(super) fn rbox_rect(&mut self, r: respawn_layout::UiRect, col: u32, radius: f32, th: f32) {
        self.rbox(r.x, r.y, r.w, r.h, col, radius, th);
    }

    #[inline(never)]
    pub(super) fn rect_ui(&mut self, r: respawn_layout::UiRect, col: u32, radius: f32) {
        self.rect(r.x, r.y, r.w, r.h, col, radius);
    }

    /// Draws segment `o + u * r0 .. o + u * r1` clipped cleanly to the center avionics aperture.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn clipped_seg(
        &mut self,
        ox: f32,
        oy: f32,
        ux: f32,
        uy: f32,
        r0: f32,
        r1: f32,
        col: u32,
    ) {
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
    pub(super) fn chevron(
        &mut self,
        tip_x: f32,
        tip_y: f32,
        dx: f32,
        dy: f32,
        size: f32,
        th: f32,
        col: u32,
    ) {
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
    pub(super) fn txt(&mut self, x: f32, y: f32, col: u32, s: &str, sa: u8) {
        self.emit_text(x, y, col, Some(s), sa);
    }

    #[inline(never)]
    pub(super) fn t1(&mut self, x: f32, y: f32, col: u32, s: &str) {
        self.emit_text(x, y, col, Some(s), S10);
    }

    #[inline(never)]
    pub(super) fn tc1(&mut self, cx: f32, y: f32, col: u32, s: &str) {
        self.emit_text(cx, y, col, Some(s), S10 | ALIGN_CENTER);
    }

    #[inline(never)]
    pub(super) fn flush(&mut self, x: f32, y: f32, col: u32, sa: u8) {
        self.emit_text(x, y, col, None, sa);
    }

    /// Formats a compact ASCII template into `self.buf` without pulling in `flt2dec`:
    /// - `~+` signed int (`+142`, `-265`), `~z` 3-digit zero-padded int (`045`),
    /// - `~s` `extra` string, `~<w><d>` fixed-point float with width `w` and decimals `d`.
    #[inline(never)]
    pub(super) fn fmt_buf(&mut self, pat: &str, nums: &[f32], extra: &str) {
        self.buf.clear();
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
    pub(super) fn fmt_txt(
        &mut self,
        x: f32,
        y: f32,
        col: u32,
        sa: u8,
        pat: &str,
        nums: &[f32],
        extra: &str,
    ) {
        self.fmt_buf(pat, nums, extra);
        self.flush(x, y, col, sa);
    }

    #[inline(never)]
    pub(super) fn num1(&mut self, x: f32, y: f32, col: u32, sa: u8, pat: &str, val: f32) {
        self.fmt_txt(x, y, col, sa, pat, &[val], "");
    }

    /// Draws an auto-sized pill/chip/panel around `self.buf`; `meta = tb_meta(style, align, scale8)`.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn text_box(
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

    /// Sets `self.buf` to `text` and draws an auto-sized `text_box` around it.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn chip_str(
        &mut self,
        ax: f32,
        y: f32,
        h: f32,
        pad: f32,
        bg: u32,
        bd: u32,
        col: u32,
        meta: u8,
        text: &str,
    ) -> f32 {
        self.set_str(text);
        self.text_box(ax, y, h, pad, bg, bd, col, meta)
    }

    /// Draws a centered distance/tag pill (`dist >= 0` formats `"~00M"`, `< 0` uses `self.buf`).
    #[inline(never)]
    pub(super) fn pill(&mut self, cx: f32, y: f32, col: u32, dist: f32) {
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
    pub(super) fn set_str(&mut self, s: &str) {
        self.buf.clear();
        self.buf.push_bytes(s.as_bytes());
    }

    #[inline(never)]
    pub(super) fn draw_centered_rows(&mut self, base_y: f32, rows: &[(f32, u8, u32, &str)]) {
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
    pub(super) fn feed_card(&mut self, x: f32, y: f32, sa: u8, fade: f32, fcol: u32, right: bool) {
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
    pub(super) fn bar(&mut self, x: f32, y: f32, w: f32, h: f32, frac: f32, fill: u32, flags: u8) {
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

    /// Draws a dark-backed overhead/world mini health bar centered on `cx`.
    #[inline(never)]
    pub(super) fn outlined_bar(&mut self, cx: f32, y: f32, w: f32, h: f32, frac: f32, col: u32) {
        let x0 = cx - w * 0.5;
        self.rect(x0 - 1.0, y - 1.0, w + 2.0, h + 2.0, DARK_PILL, 1.0);
        self.bar(x0, y, w, h, frac, col, 0);
    }
}

/// Draws a full-screen dim backdrop + centered holographic modal panel + optional header/footer dividers.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_modal_frame(
    b: &mut HudBuilder<'_>,
    m: respawn_layout::UiRect,
    dim_alpha: u8,
    border: u32,
    pad_x: f32,
    header_div_y: f32,
    footer_div_y: f32,
) {
    b.rect(0.0, 0.0, b.vw, b.vh, ca(DARK_PILL, dim_alpha), 0.0);
    b.box_ui(m.x, m.y, m.w, m.h, GLASS_DARK, border, BOX_PANEL);
    if header_div_y > 0.0 {
        b.rect(
            m.x + pad_x,
            m.y + header_div_y,
            m.w - pad_x * 2.0,
            1.5,
            ca(CYAN_ACCENT, 160),
            0.5,
        );
    }
    if footer_div_y > 0.0 {
        b.rect(
            m.x + pad_x,
            m.y + footer_div_y,
            m.w - pad_x * 2.0,
            1.0,
            ca(GLASS_BORDER, 115),
            0.0,
        );
    }
}

/// Compact 4-color button theme `(fill, hover_fill, border, text_col)`.
#[derive(Clone, Copy)]
pub(super) struct BtnTheme(pub u32, pub u32, pub u32, pub u32);

pub(super) const BTN_PRIMARY: BtnTheme =
    BtnTheme(0x143D_6BE6, 0x1D58_96F2, CYAN_ACCENT, TEXT_WHITE);
pub(super) const BTN_CTRL: BtnTheme = BtnTheme(0x0A24_3EE6, 0x1541_6CF2, CYAN_ACCENT, CYAN_ACCENT);
pub(super) const BTN_GREEN: BtnTheme =
    BtnTheme(0x0C30_26E0, 0x144A_3AF0, GREEN_ACCENT, GREEN_ACCENT);
pub(super) const BTN_MUTED: BtnTheme = BtnTheme(0x1018_26E0, 0x1A26_3CF0, GLASS_BORDER, TEXT_MUTED);
pub(super) const BTN_AMBER: BtnTheme =
    BtnTheme(0x2B21_0DE0, 0x4433_12F0, AMBER_ACCENT, AMBER_ACCENT);
pub(super) const BTN_DANGER: BtnTheme =
    BtnTheme(0x3610_14E6, 0x5218_1DF2, RED_ACCENT, DOMINION_LABEL);
pub(super) const BTN_BACK: BtnTheme =
    BtnTheme(0x0C1C_30E0, 0x1735_57F0, GLASS_BORDER, VANGUARD_LABEL);
pub(super) const BTN_STEP: BtnTheme = BtnTheme(0x0B22_3CE6, 0x1540_6EF2, CYAN_ACCENT, TEXT_WHITE);
pub(super) const BTN_DOM: BtnTheme =
    BtnTheme(0x3012_18E6, 0x4A1B_24F2, DOMINION_RED, DOMINION_LABEL);
pub(super) const BTN_VAN: BtnTheme =
    BtnTheme(0x0B24_42E6, 0x1540_70F2, VANGUARD_BLUE, VANGUARD_LABEL);

/// Draws a crisp clickable holographic menu button with distinct hover highlight.
#[inline(never)]
pub(super) fn draw_menu_button(
    b: &mut HudBuilder<'_>,
    r: menu_layout::UiRect,
    label: &str,
    theme: BtnTheme,
    sa: u8,
    hovered: bool,
) {
    let BtnTheme(fill, hover_fill, border, text_col) = theme;
    let bg = if hovered { hover_fill } else { fill };
    let bd = if hovered {
        b.pulse_col(border, false)
    } else {
        border
    };
    b.box_rect(r, bg, bd, BOX_PANEL);
    if hovered {
        b.rbox_rect(r, bd, 3.0, 1.75);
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

/// Shared faction-colored button used for `SWITCH TO DOMINION/VANGUARD` buttons.
#[inline(never)]
pub(super) fn draw_faction_button(
    b: &mut HudBuilder<'_>,
    r: menu_layout::UiRect,
    is_dom: bool,
    label: &str,
    sa: u8,
    hovered: bool,
) {
    draw_menu_button(
        b,
        r,
        label,
        if is_dom { BTN_DOM } else { BTN_VAN },
        sa,
        hovered,
    );
}

/// Borrowed view of the 6 active map configuration fields rendered by `draw_map_config_grid`
/// across both Single-Player Title and Multiplayer Intermission (PRD 063).
pub(super) struct MapConfigView<'a> {
    pub(super) density_label: &'a str,
    pub(super) size_label: &'a str,
    pub(super) terrain_label: &'a str,
    pub(super) biome_label: &'a str,
    pub(super) weather_label: &'a str,
    pub(super) seed: u64,
    pub(super) is_indoor: bool,
    pub(super) locked: bool,
    pub(super) touch: bool,
    pub(super) gamepad: bool,
    pub(super) mp_keys: bool,
}

const MAP_TILE_OPEN: u8 = 0;
const MAP_TILE_NA: u8 = 1;
const MAP_TILE_LOCKED: u8 = 2;

/// Draws a crisp 2-line interactive map configuration tile shared by Single-Player Title
/// and Multiplayer Intermission (PRD 053 & PRD 063).
#[inline(never)]
pub(super) fn draw_map_config_tile(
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

#[inline]
fn pick_key<'a>(view: &MapConfigView<'_>, touch: &'a str, gp: &'a str, kb: &'a str) -> &'a str {
    if view.touch {
        touch
    } else if view.gamepad {
        gp
    } else {
        kb
    }
}

/// Renders all 6 map configuration tiles (`Mode`, `Size`, `Terrain/Layout`, `Biome`, `Weather`, `Seed`)
/// using the shared `MapConfigGrid` geometry for both Single-Player Title and Multiplayer Intermission.
#[inline(never)]
pub(super) fn draw_map_config_grid(
    b: &mut HudBuilder<'_>,
    grid: &menu_layout::MapConfigGrid,
    view: &MapConfigView<'_>,
    hovered_field: Option<menu_layout::MapConfigField>,
) {
    use menu_layout::MapConfigField;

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
    let terrain_key = if view.is_indoor {
        pick_key(
            view,
            "LAYOUT",
            if view.mp_keys {
                "[DPAD U] LAYOUT"
            } else {
                "[DPAD D] LAYOUT"
            },
            if view.mp_keys {
                "[M] LAYOUT"
            } else {
                "[L] LAYOUT"
            },
        )
    } else {
        pick_key(view, "TERRAIN", "[DPAD U] TERRAIN", "[M] TERRAIN")
    };
    let fields = [
        (
            MapConfigField::Mode,
            pick_key(view, "MODE", "[DPAD R] MODE", "[D] MODE"),
            view.density_label,
            base_state,
        ),
        (
            MapConfigField::Size,
            pick_key(view, "SIZE", "[DPAD L] SIZE", "[S] SIZE"),
            view.size_label,
            base_state,
        ),
        (
            MapConfigField::Terrain,
            terrain_key,
            view.terrain_label,
            base_state,
        ),
        (
            MapConfigField::Biome,
            pick_key(view, "BIOME", "[Y] BIOME", "[B] BIOME"),
            view.biome_label,
            base_state,
        ),
        (
            MapConfigField::Weather,
            pick_key(view, "WEATHER", "[RB] WEATHER", "[W] WEATHER"),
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
    let sr = grid.rect(MapConfigField::Seed);
    draw_map_config_tile(
        b,
        sr,
        pick_key(view, "SEED", "[X] SEED", "[N] SEED"),
        "",
        base_state,
        hovered_field == Some(MapConfigField::Seed),
    );
    let compact = sr.w < 168.0;
    let pad_x = if compact { 8.0 } else { 12.0 };
    b.buf.clear();
    b.buf.push_bytes(b"SEED ");
    b.buf.push_int((view.seed % 1_000_000) as f32);
    b.flush(
        sr.x + pad_x,
        sr.y + 22.0,
        if view.locked { TEXT_MUTED } else { TEXT_WHITE },
        if compact { S11 } else { S12 },
    );
}
