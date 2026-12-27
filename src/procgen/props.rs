use crate::math::{Vec3, clamp, lerp, smoothstep};
use crate::procgen::builder::{MeshBuilder, lerp_color};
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

/// `MeshId::CloudPuff`: Smooth, continuous, wind-swept organic stratocumulus cloud bank
/// built from a high-resolution subdivision-3 icosphere (`642` verts, `1,280` tris) sculpted
/// with flattened underside and soft asymmetric cumulus billows — zero hard sphere-sphere
/// intersection creases or low-poly hexagon edges from side-on OR top-down!
/// Shaded bright warm sunlit white `[1.0, 0.99, 0.97]` on top to soft cool blue-grey
/// `[0.70, 0.78, 0.89]` along the base (`alpha = 1.0`).
pub fn build_cloud_puff() -> MeshData {
    let mut b = MeshBuilder::with_capacity(642, 3840);
    let top_col = [1.0f32, 0.99, 0.97, 1.0];
    let bot_col = [0.70f32, 0.78, 0.89, 1.0];

    // Asymmetric dorsal cumulus dome centers for organic billowing tops and irregular bays
    let crowns: [(Vec3, f32); 5] = [
        (Vec3::new(-0.20, 0.80, 0.12).normalize(), 0.30),
        (Vec3::new(0.48, 0.64, -0.22).normalize(), 0.25),
        (Vec3::new(-0.58, 0.44, -0.34).normalize(), 0.22),
        (Vec3::new(0.16, 0.52, 0.62).normalize(), 0.21),
        (Vec3::new(-0.34, 0.28, 0.58).normalize(), 0.16),
    ];

    b.add_icosphere(
        Vec3::ZERO,
        1.0,
        3,
        true,
        |d| {
            // Irregular wind-swept cloud outline with natural indentations and soft billows
            let macro_shape = 0.16 * (d.x * 2.3 + d.z * 1.5).sin()
                + 0.12 * (d.z * 2.8 - d.x * 1.6).cos()
                + 0.07 * (d.x * 4.9 - d.y * 3.4).sin() * (d.z * 4.5 + d.y * 3.1).cos();

            // Soft overlapping cumulus turret swells concentrated on the upper hemisphere
            let mut dome = 0.0f32;
            for &(c_dir, amp) in &crowns {
                let align = d.dot(c_dir).max(0.0);
                dome += align * align * align * amp;
            }
            clamp(0.78 + macro_shape + dome, 0.50, 1.28)
        },
        |_, _| top_col,
    );

    // Sculpt into a billowing flat-bottomed cumulus cloud bank (richer vertical crown + soft base)
    for v in &mut b.vertices {
        let p = Vec3::from_array(v.position);
        let top_blend = smoothstep(-0.32, 0.38, p.y);
        let y_scale = lerp(0.32, 0.74, top_blend);
        let deformed = Vec3::new(p.x * 1.24, p.y * y_scale + 0.05, p.z * 0.96);
        v.position = deformed.to_array();

        // Smooth vertical sunlit top-to-bottom cumulus shading (`alpha = 1.0`)
        let vertical_t = smoothstep(-0.26, 0.66, deformed.y);
        v.color = lerp_color(bot_col, top_col, vertical_t);
    }

    // Recompute exact area-weighted smooth normals after non-uniform cumulus flattening
    b.recompute_smooth_normals(0, 0);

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

/// `MeshId::PlanetSphere`: High-resolution UV sphere (`96x54` segments, `radius = 1.0`)
/// for a razor-smooth curved orbital horizon, with smooth outward normals and rich biome-matched
/// procedural vertex colors seamlessly harmonizing with the active ground battlefield.
#[inline(never)]
pub fn build_planet_sphere(map: &crate::terrain_math::MapSpec) -> MeshData {
    let mut b = MeshBuilder::with_capacity(97 * 55, 96 * 54 * 6);
    let seed = map.noise.strata_phase * 0.75;
    let bdef = map.biome.def();

    let pole_col = [
        bdef.ground_pole[0],
        bdef.ground_pole[1],
        bdef.ground_pole[2],
        1.0,
    ];
    let mid_col = [
        bdef.planet_mid[0],
        bdef.planet_mid[1],
        bdef.planet_mid[2],
        1.0,
    ];
    let high_col = [
        bdef.planet_high[0],
        bdef.planet_high[1],
        bdef.planet_high[2],
        1.0,
    ];
    let basalt = [
        bdef.rock[0] * 0.75,
        bdef.rock[1] * 0.75,
        bdef.rock[2] * 0.75,
        1.0,
    ];
    let sea_col = [
        clamp(bdef.planet_ocean[0].sqrt(), 0.06, 0.92),
        clamp(bdef.planet_ocean[1].sqrt(), 0.06, 0.92),
        clamp(bdef.planet_ocean[2].sqrt(), 0.06, 0.92),
        1.0,
    ];
    let cloud_ice = [
        bdef.cloud_color[0],
        bdef.cloud_color[1],
        bdef.cloud_color[2],
        1.0,
    ];

    b.add_uv_sphere(Vec3::ZERO, 1.0, 96, 54, false, |d| {
        // Seamless 3D trigonometric fBM evaluated directly on unit sphere direction
        let n1 = (d.x * 3.2 + seed).sin() * (d.z * 2.9 - seed * 0.6).cos()
            + 0.55 * (d.y * 4.1 + d.x * 2.3).cos() * (d.z * 3.7).sin();
        let n2 = (d.x * 7.8 - d.y * 6.4 + seed * 1.4).sin() * (d.z * 7.1 + d.y * 5.2).cos();
        let ridge = 1.0
            - (d.x * 5.6 + (d.z * 4.2).sin() * 1.3 + seed * 0.5)
                .sin()
                .abs();

        // Keep top cap around (0, +1, 0) harmonized with the active biome ground apron
        let battlefield_cap = smoothstep(0.68, 0.90, d.y);
        let elevation = clamp(
            0.50 + n1 * 0.24 + n2 * 0.12 + battlefield_cap * 0.24,
            0.0,
            1.0,
        );

        let mut col = if elevation < 0.28 {
            lerp_color(sea_col, basalt, elevation / 0.28)
        } else if elevation < 0.52 {
            lerp_color(basalt, mid_col, (elevation - 0.28) / 0.24)
        } else if elevation < 0.78 {
            lerp_color(mid_col, pole_col, (elevation - 0.52) / 0.26)
        } else {
            lerp_color(pole_col, high_col, (elevation - 0.78) / 0.22)
        };

        // Carve tectonic scars across mid continents
        let canyon_mask = smoothstep(0.70, 0.96, ridge) * (1.0 - smoothstep(0.76, 0.92, d.y.abs()));
        col = lerp_color(col, mid_col, canyon_mask * 0.42);
        // Harmonize north polar cap under battlefield to match outer terrain apron
        col = lerp_color(col, pole_col, battlefield_cap * 0.62);

        // Swirling misty cloud bands & south polar cap
        let south_polar = smoothstep(0.72, 0.92, -d.y);
        let swirl =
            (d.x * 4.5 + (d.y * 6.5).sin() * 1.8 + seed).sin() * (d.z * 3.8 + d.y * 5.0).cos();
        let cloud_wisp = smoothstep(0.45, 0.84, swirl) * (1.0 - battlefield_cap) * 0.34;
        let atm_tint = clamp(south_polar * 0.68 + cloud_wisp, 0.0, 0.78);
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
