use crate::math::{Vec2, Vec3, clamp, lerp, smoothstep};
use crate::physics::terrain::{TERRAIN_INNER_CELLS, TERRAIN_INNER_HALF};
use crate::procgen::builder::safe_unit;
use crate::terrain_math::{LiquidKind, MapSpec, TERRAIN_OUTER_RADIUS};
use crate::types::{MeshData, Vertex};

const INNER_HALF_EXTENT: f32 = TERRAIN_INNER_HALF;
const INNER_CELLS: usize = TERRAIN_INNER_CELLS;
const OUTER_RINGS: usize = 14;

/// Builds the seamless Battlefront ground terrain mesh (`MeshId::Terrain`) from `MapSpec`:
/// - High-resolution `160x160` inner grid covering `[-1300..+1300]` so archetype landmarks,
///   corridor ramps, and level Command Post / Landing Pad plateaus stay razor sharp.
/// - Seamless 14-ring radial outer planetary apron extending from the exact square perimeter
///   out to `TERRAIN_OUTER_RADIUS` (`5600m`), sharing perimeter vertex indices with zero cracks.
/// - Biome-driven vertex coloring harmonized with the planetary apron and `PlanetSphere` cap.
#[inline(never)]
pub fn build_terrain_mesh(map: &MapSpec) -> MeshData {
    let stride = INNER_CELLS + 1;
    let inner_vert_count = stride * stride;
    let perim_count = INNER_CELLS * 4;
    let total_verts = inner_vert_count + perim_count * OUTER_RINGS;
    let total_indices = (INNER_CELLS * INNER_CELLS * 6) + (perim_count * OUTER_RINGS * 6);

    let mut vertices = Vec::with_capacity(total_verts);
    let mut indices = Vec::with_capacity(total_indices);

    let step = (INNER_HALF_EXTENT * 2.0) / (INNER_CELLS as f32);

    // 1. Dense inner grid covering [-1300..+1300] x [-1300..+1300]
    for iz in 0..=INNER_CELLS {
        let z = -INNER_HALF_EXTENT + (iz as f32) * step;
        for ix in 0..=INNER_CELLS {
            let x = -INNER_HALF_EXTENT + (ix as f32) * step;
            vertices.push(sample_terrain_vertex(map, x, z));
        }
    }

    for iz in 0..INNER_CELLS {
        for ix in 0..INNER_CELLS {
            let v00 = (iz * stride + ix) as u32;
            let v10 = v00 + 1;
            let v01 = ((iz + 1) * stride + ix) as u32;
            let v11 = v01 + 1;
            // Right-handed Y-up: (+Z) x (+X) == +Y -> CCW viewed from above!
            indices.extend_from_slice(&[v00, v01, v10, v10, v01, v11]);
        }
    }

    // 2. Collect exact inner square perimeter indices in CCW order viewed from +Y.
    let mut perim_indices: Vec<u32> = Vec::with_capacity(perim_count);
    let mut perim_xz: Vec<Vec2> = Vec::with_capacity(perim_count);

    let grid_idx = |ix: usize, iz: usize| -> u32 { (iz * stride + ix) as u32 };
    let grid_xz = |ix: usize, iz: usize| -> Vec2 {
        Vec2::new(
            -INNER_HALF_EXTENT + (ix as f32) * step,
            -INNER_HALF_EXTENT + (iz as f32) * step,
        )
    };

    for iz in (1..=INNER_CELLS).rev() {
        perim_indices.push(grid_idx(INNER_CELLS, iz));
        perim_xz.push(grid_xz(INNER_CELLS, iz));
    }
    for ix in (1..=INNER_CELLS).rev() {
        perim_indices.push(grid_idx(ix, 0));
        perim_xz.push(grid_xz(ix, 0));
    }
    for iz in 0..INNER_CELLS {
        perim_indices.push(grid_idx(0, iz));
        perim_xz.push(grid_xz(0, iz));
    }
    for ix in 0..INNER_CELLS {
        perim_indices.push(grid_idx(ix, INNER_CELLS));
        perim_xz.push(grid_xz(ix, INNER_CELLS));
    }
    debug_assert_eq!(perim_indices.len(), perim_count);

    // 3. Emit seamless radial outer curved planetary apron rings to TERRAIN_OUTER_RADIUS
    let mut prev_ring = perim_indices;
    let mut curr_ring = Vec::with_capacity(perim_count);

    for ring in 1..=OUTER_RINGS {
        let t = (ring as f32 / OUTER_RINGS as f32).powf(1.65);
        curr_ring.clear();

        for &p in &perim_xz {
            let inner_r = p.length();
            let dir = p / inner_r;
            let dist = lerp(inner_r, TERRAIN_OUTER_RADIUS, t);
            let pos_xz = dir * dist;
            let idx = vertices.len() as u32;
            vertices.push(sample_terrain_vertex(map, pos_xz.x, pos_xz.y));
            curr_ring.push(idx);
        }

        for k in 0..perim_count {
            let next = (k + 1) % perim_count;
            let a = prev_ring[k];
            let b = prev_ring[next];
            let c = curr_ring[k];
            let d = curr_ring[next];
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }

        core::mem::swap(&mut prev_ring, &mut curr_ring);
    }

    MeshData { vertices, indices }
}

fn sample_terrain_vertex(map: &MapSpec, x: f32, z: f32) -> Vertex {
    let y = map.terrain_height(x, z);
    let n = safe_unit(map.terrain_normal(x, z), Vec3::Y);
    let w = map.terrain_biome_weights(x, z); // [valley_dust, canyon_rock, highland, concrete]

    let bdef = map.biome.def();
    let dust = bdef.dust;
    let rock = bdef.rock;
    let highland = bdef.highland;
    let concrete = bdef.concrete;
    let pole = bdef.ground_pole;

    let mut r = dust[0] * w[0] + rock[0] * w[1] + highland[0] * w[2] + concrete[0] * w[3];
    let mut g = dust[1] * w[0] + rock[1] * w[1] + highland[1] * w[2] + concrete[1] * w[3];
    let mut b = dust[2] * w[0] + rock[2] * w[1] + highland[2] * w[2] + concrete[2] * w[3];

    let seed_phase = map.noise.strata_phase;
    let strata = (y * 0.20 + (x * 0.011 + z * 0.009 + seed_phase).sin() * 1.35).sin();
    let macro_var = (x * 0.0033 + seed_phase).sin() * (z * 0.0029 - seed_phase * 0.7).cos() * 0.055;
    let rock_band = strata * 0.055 * (w[1] + 0.35 * w[2]);
    let slope_shade = clamp(0.88 + n.y * 0.14, 0.85, 1.04);

    // Smoothly harmonize the outer curved apron (`r > 1650m`) with the biome's polar cap tint
    let dist = (x * x + z * z).sqrt();
    let apron_blend = clamp((dist - 1650.0) / 2100.0, 0.0, 1.0);
    let mut r_raw = clamp((r + rock_band + macro_var) * slope_shade, 0.05, 0.98);
    let mut g_raw = clamp(
        (g + rock_band * 0.78 + macro_var * 0.88) * slope_shade,
        0.05,
        0.98,
    );
    let mut b_raw = clamp(
        (b + rock_band * 0.65 + macro_var * 0.75) * slope_shade,
        0.05,
        0.98,
    );

    // Shoreline wet sand / shallow aqua bed / frost rim / charred lava-bank tinting (`alpha = 1.0`)
    if let Some(liq_y) = map.liquid_level
        && dist < 1280.0
    {
        let dh = y - liq_y;
        let shore_w = (1.0 - smoothstep(0.0, 3.2, dh.abs())) * (1.0 - w[3] * 0.85);
        let sub_w = (1.0 - smoothstep(-2.4, 0.25, dh)) * (1.0 - w[3] * 0.75);
        match map.liquid_kind {
            LiquidKind::Water => {
                r_raw = lerp(r_raw, 0.44, shore_w * 0.58);
                g_raw = lerp(g_raw, 0.38, shore_w * 0.58);
                b_raw = lerp(b_raw, 0.28, shore_w * 0.58);
                r_raw = lerp(r_raw, 0.11, sub_w * 0.72);
                g_raw = lerp(g_raw, 0.30, sub_w * 0.72);
                b_raw = lerp(b_raw, 0.36, sub_w * 0.72);
            }
            LiquidKind::IceWater => {
                r_raw = lerp(r_raw, 0.76, shore_w * 0.60);
                g_raw = lerp(g_raw, 0.88, shore_w * 0.60);
                b_raw = lerp(b_raw, 0.96, shore_w * 0.60);
                r_raw = lerp(r_raw, 0.16, sub_w * 0.70);
                g_raw = lerp(g_raw, 0.34, sub_w * 0.70);
                b_raw = lerp(b_raw, 0.50, sub_w * 0.70);
            }
            LiquidKind::Lava => {
                let bank_char = 1.0 - smoothstep(0.6, 4.0, dh.max(0.0));
                r_raw = lerp(r_raw, 0.14, bank_char * 0.65);
                g_raw = lerp(g_raw, 0.10, bank_char * 0.65);
                b_raw = lerp(b_raw, 0.10, bank_char * 0.65);
                let rim_glow = 1.0 - smoothstep(0.0, 1.4, (dh - 0.35).abs());
                r_raw = lerp(r_raw, 0.78, rim_glow * 0.68);
                g_raw = lerp(g_raw, 0.22, rim_glow * 0.68);
                b_raw = lerp(b_raw, 0.04, rim_glow * 0.68);
                r_raw = lerp(r_raw, 0.85, sub_w * 0.78);
                g_raw = lerp(g_raw, 0.24, sub_w * 0.78);
                b_raw = lerp(b_raw, 0.03, sub_w * 0.78);
            }
            LiquidKind::None => {}
        }
    }

    r = lerp(r_raw, pole[0], apron_blend * 0.80);
    g = lerp(g_raw, pole[1], apron_blend * 0.80);
    b = lerp(b_raw, pole[2], apron_blend * 0.80);

    let wet_uv = if let Some(liq_y) = map.liquid_level
        && dist < 1280.0
    {
        (1.0 - smoothstep(-1.0, 2.8, y - liq_y)) * (1.0 - w[3] * 0.85)
    } else {
        0.0
    };
    Vertex::new([x, y, z], n.to_array(), [w[3], wet_uv], [r, g, b, 1.0])
}
