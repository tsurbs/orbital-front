use crate::math::{PI, Quat, TAU, Vec2, Vec3};
use crate::procgen::builder::{MeshBuilder, palette};
use crate::types::MeshData;

/// `MeshId::CommandPostBase` (radius ~7m, base strictly at `y = 0.0`).
/// Octagonal heavy capture plinth with stepped ramp edges, 4 angled energy collector pylons,
/// and glowing central holographic projector pad (`alpha = 0.25`).
pub fn build_command_post_base() -> MeshData {
    let mut b = MeshBuilder::with_capacity(520, 960);
    let oct_rot = PI / 8.0;

    // 1. Stepped outer octagonal ramp plinth (strictly y = 0.0 .. 0.58)
    b.add_prism_y(
        Vec2::ZERO,
        0.0,
        0.58,
        7.1,
        5.8,
        8,
        oct_rot,
        true,
        true,
        false,
        palette::CONCRETE_DARK,
    );
    // Raised armored capture dais (y = 0.58 .. 0.96)
    b.add_prism_y(
        Vec2::ZERO,
        0.58,
        0.96,
        5.1,
        4.6,
        8,
        oct_rot,
        false,
        true,
        false,
        palette::ARMOR_SECONDARY,
    );
    // Dark recessed emitter housing ring (y = 0.96 .. 1.12)
    b.add_prism_y(
        Vec2::ZERO,
        0.96,
        1.12,
        2.95,
        2.65,
        12,
        0.0,
        false,
        true,
        false,
        palette::CHARCOAL,
    );
    // Glowing central holographic projector pad (`alpha = 0.25`)
    b.add_prism_y(
        Vec2::ZERO,
        1.08,
        1.22,
        2.25,
        2.05,
        16,
        0.0,
        false,
        true,
        true,
        palette::glow_neutral(0.25),
    );
    // Outer glowing capture perimeter ring
    b.add_torus(
        Vec3::new(0.0, 0.98, 0.0),
        Vec3::Y,
        4.15,
        0.11,
        24,
        6,
        palette::glow_neutral(0.28),
    );

    // 2. Four dramatic inward-angled armored energy collector pylons at 45/135/225/315 deg
    for i in 0..4 {
        let angle = (i as f32) * (PI * 0.5) + (PI * 0.25);
        let dir = Vec3::new(angle.cos(), 0.0, angle.sin());
        let rot_y = Quat::from_rotation_y(-angle + PI * 0.5);

        // Anchor pylon block on plinth
        let base_pos = dir * 5.25 + Vec3::new(0.0, 0.85, 0.0);
        b.add_box_rot(
            base_pos,
            Vec3::new(1.55, 1.35, 1.85),
            rot_y,
            palette::CHARCOAL,
        );

        // Angled collector arm leaning inward toward the central emitter
        let tilt = rot_y * Quat::from_rotation_x(-0.26);
        let arm_pos = dir * 4.55 + Vec3::new(0.0, 2.75, 0.0);
        b.add_box_rot(
            arm_pos,
            Vec3::new(0.95, 3.25, 0.85),
            tilt,
            palette::ARMOR_PRIMARY,
        );
        // Inner glowing plasma collector strip facing center (`alpha = 0.25`)
        let glow_pos = dir * 4.12 + Vec3::new(0.0, 2.85, 0.0);
        b.add_box_rot(
            glow_pos,
            Vec3::new(0.36, 2.65, 0.22),
            tilt,
            palette::glow_neutral(0.25),
        );
        // Titanium emitter crown tip
        let tip_pos = dir * 3.92 + Vec3::new(0.0, 4.35, 0.0);
        b.add_box_rot(
            tip_pos,
            Vec3::new(1.08, 0.42, 1.05),
            tilt,
            palette::TITANIUM,
        );
    }

    b.build()
}

/// `MeshId::CommandPostBeacon` (height = 180m, base strictly at `y = 0.0`).
/// Sleek tapered luminous vertical skybeam + floating energy chevron rings visible from
/// both canyon floor AND high orbital altitude!
pub fn build_command_post_beacon() -> MeshData {
    let mut b = MeshBuilder::with_capacity(480, 920);

    // 1. Primary outer luminous skybeam column (y = 0.0 .. 180.0)
    b.add_cylinder_between(
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 155.0, 0.0),
        1.45,
        0.65,
        10,
        false,
        false,
        true,
        palette::glow_neutral(0.18),
    );
    // Tapered pinnacle spire tip (y = 155.0 .. 180.0)
    b.add_cylinder_between(
        Vec3::new(0.0, 155.0, 0.0),
        Vec3::new(0.0, 180.0, 0.0),
        0.65,
        0.08,
        10,
        false,
        true,
        true,
        palette::glow_neutral(0.12),
    );

    // 2. Blazing tight central energy core shaft
    b.add_cylinder_between(
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 174.0, 0.0),
        0.58,
        0.22,
        8,
        false,
        false,
        true,
        palette::glow_neutral(0.08),
    );

    // 3. Five tiered floating holographic beacon rings (read cleanly from across valley & clouds!)
    let rings: [(f32, f32, f32); 5] = [
        (10.0, 4.4, 0.24),
        (28.0, 5.4, 0.28),
        (62.0, 4.8, 0.26),
        (108.0, 4.0, 0.24),
        (152.0, 3.0, 0.22),
    ];
    for (y, major_r, minor_r) in rings {
        b.add_torus(
            Vec3::new(0.0, y, 0.0),
            Vec3::Y,
            major_r,
            minor_r,
            16,
            6,
            palette::glow_neutral(0.20),
        );
    }

    // 4. Four vertical holographic energy fins framing the lower beacon column
    for i in 0..4 {
        let a = (i as f32) * (PI * 0.5);
        let dir = Vec3::new(a.cos(), 0.0, a.sin());
        let rot = Quat::from_rotation_y(-a + PI * 0.5);
        b.add_box_rot(
            dir * 2.25 + Vec3::new(0.0, 9.5, 0.0),
            Vec3::new(0.24, 15.0, 0.95),
            rot,
            palette::glow_neutral(0.22),
        );
    }

    b.build()
}

/// `MeshId::Bunker` (`~16m x 12m x 5.5m`, base at `y = 0.0`, embedded `-1.5m` skirt).
/// Sloped armored fortification with rooftop parapet walls, recessed dark firing embrasures,
/// rear blast doorway, and glowing tactical trim lights (`alpha = 0.35`).
pub fn build_bunker() -> MeshData {
    let mut b = MeshBuilder::with_capacity(620, 1100);

    // 1. Embedded concrete foundation skirt (y = -1.5 .. +0.25) so bunker never floats on slopes
    b.add_box(
        Vec3::new(0.0, -0.625, 0.0),
        Vec3::new(16.6, 1.75, 12.6),
        palette::CONCRETE_DARK,
    );

    // 2. Main sloped armored casemate body (y = 0.0 .. 4.15, tapers inward 16x12 -> 13.8x9.8)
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

    // Reinforced corner armor buttresses (mirrored X and Z)
    let sv = b.vertex_count();
    let si = b.index_count();
    for &sz in &[-1.0f32, 1.0] {
        b.add_box_rot(
            Vec3::new(7.25, 2.0, sz * 5.25),
            Vec3::new(1.8, 4.1, 1.8),
            Quat::from_euler_yxz(sz * 0.15, -sz * 0.12, 0.12),
            palette::CONCRETE_MID,
        );
    }
    b.mirror_range_x(sv, si);

    // 3. Overhanging heavy armored roof brow slab (y = 4.05 .. 4.65)
    b.add_box(
        Vec3::new(0.0, 4.35, 0.0),
        Vec3::new(14.8, 0.62, 10.8),
        palette::ARMOR_SECONDARY,
    );
    // Dark roof utility hatch
    b.add_box(
        Vec3::new(0.0, 4.72, 0.8),
        Vec3::new(4.2, 0.24, 3.2),
        palette::CHARCOAL,
    );

    // 4. Rooftop waist-high crenelated parapet walls (y = 4.65 .. 5.50)
    let parapet_h = 0.85;
    let py = 4.65 + parapet_h * 0.5;
    // Front & back segmented battlements
    let sv = b.vertex_count();
    let si = b.index_count();
    b.add_box(
        Vec3::new(4.2, py, -5.05),
        Vec3::new(5.6, parapet_h, 0.65),
        palette::ARMOR_PRIMARY,
    );
    b.add_box(
        Vec3::new(4.2, py, 5.05),
        Vec3::new(5.6, parapet_h, 0.65),
        palette::ARMOR_PRIMARY,
    );
    // Left/Right side parapet walls
    b.add_box(
        Vec3::new(7.05, py, 0.0),
        Vec3::new(0.65, parapet_h, 9.6),
        palette::ARMOR_PRIMARY,
    );
    // Corner armored parapet capstones + glowing tactical corner lights (`alpha = 0.35`)
    for &sz in &[-1.0f32, 1.0] {
        b.add_box(
            Vec3::new(7.05, 5.20, sz * 5.05),
            Vec3::new(1.15, 0.60, 1.15),
            palette::TITANIUM,
        );
        b.add_box(
            Vec3::new(7.30, 4.36, sz * 5.20),
            Vec3::new(0.55, 0.22, 0.55),
            palette::glow_neutral(0.35),
        );
    }
    b.mirror_range_x(sv, si);

    // 5. Recessed dark firing embrasures (front -Z twin wide viewports & side slits)
    b.add_box(
        Vec3::new(0.0, 2.55, -5.32),
        Vec3::new(9.6, 1.05, 0.65),
        palette::CHARCOAL,
    );
    b.add_box(
        Vec3::new(0.0, 2.55, -5.42),
        Vec3::new(8.6, 0.62, 0.55),
        palette::DARK_RECESS,
    );
    // Embrasure armor pillar divider
    b.add_box(
        Vec3::new(0.0, 2.55, -5.46),
        Vec3::new(1.15, 1.15, 0.68),
        palette::ARMOR_SECONDARY,
    );
    // Glowing tactical visor trim line beneath front embrasure (`alpha = 0.35`)
    b.add_box(
        Vec3::new(0.0, 1.92, -5.52),
        Vec3::new(7.8, 0.16, 0.18),
        palette::glow_neutral(0.35),
    );

    // Side firing slits
    let sv = b.vertex_count();
    let si = b.index_count();
    b.add_box(
        Vec3::new(7.35, 2.55, 0.0),
        Vec3::new(0.60, 0.72, 5.2),
        palette::DARK_RECESS,
    );
    b.mirror_range_x(sv, si);

    // Rear reinforced blast doorway (+Z) with glowing frame lights
    b.add_box(
        Vec3::new(0.0, 1.65, 5.55),
        Vec3::new(3.8, 3.1, 0.75),
        palette::CHARCOAL,
    );
    b.add_box(
        Vec3::new(0.0, 1.55, 5.75),
        Vec3::new(2.7, 2.6, 0.55),
        palette::DARK_RECESS,
    );
    b.add_box(
        Vec3::new(0.0, 3.25, 5.75),
        Vec3::new(3.1, 0.22, 0.22),
        palette::glow_neutral(0.35),
    );

    b.build()
}

/// `MeshId::Tower` (`~8m x 8m x 26m`, base at `y = 0.0` with `-1.5m` foundation skirt).
/// Tall sci-fi comm/watchtower with 4 braced legs, armored lift core, upper observation deck,
/// antenna spire, and glowing beacon tip (`alpha = 0.25`).
pub fn build_tower() -> MeshData {
    let mut b = MeshBuilder::with_capacity(680, 1240);
    let oct_rot = PI / 8.0;

    // 1. Embedded foundation plinth (y = -1.5 .. +1.2, ~8.4m footprint)
    b.add_prism_y(
        Vec2::ZERO,
        -1.5,
        1.2,
        4.6,
        4.1,
        8,
        oct_rot,
        true,
        true,
        false,
        palette::CONCRETE_DARK,
    );

    // 2. Central armored lift / utility core shaft (y = 1.0 .. 15.2)
    b.add_prism_y(
        Vec2::ZERO,
        1.0,
        15.2,
        1.45,
        1.25,
        8,
        oct_rot,
        false,
        true,
        false,
        palette::CHARCOAL,
    );

    // 3. Four dramatic angled structural support legs + cross-brace collars
    for i in 0..4 {
        let a = (i as f32) * (PI * 0.5) + (PI * 0.25);
        let dir = Vec3::new(a.cos(), 0.0, a.sin());
        let p_bot = dir * 3.85 + Vec3::new(0.0, 0.8, 0.0);
        let p_top = dir * 2.25 + Vec3::new(0.0, 14.8, 0.0);
        b.add_cylinder_between(
            p_bot,
            p_top,
            0.52,
            0.38,
            6,
            true,
            true,
            false,
            palette::ARMOR_PRIMARY,
        );
        // Glowing vertical conduit accent along each leg
        let g_bot = dir * 3.55 + Vec3::new(0.0, 2.5, 0.0);
        let g_top = dir * 2.38 + Vec3::new(0.0, 13.8, 0.0);
        b.add_cylinder_between(
            g_bot,
            g_top,
            0.10,
            0.09,
            6,
            false,
            false,
            false,
            palette::glow_neutral(0.40),
        );
    }

    // Horizontal cross-bracing structural rings at y = 5.5 and y = 10.6
    for &(y, r) in &[(5.5f32, 3.35f32), (10.6, 2.75)] {
        b.add_prism_y(
            Vec2::ZERO,
            y - 0.35,
            y + 0.35,
            r,
            r,
            8,
            oct_rot,
            true,
            true,
            false,
            palette::GUNMETAL,
        );
    }

    // 4. Flared upper armored observation / gunnery deck (y = 14.5 .. 19.3, width ~8m)
    b.add_prism_y(
        Vec2::ZERO,
        14.5,
        16.1,
        2.5,
        4.2,
        8,
        oct_rot,
        true,
        true,
        false,
        palette::ARMOR_SECONDARY,
    );
    // Dark recessed panoramic observation window band (y = 16.1 .. 17.6)
    b.add_prism_y(
        Vec2::ZERO,
        16.1,
        17.6,
        3.95,
        3.95,
        8,
        oct_rot,
        false,
        false,
        false,
        palette::CANOPY_GLASS,
    );
    // Window frame mullions around the 8 corners
    for i in 0..8 {
        let a = (i as f32) * (TAU / 8.0) + oct_rot;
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
    // Glowing tactical ring just below observation windows (`alpha = 0.35`)
    b.add_torus(
        Vec3::new(0.0, 15.95, 0.0),
        Vec3::Y,
        4.12,
        0.10,
        16,
        6,
        palette::glow_neutral(0.35),
    );
    // Armored upper deck roof cap & parapet rim (y = 17.6 .. 19.3)
    b.add_prism_y(
        Vec2::ZERO,
        17.6,
        18.7,
        4.35,
        3.65,
        8,
        oct_rot,
        true,
        true,
        false,
        palette::ARMOR_PRIMARY,
    );
    b.add_prism_y(
        Vec2::ZERO,
        18.7,
        20.2,
        2.35,
        1.65,
        8,
        oct_rot,
        false,
        true,
        false,
        palette::CHARCOAL,
    );

    // 5. Tall communications antenna spire (y = 20.0 .. 26.0) + cross-fins + glowing beacon tip
    b.add_cylinder_between(
        Vec3::new(0.0, 20.0, 0.0),
        Vec3::new(0.0, 25.3, 0.0),
        0.38,
        0.14,
        8,
        false,
        true,
        true,
        palette::TITANIUM,
    );
    // Cross-dipole sensor bars
    b.add_box(
        Vec3::new(0.0, 22.6, 0.0),
        Vec3::new(3.2, 0.22, 0.22),
        palette::ARMOR_SECONDARY,
    );
    b.add_box(
        Vec3::new(0.0, 23.8, 0.0),
        Vec3::new(0.22, 0.22, 2.4),
        palette::ARMOR_SECONDARY,
    );
    // Glowing summit aviation/comm beacon tip (`alpha = 0.25`, tops out at y = 26.0)
    b.add_uv_sphere(Vec3::new(0.0, 25.55, 0.0), 0.45, 12, 8, false, |_| {
        palette::glow_neutral(0.25)
    });

    b.build()
}

/// `MeshId::LandingPad` (`~44m` diameter, flat top deck strictly at `y = 0.80m` with sloped
/// outer ramps down to `y = -1.5m` embedded skirt).
/// Octagonal heavy starport landing pad with 8 perimeter stanchions and glowing runway guide
/// light strips (`alpha = 0.30`).
pub fn build_landing_pad() -> MeshData {
    let mut b = MeshBuilder::with_capacity(680, 1240);
    let oct_rot = PI / 8.0;

    // 1. Embedded foundation skirt & sloped outer approach ramp:
    //    y = -1.5 (r = 23.2m) -> y = 0.0 (r = 22.0m, 44m diameter) -> y = 0.80 (r = 19.2m)
    b.add_prism_y(
        Vec2::ZERO,
        -1.5,
        0.0,
        23.2,
        22.0,
        8,
        oct_rot,
        true,
        false,
        false,
        palette::CONCRETE_DARK,
    );
    b.add_prism_y(
        Vec2::ZERO,
        0.0,
        0.80,
        22.0,
        19.2,
        8,
        oct_rot,
        false,
        true,
        false,
        palette::CONCRETE_MID,
    );

    // 2. Flat top tarmac landing deck accent rings (strictly flush at y = 0.80 .. 0.83)
    b.add_prism_y(
        Vec2::ZERO,
        0.79,
        0.82,
        16.8,
        16.8,
        8,
        oct_rot,
        false,
        true,
        false,
        palette::CHARCOAL,
    );
    // Touchdown center ring (subtle raised border at y = 0.82 .. 0.85)
    b.add_torus(
        Vec3::new(0.0, 0.82, 0.0),
        Vec3::Y,
        9.4,
        0.22,
        32,
        6,
        palette::CONCRETE_LIGHT,
    );
    // Bold tactical landing 'H' / starfighter center alignment markings
    let sv = b.vertex_count();
    let si = b.index_count();
    b.add_box(
        Vec3::new(4.2, 0.835, 0.0),
        Vec3::new(1.15, 0.05, 8.6),
        palette::TITANIUM,
    );
    b.mirror_range_x(sv, si);
    b.add_box(
        Vec3::new(0.0, 0.835, 0.0),
        Vec3::new(7.4, 0.05, 1.15),
        palette::TITANIUM,
    );

    // 3. Glowing parallel runway guide light strips running along approach axis (-Z .. +Z)
    let sv = b.vertex_count();
    let si = b.index_count();
    for strip_i in 0..5 {
        let z = -12.5 + (strip_i as f32) * 6.25;
        b.add_box(
            Vec3::new(11.6, 0.85, z),
            Vec3::new(0.55, 0.08, 3.6),
            palette::glow_neutral(0.30),
        );
    }
    b.mirror_range_x(sv, si);
    // Forward nose-pointing luminous landing chevron (-Z)
    b.add_box_rot(
        Vec3::new(1.85, 0.85, -13.2),
        Vec3::new(4.4, 0.08, 0.65),
        Quat::from_rotation_y(0.62),
        palette::glow_neutral(0.28),
    );
    b.add_box_rot(
        Vec3::new(-1.85, 0.85, -13.2),
        Vec3::new(4.4, 0.08, 0.65),
        Quat::from_rotation_y(-0.62),
        palette::glow_neutral(0.28),
    );

    // 4. Eight heavy octagonal perimeter corner stanchions / approach beacon pylons
    for i in 0..8 {
        let a = (i as f32) * (TAU / 8.0) + oct_rot;
        let dir = Vec3::new(a.cos(), 0.0, a.sin());
        let rot_y = Quat::from_rotation_y(-a + PI * 0.5);
        // Armored bollard housing on corner perimeter
        b.add_box_rot(
            dir * 18.2 + Vec3::new(0.0, 1.45, 0.0),
            Vec3::new(2.2, 1.35, 1.4),
            rot_y,
            palette::ARMOR_SECONDARY,
        );
        // Glowing approach beacon lens on top of each stanchion (`alpha = 0.30`)
        b.add_box_rot(
            dir * 18.0 + Vec3::new(0.0, 2.28, 0.0),
            Vec3::new(1.3, 0.35, 0.75),
            rot_y,
            palette::glow_amber(0.30),
        );
    }

    b.build()
}
