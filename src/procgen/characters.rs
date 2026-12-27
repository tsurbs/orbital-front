use core::f32::consts::FRAC_PI_8;

use crate::math::{Quat, QuatExt, Vec2, Vec3};
use crate::procgen::builder::{MeshBuilder, palette, xy_bevel_rect_ring};
use crate::types::MeshData;

/// `MeshId::TrooperBody` (height ~0.95m, origin at hips/waist, `-Z` forward).
/// Sculpted armored sci-fi chestplate, angled shoulder pauldrons, utility belt,
/// and dorsal thruster/comm backpack with glowing status LED (`alpha = 0.35`).
pub fn build_trooper_body() -> MeshData {
    let mut b = MeshBuilder::with_capacity(420, 720);

    // 1. Armored pelvis & tactical utility belt (y = -0.17..+0.07)
    b.add_tapered_box(
        Vec3::new(0.0, -0.05, -0.125),
        Vec2::new(0.36, 0.22),
        Vec3::new(0.0, -0.05, 0.125),
        Vec2::new(0.38, 0.22),
        palette::ARMOR_SECONDARY,
    );
    // Tactical dark belt & pouches
    b.add_box(
        Vec3::new(0.0, 0.02, 0.0),
        Vec3::new(0.42, 0.09, 0.28),
        palette::CHARCOAL,
    );
    let sv = b.vertex_count();
    let si = b.index_count();
    b.add_box(
        Vec3::new(0.14, 0.02, -0.155),
        Vec3::new(0.08, 0.10, 0.055),
        palette::GUNMETAL,
    );
    b.add_box(
        Vec3::new(0.22, 0.01, 0.0),
        Vec3::new(0.055, 0.11, 0.13),
        palette::GUNMETAL,
    );
    b.mirror_range_x(sv, si);
    // Belt buckle titanium accent
    b.add_box(
        Vec3::new(0.0, 0.02, -0.155),
        Vec3::new(0.09, 0.07, 0.035),
        palette::TITANIUM,
    );

    // 2. Tapered dark undersuit waist/abdomen core (y = +0.06..+0.25)
    b.add_tapered_box(
        Vec3::new(0.0, 0.15, -0.115),
        Vec2::new(0.34, 0.20),
        Vec3::new(0.0, 0.15, 0.12),
        Vec2::new(0.35, 0.20),
        palette::CHARCOAL,
    );
    // Segmented abdominal armor ribs (front -Z)
    for row in 0..2 {
        let y = 0.115 + (row as f32) * 0.08;
        b.add_box(
            Vec3::new(0.0, y, -0.125),
            Vec3::new(0.27, 0.055, 0.05),
            palette::ARMOR_SECONDARY,
        );
    }

    // 3. Heroic sculpted armored chestplate (y = +0.23..+0.62)
    let chest_rings = [
        xy_bevel_rect_ring(0.0, 0.42, -0.185, 0.17, 0.15, 0.05, 0.05),
        xy_bevel_rect_ring(0.0, 0.44, -0.125, 0.25, 0.19, 0.06, 0.05),
        xy_bevel_rect_ring(0.0, 0.44, 0.08, 0.24, 0.185, 0.06, 0.05),
        xy_bevel_rect_ring(0.0, 0.43, 0.155, 0.19, 0.16, 0.05, 0.04),
    ];
    b.add_loft_rings(&chest_rings, true, true, palette::ARMOR_PRIMARY);

    // Forward pectoral bevel armor plates + central sternum badge
    let sv = b.vertex_count();
    let si = b.index_count();
    b.add_box_rot(
        Vec3::new(0.115, 0.47, -0.175),
        Vec3::new(0.17, 0.18, 0.07),
        Quat::from_euler_yxz(-0.22, -0.12, 0.08),
        palette::TITANIUM,
    );
    b.mirror_range_x(sv, si);
    // Subtle tactical chest indicator strip
    b.add_box(
        Vec3::new(0.0, 0.46, -0.205),
        Vec3::new(0.075, 0.032, 0.025),
        palette::glow_neutral(0.45),
    );

    // Armored collar / gorget ring (meets TrooperHead cleanly at y = +0.62)
    b.add_prism_y(
        Vec2::ZERO,
        0.58,
        0.65,
        0.135,
        0.105,
        8,
        FRAC_PI_8,
        false,
        true,
        false,
        palette::CHARCOAL,
    );
    b.add_prism_y(
        Vec2::new(0.0, 0.015),
        0.56,
        0.64,
        0.165,
        0.15,
        8,
        FRAC_PI_8,
        true,
        true,
        false,
        palette::ARMOR_SECONDARY,
    );

    // 4. Angled layered shoulder pauldrons (mirrored +/-X)
    let sv = b.vertex_count();
    let si = b.index_count();
    b.add_box_rot(
        Vec3::new(0.30, 0.52, -0.01),
        Vec3::new(0.16, 0.19, 0.24),
        Quat::from_euler_yxz(0.0, 0.0, -0.34),
        palette::ARMOR_PRIMARY,
    );
    // Upper titanium shoulder ridge trim
    b.add_box_rot(
        Vec3::new(0.315, 0.585, -0.01),
        Vec3::new(0.15, 0.055, 0.20),
        Quat::from_euler_yxz(0.0, 0.0, -0.34),
        palette::TITANIUM,
    );
    b.mirror_range_x(sv, si);

    // 5. Dorsal thruster / comm backpack (+Z back, super readable in 3rd-person camera!)
    b.add_tapered_box(
        Vec3::new(0.0, 0.41, 0.14),
        Vec2::new(0.32, 0.36),
        Vec3::new(0.0, 0.40, 0.30),
        Vec2::new(0.27, 0.31),
        palette::ARMOR_SECONDARY,
    );
    // Dark central chassis spine on backpack
    b.add_box(
        Vec3::new(0.0, 0.39, 0.295),
        Vec3::new(0.14, 0.26, 0.05),
        palette::CHARCOAL,
    );
    // Glowing backpack status LED strip (`alpha = 0.35`)
    b.add_box(
        Vec3::new(0.0, 0.50, 0.315),
        Vec3::new(0.16, 0.036, 0.025),
        palette::glow_neutral(0.35),
    );
    // Dual compact jump-jet thruster nozzles pointing down-aft
    let sv = b.vertex_count();
    let si = b.index_count();
    b.add_cylinder_between(
        Vec3::new(0.095, 0.29, 0.24),
        Vec3::new(0.115, 0.16, 0.31),
        0.055,
        0.040,
        8,
        true,
        true,
        false,
        palette::GUNMETAL,
    );
    b.add_cylinder_between(
        Vec3::new(0.113, 0.17, 0.305),
        Vec3::new(0.120, 0.135, 0.325),
        0.032,
        0.018,
        8,
        false,
        true,
        true,
        palette::glow_neutral(0.32),
    );
    b.mirror_range_x(sv, si);

    // Compact tactical comm antenna mast on left shoulder pack (brings total height ~0.95m)
    b.add_cylinder_between(
        Vec3::new(-0.12, 0.55, 0.23),
        Vec3::new(-0.13, 0.77, 0.24),
        0.014,
        0.008,
        6,
        true,
        true,
        false,
        palette::GUNMETAL,
    );
    b.add_box(
        Vec3::new(-0.13, 0.77, 0.24),
        Vec3::new(0.024, 0.03, 0.024),
        palette::glow_neutral(0.35),
    );

    b.build()
}

/// `MeshId::TrooperHead` (height ~0.34m, origin at helmet center, `-Z` forward).
/// Sleek iconic sci-fi combat helmet with angled visor brow, sculpted cheek plates,
/// chin breather vents, and luminous visor slit (`alpha = 0.30`).
pub fn build_trooper_head() -> MeshData {
    let mut b = MeshBuilder::with_capacity(320, 560);

    // Neck base joint (dark undersuit)
    b.add_prism_y(
        Vec2::ZERO,
        -0.17,
        -0.08,
        0.085,
        0.095,
        10,
        0.0,
        true,
        true,
        true,
        palette::CHARCOAL,
    );

    // Main sculpted octagonal helmet shell lofted front-to-back (-Z to +Z)
    let helmet_rings = [
        xy_bevel_rect_ring(0.0, -0.005, -0.155, 0.095, 0.10, 0.04, 0.04),
        xy_bevel_rect_ring(0.0, 0.015, -0.09, 0.135, 0.145, 0.055, 0.055),
        xy_bevel_rect_ring(0.0, 0.025, 0.03, 0.142, 0.15, 0.06, 0.06),
        xy_bevel_rect_ring(0.0, 0.015, 0.12, 0.125, 0.13, 0.05, 0.05),
        xy_bevel_rect_ring(0.0, 0.005, 0.165, 0.08, 0.085, 0.03, 0.03),
    ];
    b.add_loft_rings(&helmet_rings, true, true, palette::ARMOR_PRIMARY);

    // Raised central sagittal helmet fin/crest ridge (iconic sci-fi clone trooper silhouette!)
    b.add_tapered_box(
        Vec3::new(0.0, 0.165, -0.095),
        Vec2::new(0.036, 0.045),
        Vec3::new(0.0, 0.16, 0.125),
        Vec2::new(0.048, 0.055),
        palette::TITANIUM,
    );

    // Angled armored visor brow overhang
    b.add_box_rot(
        Vec3::new(0.0, 0.072, -0.135),
        Vec3::new(0.245, 0.046, 0.09),
        Quat::from_rotation_x(0.22),
        palette::TITANIUM,
    );

    // Luminous wrap-around combat visor slit (`alpha = 0.30`)
    b.add_box(
        Vec3::new(0.0, 0.022, -0.150),
        Vec3::new(0.215, 0.052, 0.045),
        palette::glow_neutral(0.30),
    );
    // Vertical T-visor accent down nose bridge
    b.add_box(
        Vec3::new(0.0, -0.025, -0.156),
        Vec3::new(0.042, 0.075, 0.035),
        palette::glow_neutral(0.32),
    );

    // Sculpted cheek armor + ear comm pods + dark chin respirator
    let sv = b.vertex_count();
    let si = b.index_count();
    b.add_box_rot(
        Vec3::new(0.10, -0.055, -0.085),
        Vec3::new(0.095, 0.115, 0.14),
        Quat::from_euler_yxz(0.28, 0.0, 0.08),
        palette::ARMOR_SECONDARY,
    );
    // Ear-cap cylindrical comm housing
    b.add_cylinder_between(
        Vec3::new(0.135, 0.0, 0.01),
        Vec3::new(0.168, 0.0, 0.01),
        0.052,
        0.042,
        8,
        false,
        true,
        false,
        palette::GUNMETAL,
    );
    b.mirror_range_x(sv, si);

    // Chin breather / respirator vent grille
    b.add_box_rot(
        Vec3::new(0.0, -0.095, -0.145),
        Vec3::new(0.12, 0.075, 0.075),
        Quat::from_rotation_x(-0.20),
        palette::CHARCOAL,
    );

    b.build()
}

/// `MeshId::TrooperLimb` (unit segment `0.0..-0.45m` along `-Y`, pivot at joint origin).
/// Beveled armored thigh/boot/arm segment with dark joint cap and forward knee/elbow plate.
pub fn build_trooper_limb() -> MeshData {
    let mut b = MeshBuilder::with_capacity(160, 280);

    // Dark mechanical joint cap at pivot origin (prevents gaps during animation)
    b.add_prism_y(
        Vec2::ZERO,
        -0.06,
        0.03,
        0.074,
        0.068,
        8,
        FRAC_PI_8,
        true,
        true,
        false,
        palette::CHARCOAL,
    );

    // Main beveled armored limb shaft (y = -0.04 .. -0.39)
    b.add_prism_y(
        Vec2::ZERO,
        -0.39,
        -0.04,
        0.074,
        0.094,
        8,
        FRAC_PI_8,
        true,
        true,
        false,
        palette::ARMOR_PRIMARY,
    );

    // Forward-facing (-Z) sculpted knee/elbow armor plate
    b.add_box_rot(
        Vec3::new(0.0, -0.22, -0.088),
        Vec3::new(0.115, 0.13, 0.055),
        Quat::from_rotation_x(-0.10),
        palette::TITANIUM,
    );

    // Rear dark flexor seam strip (+Z)
    b.add_box(
        Vec3::new(0.0, -0.22, 0.072),
        Vec3::new(0.075, 0.24, 0.038),
        palette::CHARCOAL,
    );

    // Lower armored boot/gauntlet cuff ending strictly at y = -0.45
    b.add_prism_y(
        Vec2::ZERO,
        -0.45,
        -0.37,
        0.082,
        0.076,
        8,
        FRAC_PI_8,
        true,
        true,
        false,
        palette::GUNMETAL,
    );

    b.build()
}

/// `MeshId::TrooperRifle` (length ~0.95m along `-Z`, grip near origin).
/// Sci-fi blaster carbine with stock, beveled receiver, optical scope,
/// and glowing plasma barrel accelerator coils (`alpha = 0.35`).
pub fn build_trooper_rifle() -> MeshData {
    let mut b = MeshBuilder::with_capacity(280, 480);

    // 1. Buttstock (z = +0.25 .. +0.05)
    b.add_tapered_box(
        Vec3::new(0.0, -0.015, 0.05),
        Vec2::new(0.052, 0.082),
        Vec3::new(0.0, -0.045, 0.25),
        Vec2::new(0.046, 0.125),
        palette::CHARCOAL,
    );

    // 2. Pistol grip & trigger guard
    b.add_box_rot(
        Vec3::new(0.0, -0.085, 0.015),
        Vec3::new(0.042, 0.135, 0.058),
        Quat::from_rotation_x(-0.24),
        palette::CHARCOAL,
    );
    b.add_box(
        Vec3::new(0.0, -0.068, -0.055),
        Vec3::new(0.032, 0.018, 0.095),
        palette::GUNMETAL,
    );

    // 3. Main armored blaster receiver (z = +0.07 .. -0.34)
    b.add_box(
        Vec3::new(0.0, 0.005, -0.135),
        Vec3::new(0.068, 0.098, 0.41),
        palette::GUNMETAL,
    );
    // Upper armored bright shroud plate along receiver
    b.add_tapered_box(
        Vec3::new(0.0, 0.058, -0.35),
        Vec2::new(0.056, 0.038),
        Vec3::new(0.0, 0.058, 0.05),
        Vec2::new(0.072, 0.044),
        palette::ARMOR_PRIMARY,
    );
    // Side energy cell magazine (right side +X, classic E-11 / DC-15S sci-fi look)
    b.add_box(
        Vec3::new(0.068, -0.005, -0.14),
        Vec3::new(0.085, 0.042, 0.095),
        palette::CHARCOAL,
    );

    // 4. Optical scope assembly on top rail
    b.add_box(
        Vec3::new(0.0, 0.086, -0.12),
        Vec3::new(0.028, 0.032, 0.18),
        palette::CHARCOAL,
    );
    b.add_cylinder_between(
        Vec3::new(0.0, 0.118, -0.25),
        Vec3::new(0.0, 0.118, -0.01),
        0.026,
        0.022,
        10,
        true,
        true,
        true,
        palette::CHARCOAL,
    );
    // Glowing front scope lens
    b.add_cylinder_between(
        Vec3::new(0.0, 0.118, -0.258),
        Vec3::new(0.0, 0.118, -0.246),
        0.019,
        0.019,
        10,
        true,
        false,
        true,
        palette::glow_neutral(0.40),
    );

    // 5. Forward plasma barrel + glowing accelerator coils (`alpha = 0.35`)
    b.add_cylinder_between(
        Vec3::new(0.0, 0.022, -0.64),
        Vec3::new(0.0, 0.022, -0.32),
        0.024,
        0.030,
        10,
        true,
        false,
        true,
        palette::GUNMETAL,
    );
    // Lower underbarrel stabilizer rail
    b.add_box(
        Vec3::new(0.0, -0.022, -0.46),
        Vec3::new(0.046, 0.038, 0.25),
        palette::ARMOR_SECONDARY,
    );
    // Three glowing plasma accelerator coil rings around barrel (`alpha = 0.35`)
    for i in 0..3 {
        let z = -0.39 - (i as f32) * 0.075;
        b.add_cylinder_between(
            Vec3::new(0.0, 0.022, z - 0.022),
            Vec3::new(0.0, 0.022, z + 0.022),
            0.035,
            0.035,
            10,
            true,
            true,
            true,
            palette::glow_neutral(0.35),
        );
    }

    // 6. Flared muzzle brake tip (ends cleanly at z = -0.70 -> total length 0.95m)
    b.add_cylinder_between(
        Vec3::new(0.0, 0.022, -0.70),
        Vec3::new(0.0, 0.022, -0.62),
        0.034,
        0.026,
        10,
        true,
        true,
        false,
        palette::CHARCOAL,
    );

    b.build()
}
