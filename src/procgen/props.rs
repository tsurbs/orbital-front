use crate::math::{Vec3, clamp, lerp, smoothstep};
use crate::procgen::builder::{MeshBuilder, lerp_color, safe_unit};
use crate::types::MeshData;

/// `MeshId::Asteroid`: Organically perturbed faceted icosphere rock (`radius ~1.0`)
/// with sculpted impact craters and crisp hard-faceted lighting normals.
pub fn build_asteroid() -> MeshData {
    let mut b = MeshBuilder::with_capacity(960, 960);

    // 4 deterministic impact craters distributed across the rock surface
    let craters: [(Vec3, f32, f32); 4] = [
        (Vec3::new(0.65, 0.52, 0.55).normalize(), 0.46, 0.24),
        (Vec3::new(-0.72, -0.35, 0.60).normalize(), 0.42, 0.22),
        (Vec3::new(0.20, -0.78, -0.59).normalize(), 0.50, 0.26),
        (Vec3::new(-0.48, 0.68, -0.55).normalize(), 0.38, 0.19),
    ];

    let rock_dark = [0.24f32, 0.23, 0.25, 1.0];
    let rock_mid = [0.43f32, 0.41, 0.40, 1.0];
    let rock_light = [0.60f32, 0.56, 0.52, 1.0];

    b.add_icosphere(
        Vec3::ZERO,
        1.0,
        2,
        false,
        |d| {
            // Multi-frequency deterministic rock lumpiness (non-spherical silhouette)
            let lump = 0.14 * (d.x * 2.7 + d.z * 1.9).sin()
                + 0.10 * (d.y * 3.3 - d.x * 2.1).cos()
                + 0.06 * (d.z * 5.4 + d.y * 4.7).sin() * (d.x * 4.1).cos();
            // Slight triaxial elongation for believable space asteroid proportions
            let stretch = 1.0 + 0.12 * d.x * d.x - 0.09 * d.y * d.y;
            let mut r = stretch + lump;

            // Carve bowled impact craters with subtle raised rims
            for &(c_dir, c_ang, depth) in &craters {
                let ang = clamp(d.dot(c_dir), -1.0, 1.0).acos();
                if ang < c_ang {
                    let t = ang / c_ang;
                    let bowl = (1.0 - t * t) * depth;
                    r -= bowl;
                } else if ang < c_ang * 1.32 {
                    let rt = (ang - c_ang) / (c_ang * 0.32);
                    let rim = (1.0 - rt) * (1.0 - rt) * depth * 0.30;
                    r += rim;
                }
            }
            clamp(r, 0.62, 1.24)
        },
        |d, r_mul| {
            let t = clamp((r_mul - 0.72) / 0.45, 0.0, 1.0);
            let base = if t < 0.5 {
                lerp_color(rock_dark, rock_mid, t * 2.0)
            } else {
                lerp_color(rock_mid, rock_light, (t - 0.5) * 2.0)
            };
            // Subtle dusty ochre mineral vein variation
            let mineral = ((d.x * 3.1 - d.z * 2.4).sin() * 0.5 + 0.5) * 0.06;
            [
                clamp(base[0] + mineral, 0.05, 0.95),
                clamp(base[1] + mineral * 0.7, 0.05, 0.95),
                clamp(base[2] + mineral * 0.4, 0.05, 0.95),
                1.0,
            ]
        },
    );

    b.build()
}

/// `MeshId::BlasterBolt`: Sleek elongated tapered double-cone plasma bolt
/// (`length = 6.0` along `-Z`, `radius = 0.22`, `alpha = 0.10` intense HDR emissive core).
pub fn build_blaster_bolt() -> MeshData {
    let mut b = MeshBuilder::with_capacity(96, 160);
    let core_col = [1.0, 0.99, 0.96, 0.10];
    let tail_col = [0.96, 0.92, 0.88, 0.14];

    // Forward spear tip: z = -3.0 (apex) -> z = -0.7 (widest hot plasma head)
    b.add_cylinder_between(
        Vec3::new(0.0, 0.0, -3.0),
        Vec3::new(0.0, 0.0, -0.7),
        0.0,
        0.22,
        8,
        false,
        false,
        true,
        core_col,
    );
    // Bright cylindrical core sleeve: z = -0.7 -> z = +0.5
    b.add_cylinder_between(
        Vec3::new(0.0, 0.0, -0.7),
        Vec3::new(0.0, 0.0, 0.5),
        0.22,
        0.18,
        8,
        false,
        false,
        true,
        core_col,
    );
    // Tapered trailing plasma wake: z = +0.5 -> z = +3.0 (apex)
    b.add_cylinder_between(
        Vec3::new(0.0, 0.0, 0.5),
        Vec3::new(0.0, 0.0, 3.0),
        0.18,
        0.0,
        8,
        false,
        false,
        true,
        tail_col,
    );

    b.build()
}

/// `MeshId::ExplosionSphere`: Organic multi-spiked fireball icosphere (`radius ~1.0`,
/// fiery orange-white HDR gradient, `alpha = 0.15`).
pub fn build_explosion_sphere() -> MeshData {
    let mut b = MeshBuilder::with_capacity(320, 960);

    let core_hot = [1.0f32, 0.97, 0.80, 0.10];
    let mid_fire = [1.0f32, 0.56, 0.14, 0.15];
    let outer_ember = [0.90f32, 0.24, 0.06, 0.22];

    b.add_icosphere(
        Vec3::ZERO,
        1.0,
        2,
        true,
        |d| {
            // Turbulent expanding fireball lobes + energetic plasma spikes
            let billow = (d.x * 4.5 + d.y * 3.8).sin().abs() * 0.18
                + (d.y * 5.2 - d.z * 4.4).cos().abs() * 0.16
                + (d.z * 6.3 + d.x * 5.1).sin() * 0.10;
            0.78 + billow
        },
        |_d, r_mul| {
            let t = clamp((r_mul - 0.78) / 0.42, 0.0, 1.0);
            if t > 0.55 {
                lerp_color(mid_fire, core_hot, (t - 0.55) / 0.45)
            } else {
                lerp_color(outer_ember, mid_fire, t / 0.55)
            }
        },
    );

    b.build()
}

/// `MeshId::CloudPuff`: Lush multi-lobed organic cloud cluster (9 overlapping smooth spheres
/// merged into one fluffy cumulus silhouette, radius ~1.0).
/// Shaded bright warm sunlit white `[1.0, 0.99, 0.97]` on top to soft cool blue-grey
/// `[0.68, 0.76, 0.88]` on bottom (`alpha = 1.0`, letting the renderer's cloud shader control opacity).
pub fn build_cloud_puff() -> MeshData {
    let mut b = MeshBuilder::with_capacity(950, 1800);

    // 9 overlapping spheres sculpted into a natural billowing cumulus cloud bank
    // (wider flat-ish base + towering warm sunlit crown lobes)
    let lobes: [(Vec3, f32); 9] = [
        (Vec3::new(0.0, 0.22, 0.0), 0.48),      // Central hero crown
        (Vec3::new(-0.38, 0.10, 0.12), 0.40),   // Upper-left billow
        (Vec3::new(0.40, 0.14, -0.08), 0.42),   // Upper-right billow
        (Vec3::new(0.10, 0.16, 0.36), 0.36),    // Front mid billow
        (Vec3::new(-0.14, 0.12, -0.36), 0.37),  // Rear mid billow
        (Vec3::new(-0.66, -0.08, -0.08), 0.33), // Far-left tail puff
        (Vec3::new(0.68, -0.06, 0.10), 0.32),   // Far-right tail puff
        (Vec3::new(-0.24, -0.16, 0.26), 0.35),  // Lower-left flat-bottom base
        (Vec3::new(0.26, -0.16, -0.24), 0.35),  // Lower-right flat-bottom base
    ];

    let top_col = [1.0f32, 0.99, 0.97, 1.0];
    let bot_col = [0.68f32, 0.76, 0.88, 1.0];

    for (lobe_center, lobe_r) in lobes {
        let start = b.vertex_count();
        b.add_uv_sphere(lobe_center, lobe_r, 12, 7, false, |dir| {
            let p = lobe_center + dir * lobe_r;
            // Smooth top-to-bottom sunlit cumulus gradient + gentle warm rim boost
            let vertical_t = smoothstep(-0.48, 0.56, p.y);
            let sun_bias = clamp(dir.y * 0.20 + 0.12, 0.0, 0.22);
            lerp_color(bot_col, top_col, clamp(vertical_t + sun_bias, 0.0, 1.0))
        });

        // Soften normals slightly toward the whole-cloud cluster outward vector so overlapping
        // lobes shade as one cohesive volumetric puff while keeping exact positive dot with faces!
        for v in &mut b.vertices[start..] {
            let pos = Vec3::from_array(v.position);
            let lobe_n = Vec3::from_array(v.normal);
            let cluster_n = safe_unit(pos, lobe_n);
            let blended = safe_unit(lobe_n * 0.72 + cluster_n * 0.28, lobe_n);
            v.normal = blended.to_array();
        }
    }

    b.build()
}

/// `MeshId::ShieldDome`: Smooth high-segment geodesic energy hemisphere (`radius = 1.0`,
/// `y in [0..1]`, `alpha = 0.30` for vivid glowing energy dome).
pub fn build_shield_dome() -> MeshData {
    let mut b = MeshBuilder::with_capacity(480, 2400);

    b.add_uv_sphere(Vec3::ZERO, 1.0, 28, 14, true, |dir| {
        // Slightly stronger energy glow near the base emitter horizon & geodesic shimmer bands
        let horizon_glow = 1.0 - smoothstep(0.0, 0.45, dir.y);
        let hex_band = ((dir.x * 10.0).sin() * (dir.z * 10.0).cos() * 0.5 + 0.5) * 0.08;
        let alpha = lerp(0.32, 0.24, horizon_glow);
        [
            clamp(0.86 + hex_band + horizon_glow * 0.12, 0.0, 1.0),
            clamp(0.94 + hex_band, 0.0, 1.0),
            1.0,
            alpha,
        ]
    });

    b.build()
}

/// `MeshId::PlanetSphere`: High-resolution UV sphere (`64x36` segments, `radius = 1.0`)
/// with smooth outward normals and rich procedural planet-biome vertex colors matching
/// the sunlit canyon ochre/rust ground battlefield!
pub fn build_planet_sphere(terrain_seed: u64) -> MeshData {
    let mut b = MeshBuilder::with_capacity(65 * 37, 64 * 36 * 6);
    let seed = ((terrain_seed % 10_000) as f32) * 0.031;

    let ochre = [0.76f32, 0.56, 0.40, 1.0];
    let rust_canyon = [0.50f32, 0.29, 0.21, 1.0];
    let basalt = [0.30f32, 0.29, 0.33, 1.0];
    let dusty_sea = [0.22f32, 0.34, 0.46, 1.0];
    let cloud_ice = [0.90f32, 0.93, 0.97, 1.0];

    b.add_uv_sphere(Vec3::ZERO, 1.0, 64, 36, false, |d| {
        // Seamless 3D trigonometric fBM evaluated directly on unit sphere direction
        let n1 = (d.x * 3.2 + seed).sin() * (d.z * 2.9 - seed * 0.6).cos()
            + 0.55 * (d.y * 4.1 + d.x * 2.3).cos() * (d.z * 3.7).sin();
        let n2 = (d.x * 7.8 - d.y * 6.4 + seed * 1.4).sin() * (d.z * 7.1 + d.y * 5.2).cos();
        let ridge = 1.0
            - (d.x * 5.6 + (d.z * 4.2).sin() * 1.3 + seed * 0.5)
                .sin()
                .abs();

        // Keep top cap around (0, +1, 0) predominantly sunlit canyon ochre/rust so the
        // ground battlefield blends seamlessly into the planet curvature below!
        let battlefield_cap = smoothstep(0.62, 0.92, d.y);
        let elevation = clamp(
            0.50 + n1 * 0.24 + n2 * 0.12 + battlefield_cap * 0.18,
            0.0,
            1.0,
        );

        let mut col = if elevation < 0.30 {
            lerp_color(dusty_sea, basalt, elevation / 0.30)
        } else if elevation < 0.54 {
            lerp_color(basalt, rust_canyon, (elevation - 0.30) / 0.24)
        } else if elevation < 0.80 {
            lerp_color(rust_canyon, ochre, (elevation - 0.54) / 0.26)
        } else {
            let high_sand = [0.84, 0.67, 0.50, 1.0];
            lerp_color(ochre, high_sand, (elevation - 0.80) / 0.20)
        };

        // Carve tectonic red-rust canyon scars across mid continents
        let canyon_mask = smoothstep(0.70, 0.96, ridge) * (1.0 - smoothstep(0.75, 0.95, d.y.abs()));
        col = lerp_color(col, rust_canyon, canyon_mask * 0.45);

        // Swirling subtle misty cloud bands & cool polar frost caps (keeping north pole clear for battlefield)
        let south_polar = smoothstep(0.72, 0.92, -d.y);
        let swirl =
            (d.x * 4.5 + (d.y * 6.5).sin() * 1.8 + seed).sin() * (d.z * 3.8 + d.y * 5.0).cos();
        let cloud_wisp = smoothstep(0.42, 0.82, swirl) * (1.0 - battlefield_cap * 0.85) * 0.36;
        let atm_tint = clamp(south_polar * 0.72 + cloud_wisp, 0.0, 0.80);
        col = lerp_color(col, cloud_ice, atm_tint);

        [col[0], col[1], col[2], 1.0]
    });

    b.build()
}

/// `MeshId::Cube`: Clean unit cube `[-0.5..+0.5]^3` with exact face normals and UVs.
pub fn build_unit_cube() -> MeshData {
    let mut b = MeshBuilder::with_capacity(24, 36);
    b.add_box(Vec3::ZERO, Vec3::ONE, [1.0, 1.0, 1.0, 1.0]);
    b.build()
}

/// `MeshId::Cylinder`: Clean unit cylinder (`radius = 0.5`, `y in [-0.5..+0.5]`, 24 sides).
pub fn build_unit_cylinder() -> MeshData {
    let mut b = MeshBuilder::with_capacity(110, 288);
    b.add_cylinder_between(
        Vec3::new(0.0, -0.5, 0.0),
        Vec3::new(0.0, 0.5, 0.0),
        0.5,
        0.5,
        24,
        true,
        true,
        true,
        [1.0, 1.0, 1.0, 1.0],
    );
    b.build()
}

/// `MeshId::Cone`: Clean unit cone (`base radius = 0.5` at `y = -0.5`, apex at `y = +0.5`, 24 sides).
pub fn build_unit_cone() -> MeshData {
    let mut b = MeshBuilder::with_capacity(110, 144);
    b.add_cylinder_between(
        Vec3::new(0.0, -0.5, 0.0),
        Vec3::new(0.0, 0.5, 0.0),
        0.5,
        0.0,
        24,
        true,
        false,
        true,
        [1.0, 1.0, 1.0, 1.0],
    );
    b.build()
}
