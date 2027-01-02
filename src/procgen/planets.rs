//! Vertex-colored 3D Sector Hub biome planet meshes (`MeshId::HubPlanet*`, `44..=48`, PRD 069).
//!
//! All 5 planetary biomes share one compact `32x18` watertight CCW UV-sphere generator
//! (`did == 0`, zero extra textures, `< 1 ms` total bake time) with distinct continents,
//! oceans/ice/magma rifts, polar caps, and atmospheric cloud wisps.

use crate::math::{Vec3, clamp, lerp, smoothstep};
use crate::procgen::builder::MeshBuilder;
use crate::terrain_math::BiomeId;
use crate::types::MeshData;

#[inline]
fn lerp_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = clamp(t, 0.0, 1.0);
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

/// Builds a compact, watertight outward-CCW unit sphere (`32x18` UV grid, `did == 0`) with
/// rich per-biome vertex colors for the 3D Galactic Campaign Sector Flight Hub.
#[inline(never)]
pub fn build_hub_planet(biome: BiomeId) -> MeshData {
    let bdef = biome.def();
    let seed = 1.73 + (biome as u8 as f32) * 2.41;

    let (sea, low, mid, high, polar, cloud) = match biome {
        BiomeId::RedCanyon => (
            [0.36, 0.16, 0.11], // deep rust basin
            [0.58, 0.28, 0.17], // red canyon sandstone
            [0.78, 0.44, 0.24], // sunlit ochre mesas
            [0.92, 0.68, 0.44], // dusty highlands
            [0.88, 0.78, 0.66], // pale frost dust caps
            [0.94, 0.76, 0.58], // warm dust storm wisps
        ),
        BiomeId::CryoTundra => (
            [0.09, 0.24, 0.44], // deep glacial ocean
            [0.24, 0.48, 0.68], // fractured sea ice
            [0.64, 0.80, 0.92], // tundra shelf
            [0.90, 0.96, 1.00], // snow highlands
            [0.96, 0.99, 1.00], // bright ice caps
            [0.86, 0.94, 1.00], // blizzard cloud bands
        ),
        BiomeId::VolcanicAsh => (
            [0.98, 0.28, 0.05], // molten magma rifts
            [0.14, 0.11, 0.12], // obsidian basalt plains
            [0.26, 0.22, 0.23], // ash ridges
            [0.44, 0.34, 0.30], // cinder calderas
            [0.34, 0.32, 0.36], // smoky polar ash
            [0.64, 0.42, 0.32], // sulfur plume wisps
        ),
        BiomeId::VerdantHigh => (
            [0.06, 0.24, 0.50], // deep cerulean ocean
            [0.14, 0.46, 0.48], // turquoise coastal shelf
            [0.20, 0.52, 0.24], // lush emerald forests
            [0.54, 0.62, 0.32], // golden alpine ridges
            [0.92, 0.96, 1.00], // crisp snow polar caps
            [0.95, 0.98, 1.00], // bright white cloud swirls
        ),
        BiomeId::DuskSaltFlat => (
            [0.34, 0.22, 0.34], // twilight purple-slate basin
            [0.62, 0.42, 0.44], // dusty rose canyon floor
            [0.84, 0.68, 0.62], // sunlit salt playas
            [0.96, 0.86, 0.74], // bright cream salt crests
            [0.86, 0.82, 0.90], // lavender polar frost
            [0.96, 0.78, 0.66], // amber-rose dusk clouds
        ),
    };

    // Subtly harmonize with canonical BiomeDef rock/high colors
    let mid_col = lerp_rgb(mid, bdef.planet_mid, 0.25);
    let high_col = lerp_rgb(high, bdef.planet_high, 0.25);

    let mut b = MeshBuilder::with_capacity(640, 3456);
    b.add_uv_sphere(Vec3::ZERO, 1.0, 32, 18, false, |d| {
        // Seamless 3D trigonometric fBM on unit sphere direction
        let n1 = (d.x * 3.1 + seed).sin() * (d.z * 2.8 - seed * 0.7).cos()
            + 0.58 * (d.y * 4.2 + d.x * 2.4).cos() * (d.z * 3.5 + seed * 0.4).sin();
        let n2 = (d.x * 7.4 - d.y * 6.1 + seed * 1.3).sin() * (d.z * 6.9 + d.y * 4.8).cos();
        let ridge = 1.0
            - (d.x * 5.2 + (d.z * 4.0).sin() * 1.4 + seed * 0.6)
                .sin()
                .abs();

        let elev = clamp(0.50 + n1 * 0.27 + n2 * 0.13, 0.0, 1.0);
        let mut col = if elev < 0.34 {
            lerp_rgb(sea, low, elev / 0.34)
        } else if elev < 0.58 {
            lerp_rgb(low, mid_col, (elev - 0.34) / 0.24)
        } else if elev < 0.80 {
            lerp_rgb(mid_col, high_col, (elev - 0.58) / 0.22)
        } else {
            lerp_rgb(high_col, polar, (elev - 0.80) / 0.20)
        };

        // Tectonic rifts / canyon bands across equatorial continents
        let eq = 1.0 - smoothstep(0.68, 0.90, d.y.abs());
        let scar = smoothstep(0.72, 0.96, ridge) * eq;
        let mut alpha = 1.0f32;
        if biome == BiomeId::VolcanicAsh {
            // Molten lava rivers glow subtly via vertex alpha (< 0.99 triggers shader ve)
            let lava_seam = (1.0 - smoothstep(0.14, 0.30, elev)).max(scar * 0.75);
            col = lerp_rgb(col, [1.0, 0.36, 0.06], lava_seam * 0.85);
            if lava_seam > 0.45 {
                alpha = clamp(1.0 - (lava_seam - 0.45) * 0.32, 0.82, 1.0);
            }
        } else {
            col = lerp_rgb(col, low, scar * 0.38);
        }

        // Polar ice/frost caps + swirling atmospheric cloud wisps
        let polar_cap = smoothstep(0.72, 0.92, d.y.abs());
        let swirl = (d.x * 4.4 + (d.y * 6.2).sin() * 1.9 + seed).sin()
            * (d.z * 3.7 + d.y * 4.8 - seed * 0.3).cos();
        let wisp = smoothstep(0.42, 0.84, swirl) * (1.0 - polar_cap * 0.5) * 0.36;
        col = lerp_rgb(col, polar, polar_cap * 0.74);
        col = lerp_rgb(col, cloud, wisp);

        [col[0], col[1], col[2], alpha]
    });

    b.build()
}
