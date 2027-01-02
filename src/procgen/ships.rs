use crate::math::{PI, Vec2, Vec3};
use crate::procgen::builder::{
    BoxSpec, CAP0, CAP1, CAPS, CAPS_SMOOTH, CylSpec, MeshBuilder, PrismYSpec, RotBoxSpec, SMOOTH,
    TaperedBoxSpec, pal_id as p, palette,
};
use crate::types::MeshData;

/// `MeshId::VanguardFighter` (`~13m` long along `-Z`, `~11m` wingspan along `X`).
#[inline(never)]
pub fn build_vanguard_fighter() -> MeshData {
    const HULL_RINGS: [[f32; 7]; 7] = [
        [0.0, -0.08, -6.80, 0.14, 0.12, 0.05, 0.05],
        [0.0, -0.05, -5.60, 0.42, 0.32, 0.14, 0.10],
        [0.0, 0.00, -3.20, 0.82, 0.56, 0.26, 0.18],
        [0.0, 0.06, -1.20, 1.18, 0.74, 0.34, 0.24],
        [0.0, 0.08, 1.80, 1.38, 0.84, 0.36, 0.24],
        [0.0, 0.05, 4.40, 1.24, 0.76, 0.32, 0.22],
        [0.0, 0.04, 5.25, 0.96, 0.62, 0.25, 0.18],
    ];
    const CANOPY_RINGS: [[f32; 7]; 4] = [
        [0.0, 0.64, -1.65, 0.42, 0.16, 0.14, 0.06],
        [0.0, 0.98, -0.55, 0.66, 0.42, 0.22, 0.16],
        [0.0, 1.06, 0.70, 0.68, 0.44, 0.22, 0.16],
        [0.0, 0.86, 1.75, 0.46, 0.24, 0.14, 0.08],
    ];
    const SPINE: [TaperedBoxSpec; 2] = [
        (
            [0.0, 0.50, -5.0],
            [0.28, 0.14],
            [0.0, 0.88, 4.7],
            [0.56, 0.28],
            p::TI,
        ),
        (
            [0.0, -0.58, -3.4],
            [0.70, 0.24],
            [0.0, -0.78, 3.8],
            [1.10, 0.34],
            p::CH,
        ),
    ];
    const CANOPY_FRAMES: [RotBoxSpec; 3] = [
        (
            [0.0, 1.18, -0.55],
            [1.22, 0.09, 0.14],
            [0.0, -0.22, 0.0],
            p::TI,
        ),
        (
            [0.0, 1.38, 0.65],
            [1.18, 0.09, 0.14],
            [0.0, 0.0, 0.0],
            p::TI,
        ),
        (
            [0.0, 1.24, 2.08],
            [0.22, 0.14, 0.18],
            [0.0, 0.0, 0.0],
            p::gc(35),
        ),
    ];
    const NOSE: [CylSpec; 1] = [(
        [0.0, -0.08, -7.05],
        [0.0, -0.08, -6.68],
        0.04,
        0.14,
        8,
        CAP0 | SMOOTH,
        p::gc(35),
    )];
    const ENGINES: [CylSpec; 7] = [
        (
            [1.38, 0.14, 1.55],
            [1.38, 0.14, 5.45],
            0.58,
            0.52,
            12,
            CAPS_SMOOTH,
            p::A2,
        ),
        (
            [1.38, 0.14, 1.35],
            [1.38, 0.14, 1.65],
            0.48,
            0.58,
            12,
            CAP0 | SMOOTH,
            p::CH,
        ),
        (
            [1.38, 0.14, 5.35],
            [1.38, 0.14, 5.78],
            0.52,
            0.44,
            12,
            CAP1 | SMOOTH,
            p::CH,
        ),
        (
            [1.38, 0.14, 5.55],
            [1.38, 0.14, 6.25],
            0.37,
            0.16,
            12,
            CAP1 | SMOOTH,
            p::gc(20),
        ),
        (
            [1.38, 0.14, 5.72],
            [1.38, 0.14, 6.32],
            0.21,
            0.08,
            10,
            CAP1 | SMOOTH,
            p::gn(12),
        ),
        (
            [0.92, -0.44, 3.25],
            [0.92, -0.44, 5.45],
            0.34,
            0.29,
            10,
            CAPS_SMOOTH,
            p::GM,
        ),
        (
            [0.92, -0.44, 5.35],
            [0.92, -0.44, 5.95],
            0.22,
            0.10,
            10,
            CAP1 | SMOOTH,
            p::gc(22),
        ),
    ];
    let mut b = MeshBuilder::with_capacity(960, 1680);
    b.add_bevel_loft(&HULL_RINGS, true, true, palette::ARMOR_PRIMARY);
    b.add_cylinders(&NOSE);
    b.add_tapered_boxes(&SPINE);
    b.add_bevel_loft(&CANOPY_RINGS, true, true, palette::CANOPY_GLASS);
    b.add_rot_boxes(&CANOPY_FRAMES);
    b.add_uv_sphere(Vec3::new(0.0, 0.96, 2.35), 0.38, 12, 7, true, |_| {
        palette::TITANIUM
    });

    let (sv, si) = b.mark();
    for &sign_y in &[1.0f32, -1.0] {
        let (ry, my, ty) = (sign_y * 0.24, sign_y * 0.86, sign_y * 1.48);
        let root = [
            Vec3::new(1.08, ry - 0.15, 0.35),
            Vec3::new(1.08, ry + 0.15, 0.35),
            Vec3::new(1.08, ry + 0.12, 4.10),
            Vec3::new(1.08, ry - 0.12, 4.10),
        ];
        let mid = [
            Vec3::new(3.25, my - 0.11, 1.15),
            Vec3::new(3.25, my + 0.11, 1.15),
            Vec3::new(3.25, my + 0.09, 3.95),
            Vec3::new(3.25, my - 0.09, 3.95),
        ];
        let tip = [
            Vec3::new(5.38, ty - 0.07, 1.95),
            Vec3::new(5.38, ty + 0.07, 1.95),
            Vec3::new(5.38, ty + 0.06, 3.85),
            Vec3::new(5.38, ty - 0.06, 3.85),
        ];
        for &(a, c) in &[(root, mid), (mid, tip)] {
            b.add_quad_flat(a[1], a[2], c[2], c[1], palette::ARMOR_PRIMARY);
            b.add_quad_flat(a[0], c[0], c[3], a[3], palette::ARMOR_SECONDARY);
            b.add_quad_flat(a[0], a[1], c[1], c[0], palette::TITANIUM);
            b.add_quad_flat(a[2], a[3], c[3], c[2], palette::CHARCOAL);
        }
        b.add_quad_flat(tip[0], tip[1], tip[2], tip[3], palette::CHARCOAL);
        b.add_boxes(&[
            ([1.55, ry + sign_y * 0.08, 2.35], [0.85, 0.34, 2.85], p::CH),
            ([5.42, ty, 2.65], [0.32, 0.32, 2.15], p::GM),
        ]);
        b.add_cylinders(&[
            (
                [5.46, ty, -2.05],
                [5.46, ty, 1.85],
                0.075,
                0.125,
                8,
                CAP0 | SMOOTH,
                p::GM,
            ),
            (
                [5.46, ty, -2.28],
                [5.46, ty, -1.92],
                0.095,
                0.095,
                8,
                CAPS_SMOOTH,
                p::gc(35),
            ),
        ]);
    }
    b.add_cylinders(&ENGINES);
    b.mirror_range_x(sv, si);
    b.build()
}

/// `MeshId::DominionFighter` (`~11m` long along `-Z`, `~9.5m` wingspan).
#[inline(never)]
pub fn build_dominion_fighter() -> MeshData {
    const POD_RINGS: [[f32; 7]; 5] = [
        [0.0, 0.0, -2.85, 0.65, 0.62, 0.25, 0.25],
        [0.0, 0.05, -1.65, 1.28, 1.15, 0.48, 0.45],
        [0.0, 0.05, 0.65, 1.42, 1.28, 0.52, 0.48],
        [0.0, 0.0, 2.35, 1.22, 1.08, 0.44, 0.40],
        [0.0, 0.0, 3.25, 0.85, 0.72, 0.30, 0.26],
    ];
    const CENTER_BOXES: [BoxSpec; 4] = [
        ([0.0, 0.14, -2.72], [1.22, 0.72, 0.38], p::CH),
        ([0.0, 0.14, -2.84], [0.96, 0.44, 0.24], p::gr(35)),
        ([0.0, 0.14, -2.94], [0.11, 0.54, 0.12], p::CH),
        ([0.0, 0.14, -2.94], [1.06, 0.09, 0.12], p::CH),
    ];
    const CREST: [TaperedBoxSpec; 1] = [(
        [0.0, 1.28, -1.2],
        [0.55, 0.30],
        [0.0, 1.18, 2.5],
        [0.75, 0.38],
        p::CH,
    )];
    const PYLON: [TaperedBoxSpec; 1] = [(
        [2.68, 0.0, -0.75],
        [2.95, 0.54],
        [2.68, 0.0, 1.35],
        [2.95, 0.66],
        p::A2,
    )];
    const MIRROR_BOXES: [RotBoxSpec; 9] = [
        (
            [2.68, 0.34, 0.30],
            [2.45, 0.10, 0.24],
            [0.0, 0.0, 0.0],
            p::gr(35),
        ),
        (
            [4.42, 0.0, 0.05],
            [0.36, 1.75, 6.20],
            [0.0, 0.0, 0.0],
            p::CH,
        ),
        (
            [4.62, 0.0, 0.05],
            [0.18, 0.56, 6.45],
            [0.0, 0.0, 0.0],
            p::A1,
        ),
        (
            [4.06, 1.56, -0.35],
            [0.24, 1.95, 7.60],
            [0.0, 0.0, 0.42],
            p::CH,
        ),
        (
            [3.85, 2.12, -1.65],
            [0.34, 0.42, 8.20],
            [0.0, 0.0, 0.42],
            p::A1,
        ),
        (
            [4.10, 1.55, 3.65],
            [0.32, 1.85, 2.40],
            [0.0, 0.0, 0.42],
            p::A2,
        ),
        (
            [4.06, -1.56, -0.35],
            [0.24, 1.95, 7.60],
            [0.0, 0.0, -0.42],
            p::CH,
        ),
        (
            [3.85, -2.12, -1.65],
            [0.34, 0.42, 8.20],
            [0.0, 0.0, -0.42],
            p::A1,
        ),
        (
            [4.10, -1.55, 3.65],
            [0.32, 1.85, 2.40],
            [0.0, 0.0, -0.42],
            p::A2,
        ),
    ];
    const MIRROR_CYLS: [CylSpec; 8] = [
        (
            [0.56, -1.08, -4.35],
            [0.56, -0.96, -0.80],
            0.10,
            0.16,
            8,
            CAPS,
            p::GM,
        ),
        (
            [0.56, -1.08, -4.58],
            [0.56, -1.08, -4.28],
            0.11,
            0.11,
            8,
            CAP0 | SMOOTH,
            p::gr(30),
        ),
        (
            [3.72, 2.24, -5.85],
            [3.72, 2.24, -3.50],
            0.08,
            0.15,
            6,
            CAP0,
            p::GM,
        ),
        (
            [3.72, 2.24, -5.98],
            [3.72, 2.24, -5.72],
            0.09,
            0.09,
            6,
            CAP0 | SMOOTH,
            p::gr(28),
        ),
        (
            [3.72, -2.24, -5.85],
            [3.72, -2.24, -3.50],
            0.08,
            0.15,
            6,
            CAP0,
            p::GM,
        ),
        (
            [3.72, -2.24, -5.98],
            [3.72, -2.24, -5.72],
            0.09,
            0.09,
            6,
            CAP0 | SMOOTH,
            p::gr(28),
        ),
        (
            [0.68, 0.0, 2.45],
            [0.68, 0.0, 4.45],
            0.56,
            0.46,
            8,
            CAPS,
            p::CH,
        ),
        (
            [0.68, 0.0, 4.30],
            [0.68, 0.0, 5.15],
            0.38,
            0.16,
            10,
            CAP1 | SMOOTH,
            p::gr(20),
        ),
    ];
    let mut b = MeshBuilder::with_capacity(880, 1520);
    b.add_bevel_loft(&POD_RINGS, true, true, palette::ARMOR_PRIMARY);
    b.add_boxes(&CENTER_BOXES);
    b.add_tapered_boxes(&CREST);
    let (sv, si) = b.mark();
    b.add_tapered_boxes(&PYLON);
    b.add_rot_boxes(&MIRROR_BOXES);
    b.add_cylinders(&MIRROR_CYLS);
    b.mirror_range_x(sv, si);
    b.build()
}

/// `MeshId::CapitalCruiserHull` (`~420m` long along `-Z`, `~170m` wide, `~90m` tall) with open hangar.
#[inline(never)]
pub fn build_capital_cruiser_hull() -> MeshData {
    const BOW_UPPER: [[f32; 7]; 3] = [
        [0.0, 6.0, -210.0, 10.0, 5.0, 3.0, 2.0],
        [0.0, 9.5, -140.0, 32.0, 8.5, 8.0, 3.0],
        [0.0, 13.0, -22.0, 58.0, 10.0, 12.0, 4.0],
    ];
    const BOW_LOWER: [[f32; 7]; 3] = [
        [0.0, -4.5, -206.0, 9.0, 4.5, 3.0, 2.0],
        [0.0, -9.5, -135.0, 28.0, 8.5, 7.0, 3.0],
        [0.0, -16.0, -22.0, 52.0, 10.0, 10.0, 4.0],
    ];
    const BOW_TRENCH: [[f32; 7]; 3] = [
        [0.0, 0.5, -202.0, 8.5, 4.5, 2.0, 1.0],
        [0.0, 0.0, -130.0, 25.0, 6.0, 4.0, 1.5],
        [0.0, -0.25, -22.0, 46.0, 6.25, 6.0, 2.0],
    ];
    const MID_ROOF: [[f32; 7]; 2] = [
        [0.0, 16.0, -22.0, 58.0, 8.0, 10.0, 3.0],
        [0.0, 16.5, 66.0, 74.0, 8.5, 12.0, 3.0],
    ];
    const MID_FLOOR: [[f32; 7]; 2] = [
        [0.0, -22.0, -22.0, 52.0, 6.0, 8.0, 2.0],
        [0.0, -22.0, 66.0, 66.0, 6.0, 10.0, 2.0],
    ];
    const STERN_UPPER: [[f32; 7]; 3] = [
        [0.0, 14.0, 66.0, 74.0, 11.0, 12.0, 4.0],
        [0.0, 15.0, 154.0, 85.0, 12.0, 14.0, 4.0],
        [0.0, 12.0, 196.0, 70.0, 11.0, 10.0, 4.0],
    ];
    const STERN_LOWER: [[f32; 7]; 3] = [
        [0.0, -16.0, 66.0, 66.0, 12.0, 10.0, 4.0],
        [0.0, -15.0, 154.0, 76.0, 13.0, 12.0, 4.0],
        [0.0, -12.0, 196.0, 64.0, 11.0, 10.0, 4.0],
    ];
    const STERN_TRENCH: [[f32; 7]; 3] = [
        [0.0, 1.75, 66.0, 64.0, 7.25, 8.0, 2.0],
        [0.0, 1.75, 154.0, 74.0, 7.25, 8.0, 2.0],
        [0.0, 1.75, 196.0, 62.0, 7.25, 8.0, 2.0],
    ];
    const SUPERSTRUCTURE: [TaperedBoxSpec; 5] = [
        (
            [0.0, 13.0, -196.0],
            [6.0, 4.0],
            [0.0, 24.5, -22.0],
            [22.0, 8.0],
            p::TI,
        ),
        (
            [0.0, 27.5, 16.0],
            [48.0, 11.0],
            [0.0, 28.0, 166.0],
            [82.0, 12.0],
            p::A2,
        ),
        (
            [0.0, 37.5, 62.0],
            [34.0, 9.0],
            [0.0, 38.0, 160.0],
            [56.0, 10.0],
            p::A1,
        ),
        (
            [0.0, 46.0, 112.0],
            [20.0, 11.0],
            [0.0, 46.0, 148.0],
            [26.0, 11.0],
            p::GM,
        ),
        (
            [0.0, 53.5, 104.0],
            [54.0, 8.5],
            [0.0, 54.0, 142.0],
            [60.0, 9.5],
            p::A1,
        ),
    ];
    const CENTER_BOXES: [BoxSpec; 12] = [
        ([0.0, -15.8, 22.0], [92.0, 0.4, 80.0], p::CH),
        ([0.0, -15.45, 4.0], [14.0, 0.30, 1.8], p::gn(25)),
        ([0.0, -15.45, 22.0], [14.0, 0.30, 1.8], p::gn(25)),
        ([0.0, -15.45, 40.0], [14.0, 0.30, 1.8], p::gn(25)),
        ([-25.5, -10.75, -22.5], [41.0, 10.5, 1.0], p::A2),
        ([25.5, -10.75, -22.5], [41.0, 10.5, 1.0], p::A2),
        ([0.0, -7.0, -22.5], [10.0, 3.0, 1.0], p::GM),
        ([-31.5, -10.75, 66.5], [53.0, 10.5, 1.0], p::A2),
        ([31.5, -10.75, 66.5], [53.0, 10.5, 1.0], p::A2),
        ([0.0, -7.0, 66.5], [10.0, 3.0, 1.0], p::GM),
        ([0.0, 53.5, 103.5], [42.0, 2.4, 1.5], p::gn(25)),
        ([0.0, 60.0, 128.0], [4.0, 4.0, 18.0], p::CH),
    ];
    const MIRROR_BOXES: [RotBoxSpec; 10] = [
        (
            [22.0, -15.45, 22.0],
            [2.2, 0.35, 72.0],
            [0.0, 0.0, 0.0],
            p::gn(25),
        ),
        (
            [43.5, -15.45, 22.0],
            [1.8, 0.35, 64.0],
            [0.0, 0.0, 0.0],
            p::gn(22),
        ),
        (
            [22.0, 7.65, 22.0],
            [2.0, 0.50, 68.0],
            [0.0, 0.0, 0.0],
            p::gn(28),
        ),
        (
            [47.0, -4.0, -18.5],
            [8.0, 24.0, 7.0],
            [0.0, 0.0, 0.0],
            p::GM,
        ),
        (
            [56.0, -4.0, 62.5],
            [10.0, 24.0, 7.0],
            [0.0, 0.0, 0.0],
            p::GM,
        ),
        (
            [47.2, -4.0, -14.8],
            [1.6, 22.0, 1.6],
            [0.0, 0.0, 0.0],
            p::gn(24),
        ),
        (
            [56.2, -4.0, 58.8],
            [1.6, 22.0, 1.6],
            [0.0, 0.0, 0.0],
            p::gn(24),
        ),
        ([16.0, 59.8, 124.0], [6.0, 4.4, 8.0], [0.0, 0.0, 0.0], p::TI),
        (
            [26.5, 0.0, -112.0],
            [1.8, 2.2, 130.0],
            [-0.24, 0.0, 0.0],
            p::gn(35),
        ),
        (
            [75.5, 0.5, 128.0],
            [2.0, 2.6, 82.0],
            [0.0, 0.0, 0.0],
            p::gn(35),
        ),
    ];
    let mut b = MeshBuilder::with_capacity(2200, 3800);
    b.add_bevel_loft(&BOW_UPPER, true, true, palette::ARMOR_PRIMARY);
    b.add_bevel_loft(&BOW_LOWER, true, false, palette::ARMOR_SECONDARY);
    b.add_bevel_loft(&BOW_TRENCH, false, true, palette::CHARCOAL);
    b.add_bevel_loft(&MID_ROOF, true, true, palette::ARMOR_PRIMARY);
    b.add_bevel_loft(&MID_FLOOR, true, true, palette::ARMOR_SECONDARY);
    b.add_bevel_loft(&STERN_UPPER, true, true, palette::ARMOR_PRIMARY);
    b.add_bevel_loft(&STERN_LOWER, false, true, palette::ARMOR_SECONDARY);
    b.add_bevel_loft(&STERN_TRENCH, true, true, palette::CHARCOAL);
    b.add_tapered_boxes(&SUPERSTRUCTURE);
    b.add_boxes(&CENTER_BOXES);
    b.add_torus(
        Vec3::new(0.0, -15.45, 22.0),
        Vec3::Y,
        11.5,
        0.45,
        24,
        6,
        palette::glow_neutral(0.24),
    );
    add_cruiser_engine_bell(&mut b, Vec3::new(0.0, 0.0, 194.0), 13.5, 16.0, 15);

    let (sv, si) = b.mark();
    b.add_rot_boxes(&MIRROR_BOXES);
    for &(origin, r, len, alpha) in &[
        ([30.0f32, 0.0, 194.0], 12.2f32, 15.5f32, 15u8),
        ([53.0, 6.0, 192.0], 9.2, 14.0, 15),
        ([18.0, -14.5, 194.0], 4.8, 10.0, 22),
        ([44.0, -12.5, 193.0], 4.4, 9.5, 22),
    ] {
        add_cruiser_engine_bell(&mut b, Vec3::from_array(origin), r, len, alpha);
    }
    for &(tx, ty, tz) in &[
        (36.0f32, 20.5f32, -55.0f32),
        (56.0, 23.0, 22.0),
        (66.0, 24.5, 102.0),
    ] {
        b.add_prism_y(
            Vec2::new(tx, tz),
            ty - 2.0,
            ty + 3.8,
            5.8,
            4.5,
            8,
            0.0,
            false,
            true,
            false,
            palette::GUNMETAL,
        );
        for &dx in &[1.4f32, -1.4] {
            b.add_cylinder_between(
                Vec3::new(tx + dx, ty + 1.5, tz - 11.0),
                Vec3::new(tx + dx, ty + 1.5, tz - 2.0),
                0.85,
                1.15,
                6,
                true,
                false,
                false,
                palette::CHARCOAL,
            );
        }
    }
    b.mirror_range_x(sv, si);
    b.build()
}

#[inline(never)]
fn add_cruiser_engine_bell(b: &mut MeshBuilder, o: Vec3, r: f32, len: f32, alpha: u8) {
    let specs: [CylSpec; 3] = [
        (
            o.to_array(),
            [o.x, o.y, o.z + len * 0.72],
            r * 0.88,
            r,
            14,
            CAPS_SMOOTH,
            p::CH,
        ),
        (
            [o.x, o.y, o.z + len * 0.62],
            [o.x, o.y, o.z + len * 0.78],
            r * 1.02,
            r * 0.94,
            14,
            CAP1 | SMOOTH,
            p::GM,
        ),
        (
            [o.x, o.y, o.z + len * 0.58],
            [o.x, o.y, o.z + len],
            r * 0.74,
            r * 0.42,
            14,
            CAP1 | SMOOTH,
            p::gn(alpha),
        ),
    ];
    b.add_cylinders(&specs);
}

/// `MeshId::CapitalSubsystem` (`~24m` scale, centered around origin `[-12..+12]`).
#[inline(never)]
pub fn build_capital_subsystem() -> MeshData {
    const PRISMS: [PrismYSpec; 2] = [
        ([0.0, 0.0], -9.5, -5.5, 11.2, 9.4, 8, PI / 8.0, CAPS, p::CH),
        ([0.0, 0.0], 9.2, 12.2, 2.6, 0.9, 8, 0.0, CAPS, p::TI),
    ];
    let mut b = MeshBuilder::with_capacity(680, 1280);
    b.add_prisms_y(&PRISMS[..1]);
    b.add_icosphere(
        Vec3::new(0.0, 0.5, 0.0),
        6.2,
        1,
        false,
        |_| 1.0,
        |_, _| palette::glow_neutral(0.20),
    );
    b.add_torus(
        Vec3::new(0.0, 0.5, 0.0),
        Vec3::new(0.35, 0.94, 0.0).normalize(),
        10.2,
        0.95,
        24,
        8,
        palette::glow_neutral(0.20),
    );
    b.add_torus(
        Vec3::new(0.0, 0.5, 0.0),
        Vec3::new(-0.35, 0.94, 0.0).normalize(),
        10.2,
        0.95,
        24,
        8,
        palette::glow_neutral(0.24),
    );
    for i in 0..4 {
        let a = (i as f32) * (PI * 0.5);
        let dir = Vec3::new(a.cos(), 0.0, a.sin());
        b.add_cylinder_between(
            dir * 9.8 + Vec3::new(0.0, -6.2, 0.0),
            dir * 8.4 + Vec3::new(0.0, 4.5, 0.0),
            1.15,
            0.95,
            6,
            true,
            true,
            false,
            palette::ARMOR_PRIMARY,
        );
        b.add_cylinder_between(
            dir * 8.4 + Vec3::new(0.0, 4.5, 0.0),
            Vec3::new(0.0, 10.6, 0.0),
            0.95,
            0.75,
            6,
            false,
            true,
            false,
            palette::ARMOR_SECONDARY,
        );
    }
    b.add_prisms_y(&PRISMS[1..]);
    b.build()
}

/// `MeshId::HoverTank` (`~10m` long along `-Z`, `~6.5m` wide).
#[inline(never)]
pub fn build_hover_tank() -> MeshData {
    const HULL_RINGS: [[f32; 7]; 4] = [
        [0.0, 1.05, -4.55, 1.45, 0.42, 0.35, 0.16],
        [0.0, 1.25, -2.20, 2.25, 0.65, 0.55, 0.24],
        [0.0, 1.38, 1.60, 2.45, 0.72, 0.58, 0.24],
        [0.0, 1.32, 4.70, 2.05, 0.64, 0.48, 0.22],
    ];
    const CENTER_TAPERED: [TaperedBoxSpec; 1] = [(
        [0.0, 2.05, 1.95],
        [2.85, 0.58],
        [0.0, 1.90, 4.55],
        [2.55, 0.46],
        p::CH,
    )];
    const MIRROR_TAPERED: [TaperedBoxSpec; 2] = [
        (
            [1.42, 0.85, -5.20],
            [0.68, 0.34],
            [1.58, 1.05, -2.10],
            [1.05, 0.64],
            p::A2,
        ),
        (
            [2.65, 0.92, -3.45],
            [1.05, 0.78],
            [2.72, 0.96, 3.65],
            [1.12, 0.92],
            p::A2,
        ),
    ];
    const MIRROR_BOXES: [BoxSpec; 4] = [
        ([2.70, 0.48, 0.10], [0.95, 0.26, 6.45], p::CH),
        ([3.22, 0.72, 0.10], [0.14, 0.22, 5.65], p::gn(30)),
        ([2.70, 0.36, 0.10], [0.68, 0.12, 5.80], p::gn(28)),
        ([0.92, 1.38, 4.78], [0.88, 0.42, 0.22], p::gn(30)),
    ];
    const TURRET_RING: [PrismYSpec; 1] =
        [([0.0, 0.25], 1.88, 2.12, 1.56, 1.48, 10, 0.0, CAP1, p::GM)];
    let mut b = MeshBuilder::with_capacity(780, 1380);
    b.add_bevel_loft(&HULL_RINGS, true, true, palette::ARMOR_PRIMARY);
    b.add_boxes(&[([0.0, 1.56, -3.45], [1.55, 0.26, 0.65], p::GL)]);
    b.add_tapered_boxes(&CENTER_TAPERED);
    let (sv, si) = b.mark();
    b.add_tapered_boxes(&MIRROR_TAPERED);
    b.add_boxes(&MIRROR_BOXES);
    b.mirror_range_x(sv, si);
    b.add_prisms_y(&TURRET_RING);
    b.build()
}
