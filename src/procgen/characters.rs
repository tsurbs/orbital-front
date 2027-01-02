use core::f32::consts::FRAC_PI_8;

use crate::procgen::builder::{
    BoxSpec, CAP0, CAP1, CAPS, CAPS_SMOOTH, CylSpec, MeshBuilder, PrismYSpec, RotBoxSpec, SMOOTH,
    TaperedBoxSpec, pal_id as p, palette,
};
use crate::types::MeshData;

/// `MeshId::TrooperBody` (height ~0.95m, origin at hips/waist, `-Z` forward).
#[inline(never)]
pub fn build_trooper_body() -> MeshData {
    const TAPERED: [TaperedBoxSpec; 3] = [
        (
            [0.0, -0.05, -0.125],
            [0.36, 0.22],
            [0.0, -0.05, 0.125],
            [0.38, 0.22],
            p::A2,
        ),
        (
            [0.0, 0.15, -0.115],
            [0.34, 0.20],
            [0.0, 0.15, 0.12],
            [0.35, 0.20],
            p::CH,
        ),
        (
            [0.0, 0.41, 0.14],
            [0.32, 0.36],
            [0.0, 0.40, 0.30],
            [0.27, 0.31],
            p::A2,
        ),
    ];
    const CHEST_RINGS: [[f32; 7]; 4] = [
        [0.0, 0.42, -0.185, 0.17, 0.15, 0.05, 0.05],
        [0.0, 0.44, -0.125, 0.25, 0.19, 0.06, 0.05],
        [0.0, 0.44, 0.08, 0.24, 0.185, 0.06, 0.05],
        [0.0, 0.43, 0.155, 0.19, 0.16, 0.05, 0.04],
    ];
    const CENTER_BOXES: [BoxSpec; 8] = [
        ([0.0, 0.02, 0.0], [0.42, 0.09, 0.28], p::CH),
        ([0.0, 0.02, -0.155], [0.09, 0.07, 0.035], p::TI),
        ([0.0, 0.115, -0.125], [0.27, 0.055, 0.05], p::A2),
        ([0.0, 0.195, -0.125], [0.27, 0.055, 0.05], p::A2),
        ([0.0, 0.46, -0.205], [0.075, 0.032, 0.025], p::gn(45)),
        ([0.0, 0.39, 0.295], [0.14, 0.26, 0.05], p::CH),
        ([0.0, 0.50, 0.315], [0.16, 0.036, 0.025], p::gn(35)),
        ([-0.13, 0.77, 0.24], [0.024, 0.03, 0.024], p::gn(35)),
    ];
    const MIRROR_BOXES: [RotBoxSpec; 5] = [
        (
            [0.14, 0.02, -0.155],
            [0.08, 0.10, 0.055],
            [0.0, 0.0, 0.0],
            p::GM,
        ),
        (
            [0.22, 0.01, 0.0],
            [0.055, 0.11, 0.13],
            [0.0, 0.0, 0.0],
            p::GM,
        ),
        (
            [0.115, 0.47, -0.175],
            [0.17, 0.18, 0.07],
            [-0.22, -0.12, 0.08],
            p::TI,
        ),
        (
            [0.30, 0.52, -0.01],
            [0.16, 0.19, 0.24],
            [0.0, 0.0, -0.34],
            p::A1,
        ),
        (
            [0.315, 0.585, -0.01],
            [0.15, 0.055, 0.20],
            [0.0, 0.0, -0.34],
            p::TI,
        ),
    ];
    const COLLAR: [PrismYSpec; 2] = [
        (
            [0.0, 0.0],
            0.58,
            0.65,
            0.135,
            0.105,
            8,
            FRAC_PI_8,
            CAP1,
            p::CH,
        ),
        (
            [0.0, 0.015],
            0.56,
            0.64,
            0.165,
            0.15,
            8,
            FRAC_PI_8,
            CAPS,
            p::A2,
        ),
    ];
    const MIRROR_JETS: [CylSpec; 2] = [
        (
            [0.095, 0.29, 0.24],
            [0.115, 0.16, 0.31],
            0.055,
            0.040,
            8,
            CAPS,
            p::GM,
        ),
        (
            [0.113, 0.17, 0.305],
            [0.120, 0.135, 0.325],
            0.032,
            0.018,
            8,
            CAP1 | SMOOTH,
            p::gn(32),
        ),
    ];
    const ANTENNA: [CylSpec; 1] = [(
        [-0.12, 0.55, 0.23],
        [-0.13, 0.77, 0.24],
        0.014,
        0.008,
        6,
        CAPS,
        p::GM,
    )];
    let mut b = MeshBuilder::with_capacity(420, 720);
    b.add_tapered_boxes(&TAPERED);
    b.add_bevel_loft(&CHEST_RINGS, true, true, palette::ARMOR_PRIMARY);
    b.add_boxes(&CENTER_BOXES);
    b.add_prisms_y(&COLLAR);
    let (sv, si) = b.mark();
    b.add_rot_boxes(&MIRROR_BOXES);
    b.add_cylinders(&MIRROR_JETS);
    b.mirror_range_x(sv, si);
    b.add_cylinders(&ANTENNA);
    b.build()
}

/// `MeshId::TrooperHead` (height ~0.34m, origin at helmet center, `-Z` forward).
#[inline(never)]
pub fn build_trooper_head() -> MeshData {
    const NECK: [PrismYSpec; 1] = [(
        [0.0, 0.0],
        -0.17,
        -0.08,
        0.085,
        0.095,
        10,
        0.0,
        CAPS_SMOOTH,
        p::CH,
    )];
    const HELMET_RINGS: [[f32; 7]; 5] = [
        [0.0, -0.005, -0.155, 0.095, 0.10, 0.04, 0.04],
        [0.0, 0.015, -0.09, 0.135, 0.145, 0.055, 0.055],
        [0.0, 0.025, 0.03, 0.142, 0.15, 0.06, 0.06],
        [0.0, 0.015, 0.12, 0.125, 0.13, 0.05, 0.05],
        [0.0, 0.005, 0.165, 0.08, 0.085, 0.03, 0.03],
    ];
    const CREST: [TaperedBoxSpec; 1] = [(
        [0.0, 0.165, -0.095],
        [0.036, 0.045],
        [0.0, 0.16, 0.125],
        [0.048, 0.055],
        p::TI,
    )];
    const CENTER: [RotBoxSpec; 4] = [
        (
            [0.0, 0.072, -0.135],
            [0.245, 0.046, 0.09],
            [0.0, 0.22, 0.0],
            p::TI,
        ),
        (
            [0.0, 0.022, -0.150],
            [0.215, 0.052, 0.045],
            [0.0, 0.0, 0.0],
            p::gn(30),
        ),
        (
            [0.0, -0.025, -0.156],
            [0.042, 0.075, 0.035],
            [0.0, 0.0, 0.0],
            p::gn(32),
        ),
        (
            [0.0, -0.095, -0.145],
            [0.12, 0.075, 0.075],
            [0.0, -0.20, 0.0],
            p::CH,
        ),
    ];
    const CHEEK: [RotBoxSpec; 1] = [(
        [0.10, -0.055, -0.085],
        [0.095, 0.115, 0.14],
        [0.28, 0.0, 0.08],
        p::A2,
    )];
    const EAR: [CylSpec; 1] = [(
        [0.135, 0.0, 0.01],
        [0.168, 0.0, 0.01],
        0.052,
        0.042,
        8,
        CAP1,
        p::GM,
    )];
    let mut b = MeshBuilder::with_capacity(320, 560);
    b.add_prisms_y(&NECK);
    b.add_bevel_loft(&HELMET_RINGS, true, true, palette::ARMOR_PRIMARY);
    b.add_tapered_boxes(&CREST);
    b.add_rot_boxes(&CENTER);
    let (sv, si) = b.mark();
    b.add_rot_boxes(&CHEEK);
    b.add_cylinders(&EAR);
    b.mirror_range_x(sv, si);
    b.build()
}

/// `MeshId::TrooperLimb` (unit segment `0.0..-0.45m` along `-Y`, pivot at joint origin).
#[inline(never)]
pub fn build_trooper_limb() -> MeshData {
    const PRISMS: [PrismYSpec; 3] = [
        (
            [0.0, 0.0],
            -0.06,
            0.03,
            0.074,
            0.068,
            8,
            FRAC_PI_8,
            CAPS,
            p::CH,
        ),
        (
            [0.0, 0.0],
            -0.39,
            -0.04,
            0.074,
            0.094,
            8,
            FRAC_PI_8,
            CAPS,
            p::A1,
        ),
        (
            [0.0, 0.0],
            -0.45,
            -0.37,
            0.082,
            0.076,
            8,
            FRAC_PI_8,
            CAPS,
            p::GM,
        ),
    ];
    const BOXES: [RotBoxSpec; 2] = [
        (
            [0.0, -0.22, -0.088],
            [0.115, 0.13, 0.055],
            [0.0, -0.10, 0.0],
            p::TI,
        ),
        (
            [0.0, -0.22, 0.072],
            [0.075, 0.24, 0.038],
            [0.0, 0.0, 0.0],
            p::CH,
        ),
    ];
    let mut b = MeshBuilder::with_capacity(160, 280);
    b.add_prisms_y(&PRISMS);
    b.add_rot_boxes(&BOXES);
    b.build()
}

/// `MeshId::TrooperRifle` (length ~0.95m along `-Z`, grip near origin).
#[inline(never)]
pub fn build_trooper_rifle() -> MeshData {
    const TAPERED: [TaperedBoxSpec; 2] = [
        (
            [0.0, -0.015, 0.05],
            [0.052, 0.082],
            [0.0, -0.045, 0.25],
            [0.046, 0.125],
            p::CH,
        ),
        (
            [0.0, 0.058, -0.35],
            [0.056, 0.038],
            [0.0, 0.058, 0.05],
            [0.072, 0.044],
            p::A1,
        ),
    ];
    const BOXES: [RotBoxSpec; 6] = [
        (
            [0.0, -0.085, 0.015],
            [0.042, 0.135, 0.058],
            [0.0, -0.24, 0.0],
            p::CH,
        ),
        (
            [0.0, -0.068, -0.055],
            [0.032, 0.018, 0.095],
            [0.0, 0.0, 0.0],
            p::GM,
        ),
        (
            [0.0, 0.005, -0.135],
            [0.068, 0.098, 0.41],
            [0.0, 0.0, 0.0],
            p::GM,
        ),
        (
            [0.068, -0.005, -0.14],
            [0.085, 0.042, 0.095],
            [0.0, 0.0, 0.0],
            p::CH,
        ),
        (
            [0.0, 0.086, -0.12],
            [0.028, 0.032, 0.18],
            [0.0, 0.0, 0.0],
            p::CH,
        ),
        (
            [0.0, -0.022, -0.46],
            [0.046, 0.038, 0.25],
            [0.0, 0.0, 0.0],
            p::A2,
        ),
    ];
    const CYLS: [CylSpec; 7] = [
        (
            [0.0, 0.118, -0.25],
            [0.0, 0.118, -0.01],
            0.026,
            0.022,
            10,
            CAPS_SMOOTH,
            p::CH,
        ),
        (
            [0.0, 0.118, -0.258],
            [0.0, 0.118, -0.246],
            0.019,
            0.019,
            10,
            CAP0 | SMOOTH,
            p::gn(40),
        ),
        (
            [0.0, 0.022, -0.64],
            [0.0, 0.022, -0.32],
            0.024,
            0.030,
            10,
            CAP0 | SMOOTH,
            p::GM,
        ),
        (
            [0.0, 0.022, -0.412],
            [0.0, 0.022, -0.368],
            0.035,
            0.035,
            10,
            CAPS_SMOOTH,
            p::gn(35),
        ),
        (
            [0.0, 0.022, -0.487],
            [0.0, 0.022, -0.443],
            0.035,
            0.035,
            10,
            CAPS_SMOOTH,
            p::gn(35),
        ),
        (
            [0.0, 0.022, -0.562],
            [0.0, 0.022, -0.518],
            0.035,
            0.035,
            10,
            CAPS_SMOOTH,
            p::gn(35),
        ),
        (
            [0.0, 0.022, -0.70],
            [0.0, 0.022, -0.62],
            0.034,
            0.026,
            10,
            CAPS,
            p::CH,
        ),
    ];
    let mut b = MeshBuilder::with_capacity(280, 480);
    b.add_tapered_boxes(&TAPERED);
    b.add_rot_boxes(&BOXES);
    b.add_cylinders(&CYLS);
    b.build()
}
