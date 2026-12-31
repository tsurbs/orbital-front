//! Shared pure-Rust `512x512` seamless tileable procedural PBR texture baker.
//!
//! Used by both the native macOS Metal renderer (`metal.rs`) and the WebGL2
//! WASM frontend (`web.rs`) so both backends produce byte-for-byte identical
//! procedural PBR surface maps:
//! - `noise_tex`: `[R = fBm, G = Voronoi F1, B = high-freq grit, A = Voronoi edge cracks]`
//! - `detail_tex`: `[RG = tangent micro-normal, B = multi-radius cavity AO, A = anisotropic strata/brush]`
//! - `ground_tex`: `[RG = height-derived ground normal, B = ground height (pebbles/clumps/cracks), A = albedo breakup]`

use crate::math::{clamp, lerp, smoothstep};

/// Width and height in texels of each baked procedural PBR texture.
pub const TEX_DIM: usize = 512;
/// Byte size of one `TEX_DIM x TEX_DIM` `RGBA8Unorm` texture (`1,048,576` bytes).
pub const TEX_BYTE_LEN: usize = TEX_DIM * TEX_DIM * 4;

/// All three tileable `512x512` `RGBA8Unorm` PBR textures baked in lockstep.
pub struct BakedTextures {
    pub noise: Vec<u8>,
    pub detail: Vec<u8>,
    pub ground: Vec<u8>,
}

#[inline]
fn p_hash(ix: i32, iy: i32, px: i32, py: i32, salt: u32) -> f32 {
    let x = ix.rem_euclid(px) as u32;
    let y = iy.rem_euclid(py) as u32;
    let mut h = x
        .wrapping_mul(0x9E37_79B9)
        .wrapping_add(y.wrapping_mul(0x85EB_CA6B))
        ^ salt;
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846C_A68B);
    h ^= h >> 16;
    (h & 0xFFFF) as f32 * (1.0 / 65535.0)
}

#[inline]
fn p_val(u: f32, v: f32, fx: i32, fy: i32, salt: u32) -> f32 {
    let x = u * fx as f32;
    let y = v * fy as f32;
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let tx = x - ix as f32;
    let ty = y - iy as f32;
    let sx = tx * tx * (3.0 - 2.0 * tx);
    let sy = ty * ty * (3.0 - 2.0 * ty);
    let a = p_hash(ix, iy, fx, fy, salt);
    let b = p_hash(ix + 1, iy, fx, fy, salt);
    let c = p_hash(ix, iy + 1, fx, fy, salt);
    let d = p_hash(ix + 1, iy + 1, fx, fy, salt);
    lerp(lerp(a, b, sx), lerp(c, d, sx), sy)
}

#[inline(never)]
fn p_fbm(u: f32, v: f32, fx0: i32, fy0: i32, octs: u32, salt: u32) -> f32 {
    let (mut sum, mut norm, mut amp, mut fx, mut fy) = (0.0f32, 0.0f32, 0.5f32, fx0, fy0);
    for i in 0..octs {
        sum += p_val(u, v, fx, fy, salt.wrapping_add(i.wrapping_mul(0x517C_C1B7))) * amp;
        norm += amp;
        fx *= 2;
        fy *= 2;
        amp *= 0.5;
    }
    sum / norm
}

#[inline(never)]
fn p_voronoi(u: f32, v: f32, freq: i32, salt: u32) -> (f32, f32, f32) {
    let x = u * freq as f32;
    let y = v * freq as f32;
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let (mut f1_sq, mut f2_sq, mut best_h) = (9.0f32, 9.0f32, 0.5f32);
    for dy in -1..=1 {
        for dx in -1..=1 {
            let cx = ix + dx;
            let cy = iy + dy;
            let hx = p_hash(cx, cy, freq, freq, salt);
            let hy = p_hash(cx, cy, freq, freq, salt ^ 0xA5A5_5A5A);
            let px = cx as f32 + 0.12 + 0.76 * hx;
            let py = cy as f32 + 0.12 + 0.76 * hy;
            let d2 = (px - x) * (px - x) + (py - y) * (py - y);
            if d2 < f1_sq {
                f2_sq = f1_sq;
                f1_sq = d2;
                best_h = hx;
            } else if d2 < f2_sq {
                f2_sq = d2;
            }
        }
    }
    let f1 = f1_sq.sqrt();
    let f2 = f2_sq.sqrt();
    (
        clamp(f1, 0.0, 1.0),
        clamp((f2 - f1) * 2.2, 0.0, 1.0),
        best_h,
    )
}

#[inline]
fn to_u8(v: f32) -> u8 {
    clamp(v * 255.0 + 0.5, 0.0, 255.0) as u8
}

#[inline(never)]
fn bake_pass1_rows(y0: usize, hc: &mut [f32], ghc: &mut [f32], gac: &mut [f32], nc: &mut [u8]) {
    const N: usize = TEX_DIM;
    let inv_n = 1.0 / N as f32;
    let rows = hc.len() / N;
    for ry in 0..rows {
        let y = y0 + ry;
        let v = y as f32 * inv_n;
        for x in 0..N {
            let u = x as f32 * inv_n;
            let fbm = p_fbm(u, v, 4, 4, 4, 0x1357_9BDF);
            let (f1, edge, _) = p_voronoi(u, v, 8, 0x2468_ACE1);
            let grit = p_fbm(u, v, 16, 16, 4, 0x9E37_79B9);
            let idx = ry * N + x;
            hc[idx] = fbm * 0.56 + grit * 0.32 + f1 * 0.12;
            let o = idx * 4;
            nc[o] = to_u8(fbm);
            nc[o + 1] = to_u8(f1);
            nc[o + 2] = to_u8(grit);
            nc[o + 3] = to_u8(edge);

            // Dedicated tileable close-range ground height + albedo breakup:
            // domain-warped organic clumps + scattered micro-pebbles + fine grit/grain
            // (no straight-edged polygon cracks baked globally, so grass/snow stay organic).
            let wx = (p_fbm(u, v, 4, 4, 2, 0xA1B2_C3D4) - 0.5) * 0.06;
            let wz = (p_fbm(u, v, 4, 4, 2, 0x5E6F_7081) - 0.5) * 0.06;
            let wu = (u + wx).rem_euclid(1.0);
            let wv = (v + wz).rem_euclid(1.0);
            let clumps = p_fbm(wu, wv, 8, 8, 4, 0x7F4A_7C15);
            let (pf1, _, phash) = p_voronoi(wu, wv, 30, 0x51A3_9C2D);
            // Irregular scattered pebbles clustered in natural pockets (not uniform scales)
            let peb_mask = smoothstep(0.46, 0.78, clumps) * if phash > 0.42 { 1.0 } else { 0.0 };
            let peb_dome = (1.0 - smoothstep(0.06, 0.36, pf1)) * peb_mask;
            let fine = p_fbm(u, v, 24, 24, 4, 0xD1B5_4A32);
            let grain = p_fbm(u, v, 64, 64, 3, 0x94D0_49BB);
            let speck = p_val(u, v, 128, 128, 0x3C6E_F372);
            let gh = clamp(
                clumps * 0.34 + fine * 0.34 + grain * 0.18 + speck * 0.06 + peb_dome * 0.30,
                0.0,
                1.0,
            );
            let galb = clamp(
                0.48 + (clumps - 0.5) * 0.34
                    + (fine - 0.5) * 0.42
                    + (grain - 0.5) * 0.28
                    + (speck - 0.5) * 0.16
                    + peb_dome * (0.24 + 0.30 * (phash - 0.5)),
                0.0,
                1.0,
            );
            ghc[idx] = gh;
            gac[idx] = galb;
        }
    }
}

#[inline(never)]
fn bake_pass2_rows(
    y0: usize,
    hmap_ref: &[f32],
    gh_ref: &[f32],
    ga_ref: &[f32],
    nbuf_ref: &[u8],
    dc: &mut [u8],
    gc: &mut [u8],
) {
    const N: usize = TEX_DIM;
    let inv_n = 1.0 / N as f32;
    let rows = dc.len() / (N * 4);
    for ry in 0..rows {
        let y = y0 + ry;
        let v = y as f32 * inv_n;
        let ym = (y + N - 1) & (N - 1);
        let yp = (y + 1) & (N - 1);
        let ym3 = (y + N - 3) & (N - 1);
        let yp3 = (y + 3) & (N - 1);
        for x in 0..N {
            let u = x as f32 * inv_n;
            let xm = (x + N - 1) & (N - 1);
            let xp = (x + 1) & (N - 1);
            let xm3 = (x + N - 3) & (N - 1);
            let xp3 = (x + 3) & (N - 1);
            let gidx = y * N + x;
            let hc = hmap_ref[gidx];
            let dx = (hmap_ref[y * N + xp] - hmap_ref[y * N + xm]) * 22.0;
            let dy = (hmap_ref[yp * N + x] - hmap_ref[ym * N + x]) * 22.0;
            let inv = 1.0 / (dx * dx + dy * dy + 1.0).sqrt();
            let avg1 = 0.25
                * (hmap_ref[y * N + xm]
                    + hmap_ref[y * N + xp]
                    + hmap_ref[ym * N + x]
                    + hmap_ref[yp * N + x]);
            let avg3 = 0.25
                * (hmap_ref[y * N + xm3]
                    + hmap_ref[y * N + xp3]
                    + hmap_ref[ym3 * N + x]
                    + hmap_ref[yp3 * N + x]);
            let cav = clamp(0.5 + (hc - avg1) * 14.0 + (hc - avg3) * 5.0, 0.0, 1.0);
            let grain = p_fbm(u, v, 4, 32, 4, 0xC2B2_AE35) * 0.72
                + (nbuf_ref[gidx * 4 + 2] as f32 / 255.0) * 0.28;
            let o = (ry * N + x) * 4;
            dc[o] = to_u8(-dx * inv * 0.5 + 0.5);
            dc[o + 1] = to_u8(-dy * inv * 0.5 + 0.5);
            dc[o + 2] = to_u8(cav);
            dc[o + 3] = to_u8(grain);

            // Height-derived ground tangent normal + height + albedo breakup
            let gdx = (gh_ref[y * N + xp] - gh_ref[y * N + xm]) * 28.0;
            let gdy = (gh_ref[yp * N + x] - gh_ref[ym * N + x]) * 28.0;
            let ginv = 1.0 / (gdx * gdx + gdy * gdy + 1.0).sqrt();
            gc[o] = to_u8(-gdx * ginv * 0.5 + 0.5);
            gc[o + 1] = to_u8(-gdy * ginv * 0.5 + 0.5);
            gc[o + 2] = to_u8(gh_ref[gidx]);
            gc[o + 3] = to_u8(ga_ref[gidx]);
        }
    }
}

/// Bakes all three seamless tileable `512x512` `RGBA8Unorm` procedural PBR textures.
///
/// Runs in parallel across CPU threads via `std::thread::scope` on native platforms,
/// and directly in a deterministic single-threaded loop on `wasm32`.
#[inline(never)]
pub fn bake_procedural_textures() -> BakedTextures {
    const N: usize = TEX_DIM;
    let mut hmap = vec![0.0f32; N * N];
    let mut g_hmap = vec![0.0f32; N * N];
    let mut g_alb = vec![0.0f32; N * N];
    let mut nbuf = vec![0u8; TEX_BYTE_LEN];
    let mut dbuf = vec![0u8; TEX_BYTE_LEN];
    let mut gbuf = vec![0u8; TEX_BYTE_LEN];

    #[cfg(not(target_arch = "wasm32"))]
    {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 8);
        let rows_per_chunk = N.div_ceil(threads);

        std::thread::scope(|scope| {
            let mut h_chunks = hmap.chunks_mut(rows_per_chunk * N);
            let mut gh_chunks = g_hmap.chunks_mut(rows_per_chunk * N);
            let mut ga_chunks = g_alb.chunks_mut(rows_per_chunk * N);
            let mut n_chunks = nbuf.chunks_mut(rows_per_chunk * N * 4);
            for ti in 0..threads {
                let Some(hc) = h_chunks.next() else { break };
                let Some(ghc) = gh_chunks.next() else { break };
                let Some(gac) = ga_chunks.next() else { break };
                let Some(nc) = n_chunks.next() else { break };
                let y0 = ti * rows_per_chunk;
                scope.spawn(move || bake_pass1_rows(y0, hc, ghc, gac, nc));
            }
        });

        let hmap_ref = &hmap;
        let gh_ref = &g_hmap;
        let ga_ref = &g_alb;
        let nbuf_ref = &nbuf;
        std::thread::scope(|scope| {
            let mut d_chunks = dbuf.chunks_mut(rows_per_chunk * N * 4);
            let mut g_chunks = gbuf.chunks_mut(rows_per_chunk * N * 4);
            for ti in 0..threads {
                let Some(dc) = d_chunks.next() else { break };
                let Some(gc) = g_chunks.next() else { break };
                let y0 = ti * rows_per_chunk;
                scope.spawn(move || {
                    bake_pass2_rows(y0, hmap_ref, gh_ref, ga_ref, nbuf_ref, dc, gc);
                });
            }
        });
    }

    #[cfg(target_arch = "wasm32")]
    {
        bake_pass1_rows(0, &mut hmap, &mut g_hmap, &mut g_alb, &mut nbuf);
        bake_pass2_rows(0, &hmap, &g_hmap, &g_alb, &nbuf, &mut dbuf, &mut gbuf);
    }

    BakedTextures {
        noise: nbuf,
        detail: dbuf,
        ground: gbuf,
    }
}

/// Downsamples a square `sz x sz` `RGBA8Unorm` texture by 2x, renormalizing `RG` tangent normals
/// when `is_normal == true`.
#[inline(never)]
pub fn downsample_rgba8_mip(cur: &[u8], sz: usize, is_normal: bool) -> Vec<u8> {
    let nsz = (sz / 2).max(1);
    let mut nxt = vec![0u8; nsz * nsz * 4];
    for y in 0..nsz {
        for x in 0..nsz {
            let s0 = ((y * 2) * sz + x * 2) * 4;
            let s1 = s0 + 4;
            let s2 = s0 + sz * 4;
            let s3 = s2 + 4;
            let d = (y * nsz + x) * 4;
            if is_normal {
                let (mut nx, mut ny, mut nz) = (0.0f32, 0.0f32, 0.0f32);
                for si in [s0, s1, s2, s3] {
                    let fx = cur[si] as f32 / 127.5 - 1.0;
                    let fy = cur[si + 1] as f32 / 127.5 - 1.0;
                    nx += fx;
                    ny += fy;
                    nz += (1.0 - fx * fx - fy * fy).max(0.05).sqrt();
                }
                let inv = 1.0 / (nx * nx + ny * ny + nz * nz).max(1e-4).sqrt();
                nxt[d] = to_u8(nx * inv * 0.5 + 0.5);
                nxt[d + 1] = to_u8(ny * inv * 0.5 + 0.5);
            } else {
                nxt[d] = ((cur[s0] as u16 + cur[s1] as u16 + cur[s2] as u16 + cur[s3] as u16 + 2)
                    >> 2) as u8;
                nxt[d + 1] = ((cur[s0 + 1] as u16
                    + cur[s1 + 1] as u16
                    + cur[s2 + 1] as u16
                    + cur[s3 + 1] as u16
                    + 2)
                    >> 2) as u8;
            }
            nxt[d + 2] = ((cur[s0 + 2] as u16
                + cur[s1 + 2] as u16
                + cur[s2 + 2] as u16
                + cur[s3 + 2] as u16
                + 2)
                >> 2) as u8;
            nxt[d + 3] = ((cur[s0 + 3] as u16
                + cur[s1 + 3] as u16
                + cur[s2 + 3] as u16
                + cur[s3 + 3] as u16
                + 2)
                >> 2) as u8;
        }
    }
    nxt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn procedural_textures_bake_deterministically_with_rich_channels_and_mips() {
        let baked = bake_procedural_textures();
        assert_eq!(baked.noise.len(), TEX_BYTE_LEN);
        assert_eq!(baked.detail.len(), TEX_BYTE_LEN);
        assert_eq!(baked.ground.len(), TEX_BYTE_LEN);

        // Single-threaded pass1+pass2 must match multi-threaded output byte-for-byte
        // (proving wasm32 single-thread path is byte-identical to native multi-thread).
        let mut hmap = vec![0.0f32; TEX_DIM * TEX_DIM];
        let mut g_hmap = vec![0.0f32; TEX_DIM * TEX_DIM];
        let mut g_alb = vec![0.0f32; TEX_DIM * TEX_DIM];
        let mut nbuf = vec![0u8; TEX_BYTE_LEN];
        let mut dbuf = vec![0u8; TEX_BYTE_LEN];
        let mut gbuf = vec![0u8; TEX_BYTE_LEN];
        bake_pass1_rows(0, &mut hmap, &mut g_hmap, &mut g_alb, &mut nbuf);
        bake_pass2_rows(0, &hmap, &g_hmap, &g_alb, &nbuf, &mut dbuf, &mut gbuf);
        assert_eq!(baked.noise, nbuf);
        assert_eq!(baked.detail, dbuf);
        assert_eq!(baked.ground, gbuf);

        // Every channel of all three textures should exhibit genuine variance (not flat/zero).
        for (name, buf) in [
            ("noise", &baked.noise),
            ("detail", &baked.detail),
            ("ground", &baked.ground),
        ] {
            for ch in 0..4 {
                let mut min_v = 255u8;
                let mut max_v = 0u8;
                for px in buf.as_chunks::<4>().0.iter().step_by(17) {
                    min_v = min_v.min(px[ch]);
                    max_v = max_v.max(px[ch]);
                }
                assert!(
                    max_v.saturating_sub(min_v) >= 40,
                    "{name} channel {ch} lacked variance: [{min_v}..{max_v}]"
                );
            }
        }

        // Verify mipmap downsampler for both color and normal textures.
        let mip_n = downsample_rgba8_mip(&baked.noise, TEX_DIM, false);
        let mip_d = downsample_rgba8_mip(&baked.detail, TEX_DIM, true);
        assert_eq!(mip_n.len(), (TEX_DIM / 2) * (TEX_DIM / 2) * 4);
        assert_eq!(mip_d.len(), (TEX_DIM / 2) * (TEX_DIM / 2) * 4);
    }
}
