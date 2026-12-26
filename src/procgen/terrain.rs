use crate::math::{Vec2, Vec3, clamp, lerp};
use crate::procgen::builder::safe_unit;
use crate::terrain_math::{
    TERRAIN_OUTER_RADIUS, terrain_biome_weights, terrain_height, terrain_normal,
};
use crate::types::{MeshData, Vertex};

const INNER_HALF_EXTENT: f32 = 1300.0;
const INNER_CELLS: usize = 160;
const OUTER_RINGS: usize = 14;

/// Builds the seamless Battlefront ground terrain mesh (`MeshId::Terrain`):
/// - High-resolution `160x160` inner grid covering `[-1300..+1300]` so Citadel ramps,
///   canyon walls, and level Command Post / Landing Pad plateaus stay razor sharp.
/// - Seamless 14-ring radial outer planetary apron extending from the exact square perimeter
///   out to `TERRAIN_OUTER_RADIUS` (`5600m`), sharing perimeter vertex indices with zero cracks.
/// - Rich vertex biome coloring matching valley ochre, terraced red-brown rock, volcanic basalt,
///   and industrial concrete plateaus.
pub fn build_terrain_mesh(terrain_seed: u64) -> MeshData {
    let stride = INNER_CELLS + 1;
    let inner_vert_count = stride * stride;
    let perim_count = INNER_CELLS * 4;
    let total_verts = inner_vert_count + perim_count * OUTER_RINGS;
    let total_indices = (INNER_CELLS * INNER_CELLS * 6) + (perim_count * OUTER_RINGS * 6);

    let mut vertices = Vec::with_capacity(total_verts);
    let mut indices = Vec::with_capacity(total_indices);

    let seed_phase = ((terrain_seed % 10_000) as f32) * 0.0137;
    let step = (INNER_HALF_EXTENT * 2.0) / (INNER_CELLS as f32);

    // 1. Dense inner grid covering [-1300..+1300] x [-1300..+1300]
    for iz in 0..=INNER_CELLS {
        let z = -INNER_HALF_EXTENT + (iz as f32) * step;
        for ix in 0..=INNER_CELLS {
            let x = -INNER_HALF_EXTENT + (ix as f32) * step;
            vertices.push(sample_terrain_vertex(x, z, seed_phase));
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

    // 2. Collect exact inner square perimeter indices in CCW order viewed from +Y:
    //    East (+S, +S -> +S, -S), North (+S, -S -> -S, -S),
    //    West (-S, -S -> -S, +S), South (-S, +S -> +S, +S).
    let mut perim_indices: Vec<u32> = Vec::with_capacity(perim_count);
    let mut perim_xz: Vec<Vec2> = Vec::with_capacity(perim_count);

    let grid_idx = |ix: usize, iz: usize| -> u32 { (iz * stride + ix) as u32 };
    let grid_xz = |ix: usize, iz: usize| -> Vec2 {
        Vec2::new(
            -INNER_HALF_EXTENT + (ix as f32) * step,
            -INNER_HALF_EXTENT + (iz as f32) * step,
        )
    };

    // East edge: ix = N, iz = N down to 1
    for iz in (1..=INNER_CELLS).rev() {
        perim_indices.push(grid_idx(INNER_CELLS, iz));
        perim_xz.push(grid_xz(INNER_CELLS, iz));
    }
    // North edge: iz = 0, ix = N down to 1
    for ix in (1..=INNER_CELLS).rev() {
        perim_indices.push(grid_idx(ix, 0));
        perim_xz.push(grid_xz(ix, 0));
    }
    // West edge: ix = 0, iz = 0 up to N-1
    for iz in 0..INNER_CELLS {
        perim_indices.push(grid_idx(0, iz));
        perim_xz.push(grid_xz(0, iz));
    }
    // South edge: iz = N, ix = 0 up to N-1
    for ix in 0..INNER_CELLS {
        perim_indices.push(grid_idx(ix, INNER_CELLS));
        perim_xz.push(grid_xz(ix, INNER_CELLS));
    }
    debug_assert_eq!(perim_indices.len(), perim_count);

    // 3. Emit seamless radial outer curved planetary apron rings from square edge to TERRAIN_OUTER_RADIUS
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
            vertices.push(sample_terrain_vertex(pos_xz.x, pos_xz.y, seed_phase));
            curr_ring.push(idx);
        }

        for k in 0..perim_count {
            let next = (k + 1) % perim_count;
            let a = prev_ring[k];
            let b = prev_ring[next];
            let c = curr_ring[k];
            let d = curr_ring[next];
            // Outward radial `R = c - a`, CCW tangent `T = b - a`: `R x T == +Y` -> (a, c, b) & (b, c, d)!
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }

        core::mem::swap(&mut prev_ring, &mut curr_ring);
    }

    MeshData { vertices, indices }
}

fn sample_terrain_vertex(x: f32, z: f32, seed_phase: f32) -> Vertex {
    let y = terrain_height(x, z);
    let n = safe_unit(terrain_normal(x, z), Vec3::Y);
    let w = terrain_biome_weights(x, z); // [valley_dust, canyon_rock, highland_basalt, concrete]

    // Biome base colors tuned for sunlit canyon ochre, red-brown cliffs, dark basalt, slate concrete
    let dust = [0.76f32, 0.56, 0.40];
    let rock = [0.52f32, 0.34, 0.25];
    let highland = [0.30f32, 0.29, 0.32];
    let concrete = [0.44f32, 0.47, 0.52];

    let mut r = dust[0] * w[0] + rock[0] * w[1] + highland[0] * w[2] + concrete[0] * w[3];
    let mut g = dust[1] * w[0] + rock[1] * w[1] + highland[1] * w[2] + concrete[1] * w[3];
    let mut b = dust[2] * w[0] + rock[2] * w[1] + highland[2] * w[2] + concrete[2] * w[3];

    // Subtle geological strata banding along canyon cliff faces + macro mineral tone variation
    let strata = (y * 0.20 + (x * 0.011 + z * 0.009 + seed_phase).sin() * 1.35).sin();
    let macro_var = (x * 0.0033 + seed_phase).sin() * (z * 0.0029 - seed_phase * 0.7).cos() * 0.055;
    let rock_band = strata * 0.055 * (w[1] + 0.35 * w[2]);
    let slope_shade = clamp(0.88 + n.y * 0.14, 0.85, 1.04);

    // Smoothly harmonize the outer curved planetary apron (`r > 1650m`) with the sunlit
    // canyon ochre top cap of `PlanetSphere` so orbital/re-entry views avoid a dark rim ring.
    let dist = (x * x + z * z).sqrt();
    let apron_blend = clamp((dist - 1650.0) / 2100.0, 0.0, 1.0);
    let r_raw = clamp((r + rock_band + macro_var) * slope_shade, 0.05, 0.98);
    let g_raw = clamp(
        (g + rock_band * 0.72 + macro_var * 0.85) * slope_shade,
        0.05,
        0.98,
    );
    let b_raw = clamp(
        (b + rock_band * 0.52 + macro_var * 0.65) * slope_shade,
        0.05,
        0.98,
    );
    r = lerp(r_raw, dust[0], apron_blend * 0.78);
    g = lerp(g_raw, dust[1], apron_blend * 0.78);
    b = lerp(b_raw, dust[2], apron_blend * 0.78);

    Vertex::new(
        [x, y, z],
        n.to_array(),
        [x * 0.01, z * 0.01],
        [r, g, b, 1.0],
    )
}
