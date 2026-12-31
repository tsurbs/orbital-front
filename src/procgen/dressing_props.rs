//! Procedural foliage and battlefield artifact meshes (PRD 045).
//! Zero external assets, zero new dependencies, CCW outward normals, compact geometry.

use crate::math::{Quat, QuatExt, TAU, Vec2, Vec3, clamp};
use crate::procgen::builder::{MeshBuilder, lerp_color, palette};
use crate::types::MeshData;

const WHITE_LO: [f32; 4] = [0.68, 0.66, 0.64, 1.0];
const WHITE_MID: [f32; 4] = [0.88, 0.87, 0.85, 1.0];
const WHITE_HI: [f32; 4] = [1.0, 0.99, 0.97, 1.0];

/// `MeshId::TreeTrunk`: Flared-root tapered tree trunk (`y in [-0.18..1.0]`, base radius `~0.50`,
/// top radius `~0.16`) with 4 root buttresses and 3 angled upper structural fork branches.
/// Neutral vertex shading so `instance.color` tints into pine, oak, birch, ironwood, or charred bark.
#[inline(never)]
pub fn build_tree_trunk() -> MeshData {
    let mut b = MeshBuilder::with_capacity(220, 480);
    // Root flare skirt embedded below ground so trunks never float on hills
    b.add_cylinder_between(
        Vec3::new(0.0, -0.18, 0.0),
        Vec3::new(0.0, 0.14, 0.0),
        0.64,
        0.46,
        10,
        true,
        false,
        true,
        WHITE_LO,
    );
    // Mid tapered shaft with subtle organic crook
    b.add_cylinder_between(
        Vec3::new(0.0, 0.12, 0.0),
        Vec3::new(0.03, 0.62, -0.02),
        0.46,
        0.30,
        10,
        false,
        false,
        true,
        WHITE_MID,
    );
    // Upper tapered shaft
    b.add_cylinder_between(
        Vec3::new(0.03, 0.60, -0.02),
        Vec3::new(-0.01, 1.0, 0.02),
        0.30,
        0.15,
        8,
        false,
        true,
        true,
        WHITE_HI,
    );
    // 4 root buttress ribs gripping the soil
    for i in 0..4 {
        let a = (i as f32) * (TAU * 0.25) + 0.35;
        let (s, c) = a.sin_cos();
        b.add_cylinder_between(
            Vec3::new(c * 0.72, -0.16, s * 0.72),
            Vec3::new(c * 0.22, 0.24, s * 0.22),
            0.22,
            0.12,
            6,
            true,
            true,
            false,
            WHITE_LO,
        );
    }
    // 3 structural upper crown limbs
    const LIMBS: [(Vec3, Vec3, f32); 3] = [
        (
            Vec3::new(0.02, 0.66, 0.0),
            Vec3::new(0.46, 0.94, 0.24),
            0.15,
        ),
        (
            Vec3::new(0.0, 0.72, -0.02),
            Vec3::new(-0.42, 0.98, 0.28),
            0.14,
        ),
        (
            Vec3::new(0.01, 0.76, 0.01),
            Vec3::new(-0.08, 1.04, -0.46),
            0.13,
        ),
    ];
    for &(p0, p1, r0) in &LIMBS {
        b.add_cylinder_between(p0, p1, r0, r0 * 0.42, 6, false, true, true, WHITE_MID);
    }
    b.build()
}

/// `MeshId::PineCanopy`: Multi-tier sculpted evergreen conifer crown (`y in [0.0..1.0]`,
/// base radius `~0.54`, tapering to pointed spire) with 4 scalloped fluted drooping bough tiers
/// so silhouettes read as lush organic conifers rather than smooth cones.
#[inline(never)]
pub fn build_pine_canopy() -> MeshData {
    let mut b = MeshBuilder::with_capacity(320, 720);
    // (base_y, tip_y, base_r, flute_amp, yaw_off, color)
    const TIERS: [(f32, f32, f32, f32, f32, [f32; 4]); 4] = [
        (0.00, 0.42, 0.56, 0.13, 0.00, [0.74, 0.78, 0.75, 1.0]),
        (0.24, 0.64, 0.47, 0.13, 0.42, [0.85, 0.89, 0.86, 1.0]),
        (0.48, 0.84, 0.36, 0.12, 0.85, [0.94, 0.96, 0.94, 1.0]),
        (0.70, 1.00, 0.24, 0.10, 1.25, [1.00, 1.00, 0.99, 1.0]),
    ];
    const SIDES: usize = 12;
    for &(y0, y1, r, amp, yoff, col) in &TIERS {
        let dark_under = [col[0] * 0.68, col[1] * 0.70, col[2] * 0.72, 1.0];
        let mid_y = y0 + (y1 - y0) * 0.22;
        let tip = Vec3::new(0.0, y1, 0.0);
        let center_bot = Vec3::new(0.0, y0 + 0.04, 0.0);
        let mut ring = [Vec3::ZERO; SIDES];
        for (i, pt) in ring.iter_mut().enumerate() {
            let a = (i as f32 / SIDES as f32) * TAU + yoff;
            let lobe = if i % 2 == 0 {
                1.0 + amp
            } else {
                1.0 - amp * 0.85
            };
            let droop = if i % 2 == 0 {
                y0
            } else {
                mid_y * 0.55 + y0 * 0.45
            };
            let (s, c) = a.sin_cos();
            *pt = Vec3::new(c * r * lobe, droop, s * r * lobe);
        }
        for i in 0..SIDES {
            let next = (i + 1) % SIDES;
            // Outer sunlit bough face (CCW viewed from outside: ring[i] -> ring[next] -> tip? Check:
            // At a=0 (+X), next is (+X, +Z) Wait: (c, s) goes from +X toward +Z which is CW from +Y!
            // Wait: +X x +Z = -Y, so for outward normal from (+X, 0, 0) to (0, +1, 0):
            // (p1 - p0) x (p2 - p0) must point (+X, +Y).
            // With p0 = ring[next] (+Z), p1 = ring[i] (+X), p2 = tip (+Y):
            // (p1 - p0) ~ -Z, (p2 - p0) ~ -X + Y -> (-Z) x (-X + Y) = +Y + X = OUTWARD!)
            b.add_tri_flat(ring[next], ring[i], tip, col);
            // Underside skirt closing the bough tier (points down: -Y)
            b.add_tri_flat(ring[i], ring[next], center_bot, dark_under);
        }
    }
    b.build()
}

/// `MeshId::BroadleafCanopy`: Organic 6-lobe asymmetric clustered broadleaf crown (`radius ~0.72`,
/// centered around origin) made of offset sculpted spheres with interior shadow depth and sunlit tips.
#[inline(never)]
pub fn build_broadleaf_canopy() -> MeshData {
    let mut b = MeshBuilder::with_capacity(380, 960);
    // (offset, radius, stretch, shade_mul)
    const LOBES: [(Vec3, f32, Vec3, f32); 6] = [
        (
            Vec3::new(0.00, 0.24, 0.00),
            0.44,
            Vec3::new(1.08, 0.86, 1.04),
            1.02,
        ),
        (
            Vec3::new(0.36, 0.02, 0.18),
            0.36,
            Vec3::new(1.05, 0.80, 0.96),
            0.94,
        ),
        (
            Vec3::new(-0.34, 0.06, 0.22),
            0.35,
            Vec3::new(0.98, 0.84, 1.06),
            0.92,
        ),
        (
            Vec3::new(0.10, -0.02, -0.36),
            0.36,
            Vec3::new(1.04, 0.80, 1.00),
            0.88,
        ),
        (
            Vec3::new(-0.26, -0.08, -0.26),
            0.32,
            Vec3::new(1.02, 0.78, 0.98),
            0.84,
        ),
        (
            Vec3::new(0.24, 0.28, -0.16),
            0.30,
            Vec3::new(0.96, 0.86, 0.94),
            1.00,
        ),
    ];
    for &(off, rad, stretch, shade) in &LOBES {
        let start = b.vertex_count();
        b.add_icosphere(
            Vec3::ZERO,
            rad,
            1,
            false,
            |d| {
                let ruffle =
                    0.12 * (d.x * 4.2 + d.z * 3.1).sin() + 0.09 * (d.y * 5.0 - d.x * 3.7).cos();
                clamp(1.0 + ruffle, 0.80, 1.20)
            },
            |d, _| {
                let sun_t = clamp(d.y * 0.5 + 0.55, 0.0, 1.0);
                let l = shade * (0.64 + 0.40 * sun_t);
                [
                    clamp(l, 0.35, 1.0),
                    clamp(l, 0.38, 1.0),
                    clamp(l * 0.96, 0.32, 1.0),
                    1.0,
                ]
            },
        );
        for v in &mut b.vertices[start..] {
            v.position = [
                v.position[0] * stretch.x + off.x,
                v.position[1] * stretch.y + off.y,
                v.position[2] * stretch.z + off.z,
            ];
        }
    }
    b.build()
}

/// `MeshId::PalmCanopy`: Radiating 7-frond arched desert oasis palm crown (`radius ~1.0`,
/// crown hub at origin) with folded drooping frond blades and central date/crown heart.
#[inline(never)]
pub fn build_palm_canopy() -> MeshData {
    let mut b = MeshBuilder::with_capacity(280, 560);
    // Central fibrous crown heart
    b.add_icosphere(
        Vec3::new(0.0, -0.04, 0.0),
        0.16,
        1,
        false,
        |_| 1.0,
        |_, _| [0.62, 0.56, 0.44, 1.0],
    );
    const FRONDS: usize = 7;
    for i in 0..FRONDS {
        let a = (i as f32 / FRONDS as f32) * TAU + (i as f32) * 0.13;
        let rot = Quat::from_rotation_y(a);
        let pitch_lift = if i % 2 == 0 { 0.14 } else { 0.02 };
        // Each frond is 3 arched segments along +X with a V-fold ridge for crisp 3D volume
        let segs: [(f32, f32, f32, f32); 4] = [
            (0.08, 0.04 + pitch_lift * 0.3, 0.07, 0.02),
            (0.42, 0.22 + pitch_lift, 0.18, 0.06),
            (0.76, 0.14 + pitch_lift * 0.6, 0.15, 0.05),
            (1.04, -0.14 + pitch_lift * 0.2, 0.02, 0.01),
        ];
        for s in 0..3 {
            let (x0, y0, w0, v0) = segs[s];
            let (x1, y1, w1, v1) = segs[s + 1];
            let c0 = rot.mul_vec3(Vec3::new(x0, y0 + v0, 0.0));
            let c1 = rot.mul_vec3(Vec3::new(x1, y1 + v1, 0.0));
            let l0 = rot.mul_vec3(Vec3::new(x0, y0 - v0, -w0));
            let l1 = rot.mul_vec3(Vec3::new(x1, y1 - v1, -w1));
            let r0 = rot.mul_vec3(Vec3::new(x0, y0 - v0, w0));
            let r1 = rot.mul_vec3(Vec3::new(x1, y1 - v1, w1));
            let col_top = lerp_color(
                [0.78, 0.86, 0.72, 1.0],
                [1.0, 1.0, 0.92, 1.0],
                s as f32 / 2.0,
            );
            let col_bot = [col_top[0] * 0.66, col_top[1] * 0.70, col_top[2] * 0.64, 1.0];
            // Top folded ridge faces (+Y upward)
            b.add_quad_flat(c0, c1, l1, l0, col_top);
            b.add_quad_flat(r0, r1, c1, c0, col_top);
            // Underside faces (-Y downward) so fronds stay solid viewed from ground below
            b.add_quad_flat(l0, l1, c1, c0, col_bot);
            b.add_quad_flat(c0, c1, r1, r0, col_bot);
        }
    }
    b.build()
}

/// `MeshId::DeadSnag`: Gnarled crooked weathered/charred dead tree trunk (`y in [-0.18..1.0]`)
/// with broken jagged spire tip, flared roots, and 3 twisted splintered dead branches.
#[inline(never)]
pub fn build_dead_snag() -> MeshData {
    let mut b = MeshBuilder::with_capacity(200, 440);
    b.add_cylinder_between(
        Vec3::new(0.0, -0.18, 0.0),
        Vec3::new(0.05, 0.36, -0.02),
        0.56,
        0.34,
        8,
        true,
        false,
        false,
        WHITE_LO,
    );
    b.add_cylinder_between(
        Vec3::new(0.05, 0.34, -0.02),
        Vec3::new(-0.08, 0.76, 0.06),
        0.34,
        0.20,
        7,
        false,
        false,
        false,
        WHITE_MID,
    );
    b.add_cylinder_between(
        Vec3::new(-0.08, 0.74, 0.06),
        Vec3::new(-0.14, 1.0, 0.02),
        0.20,
        0.04,
        6,
        false,
        true,
        false,
        WHITE_HI,
    );
    const BRANCHES: [(Vec3, Vec3, f32, f32); 4] = [
        (
            Vec3::new(0.02, 0.48, 0.0),
            Vec3::new(0.42, 0.74, 0.16),
            0.16,
            0.04,
        ),
        (
            Vec3::new(0.28, 0.65, 0.10),
            Vec3::new(0.50, 0.88, -0.06),
            0.08,
            0.02,
        ),
        (
            Vec3::new(-0.05, 0.64, 0.04),
            Vec3::new(-0.46, 0.86, -0.22),
            0.14,
            0.03,
        ),
        (
            Vec3::new(-0.04, 0.72, 0.05),
            Vec3::new(0.06, 0.96, -0.34),
            0.10,
            0.02,
        ),
    ];
    for &(p0, p1, r0, r1) in &BRANCHES {
        b.add_cylinder_between(p0, p1, r0, r1, 6, false, true, false, WHITE_MID);
    }
    b.build()
}

/// `MeshId::ShrubCluster`: Organic 5-tuft multi-lobe bush/shrub undergrowth (`y in [-0.12..0.88]`,
/// horizontal radius `~0.68`). Scales/tilts cleanly into ferns, berry bushes, juniper, sagebrush, or ash scrub.
#[inline(never)]
pub fn build_shrub_cluster() -> MeshData {
    let mut b = MeshBuilder::with_capacity(300, 760);
    const TUFTS: [(Vec3, f32, Vec3, f32); 5] = [
        (
            Vec3::new(0.00, 0.36, 0.00),
            0.42,
            Vec3::new(1.04, 1.02, 1.00),
            1.00,
        ),
        (
            Vec3::new(0.34, 0.22, 0.16),
            0.32,
            Vec3::new(1.12, 0.82, 0.98),
            0.92,
        ),
        (
            Vec3::new(-0.32, 0.24, 0.20),
            0.31,
            Vec3::new(1.02, 0.86, 1.10),
            0.90,
        ),
        (
            Vec3::new(0.08, 0.20, -0.34),
            0.30,
            Vec3::new(1.08, 0.80, 1.04),
            0.86,
        ),
        (
            Vec3::new(-0.24, 0.18, -0.24),
            0.28,
            Vec3::new(1.00, 0.78, 1.02),
            0.82,
        ),
    ];
    for &(off, rad, stretch, shade) in &TUFTS {
        let start = b.vertex_count();
        b.add_icosphere(
            Vec3::ZERO,
            rad,
            1,
            false,
            |d| {
                let jagged =
                    0.16 * (d.x * 5.1 + d.y * 3.7).sin() + 0.11 * (d.z * 4.7 - d.x * 4.3).cos();
                clamp(1.0 + jagged, 0.74, 1.24)
            },
            |d, _| {
                let top_t = clamp(d.y * 0.55 + 0.48, 0.0, 1.0);
                let l = shade * (0.50 + 0.52 * top_t);
                [
                    clamp(l, 0.26, 1.0),
                    clamp(l, 0.28, 1.0),
                    clamp(l * 0.94, 0.24, 1.0),
                    1.0,
                ]
            },
        );
        for v in &mut b.vertices[start..] {
            v.position = [
                v.position[0] * stretch.x + off.x,
                v.position[1] * stretch.y + off.y,
                v.position[2] * stretch.z + off.z,
            ];
        }
    }
    b.build()
}

/// `MeshId::FallenLog`: Horizontal felled timber trunk along `X` (`x in [-0.5..+0.5]`, `y in [-0.08..0.34]`)
/// with flared root burl end, lighter sawn/broken heartwood cap, and 2 short broken limb stubs.
#[inline(never)]
pub fn build_fallen_log() -> MeshData {
    let mut b = MeshBuilder::with_capacity(180, 380);
    // Main trunk shaft lying on ground
    b.add_cylinder_between(
        Vec3::new(-0.48, 0.16, 0.0),
        Vec3::new(0.48, 0.14, 0.02),
        0.19,
        0.14,
        10,
        true,
        true,
        true,
        WHITE_MID,
    );
    // Flared root burl collar at -X end
    b.add_cylinder_between(
        Vec3::new(-0.54, 0.17, 0.0),
        Vec3::new(-0.36, 0.16, 0.0),
        0.25,
        0.19,
        9,
        true,
        false,
        false,
        WHITE_LO,
    );
    // Pale exposed heartwood cap at +X broken end
    b.add_cylinder_between(
        Vec3::new(0.47, 0.14, 0.02),
        Vec3::new(0.50, 0.14, 0.02),
        0.13,
        0.12,
        8,
        false,
        true,
        false,
        [1.0, 0.94, 0.84, 1.0],
    );
    // Two short broken branch stubs giving natural silhouette
    b.add_cylinder_between(
        Vec3::new(-0.08, 0.22, 0.04),
        Vec3::new(0.06, 0.38, 0.18),
        0.07,
        0.03,
        6,
        false,
        true,
        false,
        WHITE_LO,
    );
    b.add_cylinder_between(
        Vec3::new(0.18, 0.18, -0.04),
        Vec3::new(0.32, 0.30, -0.18),
        0.06,
        0.025,
        6,
        false,
        true,
        false,
        WHITE_LO,
    );
    b.build()
}

/// `MeshId::TreeStump`: Flared buttress-rooted cut/broken tree stump (`y in [-0.22..1.0]`,
/// base radius `~0.68`, cut top radius `~0.44` with lighter wood heartwood cap).
#[inline(never)]
pub fn build_tree_stump() -> MeshData {
    let mut b = MeshBuilder::with_capacity(140, 300);
    b.add_cylinder_between(
        Vec3::new(0.0, -0.22, 0.0),
        Vec3::new(0.0, 0.35, 0.0),
        0.68,
        0.48,
        10,
        true,
        false,
        true,
        WHITE_LO,
    );
    b.add_cylinder_between(
        Vec3::new(0.0, 0.33, 0.0),
        Vec3::new(0.02, 0.96, -0.01),
        0.48,
        0.42,
        10,
        false,
        false,
        true,
        WHITE_MID,
    );
    // Pale cut heartwood top disk
    b.add_cylinder_between(
        Vec3::new(0.02, 0.94, -0.01),
        Vec3::new(0.02, 1.00, -0.01),
        0.41,
        0.39,
        10,
        false,
        true,
        false,
        [1.0, 0.94, 0.82, 1.0],
    );
    // 4 root buttresses
    for i in 0..4 {
        let a = (i as f32) * (TAU * 0.25) + 0.2;
        let (s, c) = a.sin_cos();
        b.add_cylinder_between(
            Vec3::new(c * 0.78, -0.18, s * 0.78),
            Vec3::new(c * 0.34, 0.42, s * 0.34),
            0.22,
            0.13,
            6,
            true,
            true,
            false,
            WHITE_LO,
        );
    }
    b.build()
}

/// `MeshId::SupplyCrate`: Armored military cargo crate (`x,z in [-0.5..0.5]`, `y in [0.0..1.0]`)
/// with recessed inner body, corner bumper rails, top latch lid, and bright faction stencil band.
#[inline(never)]
pub fn build_supply_crate() -> MeshData {
    let mut b = MeshBuilder::with_capacity(280, 420);
    // Recessed inner hull
    b.add_box(
        Vec3::new(0.0, 0.50, 0.0),
        Vec3::new(0.90, 0.88, 0.90),
        palette::ARMOR_SECONDARY,
    );
    // Top & bottom bumper frames
    b.add_box(
        Vec3::new(0.0, 0.08, 0.0),
        Vec3::new(1.00, 0.16, 1.00),
        palette::GUNMETAL,
    );
    b.add_box(
        Vec3::new(0.0, 0.92, 0.0),
        Vec3::new(1.00, 0.16, 1.00),
        palette::GUNMETAL,
    );
    // 4 vertical armored corner bumper posts
    for &sx in &[-0.44f32, 0.44] {
        for &sz in &[-0.44f32, 0.44] {
            b.add_box(
                Vec3::new(sx, 0.50, sz),
                Vec3::new(0.12, 0.96, 0.12),
                palette::CHARCOAL,
            );
        }
    }
    // Bright faction-tintable stencil stripe around waist + top lid handle bars
    b.add_box(
        Vec3::new(0.0, 0.56, 0.0),
        Vec3::new(0.94, 0.18, 0.94),
        palette::TITANIUM,
    );
    b.add_box(
        Vec3::new(0.0, 0.99, -0.24),
        Vec3::new(0.56, 0.06, 0.08),
        palette::CHARCOAL,
    );
    b.add_box(
        Vec3::new(0.0, 0.99, 0.24),
        Vec3::new(0.56, 0.06, 0.08),
        palette::CHARCOAL,
    );
    b.build()
}

/// `MeshId::FuelBarrel`: Ribbed pressurized industrial fuel drum (`y in [0.0..1.0]`, radius `~0.34`)
/// with rolled chimes, 2 reinforcing center hoops, bright hazard/faction band, and top bung caps.
#[inline(never)]
pub fn build_fuel_barrel() -> MeshData {
    let mut b = MeshBuilder::with_capacity(240, 560);
    // Lower & upper barrel body sections
    b.add_cylinder_between(
        Vec3::new(0.0, 0.02, 0.0),
        Vec3::new(0.0, 0.34, 0.0),
        0.32,
        0.32,
        14,
        true,
        false,
        true,
        palette::ARMOR_SECONDARY,
    );
    // Bright faction/hazard center band
    b.add_cylinder_between(
        Vec3::new(0.0, 0.34, 0.0),
        Vec3::new(0.0, 0.66, 0.0),
        0.325,
        0.325,
        14,
        false,
        false,
        true,
        palette::TITANIUM,
    );
    b.add_cylinder_between(
        Vec3::new(0.0, 0.66, 0.0),
        Vec3::new(0.0, 0.98, 0.0),
        0.32,
        0.32,
        14,
        false,
        true,
        true,
        palette::ARMOR_SECONDARY,
    );
    // 4 raised rolling hoops / chimes
    for &hy in &[0.03f32, 0.34, 0.66, 0.96] {
        b.add_cylinder_between(
            Vec3::new(0.0, hy - 0.025, 0.0),
            Vec3::new(0.0, hy + 0.025, 0.0),
            0.35,
            0.35,
            14,
            true,
            true,
            true,
            palette::GUNMETAL,
        );
    }
    // Top filler nozzle & pressure valve
    b.add_cylinder_between(
        Vec3::new(0.12, 0.97, 0.0),
        Vec3::new(0.12, 1.04, 0.0),
        0.055,
        0.055,
        8,
        false,
        true,
        true,
        palette::CHARCOAL,
    );
    b.add_cylinder_between(
        Vec3::new(-0.14, 0.97, 0.06),
        Vec3::new(-0.14, 1.02, 0.06),
        0.035,
        0.035,
        8,
        false,
        true,
        true,
        palette::CHARCOAL,
    );
    b.build()
}

/// `MeshId::SandbagPile`: Curved 3-tier staggered military sandbag wall (`x in [-1.9..1.9]`,
/// `y in [-0.08..1.05]`, `z in [-0.55..0.55]`) providing crisp waist-high battlefield cover.
#[inline(never)]
pub fn build_sandbag_pile() -> MeshData {
    let mut b = MeshBuilder::with_capacity(420, 840);
    // Embedded dirt/sand base apron so wall sits cleanly on uneven terrain
    b.add_box(
        Vec3::new(0.0, 0.02, 0.0),
        Vec3::new(3.7, 0.20, 1.05),
        [0.68, 0.64, 0.56, 1.0],
    );

    let add_bag = |b: &mut MeshBuilder, pos: Vec3, yaw: f32, shade: f32| {
        let col = [
            clamp(0.92 * shade, 0.5, 1.0),
            clamp(0.88 * shade, 0.48, 1.0),
            clamp(0.76 * shade, 0.42, 1.0),
            1.0,
        ];
        let start = b.vertex_count();
        b.add_tapered_box(
            Vec3::new(0.0, 0.0, -0.42),
            Vec2::new(0.62, 0.28),
            Vec3::new(0.0, 0.0, 0.42),
            Vec2::new(0.62, 0.28),
            col,
        );
        // Slightly pinched ends via tapered side caps along X (rotated 90° so length is along X)
        b.transform_range(
            start,
            Quat::from_rotation_y(yaw + core::f32::consts::FRAC_PI_2),
            pos,
        );
    };

    // Row 0 (bottom, 4 bags in gentle arc)
    const R0: [(f32, f32, f32); 4] = [
        (-1.32, 0.14, -0.18),
        (-0.44, 0.02, -0.05),
        (0.44, 0.02, 0.05),
        (1.32, 0.14, 0.18),
    ];
    for (i, &(x, z, yaw)) in R0.iter().enumerate() {
        add_bag(
            &mut b,
            Vec3::new(x, 0.24, z),
            yaw,
            0.86 + (i as f32 % 2.0) * 0.06,
        );
    }
    // Row 1 (mid, 4 staggered bags)
    const R1: [(f32, f32, f32); 4] = [
        (-1.18, 0.12, -0.16),
        (-0.36, 0.0, -0.04),
        (0.46, 0.02, 0.06),
        (1.24, 0.13, 0.17),
    ];
    for (i, &(x, z, yaw)) in R1.iter().enumerate() {
        add_bag(
            &mut b,
            Vec3::new(x, 0.54, z),
            yaw,
            0.94 + ((i + 1) as f32 % 2.0) * 0.05,
        );
    }
    // Row 2 (top, 3 crenellated crest bags)
    const R2: [(f32, f32, f32); 3] = [(-0.88, 0.07, -0.11), (0.0, -0.01, 0.0), (0.88, 0.07, 0.11)];
    for &(x, z, yaw) in &R2 {
        add_bag(&mut b, Vec3::new(x, 0.84, z), yaw, 1.02);
    }
    b.build()
}

/// `MeshId::JerseyBarrier`: Sloped reinforced concrete military checkpoint barrier
/// (`x in [-1.8..1.8]`, `y in [-0.15..1.12]`, `z in [-0.46..0.46]`) with flared foot & hazard top stripe.
#[inline(never)]
pub fn build_jersey_barrier() -> MeshData {
    let mut b = MeshBuilder::with_capacity(140, 260);
    // Extrude classic Jersey profile along X using loft rings (CCW viewed from +X -> -X):
    // In YZ plane viewed from +X looking toward -X: +Z is left, -Z is right, +Y is up.
    // Wait: let's verify add_loft_rings winding! For rings stepping from -X to +X,
    // ring points must wind CCW viewed from +X looking toward -X:
    // At angle from +Y -> -Z -> -Y -> +Z: (+Y) x (-Z) = -X... wait:
    // Let's check cross product directly:
    // r0 at x=-1.8, r1 at x=+1.8. add_quad_flat(r0[i], r0[i+1], r1[i+1], r1[i]):
    // (r0[i+1] - r0[i]) x (r1[i] - r0[i]) = d_ring x (+X).
    // For top edge moving toward +Z: (+Z) x (+X) = +Y (UPWARD/OUTWARD)!
    // For +Z slope moving down (-Y, +Z): (-Y) x (+X) = +Z (OUTWARD)!
    // For bottom edge moving toward -Z: (-Z) x (+X) = -Y (DOWNWARD/OUTWARD)!
    // For -Z slope moving up (+Y, -Z): (+Y) x (+X) = -Z (OUTWARD)!
    // So the CCW ring order in (y, z) is: top-back -> top-front -> lower-front -> foot-front -> foot-back -> lower-back!
    const PROFILE: [(f32, f32); 8] = [
        (1.12, -0.14),  // top -Z
        (1.12, 0.14),   // top +Z
        (0.46, 0.22),   // haunch +Z
        (0.24, 0.45),   // flare +Z
        (-0.15, 0.45),  // skirt base +Z
        (-0.15, -0.45), // skirt base -Z
        (0.24, -0.45),  // flare -Z
        (0.46, -0.22),  // haunch -Z
    ];
    let r0: Vec<Vec3> = PROFILE
        .iter()
        .map(|&(y, z)| Vec3::new(-1.80, y, z))
        .collect();
    let r1: Vec<Vec3> = PROFILE
        .iter()
        .map(|&(y, z)| Vec3::new(1.80, y, z))
        .collect();
    b.add_loft_rings(&[r0, r1], true, true, palette::CONCRETE_LIGHT);

    // Recessed forklift drain notches along bottom + faction/hazard stripe band near crest
    b.add_box(
        Vec3::new(0.0, 0.96, 0.0),
        Vec3::new(3.46, 0.14, 0.34),
        palette::TITANIUM,
    );
    b.add_box(
        Vec3::new(-1.05, 0.08, 0.0),
        Vec3::new(0.36, 0.16, 0.92),
        palette::DARK_RECESS,
    );
    b.add_box(
        Vec3::new(1.05, 0.08, 0.0),
        Vec3::new(0.36, 0.16, 0.92),
        palette::DARK_RECESS,
    );
    b.build()
}

/// `MeshId::MetalFence`: Framed perimeter security fence panel (`x in [-2.2..2.2]`, `y in [-0.20..2.35]`)
/// with 3 armored steel stanchions, top/mid/bottom rails, X-bracing bars, and angled security outriggers.
#[inline(never)]
pub fn build_metal_fence() -> MeshData {
    let mut b = MeshBuilder::with_capacity(280, 420);
    // 3 heavy vertical posts embedded below ground
    for &px in &[-2.15f32, 0.0, 2.15] {
        b.add_box(
            Vec3::new(px, 0.95, 0.0),
            Vec3::new(0.14, 2.30, 0.14),
            palette::GUNMETAL,
        );
        // Angled security outrigger arm at top
        b.add_box_rot(
            Vec3::new(px, 2.22, 0.16),
            Vec3::new(0.09, 0.42, 0.09),
            Quat::from_rotation_x(0.68),
            palette::CHARCOAL,
        );
    }
    // Horizontal structural rails + bottom concrete curb
    b.add_box(
        Vec3::new(0.0, 0.06, 0.0),
        Vec3::new(4.36, 0.28, 0.22),
        palette::CONCRETE_MID,
    );
    for &ry in &[0.34f32, 1.15, 2.02] {
        b.add_box(
            Vec3::new(0.0, ry, 0.0),
            Vec3::new(4.28, 0.09, 0.08),
            palette::ARMOR_SECONDARY,
        );
    }
    // Security top wire strands along outrigger
    b.add_box(
        Vec3::new(0.0, 2.34, 0.26),
        Vec3::new(4.30, 0.04, 0.04),
        palette::TITANIUM,
    );
    b.add_box(
        Vec3::new(0.0, 2.18, 0.14),
        Vec3::new(4.30, 0.04, 0.04),
        palette::TITANIUM,
    );
    // Vertical mesh picket bars & diagonal cross braces (open silhouette!)
    for &bx in &[-1.62f32, -1.08, -0.54, 0.54, 1.08, 1.62] {
        b.add_box(
            Vec3::new(bx, 1.18, 0.0),
            Vec3::new(0.045, 1.66, 0.045),
            palette::CHARCOAL,
        );
    }
    for &cx in &[-1.08f32, 1.08] {
        b.add_box_rot(
            Vec3::new(cx, 1.18, 0.0),
            Vec3::new(2.22, 0.055, 0.055),
            Quat::from_rotation_z(0.62),
            palette::GUNMETAL,
        );
    }
    b.build()
}

/// `MeshId::AntennaMast`: Tall latticed tactical comms mast (`y in [-0.25..14.0]`) with armored
/// base plinth, 4 tapered lattice legs, cross-collar rings, sensor booms, and glowing beacon tip.
#[inline(never)]
pub fn build_antenna_mast() -> MeshData {
    let mut b = MeshBuilder::with_capacity(320, 640);
    // Anchored armored equipment plinth
    b.add_box(
        Vec3::new(0.0, 0.45, 0.0),
        Vec3::new(1.80, 1.40, 1.80),
        palette::CONCRETE_MID,
    );
    b.add_box(
        Vec3::new(0.0, 1.22, 0.0),
        Vec3::new(1.50, 0.24, 1.50),
        palette::GUNMETAL,
    );
    // 4 tapered lattice corner legs
    for i in 0..4 {
        let a = (i as f32) * (TAU * 0.25) + core::f32::consts::FRAC_PI_4;
        let (s, c) = a.sin_cos();
        b.add_cylinder_between(
            Vec3::new(c * 0.72, 1.20, s * 0.72),
            Vec3::new(c * 0.16, 11.2, s * 0.16),
            0.09,
            0.055,
            6,
            false,
            true,
            false,
            palette::ARMOR_SECONDARY,
        );
    }
    // Horizontal cross-frame collar rings ascending the mast
    for &(ry, hw) in &[(3.2f32, 0.62f32), (5.6, 0.48), (8.0, 0.34), (10.2, 0.24)] {
        b.add_box(
            Vec3::new(0.0, ry, hw),
            Vec3::new(hw * 2.0, 0.09, 0.08),
            palette::CHARCOAL,
        );
        b.add_box(
            Vec3::new(0.0, ry, -hw),
            Vec3::new(hw * 2.0, 0.09, 0.08),
            palette::CHARCOAL,
        );
        b.add_box(
            Vec3::new(hw, ry, 0.0),
            Vec3::new(0.08, 0.09, hw * 2.0),
            palette::CHARCOAL,
        );
        b.add_box(
            Vec3::new(-hw, ry, 0.0),
            Vec3::new(0.08, 0.09, hw * 2.0),
            palette::CHARCOAL,
        );
    }
    // Upper sensor cross-arms & whip spire
    b.add_box(
        Vec3::new(0.0, 9.6, 0.0),
        Vec3::new(2.8, 0.12, 0.12),
        palette::TITANIUM,
    );
    b.add_box(
        Vec3::new(0.0, 10.6, 0.0),
        Vec3::new(0.12, 0.12, 2.2),
        palette::TITANIUM,
    );
    b.add_cylinder_between(
        Vec3::new(0.0, 11.0, 0.0),
        Vec3::new(0.0, 13.7, 0.0),
        0.09,
        0.035,
        8,
        true,
        true,
        true,
        palette::ARMOR_PRIMARY,
    );
    // Glowing aviation/tactical warning beacon at apex
    b.add_icosphere(
        Vec3::new(0.0, 13.85, 0.0),
        0.22,
        1,
        true,
        |_| 1.0,
        |_, _| palette::glow_neutral(0.24),
    );
    b.build()
}

/// `MeshId::CommDish`: Armored tactical relay pedestal with angled parabolic dish bowl
/// (`y in [-0.20..4.2]`), backing structural ribs, tripod feed horn, and emissive receiver node.
#[inline(never)]
pub fn build_comm_dish() -> MeshData {
    let mut b = MeshBuilder::with_capacity(320, 680);
    // Pedestal base & rotating yoke
    b.add_prism_y(
        Vec2::ZERO,
        -0.20,
        0.55,
        1.15,
        0.95,
        8,
        0.39,
        true,
        true,
        false,
        palette::CONCRETE_MID,
    );
    b.add_cylinder_between(
        Vec3::new(0.0, 0.55, 0.0),
        Vec3::new(0.0, 1.95, 0.0),
        0.46,
        0.34,
        10,
        false,
        true,
        true,
        palette::GUNMETAL,
    );
    b.add_box(
        Vec3::new(0.0, 2.05, 0.0),
        Vec3::new(1.10, 0.42, 0.68),
        palette::CHARCOAL,
    );

    // Parabolic dish built upright around +Y then tilted 52° forward
    let dish_start = b.vertex_count();
    let sides = 12usize;
    let ring_pts = |r: f32, y: f32| -> Vec<Vec3> {
        // CCW viewed from +Y looking toward -Y: (c, y, -s) has +X -> -Z -> -X -> +Z!
        // Wait: check cross product for loft stepping from r0 to r1 along +Y:
        // At i=0 (+X), i=1 (+X, -Z): d_ring = -Z, d_loft = +Y -> (-Z) x (+Y) = +X (OUTWARD)!
        (0..sides)
            .map(|i| {
                let a = (i as f32 / sides as f32) * TAU;
                let (s, c) = a.sin_cos();
                Vec3::new(c * r, y, -s * r)
            })
            .collect()
    };
    // Outer convex shell (bottom -> rim)
    let outer = vec![
        ring_pts(0.28, -0.22),
        ring_pts(0.95, -0.02),
        ring_pts(1.62, 0.44),
        ring_pts(1.66, 0.54),
    ];
    b.add_loft_rings(&outer, true, false, palette::ARMOR_SECONDARY);
    // Inner concave dish bowl (rim -> center, reversed radius progression so normals face +Y concave)
    let inner = vec![
        ring_pts(1.66, 0.54),
        ring_pts(1.52, 0.48),
        ring_pts(0.86, 0.14),
        ring_pts(0.22, 0.00),
    ];
    b.add_loft_rings(&inner, false, true, palette::TITANIUM);
    // Tripod feed horn struts + emissive receiver tip
    for i in 0..3 {
        let a = (i as f32 / 3.0) * TAU;
        let (s, c) = a.sin_cos();
        b.add_cylinder_between(
            Vec3::new(c * 1.12, 0.28, s * 1.12),
            Vec3::new(0.0, 1.35, 0.0),
            0.045,
            0.035,
            6,
            false,
            true,
            false,
            palette::CHARCOAL,
        );
    }
    b.add_cylinder_between(
        Vec3::new(0.0, 1.18, 0.0),
        Vec3::new(0.0, 1.48, 0.0),
        0.14,
        0.09,
        8,
        true,
        true,
        true,
        palette::glow_neutral(0.28),
    );
    b.transform_range(
        dish_start,
        Quat::from_rotation_x(-0.88),
        Vec3::new(0.0, 2.38, 0.0),
    );
    b.build()
}

/// `MeshId::LampPost`: Armored battlefield floodlight stanchion (`y in [-0.25..6.8]`) with
/// chamfered base plinth, tapered mast, cantilevered light hood, and glowing emissive flood lens.
#[inline(never)]
pub fn build_lamp_post() -> MeshData {
    let mut b = MeshBuilder::with_capacity(180, 340);
    // Weighted concrete/steel base plinth
    b.add_box(
        Vec3::new(0.0, 0.35, 0.0),
        Vec3::new(0.68, 1.20, 0.68),
        palette::CONCRETE_MID,
    );
    // Tapered stanchion shaft
    b.add_cylinder_between(
        Vec3::new(0.0, 0.90, 0.0),
        Vec3::new(0.0, 6.25, 0.0),
        0.15,
        0.09,
        8,
        false,
        true,
        true,
        palette::GUNMETAL,
    );
    // Angled cantilever arm extending toward -Z
    b.add_cylinder_between(
        Vec3::new(0.0, 6.15, 0.0),
        Vec3::new(0.0, 6.62, -1.35),
        0.09,
        0.075,
        8,
        false,
        true,
        false,
        palette::ARMOR_SECONDARY,
    );
    // Armored floodlight hood + glowing luminaire face underneath
    b.add_box(
        Vec3::new(0.0, 6.64, -1.52),
        Vec3::new(0.76, 0.20, 0.56),
        palette::CHARCOAL,
    );
    b.add_box(
        Vec3::new(0.0, 6.50, -1.52),
        Vec3::new(0.64, 0.10, 0.44),
        palette::glow_amber(0.16),
    );
    b.build()
}

/// `MeshId::TankWreck`: Burned-out, breached armored hover tank carcass (`~7.2m x 2.3m x 4.6m`)
/// with tilted scorched hull, blown-off crooked turret, broken cannon barrel, and glowing ember core.
#[inline(never)]
pub fn build_tank_wreck() -> MeshData {
    let mut b = MeshBuilder::with_capacity(280, 460);
    let hull_char = [0.24, 0.23, 0.24, 1.0];
    let hull_scorch = [0.16, 0.15, 0.16, 1.0];
    let hull_metal = [0.36, 0.35, 0.34, 1.0];
    // Lower armored hull chassis tilted asymmetrically into ground
    let hull_rot = Quat::from_euler_yxz(0.0, 0.08, -0.14);
    b.add_box_rot(
        Vec3::new(0.0, 0.72, 0.0),
        Vec3::new(4.1, 1.15, 6.6),
        hull_rot,
        hull_char,
    );
    // Sloped front glacis plate
    b.add_box_rot(
        Vec3::new(0.0, 0.86, -3.55),
        Vec3::new(3.7, 0.75, 1.45),
        Quat::from_euler_yxz(0.0, 0.34, -0.12),
        hull_metal,
    );
    // Torn left/right hover skirt sponsons
    b.add_box_rot(
        Vec3::new(-2.22, 0.54, 0.2),
        Vec3::new(0.65, 0.72, 5.4),
        Quat::from_euler_yxz(0.08, 0.05, -0.28),
        hull_scorch,
    );
    b.add_box_rot(
        Vec3::new(2.15, 0.62, -0.4),
        Vec3::new(0.60, 0.65, 4.6),
        Quat::from_euler_yxz(-0.12, 0.10, 0.18),
        hull_metal,
    );
    // Blown-askew breached turret + snapped downward cannon barrel
    let tur_rot = Quat::from_euler_yxz(0.42, 0.22, -0.26);
    b.add_box_rot(
        Vec3::new(-0.22, 1.56, 0.35),
        Vec3::new(2.45, 0.82, 2.75),
        tur_rot,
        hull_metal,
    );
    b.add_cylinder_between(
        Vec3::new(-0.35, 1.68, -0.85),
        Vec3::new(-1.35, 1.05, -3.95),
        0.18,
        0.13,
        8,
        true,
        true,
        true,
        palette::CHARCOAL,
    );
    // Glowing cooling slag/ember vent deep in the breached rear engine bay
    b.add_box_rot(
        Vec3::new(0.18, 1.18, 1.95),
        Vec3::new(1.35, 0.26, 1.10),
        hull_rot,
        [1.0, 0.38, 0.10, 0.34],
    );
    b.build()
}

/// `MeshId::FighterWreck`: Crashed starfighter wreckage nose-embedded at an angle
/// (`~8.5m x 2.6m x 6.8m`) with shattered fuselage, snapped asymmetric wing, dark cockpit, and smoldering thruster.
#[inline(never)]
pub fn build_fighter_wreck() -> MeshData {
    let mut b = MeshBuilder::with_capacity(280, 480);
    let hull_dark = [0.28, 0.28, 0.30, 1.0];
    let hull_tint = [0.68, 0.68, 0.70, 1.0];
    let char_col = [0.15, 0.14, 0.15, 1.0];

    let start = b.vertex_count();
    // Forward tapered nose fuselage
    b.add_tapered_box(
        Vec3::new(0.0, 0.0, -4.4),
        Vec2::new(0.65, 0.45),
        Vec3::new(0.0, 0.15, -0.6),
        Vec2::new(1.75, 1.05),
        hull_tint,
    );
    // Aft fuselage body
    b.add_box(
        Vec3::new(0.0, 0.18, 1.45),
        Vec3::new(1.85, 1.10, 4.1),
        hull_dark,
    );
    // Shattered dark cockpit canopy
    b.add_tapered_box(
        Vec3::new(0.0, 0.86, -1.6),
        Vec2::new(0.82, 0.48),
        Vec3::new(0.0, 0.96, 0.8),
        Vec2::new(1.10, 0.56),
        palette::CANOPY_GLASS,
    );
    // Intact left swept wing angled sharply upward
    b.add_box_rot(
        Vec3::new(-2.85, 0.55, 0.9),
        Vec3::new(4.2, 0.20, 2.1),
        Quat::from_euler_yxz(0.26, 0.0, -0.22),
        hull_tint,
    );
    // Broken stub right wing + torn plate debris
    b.add_box_rot(
        Vec3::new(1.65, -0.05, 1.3),
        Vec3::new(1.8, 0.22, 1.7),
        Quat::from_euler_yxz(-0.22, 0.08, 0.32),
        char_col,
    );
    // Twin aft engine nacelles with one smoldering amber/orange cooling exhaust glow
    b.add_cylinder_between(
        Vec3::new(-0.55, 0.18, 2.4),
        Vec3::new(-0.55, 0.18, 3.65),
        0.42,
        0.34,
        10,
        true,
        true,
        true,
        char_col,
    );
    b.add_cylinder_between(
        Vec3::new(0.55, 0.18, 2.4),
        Vec3::new(0.55, 0.18, 3.65),
        0.42,
        0.34,
        10,
        true,
        true,
        true,
        char_col,
    );
    b.add_cylinder_between(
        Vec3::new(0.55, 0.18, 3.55),
        Vec3::new(0.55, 0.18, 3.74),
        0.26,
        0.24,
        8,
        false,
        true,
        false,
        [1.0, 0.42, 0.12, 0.28],
    );
    // Pitch nose-down and roll asymmetrically into crash trench
    b.transform_range(
        start,
        Quat::from_euler_yxz(0.0, -0.28, 0.36),
        Vec3::new(0.0, 1.10, 0.0),
    );
    b.build()
}

/// `MeshId::ShellCrater`: Terrain-hugging flat scorched blast crater (`radius = 1.0`, `y in [-0.42..0.16]`)
/// with charred dark center bowl fading smoothly to a low biome-tintable outer rim and deep grounded skirt.
#[inline(never)]
pub fn build_shell_crater() -> MeshData {
    let mut b = MeshBuilder::with_capacity(140, 240);
    const SIDES: usize = 16;
    let center_col = [0.22, 0.21, 0.20, 1.0];
    let scorch_col = [0.46, 0.44, 0.42, 1.0];
    let rim_col = [0.84, 0.82, 0.80, 1.0];

    let ring = |r: f32, y: f32, jitter: f32| -> [Vec3; SIDES] {
        let mut out = [Vec3::ZERO; SIDES];
        for (i, pt) in out.iter_mut().enumerate() {
            let a = (i as f32 / SIDES as f32) * TAU;
            let wob = 1.0 + jitter * ((a * 3.0).sin() * 0.6 + (a * 5.0 + 0.9).cos() * 0.4);
            let (s, c) = a.sin_cos();
            *pt = Vec3::new(c * r * wob, y, s * r * wob);
        }
        out
    };
    let r_in = ring(0.42, 0.04, 0.10);
    let r_rim = ring(0.72, 0.15, 0.12);
    let r_out = ring(1.00, -0.42, 0.10);
    let ctr = Vec3::new(0.0, 0.01, 0.0);

    for i in 0..SIDES {
        let next = (i + 1) % SIDES;
        b.add_tri_flat(ctr, r_in[next], r_in[i], center_col);
        b.add_quad_flat(r_in[next], r_rim[next], r_rim[i], r_in[i], scorch_col);
        b.add_quad_flat(r_rim[next], r_out[next], r_out[i], r_rim[i], rim_col);
    }
    b.build()
}

/// `MeshId::TechConsole`: Sloped sci-fi indoor tactical terminal (`~1.6m x 1.35m x 0.9m`)
/// with armored cabinet pedestal, tilted control deck, overhead hood, and glowing screen face.
#[inline(never)]
pub fn build_tech_console() -> MeshData {
    let mut b = MeshBuilder::with_capacity(220, 340);
    // Main armored pedestal base
    b.add_box(
        Vec3::new(0.0, 0.42, 0.04),
        Vec3::new(1.56, 0.84, 0.82),
        palette::GUNMETAL,
    );
    // Sloped keypad desk deck protruding slightly toward -Z
    b.add_box_rot(
        Vec3::new(0.0, 0.86, -0.22),
        Vec3::new(1.48, 0.12, 0.44),
        Quat::from_rotation_x(0.32),
        palette::ARMOR_SECONDARY,
    );
    // Glowing keypad accent strip
    b.add_box_rot(
        Vec3::new(0.0, 0.92, -0.24),
        Vec3::new(1.12, 0.04, 0.18),
        Quat::from_rotation_x(0.32),
        palette::glow_neutral(0.35),
    );
    // Upper monitor bezel housing
    b.add_box_rot(
        Vec3::new(0.0, 1.18, 0.12),
        Vec3::new(1.48, 0.56, 0.36),
        Quat::from_rotation_x(-0.20),
        palette::CHARCOAL,
    );
    // Bright glowing holographic screen face (facing -Z toward operator)
    b.add_box_rot(
        Vec3::new(0.0, 1.18, -0.05),
        Vec3::new(1.26, 0.38, 0.06),
        Quat::from_rotation_x(-0.20),
        palette::glow_neutral(0.20),
    );
    // Side protective armor flanges
    for &sx in &[-0.78f32, 0.78] {
        b.add_box(
            Vec3::new(sx, 0.68, 0.04),
            Vec3::new(0.10, 1.36, 0.86),
            palette::ARMOR_PRIMARY,
        );
    }
    b.build()
}
