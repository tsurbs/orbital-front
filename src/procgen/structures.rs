use crate::math::{PI, Quat, TAU, Vec3};
use crate::procgen::builder::{
    BoxSpec, CAP0, CAP1, CAPS, CylSpec, MeshBuilder, PrismYSpec, RotBoxSpec, SMOOTH, pal_id as p,
    palette,
};
use crate::types::MeshData;

const OCT_ROT: f32 = PI / 8.0;

/// `MeshId::CommandPostBase` (radius ~7m, base strictly at `y = 0.0`).
#[inline(never)]
pub fn build_command_post_base() -> MeshData {
    const PRISMS: [PrismYSpec; 4] = [
        ([0.0, 0.0], 0.0, 0.58, 7.1, 5.8, 8, OCT_ROT, CAPS, p::CD),
        ([0.0, 0.0], 0.58, 0.96, 5.1, 4.6, 8, OCT_ROT, CAP1, p::A2),
        ([0.0, 0.0], 0.96, 1.12, 2.95, 2.65, 12, 0.0, CAP1, p::CH),
        (
            [0.0, 0.0],
            1.08,
            1.22,
            2.25,
            2.05,
            16,
            0.0,
            CAP1 | SMOOTH,
            p::gn(25),
        ),
    ];
    let mut b = MeshBuilder::with_capacity(520, 960);
    b.add_prisms_y(&PRISMS);
    b.add_torus(
        Vec3::new(0.0, 0.98, 0.0),
        Vec3::Y,
        4.15,
        0.11,
        24,
        6,
        palette::glow_neutral(0.28),
    );

    for i in 0..4 {
        let angle = (i as f32) * (PI * 0.5) + (PI * 0.25);
        let dir = Vec3::new(angle.cos(), 0.0, angle.sin());
        let rot_y = Quat::from_rotation_y(-angle + PI * 0.5);
        let tilt = rot_y * Quat::from_rotation_x(-0.26);
        b.add_box_rot(
            dir * 5.25 + Vec3::new(0.0, 0.85, 0.0),
            Vec3::new(1.55, 1.35, 1.85),
            rot_y,
            palette::CHARCOAL,
        );
        for &(r, y, sz, col) in &[
            (
                4.55f32,
                2.75f32,
                [0.95f32, 3.25, 0.85],
                palette::ARMOR_PRIMARY,
            ),
            (4.12, 2.85, [0.36, 2.65, 0.22], palette::glow_neutral(0.25)),
            (3.92, 4.35, [1.08, 0.42, 1.05], palette::TITANIUM),
        ] {
            b.add_box_rot(
                dir * r + Vec3::new(0.0, y, 0.0),
                Vec3::from_array(sz),
                tilt,
                col,
            );
        }
    }
    b.build()
}

/// `MeshId::CommandPostBeacon` (height = 180m, base strictly at `y = 0.0`).
#[inline(never)]
pub fn build_command_post_beacon() -> MeshData {
    const CYLS: [CylSpec; 3] = [
        (
            [0.0, 0.0, 0.0],
            [0.0, 162.0, 0.0],
            0.52,
            0.36,
            10,
            SMOOTH,
            p::gn(85),
        ),
        (
            [0.0, 162.0, 0.0],
            [0.0, 180.0, 0.0],
            0.36,
            0.08,
            10,
            CAP1 | SMOOTH,
            p::gn(82),
        ),
        (
            [0.0, 0.0, 0.0],
            [0.0, 176.0, 0.0],
            0.22,
            0.12,
            8,
            SMOOTH,
            p::gn(74),
        ),
    ];
    const RINGS: [(f32, f32, f32); 5] = [
        (10.0, 2.8, 0.14),
        (28.0, 3.5, 0.16),
        (64.0, 3.1, 0.15),
        (110.0, 2.6, 0.14),
        (152.0, 2.1, 0.13),
    ];
    let mut b = MeshBuilder::with_capacity(420, 820);
    b.add_cylinders(&CYLS);
    for &(y, major_r, minor_r) in &RINGS {
        b.add_torus(
            Vec3::new(0.0, y, 0.0),
            Vec3::Y,
            major_r,
            minor_r,
            16,
            6,
            palette::glow_neutral(0.78),
        );
    }
    b.build()
}

/// `MeshId::Bunker` (`~16m x 12m x 5.5m`, base at `y = 0.0`, embedded `-1.5m` skirt).
#[inline(never)]
pub fn build_bunker() -> MeshData {
    const CENTER_BOXES: [BoxSpec; 10] = [
        ([0.0, -0.625, 0.0], [16.6, 1.75, 12.6], p::CD),
        ([0.0, 4.35, 0.0], [14.8, 0.62, 10.8], p::A2),
        ([0.0, 4.72, 0.8], [4.2, 0.24, 3.2], p::CH),
        ([0.0, 2.55, -5.32], [9.6, 1.05, 0.65], p::CH),
        ([0.0, 2.55, -5.42], [8.6, 0.62, 0.55], p::DR),
        ([0.0, 2.55, -5.46], [1.15, 1.15, 0.68], p::A2),
        ([0.0, 1.92, -5.52], [7.8, 0.16, 0.18], p::gn(35)),
        ([0.0, 1.65, 5.55], [3.8, 3.1, 0.75], p::CH),
        ([0.0, 1.55, 5.75], [2.7, 2.6, 0.55], p::DR),
        ([0.0, 3.25, 5.75], [3.1, 0.22, 0.22], p::gn(35)),
    ];
    const PY: f32 = 4.65 + 0.85 * 0.5;
    const MIRROR_BOXES: [RotBoxSpec; 10] = [
        (
            [7.25, 2.0, -5.25],
            [1.8, 4.1, 1.8],
            [-0.15, 0.12, 0.12],
            p::CM,
        ),
        (
            [7.25, 2.0, 5.25],
            [1.8, 4.1, 1.8],
            [0.15, -0.12, 0.12],
            p::CM,
        ),
        ([4.2, PY, -5.05], [5.6, 0.85, 0.65], [0.0, 0.0, 0.0], p::A1),
        ([4.2, PY, 5.05], [5.6, 0.85, 0.65], [0.0, 0.0, 0.0], p::A1),
        ([7.05, PY, 0.0], [0.65, 0.85, 9.6], [0.0, 0.0, 0.0], p::A1),
        (
            [7.05, 5.20, -5.05],
            [1.15, 0.60, 1.15],
            [0.0, 0.0, 0.0],
            p::TI,
        ),
        (
            [7.30, 4.36, -5.20],
            [0.55, 0.22, 0.55],
            [0.0, 0.0, 0.0],
            p::gn(35),
        ),
        (
            [7.05, 5.20, 5.05],
            [1.15, 0.60, 1.15],
            [0.0, 0.0, 0.0],
            p::TI,
        ),
        (
            [7.30, 4.36, 5.20],
            [0.55, 0.22, 0.55],
            [0.0, 0.0, 0.0],
            p::gn(35),
        ),
        ([7.35, 2.55, 0.0], [0.60, 0.72, 5.2], [0.0, 0.0, 0.0], p::DR),
    ];
    let mut b = MeshBuilder::with_capacity(620, 1100);
    let f = [
        Vec3::new(-8.0, 0.0, -6.0),
        Vec3::new(8.0, 0.0, -6.0),
        Vec3::new(6.9, 4.15, -4.9),
        Vec3::new(-6.9, 4.15, -4.9),
    ];
    let bk = [
        Vec3::new(-8.0, 0.0, 6.0),
        Vec3::new(8.0, 0.0, 6.0),
        Vec3::new(6.9, 4.15, 4.9),
        Vec3::new(-6.9, 4.15, 4.9),
    ];
    b.add_quad_frustum(f, bk, true, true, palette::ARMOR_PRIMARY);
    b.add_boxes(&CENTER_BOXES);
    let (sv, si) = b.mark();
    b.add_rot_boxes(&MIRROR_BOXES);
    b.mirror_range_x(sv, si);
    b.build()
}

/// `MeshId::Tower` (`~8m x 8m x 26m`, base at `y = 0.0` with `-1.5m` foundation skirt).
#[inline(never)]
pub fn build_tower() -> MeshData {
    const PRISMS: [PrismYSpec; 8] = [
        ([0.0, 0.0], -1.5, 1.2, 4.6, 4.1, 8, OCT_ROT, CAPS, p::CD),
        ([0.0, 0.0], 1.0, 15.2, 1.45, 1.25, 8, OCT_ROT, CAP1, p::CH),
        ([0.0, 0.0], 5.15, 5.85, 3.35, 3.35, 8, OCT_ROT, CAPS, p::GM),
        (
            [0.0, 0.0],
            10.25,
            10.95,
            2.75,
            2.75,
            8,
            OCT_ROT,
            CAPS,
            p::GM,
        ),
        ([0.0, 0.0], 14.5, 16.1, 2.5, 4.2, 8, OCT_ROT, CAPS, p::A2),
        ([0.0, 0.0], 16.1, 17.6, 3.95, 3.95, 8, OCT_ROT, 0, p::GL),
        ([0.0, 0.0], 17.6, 18.7, 4.35, 3.65, 8, OCT_ROT, CAPS, p::A1),
        ([0.0, 0.0], 18.7, 20.2, 2.35, 1.65, 8, OCT_ROT, CAP1, p::CH),
    ];
    const ANTENNA_BARS: [BoxSpec; 2] = [
        ([0.0, 22.6, 0.0], [3.2, 0.22, 0.22], p::A2),
        ([0.0, 23.8, 0.0], [0.22, 0.22, 2.4], p::A2),
    ];
    let mut b = MeshBuilder::with_capacity(680, 1240);
    b.add_prisms_y(&PRISMS);

    for i in 0..4 {
        let a = (i as f32) * (PI * 0.5) + (PI * 0.25);
        let dir = Vec3::new(a.cos(), 0.0, a.sin());
        b.add_cylinder_between(
            dir * 3.85 + Vec3::new(0.0, 0.8, 0.0),
            dir * 2.25 + Vec3::new(0.0, 14.8, 0.0),
            0.52,
            0.38,
            6,
            true,
            true,
            false,
            palette::ARMOR_PRIMARY,
        );
        b.add_cylinder_between(
            dir * 3.55 + Vec3::new(0.0, 2.5, 0.0),
            dir * 2.38 + Vec3::new(0.0, 13.8, 0.0),
            0.10,
            0.09,
            6,
            false,
            false,
            false,
            palette::glow_neutral(0.40),
        );
    }
    for i in 0..8 {
        let a = (i as f32) * (TAU / 8.0) + OCT_ROT;
        let dir = Vec3::new(a.cos(), 0.0, a.sin());
        b.add_cylinder_between(
            dir * 4.02 + Vec3::new(0.0, 16.0, 0.0),
            dir * 4.02 + Vec3::new(0.0, 17.7, 0.0),
            0.22,
            0.22,
            6,
            false,
            false,
            false,
            palette::TITANIUM,
        );
    }
    b.add_torus(
        Vec3::new(0.0, 15.95, 0.0),
        Vec3::Y,
        4.12,
        0.10,
        16,
        6,
        palette::glow_neutral(0.35),
    );
    b.add_cylinders(&[(
        [0.0, 20.0, 0.0],
        [0.0, 25.3, 0.0],
        0.38,
        0.14,
        8,
        CAP1 | SMOOTH,
        p::TI,
    )]);
    b.add_boxes(&ANTENNA_BARS);
    b.add_uv_sphere(Vec3::new(0.0, 25.55, 0.0), 0.45, 12, 8, false, |_| {
        palette::glow_neutral(0.25)
    });
    b.build()
}

/// `MeshId::LandingPad` (`~44m` diameter, flat top deck strictly at `y = 0.80m`).
#[inline(never)]
pub fn build_landing_pad() -> MeshData {
    const PRISMS: [PrismYSpec; 3] = [
        ([0.0, 0.0], -1.5, 0.0, 23.2, 22.0, 8, OCT_ROT, CAP0, p::CD),
        ([0.0, 0.0], 0.0, 0.80, 22.0, 19.2, 8, OCT_ROT, CAP1, p::CM),
        ([0.0, 0.0], 0.79, 0.82, 16.8, 16.8, 8, OCT_ROT, CAP1, p::CH),
    ];
    const MIRROR_MARKINGS: [RotBoxSpec; 7] = [
        ([4.2, 0.835, 0.0], [1.15, 0.05, 8.6], [0.0, 0.0, 0.0], p::TI),
        (
            [11.6, 0.85, -12.5],
            [0.55, 0.08, 3.6],
            [0.0, 0.0, 0.0],
            p::gn(30),
        ),
        (
            [11.6, 0.85, -6.25],
            [0.55, 0.08, 3.6],
            [0.0, 0.0, 0.0],
            p::gn(30),
        ),
        (
            [11.6, 0.85, 0.0],
            [0.55, 0.08, 3.6],
            [0.0, 0.0, 0.0],
            p::gn(30),
        ),
        (
            [11.6, 0.85, 6.25],
            [0.55, 0.08, 3.6],
            [0.0, 0.0, 0.0],
            p::gn(30),
        ),
        (
            [11.6, 0.85, 12.5],
            [0.55, 0.08, 3.6],
            [0.0, 0.0, 0.0],
            p::gn(30),
        ),
        (
            [1.85, 0.85, -13.2],
            [4.4, 0.08, 0.65],
            [0.62, 0.0, 0.0],
            p::gn(28),
        ),
    ];
    let mut b = MeshBuilder::with_capacity(680, 1240);
    b.add_prisms_y(&PRISMS);
    b.add_torus(
        Vec3::new(0.0, 0.82, 0.0),
        Vec3::Y,
        9.4,
        0.22,
        32,
        6,
        palette::CONCRETE_LIGHT,
    );
    b.add_boxes(&[([0.0, 0.835, 0.0], [7.4, 0.05, 1.15], p::TI)]);
    let (sv, si) = b.mark();
    b.add_rot_boxes(&MIRROR_MARKINGS);
    b.mirror_range_x(sv, si);

    for i in 0..8 {
        let a = (i as f32) * (TAU / 8.0) + OCT_ROT;
        let dir = Vec3::new(a.cos(), 0.0, a.sin());
        let rot_y = Quat::from_rotation_y(-a + PI * 0.5);
        b.add_box_rot(
            dir * 18.2 + Vec3::new(0.0, 1.45, 0.0),
            Vec3::new(2.2, 1.35, 1.4),
            rot_y,
            palette::ARMOR_SECONDARY,
        );
        b.add_box_rot(
            dir * 18.0 + Vec3::new(0.0, 2.28, 0.0),
            Vec3::new(1.3, 0.35, 0.75),
            rot_y,
            palette::glow_amber(0.30),
        );
    }
    b.build()
}
