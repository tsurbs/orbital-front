//! Procedural foliage and battlefield artifact meshes (PRD 045).
//! Zero external assets, zero new dependencies, CCW outward normals, compact table-driven geometry.

use crate::math::{Quat, QuatExt, TAU, Vec2, Vec3, clamp};
use crate::procgen::builder::{
    BoxSpec, CAP0, CAP1, CAPS_SMOOTH, CylSpec, MeshBuilder, RotBoxSpec, SMOOTH, TaperedBoxSpec,
    lerp_color, pal_id as p, palette,
};
use crate::types::MeshData;

const WHITE_LO: [f32; 4] = [0.68, 0.66, 0.64, 1.0];
type LobeSpec = ([f32; 3], f32, [f32; 3], f32);

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn add_root_buttresses(
    b: &mut MeshBuilder,
    yaw_off: f32,
    r_out: f32,
    y0: f32,
    r_in: f32,
    y1: f32,
    rad0: f32,
    rad1: f32,
) {
    for i in 0..4 {
        let (s, c) = ((i as f32) * (TAU * 0.25) + yaw_off).sin_cos();
        b.add_cylinder_between(
            Vec3::new(c * r_out, y0, s * r_out),
            Vec3::new(c * r_in, y1, s * r_in),
            rad0,
            rad1,
            6,
            true,
            true,
            false,
            WHITE_LO,
        );
    }
}

#[inline(never)]
fn add_organic_lobes<D, C>(b: &mut MeshBuilder, lobes: &[LobeSpec], mut disp: D, mut col: C)
where
    D: FnMut(Vec3) -> f32,
    C: FnMut(Vec3, f32) -> [f32; 4],
{
    for &(off, rad, stretch, shade) in lobes {
        let start = b.vertex_count();
        b.add_icosphere(Vec3::ZERO, rad, 1, false, &mut disp, |d, _| col(d, shade));
        for v in &mut b.vertices[start..] {
            v.position = [
                v.position[0] * stretch[0] + off[0],
                v.position[1] * stretch[1] + off[1],
                v.position[2] * stretch[2] + off[2],
            ];
        }
    }
}

/// `MeshId::TreeTrunk`: Flared-root tapered tree trunk (`y in [-0.18..1.0]`, base radius `~0.50`).
#[inline(never)]
pub fn build_tree_trunk() -> MeshData {
    const CYLS: [CylSpec; 6] = [
        (
            [0.0, -0.18, 0.0],
            [0.0, 0.14, 0.0],
            0.64,
            0.46,
            10,
            CAP0 | SMOOTH,
            p::WL,
        ),
        (
            [0.0, 0.12, 0.0],
            [0.03, 0.62, -0.02],
            0.46,
            0.30,
            10,
            SMOOTH,
            p::WM,
        ),
        (
            [0.03, 0.60, -0.02],
            [-0.01, 1.0, 0.02],
            0.30,
            0.15,
            8,
            CAP1 | SMOOTH,
            p::WH,
        ),
        (
            [0.02, 0.66, 0.0],
            [0.46, 0.94, 0.24],
            0.15,
            0.063,
            6,
            CAP1 | SMOOTH,
            p::WM,
        ),
        (
            [0.0, 0.72, -0.02],
            [-0.42, 0.98, 0.28],
            0.14,
            0.0588,
            6,
            CAP1 | SMOOTH,
            p::WM,
        ),
        (
            [0.01, 0.76, 0.01],
            [-0.08, 1.04, -0.46],
            0.13,
            0.0546,
            6,
            CAP1 | SMOOTH,
            p::WM,
        ),
    ];
    let mut b = MeshBuilder::with_capacity(220, 480);
    b.add_cylinders(&CYLS[..3]);
    add_root_buttresses(&mut b, 0.35, 0.72, -0.16, 0.22, 0.24, 0.22, 0.12);
    b.add_cylinders(&CYLS[3..]);
    b.build()
}

/// `MeshId::PineCanopy`: Multi-tier sculpted evergreen conifer crown (`y in [0.0..1.0]`).
#[inline(never)]
pub fn build_pine_canopy() -> MeshData {
    const TIERS: [(f32, f32, f32, f32, f32, [f32; 4]); 4] = [
        (0.00, 0.42, 0.56, 0.13, 0.00, [0.74, 0.78, 0.75, 1.0]),
        (0.24, 0.64, 0.47, 0.13, 0.42, [0.85, 0.89, 0.86, 1.0]),
        (0.48, 0.84, 0.36, 0.12, 0.85, [0.94, 0.96, 0.94, 1.0]),
        (0.70, 1.00, 0.24, 0.10, 1.25, [1.00, 1.00, 0.99, 1.0]),
    ];
    const SIDES: usize = 12;
    let mut b = MeshBuilder::with_capacity(320, 720);
    for &(y0, y1, r, amp, yoff, col) in &TIERS {
        let dark_under = [col[0] * 0.68, col[1] * 0.70, col[2] * 0.72, 1.0];
        let mid_y = y0 + (y1 - y0) * 0.22;
        let tip = Vec3::new(0.0, y1, 0.0);
        let center_bot = Vec3::new(0.0, y0 + 0.04, 0.0);
        let mut ring = [Vec3::ZERO; SIDES];
        for (i, pt) in ring.iter_mut().enumerate() {
            let (s, c) = ((i as f32 / SIDES as f32) * TAU + yoff).sin_cos();
            let even = i % 2 == 0;
            let lobe = if even { 1.0 + amp } else { 1.0 - amp * 0.85 };
            let droop = if even { y0 } else { mid_y * 0.55 + y0 * 0.45 };
            *pt = Vec3::new(c * r * lobe, droop, s * r * lobe);
        }
        for i in 0..SIDES {
            let next = (i + 1) % SIDES;
            b.add_tri_flat(ring[next], ring[i], tip, col);
            b.add_tri_flat(ring[i], ring[next], center_bot, dark_under);
        }
    }
    b.build()
}

/// `MeshId::BroadleafCanopy`: Organic 6-lobe asymmetric clustered broadleaf crown (`radius ~0.72`).
#[inline(never)]
pub fn build_broadleaf_canopy() -> MeshData {
    const LOBES: [LobeSpec; 6] = [
        ([0.00, 0.24, 0.00], 0.44, [1.08, 0.86, 1.04], 1.02),
        ([0.36, 0.02, 0.18], 0.36, [1.05, 0.80, 0.96], 0.94),
        ([-0.34, 0.06, 0.22], 0.35, [0.98, 0.84, 1.06], 0.92),
        ([0.10, -0.02, -0.36], 0.36, [1.04, 0.80, 1.00], 0.88),
        ([-0.26, -0.08, -0.26], 0.32, [1.02, 0.78, 0.98], 0.84),
        ([0.24, 0.28, -0.16], 0.30, [0.96, 0.86, 0.94], 1.00),
    ];
    let mut b = MeshBuilder::with_capacity(380, 960);
    add_organic_lobes(
        &mut b,
        &LOBES,
        |d| {
            let r = 0.12 * (d.x * 4.2 + d.z * 3.1).sin() + 0.09 * (d.y * 5.0 - d.x * 3.7).cos();
            clamp(1.0 + r, 0.80, 1.20)
        },
        |d, shade| {
            let l = shade * (0.64 + 0.40 * clamp(d.y * 0.5 + 0.55, 0.0, 1.0));
            [
                clamp(l, 0.35, 1.0),
                clamp(l, 0.38, 1.0),
                clamp(l * 0.96, 0.32, 1.0),
                1.0,
            ]
        },
    );
    b.build()
}

/// `MeshId::PalmCanopy`: Radiating 7-frond arched desert oasis palm crown (`radius ~1.0`).
#[inline(never)]
pub fn build_palm_canopy() -> MeshData {
    let mut b = MeshBuilder::with_capacity(280, 560);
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
        let rot = Quat::from_rotation_y((i as f32 / FRONDS as f32) * TAU + (i as f32) * 0.13);
        let lift = if i % 2 == 0 { 0.14 } else { 0.02 };
        let segs = [
            (0.08, 0.04 + lift * 0.3, 0.07, 0.02),
            (0.42, 0.22 + lift, 0.18, 0.06),
            (0.76, 0.14 + lift * 0.6, 0.15, 0.05),
            (1.04, -0.14 + lift * 0.2, 0.02, 0.01),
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
            let top = lerp_color(
                [0.78, 0.86, 0.72, 1.0],
                [1.0, 1.0, 0.92, 1.0],
                s as f32 / 2.0,
            );
            let bot = [top[0] * 0.66, top[1] * 0.70, top[2] * 0.64, 1.0];
            b.add_quad_flat(c0, c1, l1, l0, top);
            b.add_quad_flat(r0, r1, c1, c0, top);
            b.add_quad_flat(l0, l1, c1, c0, bot);
            b.add_quad_flat(c0, c1, r1, r0, bot);
        }
    }
    b.build()
}

/// `MeshId::DeadSnag`: Gnarled crooked weathered/charred dead tree trunk (`y in [-0.18..1.0]`).
#[inline(never)]
pub fn build_dead_snag() -> MeshData {
    const CYLS: [CylSpec; 7] = [
        (
            [0.0, -0.18, 0.0],
            [0.05, 0.36, -0.02],
            0.56,
            0.34,
            8,
            CAP0,
            p::WL,
        ),
        (
            [0.05, 0.34, -0.02],
            [-0.08, 0.76, 0.06],
            0.34,
            0.20,
            7,
            0,
            p::WM,
        ),
        (
            [-0.08, 0.74, 0.06],
            [-0.14, 1.0, 0.02],
            0.20,
            0.04,
            6,
            CAP1,
            p::WH,
        ),
        (
            [0.02, 0.48, 0.0],
            [0.42, 0.74, 0.16],
            0.16,
            0.04,
            6,
            CAP1,
            p::WM,
        ),
        (
            [0.28, 0.65, 0.10],
            [0.50, 0.88, -0.06],
            0.08,
            0.02,
            6,
            CAP1,
            p::WM,
        ),
        (
            [-0.05, 0.64, 0.04],
            [-0.46, 0.86, -0.22],
            0.14,
            0.03,
            6,
            CAP1,
            p::WM,
        ),
        (
            [-0.04, 0.72, 0.05],
            [0.06, 0.96, -0.34],
            0.10,
            0.02,
            6,
            CAP1,
            p::WM,
        ),
    ];
    let mut b = MeshBuilder::with_capacity(200, 440);
    b.add_cylinders(&CYLS);
    b.build()
}

/// `MeshId::ShrubCluster`: Organic 5-tuft multi-lobe bush/shrub undergrowth (`y in [-0.12..0.88]`).
#[inline(never)]
pub fn build_shrub_cluster() -> MeshData {
    const TUFTS: [LobeSpec; 5] = [
        ([0.00, 0.36, 0.00], 0.42, [1.04, 1.02, 1.00], 1.00),
        ([0.34, 0.22, 0.16], 0.32, [1.12, 0.82, 0.98], 0.92),
        ([-0.32, 0.24, 0.20], 0.31, [1.02, 0.86, 1.10], 0.90),
        ([0.08, 0.20, -0.34], 0.30, [1.08, 0.80, 1.04], 0.86),
        ([-0.24, 0.18, -0.24], 0.28, [1.00, 0.78, 1.02], 0.82),
    ];
    let mut b = MeshBuilder::with_capacity(300, 760);
    add_organic_lobes(
        &mut b,
        &TUFTS,
        |d| {
            let j = 0.16 * (d.x * 5.1 + d.y * 3.7).sin() + 0.11 * (d.z * 4.7 - d.x * 4.3).cos();
            clamp(1.0 + j, 0.74, 1.24)
        },
        |d, shade| {
            let l = shade * (0.50 + 0.52 * clamp(d.y * 0.55 + 0.48, 0.0, 1.0));
            [
                clamp(l, 0.26, 1.0),
                clamp(l, 0.28, 1.0),
                clamp(l * 0.94, 0.24, 1.0),
                1.0,
            ]
        },
    );
    b.build()
}

/// `MeshId::FallenLog`: Horizontal felled timber trunk along `X` (`x in [-0.5..+0.5]`).
#[inline(never)]
pub fn build_fallen_log() -> MeshData {
    const CYLS: [CylSpec; 5] = [
        (
            [-0.48, 0.16, 0.0],
            [0.48, 0.14, 0.02],
            0.19,
            0.14,
            10,
            CAPS_SMOOTH,
            p::WM,
        ),
        (
            [-0.54, 0.17, 0.0],
            [-0.36, 0.16, 0.0],
            0.25,
            0.19,
            9,
            CAP0,
            p::WL,
        ),
        (
            [0.47, 0.14, 0.02],
            [0.50, 0.14, 0.02],
            0.13,
            0.12,
            8,
            CAP1,
            p::HW,
        ),
        (
            [-0.08, 0.22, 0.04],
            [0.06, 0.38, 0.18],
            0.07,
            0.03,
            6,
            CAP1,
            p::WL,
        ),
        (
            [0.18, 0.18, -0.04],
            [0.32, 0.30, -0.18],
            0.06,
            0.025,
            6,
            CAP1,
            p::WL,
        ),
    ];
    let mut b = MeshBuilder::with_capacity(180, 380);
    b.add_cylinders(&CYLS);
    b.build()
}

/// `MeshId::TreeStump`: Flared buttress-rooted cut/broken tree stump (`y in [-0.22..1.0]`).
#[inline(never)]
pub fn build_tree_stump() -> MeshData {
    const CYLS: [CylSpec; 3] = [
        (
            [0.0, -0.22, 0.0],
            [0.0, 0.35, 0.0],
            0.68,
            0.48,
            10,
            CAP0 | SMOOTH,
            p::WL,
        ),
        (
            [0.0, 0.33, 0.0],
            [0.02, 0.96, -0.01],
            0.48,
            0.42,
            10,
            SMOOTH,
            p::WM,
        ),
        (
            [0.02, 0.94, -0.01],
            [0.02, 1.00, -0.01],
            0.41,
            0.39,
            10,
            CAP1,
            p::HW2,
        ),
    ];
    let mut b = MeshBuilder::with_capacity(140, 300);
    b.add_cylinders(&CYLS);
    add_root_buttresses(&mut b, 0.2, 0.78, -0.18, 0.34, 0.42, 0.22, 0.13);
    b.build()
}

/// `MeshId::SupplyCrate`: Armored military cargo crate (`x,z in [-0.5..0.5]`, `y in [0.0..1.0]`).
#[inline(never)]
pub fn build_supply_crate() -> MeshData {
    const BOXES: [BoxSpec; 10] = [
        ([0.0, 0.50, 0.0], [0.90, 0.88, 0.90], p::A2),
        ([0.0, 0.08, 0.0], [1.00, 0.16, 1.00], p::GM),
        ([0.0, 0.92, 0.0], [1.00, 0.16, 1.00], p::GM),
        ([-0.44, 0.50, -0.44], [0.12, 0.96, 0.12], p::CH),
        ([-0.44, 0.50, 0.44], [0.12, 0.96, 0.12], p::CH),
        ([0.44, 0.50, -0.44], [0.12, 0.96, 0.12], p::CH),
        ([0.44, 0.50, 0.44], [0.12, 0.96, 0.12], p::CH),
        ([0.0, 0.56, 0.0], [0.94, 0.18, 0.94], p::TI),
        ([0.0, 0.99, -0.24], [0.56, 0.06, 0.08], p::CH),
        ([0.0, 0.99, 0.24], [0.56, 0.06, 0.08], p::CH),
    ];
    let mut b = MeshBuilder::with_capacity(280, 420);
    b.add_boxes(&BOXES);
    b.build()
}

/// `MeshId::FuelBarrel`: Ribbed pressurized industrial fuel drum (`y in [0.0..1.0]`, radius `~0.34`).
#[inline(never)]
pub fn build_fuel_barrel() -> MeshData {
    const CYLS: [CylSpec; 9] = [
        (
            [0.0, 0.02, 0.0],
            [0.0, 0.34, 0.0],
            0.32,
            0.32,
            14,
            CAP0 | SMOOTH,
            p::A2,
        ),
        (
            [0.0, 0.34, 0.0],
            [0.0, 0.66, 0.0],
            0.325,
            0.325,
            14,
            SMOOTH,
            p::TI,
        ),
        (
            [0.0, 0.66, 0.0],
            [0.0, 0.98, 0.0],
            0.32,
            0.32,
            14,
            CAP1 | SMOOTH,
            p::A2,
        ),
        (
            [0.0, 0.005, 0.0],
            [0.0, 0.055, 0.0],
            0.35,
            0.35,
            14,
            CAPS_SMOOTH,
            p::GM,
        ),
        (
            [0.0, 0.315, 0.0],
            [0.0, 0.365, 0.0],
            0.35,
            0.35,
            14,
            CAPS_SMOOTH,
            p::GM,
        ),
        (
            [0.0, 0.635, 0.0],
            [0.0, 0.685, 0.0],
            0.35,
            0.35,
            14,
            CAPS_SMOOTH,
            p::GM,
        ),
        (
            [0.0, 0.935, 0.0],
            [0.0, 0.985, 0.0],
            0.35,
            0.35,
            14,
            CAPS_SMOOTH,
            p::GM,
        ),
        (
            [0.12, 0.97, 0.0],
            [0.12, 1.04, 0.0],
            0.055,
            0.055,
            8,
            CAP1 | SMOOTH,
            p::CH,
        ),
        (
            [-0.14, 0.97, 0.06],
            [-0.14, 1.02, 0.06],
            0.035,
            0.035,
            8,
            CAP1 | SMOOTH,
            p::CH,
        ),
    ];
    let mut b = MeshBuilder::with_capacity(240, 560);
    b.add_cylinders(&CYLS);
    b.build()
}

/// `MeshId::SandbagPile`: Curved 3-tier staggered military sandbag wall (`x in [-1.9..1.9]`).
#[inline(never)]
pub fn build_sandbag_pile() -> MeshData {
    const BAGS: [([f32; 3], f32, f32); 11] = [
        ([-1.32, 0.24, 0.14], -0.18, 0.86),
        ([-0.44, 0.24, 0.02], -0.05, 0.92),
        ([0.44, 0.24, 0.02], 0.05, 0.86),
        ([1.32, 0.24, 0.14], 0.18, 0.92),
        ([-1.18, 0.54, 0.12], -0.16, 0.99),
        ([-0.36, 0.54, 0.0], -0.04, 0.94),
        ([0.46, 0.54, 0.02], 0.06, 0.99),
        ([1.24, 0.54, 0.13], 0.17, 0.94),
        ([-0.88, 0.84, 0.07], -0.11, 1.02),
        ([0.0, 0.84, -0.01], 0.0, 1.02),
        ([0.88, 0.84, 0.07], 0.11, 1.02),
    ];
    let mut b = MeshBuilder::with_capacity(420, 840);
    b.add_box(
        Vec3::new(0.0, 0.02, 0.0),
        Vec3::new(3.7, 0.20, 1.05),
        [0.68, 0.64, 0.56, 1.0],
    );
    for &(pos, yaw, shade) in &BAGS {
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
        b.transform_range(
            start,
            Quat::from_rotation_y(yaw + core::f32::consts::FRAC_PI_2),
            Vec3::from_array(pos),
        );
    }
    b.build()
}

/// `MeshId::JerseyBarrier`: Sloped reinforced concrete military checkpoint barrier.
#[inline(never)]
pub fn build_jersey_barrier() -> MeshData {
    const PROFILE: [(f32, f32); 8] = [
        (1.12, -0.14),
        (1.12, 0.14),
        (0.46, 0.22),
        (0.24, 0.45),
        (-0.15, 0.45),
        (-0.15, -0.45),
        (0.24, -0.45),
        (0.46, -0.22),
    ];
    const DETAILS: [BoxSpec; 3] = [
        ([0.0, 0.96, 0.0], [3.46, 0.14, 0.34], p::TI),
        ([-1.05, 0.08, 0.0], [0.36, 0.16, 0.92], p::DR),
        ([1.05, 0.08, 0.0], [0.36, 0.16, 0.92], p::DR),
    ];
    let mut b = MeshBuilder::with_capacity(140, 260);
    let r0: Vec<Vec3> = PROFILE
        .iter()
        .map(|&(y, z)| Vec3::new(-1.80, y, z))
        .collect();
    let r1: Vec<Vec3> = PROFILE
        .iter()
        .map(|&(y, z)| Vec3::new(1.80, y, z))
        .collect();
    b.add_loft_rings(&[r0, r1], true, true, palette::CONCRETE_LIGHT);
    b.add_boxes(&DETAILS);
    b.build()
}

/// `MeshId::MetalFence`: Framed perimeter security fence panel (`x in [-2.2..2.2]`).
#[inline(never)]
pub fn build_metal_fence() -> MeshData {
    const BOXES: [BoxSpec; 6] = [
        ([0.0, 0.06, 0.0], [4.36, 0.28, 0.22], p::CM),
        ([0.0, 0.34, 0.0], [4.28, 0.09, 0.08], p::A2),
        ([0.0, 1.15, 0.0], [4.28, 0.09, 0.08], p::A2),
        ([0.0, 2.02, 0.0], [4.28, 0.09, 0.08], p::A2),
        ([0.0, 2.34, 0.26], [4.30, 0.04, 0.04], p::TI),
        ([0.0, 2.18, 0.14], [4.30, 0.04, 0.04], p::TI),
    ];
    const BRACES: [RotBoxSpec; 2] = [
        (
            [-1.08, 1.18, 0.0],
            [2.22, 0.055, 0.055],
            [0.0, 0.0, 0.62],
            p::GM,
        ),
        (
            [1.08, 1.18, 0.0],
            [2.22, 0.055, 0.055],
            [0.0, 0.0, 0.62],
            p::GM,
        ),
    ];
    let mut b = MeshBuilder::with_capacity(280, 420);
    for &px in &[-2.15f32, 0.0, 2.15] {
        b.add_box(
            Vec3::new(px, 0.95, 0.0),
            Vec3::new(0.14, 2.30, 0.14),
            palette::GUNMETAL,
        );
        b.add_box_rot(
            Vec3::new(px, 2.22, 0.16),
            Vec3::new(0.09, 0.42, 0.09),
            Quat::from_rotation_x(0.68),
            palette::CHARCOAL,
        );
    }
    b.add_boxes(&BOXES);
    for &bx in &[-1.62f32, -1.08, -0.54, 0.54, 1.08, 1.62] {
        b.add_box(
            Vec3::new(bx, 1.18, 0.0),
            Vec3::new(0.045, 1.66, 0.045),
            palette::CHARCOAL,
        );
    }
    b.add_rot_boxes(&BRACES);
    b.build()
}

/// `MeshId::AntennaMast`: Tall latticed tactical comms mast (`y in [-0.25..14.0]`).
#[inline(never)]
pub fn build_antenna_mast() -> MeshData {
    const BOXES: [BoxSpec; 4] = [
        ([0.0, 0.45, 0.0], [1.80, 1.40, 1.80], p::CM),
        ([0.0, 1.22, 0.0], [1.50, 0.24, 1.50], p::GM),
        ([0.0, 9.6, 0.0], [2.8, 0.12, 0.12], p::TI),
        ([0.0, 10.6, 0.0], [0.12, 0.12, 2.2], p::TI),
    ];
    let mut b = MeshBuilder::with_capacity(320, 640);
    b.add_boxes(&BOXES[..2]);
    for i in 0..4 {
        let (s, c) = ((i as f32) * (TAU * 0.25) + core::f32::consts::FRAC_PI_4).sin_cos();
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
    for &(ry, hw) in &[(3.2f32, 0.62f32), (5.6, 0.48), (8.0, 0.34), (10.2, 0.24)] {
        let ring = [
            ([0.0, ry, hw], [hw * 2.0, 0.09, 0.08], p::CH),
            ([0.0, ry, -hw], [hw * 2.0, 0.09, 0.08], p::CH),
            ([hw, ry, 0.0], [0.08, 0.09, hw * 2.0], p::CH),
            ([-hw, ry, 0.0], [0.08, 0.09, hw * 2.0], p::CH),
        ];
        b.add_boxes(&ring);
    }
    b.add_boxes(&BOXES[2..]);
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

/// `MeshId::CommDish`: Armored tactical relay pedestal with angled parabolic dish bowl.
#[inline(never)]
pub fn build_comm_dish() -> MeshData {
    let mut b = MeshBuilder::with_capacity(320, 680);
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

    let dish_start = b.vertex_count();
    let sides = 12usize;
    let ring_pts = |r: f32, y: f32| -> Vec<Vec3> {
        (0..sides)
            .map(|i| {
                let (s, c) = ((i as f32 / sides as f32) * TAU).sin_cos();
                Vec3::new(c * r, y, -s * r)
            })
            .collect()
    };
    let outer = [
        ring_pts(0.28, -0.22),
        ring_pts(0.95, -0.02),
        ring_pts(1.62, 0.44),
        ring_pts(1.66, 0.54),
    ];
    b.add_loft_rings(&outer, true, false, palette::ARMOR_SECONDARY);
    let inner = [
        ring_pts(1.66, 0.54),
        ring_pts(1.52, 0.48),
        ring_pts(0.86, 0.14),
        ring_pts(0.22, 0.00),
    ];
    b.add_loft_rings(&inner, false, true, palette::TITANIUM);
    for i in 0..3 {
        let (s, c) = ((i as f32 / 3.0) * TAU).sin_cos();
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

/// `MeshId::LampPost`: Armored battlefield floodlight stanchion (`y in [-0.25..6.8]`).
#[inline(never)]
pub fn build_lamp_post() -> MeshData {
    const BOXES: [BoxSpec; 3] = [
        ([0.0, 0.35, 0.0], [0.68, 1.20, 0.68], p::CM),
        ([0.0, 6.64, -1.52], [0.76, 0.20, 0.56], p::CH),
        ([0.0, 6.50, -1.52], [0.64, 0.10, 0.44], p::ga(16)),
    ];
    const CYLS: [CylSpec; 2] = [
        (
            [0.0, 0.90, 0.0],
            [0.0, 6.25, 0.0],
            0.15,
            0.09,
            8,
            CAP1 | SMOOTH,
            p::GM,
        ),
        (
            [0.0, 6.15, 0.0],
            [0.0, 6.62, -1.35],
            0.09,
            0.075,
            8,
            CAP1,
            p::A2,
        ),
    ];
    let mut b = MeshBuilder::with_capacity(180, 340);
    b.add_boxes(&BOXES[..1]);
    b.add_cylinders(&CYLS);
    b.add_boxes(&BOXES[1..]);
    b.build()
}

/// `MeshId::TankWreck`: Burned-out, breached armored hover tank carcass.
#[inline(never)]
pub fn build_tank_wreck() -> MeshData {
    const BOXES: [RotBoxSpec; 6] = [
        (
            [0.0, 0.72, 0.0],
            [4.1, 1.15, 6.6],
            [0.0, 0.08, -0.14],
            p::HC,
        ),
        (
            [0.0, 0.86, -3.55],
            [3.7, 0.75, 1.45],
            [0.0, 0.34, -0.12],
            p::HM,
        ),
        (
            [-2.22, 0.54, 0.2],
            [0.65, 0.72, 5.4],
            [0.08, 0.05, -0.28],
            p::HS,
        ),
        (
            [2.15, 0.62, -0.4],
            [0.60, 0.65, 4.6],
            [-0.12, 0.10, 0.18],
            p::HM,
        ),
        (
            [-0.22, 1.56, 0.35],
            [2.45, 0.82, 2.75],
            [0.42, 0.22, -0.26],
            p::HM,
        ),
        (
            [0.18, 1.18, 1.95],
            [1.35, 0.26, 1.10],
            [0.0, 0.08, -0.14],
            p::emb(34),
        ),
    ];
    const BARREL: [CylSpec; 1] = [(
        [-0.35, 1.68, -0.85],
        [-1.35, 1.05, -3.95],
        0.18,
        0.13,
        8,
        CAPS_SMOOTH,
        p::CH,
    )];
    let mut b = MeshBuilder::with_capacity(280, 460);
    b.add_rot_boxes(&BOXES[..5]);
    b.add_cylinders(&BARREL);
    b.add_rot_boxes(&BOXES[5..]);
    b.build()
}

/// `MeshId::FighterWreck`: Crashed starfighter wreckage nose-embedded at an angle.
#[inline(never)]
pub fn build_fighter_wreck() -> MeshData {
    const TAPERED: [TaperedBoxSpec; 2] = [
        (
            [0.0, 0.0, -4.4],
            [0.65, 0.45],
            [0.0, 0.15, -0.6],
            [1.75, 1.05],
            p::HT,
        ),
        (
            [0.0, 0.86, -1.6],
            [0.82, 0.48],
            [0.0, 0.96, 0.8],
            [1.10, 0.56],
            p::GL,
        ),
    ];
    const WINGS: [RotBoxSpec; 2] = [
        (
            [-2.85, 0.55, 0.9],
            [4.2, 0.20, 2.1],
            [0.26, 0.0, -0.22],
            p::HT,
        ),
        (
            [1.65, -0.05, 1.3],
            [1.8, 0.22, 1.7],
            [-0.22, 0.08, 0.32],
            p::CC,
        ),
    ];
    const ENGINES: [CylSpec; 3] = [
        (
            [-0.55, 0.18, 2.4],
            [-0.55, 0.18, 3.65],
            0.42,
            0.34,
            10,
            CAPS_SMOOTH,
            p::CC,
        ),
        (
            [0.55, 0.18, 2.4],
            [0.55, 0.18, 3.65],
            0.42,
            0.34,
            10,
            CAPS_SMOOTH,
            p::CC,
        ),
        (
            [0.55, 0.18, 3.55],
            [0.55, 0.18, 3.74],
            0.26,
            0.24,
            8,
            CAP1,
            p::emb(28),
        ),
    ];
    let mut b = MeshBuilder::with_capacity(280, 480);
    let start = b.vertex_count();
    b.add_tapered_boxes(&TAPERED[..1]);
    b.add_boxes(&[([0.0, 0.18, 1.45], [1.85, 1.10, 4.1], p::HD)]);
    b.add_tapered_boxes(&TAPERED[1..]);
    b.add_rot_boxes(&WINGS);
    b.add_cylinders(&ENGINES);
    b.transform_range(
        start,
        Quat::from_euler_yxz(0.0, -0.28, 0.36),
        Vec3::new(0.0, 1.10, 0.0),
    );
    b.build()
}

/// `MeshId::ShellCrater`: Terrain-hugging flat scorched blast crater (`radius = 1.0`).
#[inline(never)]
pub fn build_shell_crater() -> MeshData {
    const SIDES: usize = 16;
    let ring = |r: f32, y: f32, jitter: f32| -> [Vec3; SIDES] {
        core::array::from_fn(|i| {
            let a = (i as f32 / SIDES as f32) * TAU;
            let wob = 1.0 + jitter * ((a * 3.0).sin() * 0.6 + (a * 5.0 + 0.9).cos() * 0.4);
            let (s, c) = a.sin_cos();
            Vec3::new(c * r * wob, y, s * r * wob)
        })
    };
    let mut b = MeshBuilder::with_capacity(140, 240);
    let (r_in, r_rim, r_out) = (
        ring(0.42, 0.04, 0.10),
        ring(0.72, 0.15, 0.12),
        ring(1.00, -0.42, 0.10),
    );
    let ctr = Vec3::new(0.0, 0.01, 0.0);
    for i in 0..SIDES {
        let next = (i + 1) % SIDES;
        b.add_tri_flat(ctr, r_in[next], r_in[i], [0.22, 0.21, 0.20, 1.0]);
        b.add_quad_flat(
            r_in[next],
            r_rim[next],
            r_rim[i],
            r_in[i],
            [0.46, 0.44, 0.42, 1.0],
        );
        b.add_quad_flat(
            r_rim[next],
            r_out[next],
            r_out[i],
            r_rim[i],
            [0.84, 0.82, 0.80, 1.0],
        );
    }
    b.build()
}

/// `MeshId::TechConsole`: Sloped sci-fi indoor tactical terminal (`~1.6m x 1.35m x 0.9m`).
#[inline(never)]
pub fn build_tech_console() -> MeshData {
    const BOXES: [RotBoxSpec; 7] = [
        (
            [0.0, 0.42, 0.04],
            [1.56, 0.84, 0.82],
            [0.0, 0.0, 0.0],
            p::GM,
        ),
        (
            [0.0, 0.86, -0.22],
            [1.48, 0.12, 0.44],
            [0.0, 0.32, 0.0],
            p::A2,
        ),
        (
            [0.0, 0.92, -0.24],
            [1.12, 0.04, 0.18],
            [0.0, 0.32, 0.0],
            p::gn(35),
        ),
        (
            [0.0, 1.18, 0.12],
            [1.48, 0.56, 0.36],
            [0.0, -0.20, 0.0],
            p::CH,
        ),
        (
            [0.0, 1.18, -0.05],
            [1.26, 0.38, 0.06],
            [0.0, -0.20, 0.0],
            p::gn(20),
        ),
        (
            [-0.78, 0.68, 0.04],
            [0.10, 1.36, 0.86],
            [0.0, 0.0, 0.0],
            p::A1,
        ),
        (
            [0.78, 0.68, 0.04],
            [0.10, 1.36, 0.86],
            [0.0, 0.0, 0.0],
            p::A1,
        ),
    ];
    let mut b = MeshBuilder::with_capacity(220, 340);
    b.add_rot_boxes(&BOXES);
    b.build()
}
