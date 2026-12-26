//! Embedded crisp 5x7 sci-fi ASCII bitmap font and `R8Unorm` GPU atlas generator.

/// Atlas grid layout: 16 columns x 6 rows of 8x8 texel cells = 128x48 `R8Unorm` texture
/// covering ASCII codes `32..=95` (64 glyphs, with lowercase `a..=z` folded to `A..=Z`).
pub const ATLAS_WIDTH: u32 = 128;
pub const ATLAS_HEIGHT: u32 = 48;
pub const CELL_SIZE: u32 = 8;
pub const ATLAS_COLS: u32 = 16;

pub const GLYPH_W: f32 = 5.0;
pub const GLYPH_H: f32 = 7.0;
pub const GLYPH_ADVANCE: f32 = 6.0;

/// Returns the 7-row 5-bit bitmap for an ASCII character (bit 4 = leftmost pixel, bit 0 = rightmost).
/// Lowercase letters are automatically uppercased for crisp military/sci-fi HUD typography.
pub fn glyph_bitmap(ch: char) -> [u8; 7] {
    let c = ch.to_ascii_uppercase();
    match c {
        ' ' => [0, 0, 0, 0, 0, 0, 0],
        '!' => [
            0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00000, 0b00100,
        ],
        '"' => [
            0b01010, 0b01010, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000,
        ],
        '#' => [
            0b01010, 0b11111, 0b01010, 0b01010, 0b11111, 0b01010, 0b00000,
        ],
        '$' => [
            0b00100, 0b01111, 0b10100, 0b01110, 0b00101, 0b11110, 0b00100,
        ],
        '%' => [
            0b11001, 0b11010, 0b00100, 0b00100, 0b01011, 0b10011, 0b00000,
        ],
        '&' => [
            0b01100, 0b10010, 0b10100, 0b01000, 0b10101, 0b10010, 0b01101,
        ],
        '\'' => [
            0b00100, 0b00100, 0b01000, 0b00000, 0b00000, 0b00000, 0b00000,
        ],
        '(' => [
            0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010,
        ],
        ')' => [
            0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000,
        ],
        '*' => [
            0b00000, 0b00100, 0b10101, 0b01110, 0b10101, 0b00100, 0b00000,
        ],
        '+' => [
            0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000,
        ],
        ',' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00100, 0b00100, 0b01000,
        ],
        '-' => [
            0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000,
        ],
        '.' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100,
        ],
        '/' => [
            0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000,
        ],
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110,
        ],
        ':' => [
            0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000,
        ],
        ';' => [
            0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b01000,
        ],
        '<' => [
            0b00010, 0b00100, 0b01000, 0b10000, 0b01000, 0b00100, 0b00010,
        ],
        '=' => [
            0b00000, 0b00000, 0b11111, 0b00000, 0b11111, 0b00000, 0b00000,
        ],
        '>' => [
            0b01000, 0b00100, 0b00010, 0b00001, 0b00010, 0b00100, 0b01000,
        ],
        '?' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b00100, 0b00000, 0b00100,
        ],
        '@' => [
            0b01110, 0b10001, 0b10111, 0b10101, 0b10110, 0b10000, 0b01110,
        ],
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'C' => [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
        'D' => [
            0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'G' => [
            0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110,
        ],
        'H' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'I' => [
            0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'J' => [
            0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'N' => [
            0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
        ],
        'O' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'Q' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'U' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'W' => [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001,
        ],
        'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        'Y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'Z' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
        '[' => [
            0b01110, 0b01000, 0b01000, 0b01000, 0b01000, 0b01000, 0b01110,
        ],
        '\\' => [
            0b10000, 0b01000, 0b01000, 0b00100, 0b00010, 0b00010, 0b00001,
        ],
        ']' => [
            0b01110, 0b00010, 0b00010, 0b00010, 0b00010, 0b00010, 0b01110,
        ],
        '^' => [
            0b00100, 0b01010, 0b10001, 0b00000, 0b00000, 0b00000, 0b00000,
        ],
        '_' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b11111,
        ],
        _ => [
            0b11111, 0b10001, 0b10101, 0b10101, 0b10101, 0b10001, 0b11111,
        ],
    }
}

/// Maps any char to its slot index (`0..64`) in the bitmap atlas.
#[inline]
pub fn glyph_slot(ch: char) -> u32 {
    let upper = ch.to_ascii_uppercase() as u32;
    if (32..=95).contains(&upper) {
        upper - 32
    } else {
        // Map unknown characters to '?' (ASCII 63 -> slot 31)
        31
    }
}

/// Builds the `ATLAS_WIDTH * ATLAS_HEIGHT` (`128 * 48`) single-channel `R8Unorm` bitmap atlas.
/// Each 5x7 glyph is placed at local `(1..6, 0..7)` inside its 8x8 cell with clean padding.
pub fn build_font_atlas() -> Vec<u8> {
    let mut pixels = vec![0u8; (ATLAS_WIDTH * ATLAS_HEIGHT) as usize];
    for slot in 0..64u32 {
        let ch = char::from((slot + 32) as u8);
        let rows = glyph_bitmap(ch);
        let cell_x = (slot % ATLAS_COLS) * CELL_SIZE;
        let cell_y = (slot / ATLAS_COLS) * CELL_SIZE;
        for (ry, &mask) in rows.iter().enumerate() {
            for rx in 0..5u32 {
                if (mask & (1 << (4 - rx))) != 0 {
                    let px = cell_x + 1 + rx;
                    let py = cell_y + (ry as u32);
                    pixels[(py * ATLAS_WIDTH + px) as usize] = 255;
                }
            }
        }
    }
    pixels
}

/// Returns `[u0, v0, u1, v1]` UV rect for sampling a character's 5x7 pixels cleanly.
#[inline]
pub fn glyph_uv(ch: char) -> [f32; 4] {
    let slot = glyph_slot(ch);
    let cell_x = ((slot % ATLAS_COLS) * CELL_SIZE) as f32;
    let cell_y = ((slot / ATLAS_COLS) * CELL_SIZE) as f32;
    let inv_w = 1.0 / (ATLAS_WIDTH as f32);
    let inv_h = 1.0 / (ATLAS_HEIGHT as f32);
    [
        (cell_x + 1.0) * inv_w,
        cell_y * inv_h,
        (cell_x + 6.0) * inv_w,
        (cell_y + 7.0) * inv_h,
    ]
}

/// Returns the rendered pixel width of `text` at pixel multiplier `scale`.
#[inline]
pub fn measure_text(text: &str, scale: f32) -> f32 {
    let count = text.chars().count();
    if count == 0 {
        0.0
    } else {
        ((count as f32) * GLYPH_ADVANCE - 1.0) * scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_alphanumeric_and_hud_punctuation_glyph_is_non_empty() {
        let required = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!%()+,-./:<>?[]_";
        for ch in required.chars() {
            let bits = glyph_bitmap(ch);
            assert!(
                bits.iter().any(|&r| r != 0),
                "glyph '{ch}' must have lit pixels"
            );
            let uv = glyph_uv(ch);
            assert!(uv[0] >= 0.0 && uv[2] <= 1.0 && uv[2] > uv[0]);
            assert!(uv[1] >= 0.0 && uv[3] <= 1.0 && uv[3] > uv[1]);
        }
        assert!(glyph_bitmap(' ').iter().all(|&r| r == 0));
        assert_eq!(glyph_bitmap('a'), glyph_bitmap('A'));
        assert_eq!(glyph_slot('z'), glyph_slot('Z'));
    }

    #[test]
    fn font_atlas_has_expected_dimensions_and_lit_pixels() {
        let atlas = build_font_atlas();
        assert_eq!(atlas.len(), (ATLAS_WIDTH * ATLAS_HEIGHT) as usize);
        let lit = atlas.iter().filter(|&&b| b == 255).count();
        assert!(lit > 500, "atlas should contain hundreds of glyph texels");
    }

    #[test]
    fn measure_text_scales_linearly() {
        assert_eq!(measure_text("", 2.0), 0.0);
        assert_eq!(measure_text("A", 2.0), 10.0);
        assert_eq!(measure_text("AB", 2.0), 22.0);
    }
}
