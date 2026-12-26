//! Zero-dependency pure-Rust PNG encoder (RGBA8 + zlib stored blocks + CRC32 + Adler32).

use std::fs::File;
use std::io::Write;
use std::path::Path;

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Computes standard IEEE 802.3 CRC-32 used by PNG chunks.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
        }
    }
    !crc
}

/// Computes RFC 1950 Adler-32 checksum used at the end of a zlib stream.
pub fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65521;
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &b in data {
        s1 = (s1 + b as u32) % MOD_ADLER;
        s2 = (s2 + s1) % MOD_ADLER;
    }
    (s2 << 16) | s1
}

fn append_chunk(out: &mut Vec<u8>, chunk_type: [u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(&chunk_type);
    out.extend_from_slice(payload);
    let checksum = crc32(&out[crc_start..]);
    out.extend_from_slice(&checksum.to_be_bytes());
}

/// Encodes tightly packed `RGBA8` pixel data (`width * height * 4` bytes) into a valid PNG buffer.
pub fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("PNG dimensions must be non-zero".to_string());
    }
    let row_bytes = (width as usize)
        .checked_mul(4)
        .ok_or_else(|| "PNG row size overflow".to_string())?;
    let expected = row_bytes
        .checked_mul(height as usize)
        .ok_or_else(|| "PNG buffer size overflow".to_string())?;
    if rgba.len() != expected {
        return Err(format!(
            "PNG RGBA buffer size mismatch: got {}, expected {}",
            rgba.len(),
            expected
        ));
    }

    // Build filtered scanlines (filter type 0 = None for every scanline).
    let raw_len = (row_bytes + 1) * (height as usize);
    let mut raw = Vec::with_capacity(raw_len);
    for row in 0..(height as usize) {
        raw.push(0u8);
        let start = row * row_bytes;
        raw.extend_from_slice(&rgba[start..start + row_bytes]);
    }

    // Wrap raw scanlines in a valid zlib stream using uncompressed DEFLATE stored blocks.
    let block_count = raw.len().div_ceil(65535).max(1);
    let mut zlib = Vec::with_capacity(2 + raw.len() + block_count * 5 + 4);
    zlib.push(0x78); // CMF: deflate, 32K window
    zlib.push(0x01); // FLG: no dict, fastest level (0x7801 % 31 == 0)

    let mut offset = 0usize;
    while offset < raw.len() {
        let remaining = raw.len() - offset;
        let chunk_len = remaining.min(65535);
        let is_final = offset + chunk_len == raw.len();
        zlib.push(if is_final { 0x01 } else { 0x00 });
        let len16 = chunk_len as u16;
        zlib.extend_from_slice(&len16.to_le_bytes());
        zlib.extend_from_slice(&(!len16).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + chunk_len]);
        offset += chunk_len;
    }

    let adler = adler32(&raw);
    zlib.extend_from_slice(&adler.to_be_bytes());

    // Assemble full PNG byte stream.
    let mut png = Vec::with_capacity(8 + 25 + 12 + zlib.len() + 12);
    png.extend_from_slice(&PNG_SIGNATURE);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // color type: RGBA
    ihdr[10] = 0; // compression: deflate
    ihdr[11] = 0; // filter: adaptive
    ihdr[12] = 0; // interlace: none
    append_chunk(&mut png, *b"IHDR", &ihdr);
    append_chunk(&mut png, *b"IDAT", &zlib);
    append_chunk(&mut png, *b"IEND", &[]);

    Ok(png)
}

/// Converts a `BGRA8Unorm` GPU framebuffer (with arbitrary `bytes_per_row` stride)
/// into an opaque RGBA PNG written to `path`.
pub fn write_bgra_png(
    path: &Path,
    width: u32,
    height: u32,
    bgra: &[u8],
    bytes_per_row: usize,
) -> Result<(), String> {
    let min_stride = (width as usize) * 4;
    if bytes_per_row < min_stride {
        return Err(format!(
            "invalid bytes_per_row {bytes_per_row} < {min_stride}"
        ));
    }
    let required = bytes_per_row
        .checked_mul(height as usize)
        .ok_or_else(|| "BGRA stride overflow".to_string())?;
    if bgra.len() < required {
        return Err(format!(
            "BGRA buffer too small: {} < {}",
            bgra.len(),
            required
        ));
    }

    let mut rgba = vec![0u8; min_stride * (height as usize)];
    for y in 0..(height as usize) {
        let src_row = &bgra[y * bytes_per_row..y * bytes_per_row + min_stride];
        let dst_row = &mut rgba[y * min_stride..(y + 1) * min_stride];
        for (src_px, dst_px) in src_row
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
        {
            dst_px[0] = src_px[2]; // R
            dst_px[1] = src_px[1]; // G
            dst_px[2] = src_px[0]; // B
            dst_px[3] = 255; // Opaque output image
        }
    }

    let png_bytes = encode_rgba_png(width, height, &rgba)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create capture dir {}: {e}", parent.display()))?;
    }
    let mut file =
        File::create(path).map_err(|e| format!("failed to create PNG {}: {e}", path.display()))?;
    file.write_all(&png_bytes)
        .map_err(|e| format!("failed to write PNG {}: {e}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_and_adler32_match_known_test_vectors() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn encode_rgba_png_produces_valid_chunks_and_crcs() {
        let w = 4u32;
        let h = 3u32;
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&[(x * 60) as u8, (y * 80) as u8, 200, 255]);
            }
        }
        let png = encode_rgba_png(w, h, &rgba).expect("encode png");
        assert_eq!(&png[0..8], &PNG_SIGNATURE);

        // Parse and validate every chunk CRC + chunk sequence: IHDR -> IDAT -> IEND
        let mut pos = 8usize;
        let mut types = Vec::new();
        while pos < png.len() {
            let len = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
            let ty = &png[pos + 4..pos + 8];
            types.push([ty[0], ty[1], ty[2], ty[3]]);
            let data_end = pos + 8 + len;
            let expected_crc = u32::from_be_bytes(png[data_end..data_end + 4].try_into().unwrap());
            let actual_crc = crc32(&png[pos + 4..data_end]);
            assert_eq!(actual_crc, expected_crc, "CRC mismatch for chunk {ty:?}");
            if ty == b"IHDR" {
                assert_eq!(len, 13);
                assert_eq!(
                    u32::from_be_bytes(png[pos + 8..pos + 12].try_into().unwrap()),
                    w
                );
                assert_eq!(
                    u32::from_be_bytes(png[pos + 12..pos + 16].try_into().unwrap()),
                    h
                );
                assert_eq!(png[pos + 16], 8);
                assert_eq!(png[pos + 17], 6);
            }
            pos = data_end + 4;
        }
        assert_eq!(pos, png.len());
        assert_eq!(types, vec![*b"IHDR", *b"IDAT", *b"IEND"]);
    }

    #[test]
    fn encode_rgba_png_handles_multi_block_deflate_images() {
        // 300x100 RGBA = 120,100 raw bytes (> 65,535 stored block limit)
        let w = 300u32;
        let h = 100u32;
        let rgba = vec![128u8; (w * h * 4) as usize];
        let png = encode_rgba_png(w, h, &rgba).expect("multi-block png");
        assert_eq!(&png[0..8], &PNG_SIGNATURE);
        assert!(png.len() > rgba.len());
    }
}
