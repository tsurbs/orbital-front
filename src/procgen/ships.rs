use crate::math::{PI, Quat, Vec2, Vec3};
use crate::procgen::builder::{MeshBuilder, palette, xy_bevel_rect_ring};
use crate::types::MeshData;

/// `MeshId::VanguardFighter` (`~13m` long along `-Z`, `~11m` wingspan along `X`, centered at cockpit).
/// Sleek iconic sci-fi starfighter: needle fuselage, raised dark-glass canopy with titanium framing,
/// 4 dramatic X-angled swept wings with wingtip twin laser cannons, dual rear glowing cyan-white
/// ion thruster cones (`alpha = 0.20`), and nose targeting emitter.
pub fn build_vanguard_fighter() -> MeshData {
    let mut b = MeshBuilder::with_capacity(960, 1680);

    // 1. Sleek needle-tapered armored fuselage lofted from bow (-6.8) to aft engine bulkhead (+5.3)
    let hull_rings = [
        xy_bevel_rect_ring(0.0, -0.08, -6.80, 0.14, 0.12, 0.05, 0.05),
        xy_bevel_rect_ring(0.0, -0.05, -5.60, 0.42, 0.32, 0.14, 0.10),
        xy_bevel_rect_ring(0.0, 0.00, -3.20, 0.82, 0.56, 0.26, 0.18),
        xy_bevel_rect_ring(0.0, 0.06, -1.20, 1.18, 0.74, 0.34, 0.24),
        xy_bevel_rect_ring(0.0, 0.08, 1.80, 1.38, 0.84, 0.36, 0.24),
        xy_bevel_rect_ring(0.0, 0.05, 4.40, 1.24, 0.76, 0.32, 0.22),
        xy_bevel_rect_ring(0.0, 0.04, 5.25, 0.96, 0.62, 0.25, 0.18),
    ];
    b.add_loft_rings(&hull_rings, true, true, palette::ARMOR_PRIMARY);

    // Glowing nose targeting sensor tip (`alpha = 0.35`)
    b.add_cylinder_between(
        Vec3::new(0.0, -0.08, -7.05),
        Vec3::new(0.0, -0.08, -6.68),
        0.04,
        0.14,
        8,
        true,
        false,
        true,
        palette::glow_cyan(0.35),
    );

    // High-contrast titanium dorsal spine & dark ventral belly intake keel
    b.add_tapered_box(
        Vec3::new(0.0, 0.50, -5.0),
        Vec2::new(0.28, 0.14),
        Vec3::new(0.0, 0.88, 4.7),
        Vec2::new(0.56, 0.28),
        palette::TITANIUM,
    );
    b.add_tapered_box(
        Vec3::new(0.0, -0.58, -3.4),
        Vec2::new(0.70, 0.24),
        Vec3::new(0.0, -0.78, 3.8),
        Vec2::new(1.10, 0.34),
        palette::CHARCOAL,
    );

    // 2. Raised glossy dark armored cockpit canopy (`z = -1.6 .. +1.6`) + titanium strut frame
    let canopy_rings = [
        xy_bevel_rect_ring(0.0, 0.64, -1.65, 0.42, 0.16, 0.14, 0.06),
        xy_bevel_rect_ring(0.0, 0.98, -0.55, 0.66, 0.42, 0.22, 0.16),
        xy_bevel_rect_ring(0.0, 1.06, 0.70, 0.68, 0.44, 0.22, 0.16),
        xy_bevel_rect_ring(0.0, 0.86, 1.75, 0.46, 0.24, 0.14, 0.08),
    ];
    b.add_loft_rings(&canopy_rings, true, true, palette::CANOPY_GLASS);
    // Crisp canopy framing arches & astromech/sensor dome behind cockpit
    b.add_box_rot(
        Vec3::new(0.0, 1.18, -0.55),
        Vec3::new(1.22, 0.09, 0.14),
        Quat::from_rotation_x(-0.22),
        palette::TITANIUM,
    );
    b.add_box(
        Vec3::new(0.0, 1.38, 0.65),
        Vec3::new(1.18, 0.09, 0.14),
        palette::TITANIUM,
    );
    // Dorsal tactical sensor droid dome behind canopy (iconic detail from chase cam!)
    b.add_uv_sphere(Vec3::new(0.0, 0.96, 2.35), 0.38, 12, 7, true, |_| {
        palette::TITANIUM
    });
    b.add_box(
        Vec3::new(0.0, 1.24, 2.08),
        Vec3::new(0.22, 0.14, 0.18),
        palette::glow_cyan(0.35),
    );

    // 3. Four dramatic X-angled swept S-foil wings + 4 wingtip twin laser cannons (built on +X, mirrored to -X)
    let sv = b.vertex_count();
    let si = b.index_count();

    for &sign_y in &[1.0f32, -1.0] {
        let root_y = sign_y * 0.24;
        let tip_y = sign_y * 1.48;
        let mid_y = sign_y * 0.86;

        // Swept tapered airfoil wing (root x = 1.10 -> mid x = 3.25 -> tip x = 5.38)
        let wing_root = [
            Vec3::new(1.08, root_y - 0.15, 0.35),
            Vec3::new(1.08, root_y + 0.15, 0.35),
            Vec3::new(1.08, root_y + 0.12, 4.10),
            Vec3::new(1.08, root_y - 0.12, 4.10),
        ];
        let wing_mid = [
            Vec3::new(3.25, mid_y - 0.11, 1.15),
            Vec3::new(3.25, mid_y + 0.11, 1.15),
            Vec3::new(3.25, mid_y + 0.09, 3.95),
            Vec3::new(3.25, mid_y - 0.09, 3.95),
        ];
        let wing_tip = [
            Vec3::new(5.38, tip_y - 0.07, 1.95),
            Vec3::new(5.38, tip_y + 0.07, 1.95),
            Vec3::new(5.38, tip_y + 0.06, 3.85),
            Vec3::new(5.38, tip_y - 0.06, 3.85),
        ];

        // Loft root -> mid -> tip using explicit outward quads
        for &(a, c) in &[(wing_root, wing_mid), (wing_mid, wing_tip)] {
            // Top face (+Y outward): a[1], a[2], c[2], c[1]
            // Check: (a[2]-a[1])=+Z, (c[2]-a[1])=+X+Z -> (+Z)x(+X) = +Y!
            b.add_quad_flat(a[1], a[2], c[2], c[1], palette::ARMOR_PRIMARY);
            // Bottom face (-Y outward): a[0], c[0], c[3], a[3]
            // Check: (+X)x(+Z) = -Y!
            b.add_quad_flat(a[0], c[0], c[3], a[3], palette::ARMOR_SECONDARY);
            // Leading edge (-Z outward): a[0], a[1], c[1], c[0]
            // Check: (+Y)x(+X) = -Z!
            b.add_quad_flat(a[0], a[1], c[1], c[0], palette::TITANIUM);
            // Trailing edge (+Z outward): a[2], a[3], c[3], c[2]
            // Check: (-Y)x(+X) = +Z!
            b.add_quad_flat(a[2], a[3], c[3], c[2], palette::CHARCOAL);
        }
        // Wingtip cap (+X outward): tip[0], tip[1], tip[2], tip[3] -> (+Y)x(+Z) = +X!
        b.add_quad_flat(
            wing_tip[0],
            wing_tip[1],
            wing_tip[2],
            wing_tip[3],
            palette::CHARCOAL,
        );

        // Dark charcoal wing-root actuator housing
        b.add_box(
            Vec3::new(1.55, root_y + sign_y * 0.08, 2.35),
            Vec3::new(0.85, 0.34, 2.85),
            palette::CHARCOAL,
        );

        // Wingtip heavy laser cannon pod + twin forward barrels + glowing muzzle tip
        b.add_box(
            Vec3::new(5.42, tip_y, 2.65),
            Vec3::new(0.32, 0.32, 2.15),
            palette::GUNMETAL,
        );
        b.add_cylinder_between(
            Vec3::new(5.46, tip_y, -2.05),
            Vec3::new(5.46, tip_y, 1.85),
            0.075,
            0.125,
            8,
            true,
            false,
            true,
            palette::GUNMETAL,
        );
        // Cooling collar & glowing cyan muzzle accelerator tip
        b.add_cylinder_between(
            Vec3::new(5.46, tip_y, -2.28),
            Vec3::new(5.46, tip_y, -1.92),
            0.095,
            0.095,
            8,
            true,
            true,
            true,
            palette::glow_cyan(0.35),
        );
    }

    // 4. Dual heavy rear ion engine nacelles (built on +X, mirrored to -X -> twin + quad silhouette!)
    // Primary upper-outer ion turbine nacelle
    b.add_cylinder_between(
        Vec3::new(1.38, 0.14, 1.55),
        Vec3::new(1.38, 0.14, 5.45),
        0.58,
        0.52,
        12,
        true,
        true,
        true,
        palette::ARMOR_SECONDARY,
    );
    // Dark front air/flux intake ring
    b.add_cylinder_between(
        Vec3::new(1.38, 0.14, 1.35),
        Vec3::new(1.38, 0.14, 1.65),
        0.48,
        0.58,
        12,
        true,
        false,
        true,
        palette::CHARCOAL,
    );
    // Dark exhaust nozzle cowling
    b.add_cylinder_between(
        Vec3::new(1.38, 0.14, 5.35),
        Vec3::new(1.38, 0.14, 5.78),
        0.52,
        0.44,
        12,
        false,
        true,
        true,
        palette::CHARCOAL,
    );
    // Vivid glowing cyan-white ion thruster cone (`alpha = 0.20`, reaches z = +6.25 -> ~13m length!)
    b.add_cylinder_between(
        Vec3::new(1.38, 0.14, 5.55),
        Vec3::new(1.38, 0.14, 6.25),
        0.37,
        0.16,
        12,
        false,
        true,
        true,
        palette::glow_cyan(0.20),
    );
    // White-hot inner ion core disc for high-contrast chase-cam bloom (`alpha = 0.12`)
    b.add_cylinder_between(
        Vec3::new(1.38, 0.14, 5.72),
        Vec3::new(1.38, 0.14, 6.32),
        0.21,
        0.08,
        10,
        false,
        true,
        true,
        palette::glow_neutral(0.12),
    );
    // Lower auxiliary vectoring ion thruster
    b.add_cylinder_between(
        Vec3::new(0.92, -0.44, 3.25),
        Vec3::new(0.92, -0.44, 5.45),
        0.34,
        0.29,
        10,
        true,
        true,
        true,
        palette::GUNMETAL,
    );
    b.add_cylinder_between(
        Vec3::new(0.92, -0.44, 5.35),
        Vec3::new(0.92, -0.44, 5.95),
        0.22,
        0.10,
        10,
        false,
        true,
        true,
        palette::glow_cyan(0.22),
    );

    b.mirror_range_x(sv, si);

    b.build()
}

/// `MeshId::DominionFighter` (`~11m` long along `-Z`, `~9.5m` wingspan).
/// Menacing angular twin-pylon aggressor interceptor: faceted armored central pod with
/// glowing crimson cockpit viewport (`alpha = 0.35`), twin forward-swept hexagonal bent
/// armored wing shields, chin cannons, and glowing crimson rear ion exhausts (`alpha = 0.20`).
pub fn build_dominion_fighter() -> MeshData {
    let mut b = MeshBuilder::with_capacity(880, 1520);

    // 1. Central angular faceted combat pod (z = -2.85 .. +3.2)
    let pod_rings = [
        xy_bevel_rect_ring(0.0, 0.0, -2.85, 0.65, 0.62, 0.25, 0.25),
        xy_bevel_rect_ring(0.0, 0.05, -1.65, 1.28, 1.15, 0.48, 0.45),
        xy_bevel_rect_ring(0.0, 0.05, 0.65, 1.42, 1.28, 0.52, 0.48),
        xy_bevel_rect_ring(0.0, 0.0, 2.35, 1.22, 1.08, 0.44, 0.40),
        xy_bevel_rect_ring(0.0, 0.0, 3.25, 0.85, 0.72, 0.30, 0.26),
    ];
    b.add_loft_rings(&pod_rings, true, true, palette::ARMOR_PRIMARY);

    // Recessed menacing glowing crimson cockpit viewport (`alpha = 0.35`) + dark frame spokes
    b.add_box(
        Vec3::new(0.0, 0.14, -2.72),
        Vec3::new(1.22, 0.72, 0.38),
        palette::CHARCOAL,
    );
    b.add_box(
        Vec3::new(0.0, 0.14, -2.84),
        Vec3::new(0.96, 0.44, 0.24),
        palette::glow_crimson(0.35),
    );
    // Vertical & horizontal viewport armor bars (classic TIE/interceptor framing)
    b.add_box(
        Vec3::new(0.0, 0.14, -2.94),
        Vec3::new(0.11, 0.54, 0.12),
        palette::CHARCOAL,
    );
    b.add_box(
        Vec3::new(0.0, 0.14, -2.94),
        Vec3::new(1.06, 0.09, 0.12),
        palette::CHARCOAL,
    );

    // Dorsal armored crest ridge
    b.add_tapered_box(
        Vec3::new(0.0, 1.28, -1.2),
        Vec2::new(0.55, 0.30),
        Vec3::new(0.0, 1.18, 2.5),
        Vec2::new(0.75, 0.38),
        palette::CHARCOAL,
    );

    // 2. Symmetrical components built on +X and mirrored cleanly to -X
    let sv = b.vertex_count();
    let si = b.index_count();

    // Underslung heavy chin blaster cannon
    b.add_cylinder_between(
        Vec3::new(0.56, -1.08, -4.35),
        Vec3::new(0.56, -0.96, -0.80),
        0.10,
        0.16,
        8,
        true,
        true,
        false,
        palette::GUNMETAL,
    );
    b.add_cylinder_between(
        Vec3::new(0.56, -1.08, -4.58),
        Vec3::new(0.56, -1.08, -4.28),
        0.11,
        0.11,
        8,
        true,
        false,
        true,
        palette::glow_crimson(0.30),
    );

    // Heavy armored horizontal wing pylon connecting pod to outer wing shield (`x = 1.25 .. 4.10`)
    b.add_tapered_box(
        Vec3::new(2.68, 0.0, -0.75),
        Vec2::new(2.95, 0.54),
        Vec3::new(2.68, 0.0, 1.35),
        Vec2::new(2.95, 0.66),
        palette::ARMOR_SECONDARY,
    );
    // Glowing crimson power conduit bar along pylon
    b.add_box(
        Vec3::new(2.68, 0.34, 0.30),
        Vec3::new(2.45, 0.10, 0.24),
        palette::glow_crimson(0.35),
    );

    // Aggressive forward-swept C-bent hexagonal armored wing shield (x = 3.95 .. 4.75, z = -5.8 .. +4.8)
    // Central vertical armored blade
    b.add_box(
        Vec3::new(4.42, 0.0, 0.05),
        Vec3::new(0.36, 1.75, 6.20),
        palette::CHARCOAL,
    );
    // Outer armor trim frame along central blade
    b.add_box(
        Vec3::new(4.62, 0.0, 0.05),
        Vec3::new(0.18, 0.56, 6.45),
        palette::ARMOR_PRIMARY,
    );

    // Upper & lower inward-bent dagger wing panels (sweeping sharply forward to z = -5.8!)
    for &sy in &[1.0f32, -1.0] {
        let tilt = Quat::from_rotation_z(sy * 0.42);
        // Dark solar-collector radiator wing slab
        b.add_box_rot(
            Vec3::new(4.06, sy * 1.56, -0.35),
            Vec3::new(0.24, 1.95, 7.60),
            tilt,
            palette::CHARCOAL,
        );
        // Forward-extending razor dagger armor rib reaching z = -5.75
        b.add_box_rot(
            Vec3::new(3.85, sy * 2.12, -1.65),
            Vec3::new(0.34, 0.42, 8.20),
            tilt,
            palette::ARMOR_PRIMARY,
        );
        // Rear beveled armored frame spar reaching z = +4.95
        b.add_box_rot(
            Vec3::new(4.10, sy * 1.55, 3.65),
            Vec3::new(0.32, 1.85, 2.40),
            tilt,
            palette::ARMOR_SECONDARY,
        );
        // Forward wingtip dagger laser prong + crimson glow emitter
        b.add_cylinder_between(
            Vec3::new(3.72, sy * 2.24, -5.85),
            Vec3::new(3.72, sy * 2.24, -3.50),
            0.08,
            0.15,
            6,
            true,
            false,
            false,
            palette::GUNMETAL,
        );
        b.add_cylinder_between(
            Vec3::new(3.72, sy * 2.24, -5.98),
            Vec3::new(3.72, sy * 2.24, -5.72),
            0.09,
            0.09,
            6,
            true,
            false,
            true,
            palette::glow_crimson(0.28),
        );
    }

    // Twin rear faceted crimson ion exhaust housings + glowing cores (`alpha = 0.20`, reaches z = +5.15)
    b.add_cylinder_between(
        Vec3::new(0.68, 0.0, 2.45),
        Vec3::new(0.68, 0.0, 4.45),
        0.56,
        0.46,
        8,
        true,
        true,
        false,
        palette::CHARCOAL,
    );
    b.add_cylinder_between(
        Vec3::new(0.68, 0.0, 4.30),
        Vec3::new(0.68, 0.0, 5.15),
        0.38,
        0.16,
        10,
        false,
        true,
        true,
        palette::glow_crimson(0.20),
    );

    b.mirror_range_x(sv, si);

    b.build()
}

/// `MeshId::CapitalCruiserHull` (`~420m` long along `-Z` from `+210` stern to `-210` bow,
/// `~170m` wide at stern, `~90m` tall from `-28` keel to `+62` bridge mast).
///
/// Includes a genuine **recessed open ventral/mid-hull landing hangar bay**
/// (`y = -16..+8`, `x = -28..+28` open side-to-side, `z = -20..+65`, centered near `(0, -10, +20)`)
/// lined with glowing holographic landing guide strips (`alpha = 0.25`) so starfighters can fly
/// straight inside and land on the flat `y = -16` deck!
pub fn build_capital_cruiser_hull() -> MeshData {
    let mut b = MeshBuilder::with_capacity(2200, 3800);

    // -------------------------------------------------------------------------
    // 1. FORWARD ARROWHEAD BOW WEDGE (`z = -210 .. -22`)
    //    Split into upper dorsal hull, dark recessed side trenches, and ventral keel.
    // -------------------------------------------------------------------------
    // Upper forward armored hull deck (`y = +4 .. +20`)
    let bow_upper = [
        xy_bevel_rect_ring(0.0, 6.0, -210.0, 10.0, 5.0, 3.0, 2.0),
        xy_bevel_rect_ring(0.0, 9.5, -140.0, 32.0, 8.5, 8.0, 3.0),
        xy_bevel_rect_ring(0.0, 13.0, -22.0, 58.0, 10.0, 12.0, 4.0),
    ];
    b.add_loft_rings(&bow_upper, true, true, palette::ARMOR_PRIMARY);

    // Lower forward ventral armored keel (`y = -24 .. -4`)
    let bow_lower = [
        xy_bevel_rect_ring(0.0, -4.5, -206.0, 9.0, 4.5, 3.0, 2.0),
        xy_bevel_rect_ring(0.0, -9.5, -135.0, 28.0, 8.5, 7.0, 3.0),
        xy_bevel_rect_ring(0.0, -16.0, -22.0, 52.0, 10.0, 10.0, 4.0),
    ];
    b.add_loft_rings(&bow_lower, true, true, palette::ARMOR_SECONDARY);

    // Dark recessed forward structural hull trench between upper & lower wedges
    let bow_trench = [
        xy_bevel_rect_ring(0.0, 0.5, -202.0, 8.5, 4.5, 2.0, 1.0),
        xy_bevel_rect_ring(0.0, 0.0, -130.0, 25.0, 6.0, 4.0, 1.5),
        xy_bevel_rect_ring(0.0, -1.5, -22.0, 46.0, 7.5, 6.0, 2.0),
    ];
    b.add_loft_rings(&bow_trench, false, true, palette::CHARCOAL);

    // Bold forward dorsal spinal armor ridge
    b.add_tapered_box(
        Vec3::new(0.0, 13.0, -196.0),
        Vec2::new(6.0, 4.0),
        Vec3::new(0.0, 24.5, -22.0),
        Vec2::new(22.0, 8.0),
        palette::TITANIUM,
    );

    // -------------------------------------------------------------------------
    // 2. MID-HULL OPEN RECESSED LANDING HANGAR BAY (`z = -22 .. +66`)
    //    Flat unobstructed hangar deck at `y = -16.0`, ceiling at `y = +8.0`,
    //    clear interior height `24m`, completely open on Port (-X) & Starboard (+X)!
    // -------------------------------------------------------------------------
    // Upper hangar roof & wide flanking armored overhang (`y = +8 .. +24`)
    let mid_roof = [
        xy_bevel_rect_ring(0.0, 16.0, -22.0, 58.0, 8.0, 10.0, 3.0),
        xy_bevel_rect_ring(0.0, 16.5, 66.0, 74.0, 8.5, 12.0, 3.0),
    ];
    b.add_loft_rings(&mid_roof, true, true, palette::ARMOR_PRIMARY);

    // Lower hangar deck floor slab (`y = -28 .. -16`, strictly flat landing deck at `y = -16.0`!)
    let mid_floor = [
        xy_bevel_rect_ring(0.0, -22.0, -22.0, 52.0, 6.0, 8.0, 2.0),
        xy_bevel_rect_ring(0.0, -22.0, 66.0, 66.0, 6.0, 10.0, 2.0),
    ];
    b.add_loft_rings(&mid_floor, true, true, palette::ARMOR_SECONDARY);

    // Dark flat industrial hangar deck tarmac overlay (`y = -16.0 .. -15.6`, `x = -46..+46`, `z = -18..+62`)
    b.add_box(
        Vec3::new(0.0, -15.8, 22.0),
        Vec3::new(92.0, 0.4, 80.0),
        palette::CHARCOAL,
    );

    // Glowing holographic hangar deck landing strips & overhead guidance rails (`alpha = 0.25`)
    let sv = b.vertex_count();
    let si = b.index_count();
    // Longitudinal deck runway guidance rails
    b.add_box(
        Vec3::new(22.0, -15.45, 22.0),
        Vec3::new(2.2, 0.35, 72.0),
        palette::glow_neutral(0.25),
    );
    // Transverse approach threshold glow strips at hangar side mouths (x = +/-44)
    b.add_box(
        Vec3::new(43.5, -15.45, 22.0),
        Vec3::new(1.8, 0.35, 64.0),
        palette::glow_neutral(0.22),
    );
    // Overhead hangar ceiling guide strip
    b.add_box(
        Vec3::new(22.0, 7.65, 22.0),
        Vec3::new(2.0, 0.50, 68.0),
        palette::glow_neutral(0.28),
    );
    // Heavy structural corner hangar arch buttresses at z = -19 and z = +63 (clear of x = -28..+28 & wide side mouth!)
    b.add_box(
        Vec3::new(47.0, -4.0, -18.5),
        Vec3::new(8.0, 24.0, 7.0),
        palette::GUNMETAL,
    );
    b.add_box(
        Vec3::new(56.0, -4.0, 62.5),
        Vec3::new(10.0, 24.0, 7.0),
        palette::GUNMETAL,
    );
    b.mirror_range_x(sv, si);

    // Centerline deck touchdown chevron strips (at x = 0, z = +4, +22, +40) + center landing ring
    for &z in &[4.0f32, 22.0, 40.0] {
        b.add_box(
            Vec3::new(0.0, -15.45, z),
            Vec3::new(14.0, 0.30, 1.8),
            palette::glow_neutral(0.25),
        );
    }
    b.add_torus(
        Vec3::new(0.0, -15.45, 22.0),
        Vec3::Y,
        11.5,
        0.45,
        24,
        6,
        palette::glow_neutral(0.24),
    );
    // Illuminated vertical hangar bay containment force-field gate posts along port/starboard mouths
    let sv = b.vertex_count();
    let si = b.index_count();
    b.add_box(
        Vec3::new(47.2, -4.0, -14.8),
        Vec3::new(1.6, 22.0, 1.6),
        palette::glow_neutral(0.24),
    );
    b.add_box(
        Vec3::new(56.2, -4.0, 58.8),
        Vec3::new(1.6, 22.0, 1.6),
        palette::glow_neutral(0.24),
    );
    b.mirror_range_x(sv, si);

    // -------------------------------------------------------------------------
    // 3. STERN MAIN ARMORED HULL (`z = +66 .. +196`, widens to 170m at z = +155!)
    // -------------------------------------------------------------------------
    let stern_upper = [
        xy_bevel_rect_ring(0.0, 14.0, 66.0, 74.0, 11.0, 12.0, 4.0),
        xy_bevel_rect_ring(0.0, 15.0, 154.0, 85.0, 12.0, 14.0, 4.0),
        xy_bevel_rect_ring(0.0, 12.0, 196.0, 70.0, 11.0, 10.0, 4.0),
    ];
    b.add_loft_rings(&stern_upper, true, true, palette::ARMOR_PRIMARY);

    let stern_lower = [
        xy_bevel_rect_ring(0.0, -16.0, 66.0, 66.0, 12.0, 10.0, 4.0),
        xy_bevel_rect_ring(0.0, -15.0, 154.0, 76.0, 13.0, 12.0, 4.0),
        xy_bevel_rect_ring(0.0, -12.0, 196.0, 64.0, 11.0, 10.0, 4.0),
    ];
    b.add_loft_rings(&stern_lower, true, true, palette::ARMOR_SECONDARY);

    // Recessed stern side mechanical trench (`y = -5 .. +5`)
    let stern_trench = [
        xy_bevel_rect_ring(0.0, 0.0, 66.0, 64.0, 9.0, 8.0, 2.0),
        xy_bevel_rect_ring(0.0, 0.0, 154.0, 74.0, 9.5, 8.0, 2.0),
        xy_bevel_rect_ring(0.0, 0.0, 196.0, 62.0, 9.0, 8.0, 2.0),
    ];
    b.add_loft_rings(&stern_trench, true, true, palette::CHARCOAL);

    // -------------------------------------------------------------------------
    // 4. MULTI-TIERED DORSAL SUPERSTRUCTURE & ELEVATED COMMAND BRIDGE TOWER
    //    Reaches `y = +62m` -> total hull height `-28 .. +62 = 90m`!
    // -------------------------------------------------------------------------
    // Tier 1 Armored Citadel Deck (`z = +16 .. +166`, `y = +22 .. +33`)
    b.add_tapered_box(
        Vec3::new(0.0, 27.5, 16.0),
        Vec2::new(48.0, 11.0),
        Vec3::new(0.0, 28.0, 166.0),
        Vec2::new(82.0, 12.0),
        palette::ARMOR_SECONDARY,
    );
    // Tier 2 Command Deck (`z = +62 .. +160`, `y = +33 .. +42`)
    b.add_tapered_box(
        Vec3::new(0.0, 37.5, 62.0),
        Vec2::new(34.0, 9.0),
        Vec3::new(0.0, 38.0, 160.0),
        Vec2::new(56.0, 10.0),
        palette::ARMOR_PRIMARY,
    );
    // Elevated Bridge Superstructure Neck (`z = +112 .. +146`, `y = +41 .. +51`)
    b.add_tapered_box(
        Vec3::new(0.0, 46.0, 112.0),
        Vec2::new(20.0, 11.0),
        Vec3::new(0.0, 46.0, 148.0),
        Vec2::new(26.0, 11.0),
        palette::GUNMETAL,
    );
    // Iconic Wide Hammerhead Command Bridge Module (`z = +104 .. +142`, `y = +49 .. +58`, width `58m`)
    b.add_tapered_box(
        Vec3::new(0.0, 53.5, 104.0),
        Vec2::new(54.0, 8.5),
        Vec3::new(0.0, 54.0, 142.0),
        Vec2::new(60.0, 9.5),
        palette::ARMOR_PRIMARY,
    );
    // Glowing panoramic Command Bridge forward viewport strip (`alpha = 0.25`)
    b.add_box(
        Vec3::new(0.0, 53.5, 103.5),
        Vec3::new(42.0, 2.4, 1.5),
        palette::glow_neutral(0.25),
    );
    // Dorsal twin shield-sensor communications crest towers atop bridge (top = y +62.0)
    let sv = b.vertex_count();
    let si = b.index_count();
    b.add_box(
        Vec3::new(16.0, 59.8, 124.0),
        Vec3::new(6.0, 4.4, 8.0),
        palette::TITANIUM,
    );
    b.mirror_range_x(sv, si);
    // Central communications spine atop bridge
    b.add_box(
        Vec3::new(0.0, 60.0, 128.0),
        Vec3::new(4.0, 4.0, 18.0),
        palette::CHARCOAL,
    );

    // -------------------------------------------------------------------------
    // 5. FIVE COLOSSAL GLOWING REAR MAIN ION ENGINE BELLS (`alpha = 0.15`)
    //    + FOUR SECONDARY VENTRAL THRUSTERS (stern `z = +194 .. +210`)
    // -------------------------------------------------------------------------
    // Center primary massive ion bell (`x = 0, y = 0`)
    add_cruiser_engine_bell(&mut b, Vec3::new(0.0, 0.0, 194.0), 13.5, 16.0, 0.15);

    // Port & Starboard mirrored engines, flank trenches, glowing window bands, and turbolaser barbettes
    let sv = b.vertex_count();
    let si = b.index_count();

    // Inner-flank colossal main engine bell (`x = ±30, y = 0`)
    add_cruiser_engine_bell(&mut b, Vec3::new(30.0, 0.0, 194.0), 12.2, 15.5, 0.15);
    // Outer-flank heavy main engine bell (`x = ±53, y = +6`) -> total 5 colossal main engine bells!
    add_cruiser_engine_bell(&mut b, Vec3::new(53.0, 6.0, 192.0), 9.2, 14.0, 0.15);
    // Two secondary ventral maneuvering thrusters per side (4 total)
    add_cruiser_engine_bell(&mut b, Vec3::new(18.0, -14.5, 194.0), 4.8, 10.0, 0.22);
    add_cruiser_engine_bell(&mut b, Vec3::new(44.0, -12.5, 193.0), 4.4, 9.5, 0.22);

    // Glowing side hull viewport ribbon strips along bow & stern trenches (`alpha = 0.35`)
    b.add_box_rot(
        Vec3::new(26.5, 0.0, -112.0),
        Vec3::new(1.8, 2.2, 130.0),
        Quat::from_rotation_y(-0.24),
        palette::glow_neutral(0.35),
    );
    b.add_box(
        Vec3::new(75.5, 0.5, 128.0),
        Vec3::new(2.0, 2.6, 82.0),
        palette::glow_neutral(0.35),
    );

    // Heavy armored broadside turbolaser barbettes along port/starboard hull edges (3 per side = 6 total)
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
        // Twin heavy turbolaser barrels pointing outward-forward
        b.add_cylinder_between(
            Vec3::new(tx + 1.4, ty + 1.5, tz - 11.0),
            Vec3::new(tx + 1.4, ty + 1.5, tz - 2.0),
            0.85,
            1.15,
            6,
            true,
            false,
            false,
            palette::CHARCOAL,
        );
        b.add_cylinder_between(
            Vec3::new(tx - 1.4, ty + 1.5, tz - 11.0),
            Vec3::new(tx - 1.4, ty + 1.5, tz - 2.0),
            0.85,
            1.15,
            6,
            true,
            false,
            false,
            palette::CHARCOAL,
        );
    }

    b.mirror_range_x(sv, si);

    b.build()
}

fn add_cruiser_engine_bell(
    b: &mut MeshBuilder,
    origin: Vec3,
    radius: f32,
    length: f32,
    glow_alpha: f32,
) {
    // Heavy outer armored thruster bell shroud extending toward +Z
    b.add_cylinder_between(
        origin,
        origin + Vec3::new(0.0, 0.0, length * 0.72),
        radius * 0.88,
        radius,
        14,
        true,
        true,
        true,
        palette::CHARCOAL,
    );
    // Metallic inner expansion lip ring
    b.add_cylinder_between(
        origin + Vec3::new(0.0, 0.0, length * 0.62),
        origin + Vec3::new(0.0, 0.0, length * 0.78),
        radius * 1.02,
        radius * 0.94,
        14,
        false,
        true,
        true,
        palette::GUNMETAL,
    );
    // Blazing HDR ion plasma exhaust core cone (`alpha = 0.15`)
    b.add_cylinder_between(
        origin + Vec3::new(0.0, 0.0, length * 0.58),
        origin + Vec3::new(0.0, 0.0, length),
        radius * 0.74,
        radius * 0.42,
        14,
        false,
        true,
        true,
        palette::glow_neutral(glow_alpha),
    );
}

/// `MeshId::CapitalSubsystem` (`~24m` scale, centered around origin `[-12..+12]`).
/// Armored geodesic shield-generator / reactor housing with exposed blazing core sphere
/// and intersecting containment glow rings (`alpha = 0.20`) so orbital targets pop visually!
pub fn build_capital_subsystem() -> MeshData {
    let mut b = MeshBuilder::with_capacity(680, 1280);

    // 1. Armored octagonal mounting base collar (`y = -9.5 .. -5.5`)
    b.add_prism_y(
        Vec2::ZERO,
        -9.5,
        -5.5,
        11.2,
        9.4,
        8,
        PI / 8.0,
        true,
        true,
        false,
        palette::CHARCOAL,
    );

    // 2. Exposed glowing geodesic energy reactor core (`radius = 6.2m`, `alpha = 0.20`)
    b.add_icosphere(
        Vec3::new(0.0, 0.5, 0.0),
        6.2,
        1,
        false,
        |_| 1.0,
        |_, _| palette::glow_neutral(0.20),
    );

    // 3. Two intersecting tilted glowing plasma containment torus rings (`radius ~10.4m`, `alpha = 0.20`)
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

    // 4. Four armored exterior protective cage ribs arching over the core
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

    // 5. Dorsal emitter pinnacle cap (reaches y = +12.2 -> ~24m diameter & height!)
    b.add_prism_y(
        Vec2::ZERO,
        9.2,
        12.2,
        2.6,
        0.9,
        8,
        0.0,
        true,
        true,
        false,
        palette::TITANIUM,
    );

    b.build()
}

/// `MeshId::HoverTank` (`~10m` long along `-Z`, `~6.5m` wide).
/// Sleek low-profile sci-fi repulsor battle tank with sloped armored hull, side repulsor
/// glow pods (`alpha = 0.30`), and dorsal heavy plasma turret barrel.
pub fn build_hover_tank() -> MeshData {
    let mut b = MeshBuilder::with_capacity(780, 1380);

    // 1. Sloped wedge main armored hull (`z = -4.6 .. +4.7`, `y = 0.55 .. 2.05`)
    let hull_rings = [
        xy_bevel_rect_ring(0.0, 1.05, -4.55, 1.45, 0.42, 0.35, 0.16),
        xy_bevel_rect_ring(0.0, 1.25, -2.20, 2.25, 0.65, 0.55, 0.24),
        xy_bevel_rect_ring(0.0, 1.38, 1.60, 2.45, 0.72, 0.58, 0.24),
        xy_bevel_rect_ring(0.0, 1.32, 4.70, 2.05, 0.64, 0.48, 0.22),
    ];
    b.add_loft_rings(&hull_rings, true, true, palette::ARMOR_PRIMARY);

    // Dark recessed forward driver viewport slit (-Z)
    b.add_box(
        Vec3::new(0.0, 1.56, -3.45),
        Vec3::new(1.55, 0.26, 0.65),
        palette::CANOPY_GLASS,
    );

    // Rear angled reactor deck housing
    b.add_tapered_box(
        Vec3::new(0.0, 2.05, 1.95),
        Vec2::new(2.85, 0.58),
        Vec3::new(0.0, 1.90, 4.55),
        Vec2::new(2.55, 0.46),
        palette::CHARCOAL,
    );

    // 2. Symmetrical forward armored glacis forks, side repulsor-lift pods & glowing vents (mirrored +/-X)
    let sv = b.vertex_count();
    let si = b.index_count();

    // Forward armored twin prow fork extending to z = -5.20
    b.add_tapered_box(
        Vec3::new(1.42, 0.85, -5.20),
        Vec2::new(0.68, 0.34),
        Vec3::new(1.58, 1.05, -2.10),
        Vec2::new(1.05, 0.64),
        palette::ARMOR_SECONDARY,
    );

    // Flared side repulsor-lift skirt pod (`x = 2.25 .. 3.25` -> total width `6.5m`!)
    b.add_tapered_box(
        Vec3::new(2.65, 0.92, -3.45),
        Vec2::new(1.05, 0.78),
        Vec3::new(2.72, 0.96, 3.65),
        Vec2::new(1.12, 0.92),
        palette::ARMOR_SECONDARY,
    );
    // Dark skirt underside bumper
    b.add_box(
        Vec3::new(2.70, 0.48, 0.10),
        Vec3::new(0.95, 0.26, 6.45),
        palette::CHARCOAL,
    );
    // Glowing side & underside repulsor-lift energy strips (`alpha = 0.30`)
    b.add_box(
        Vec3::new(3.22, 0.72, 0.10),
        Vec3::new(0.14, 0.22, 5.65),
        palette::glow_neutral(0.30),
    );
    b.add_box(
        Vec3::new(2.70, 0.36, 0.10),
        Vec3::new(0.68, 0.12, 5.80),
        palette::glow_neutral(0.28),
    );

    // Rear glowing twin engine thruster exhausts
    b.add_box(
        Vec3::new(0.92, 1.38, 4.78),
        Vec3::new(0.88, 0.42, 0.22),
        palette::glow_neutral(0.30),
    );

    // Side turret cheek sponsons / rocket pod blisters
    b.add_box(
        Vec3::new(1.56, 2.45, 0.35),
        Vec3::new(0.62, 0.64, 1.85),
        palette::GUNMETAL,
    );

    b.mirror_range_x(sv, si);

    // 3. Sleek beveled dorsal plasma battle turret (`y = 2.0 .. 3.05`) + long heavy cannon barrel
    let turret_rings = [
        xy_bevel_rect_ring(0.0, 2.45, -1.65, 0.95, 0.42, 0.28, 0.16),
        xy_bevel_rect_ring(0.0, 2.52, -0.35, 1.38, 0.52, 0.36, 0.18),
        xy_bevel_rect_ring(0.0, 2.52, 1.65, 1.42, 0.52, 0.36, 0.18),
        xy_bevel_rect_ring(0.0, 2.46, 2.55, 1.15, 0.44, 0.30, 0.16),
    ];
    b.add_loft_rings(&turret_rings, true, true, palette::ARMOR_PRIMARY);

    // Turret commander optic cupola
    b.add_prism_y(
        Vec2::new(0.0, 0.85),
        2.95,
        3.35,
        0.58,
        0.48,
        8,
        0.0,
        false,
        true,
        false,
        palette::TITANIUM,
    );

    // Heavy armored plasma cannon mantlet & long barrel extending forward to z = -5.6
    b.add_box(
        Vec3::new(0.0, 2.48, -1.95),
        Vec3::new(0.95, 0.66, 0.95),
        palette::CHARCOAL,
    );
    b.add_cylinder_between(
        Vec3::new(0.0, 2.48, -5.55),
        Vec3::new(0.0, 2.48, -1.80),
        0.22,
        0.30,
        10,
        true,
        false,
        true,
        palette::GUNMETAL,
    );
    // Glowing plasma rail accelerator strips flanking cannon barrel (`alpha = 0.35`)
    let sv = b.vertex_count();
    let si = b.index_count();
    b.add_box(
        Vec3::new(0.28, 2.48, -3.95),
        Vec3::new(0.11, 0.14, 2.85),
        palette::glow_neutral(0.35),
    );
    b.mirror_range_x(sv, si);
    // Flared muzzle brake
    b.add_cylinder_between(
        Vec3::new(0.0, 2.48, -5.80),
        Vec3::new(0.0, 2.48, -5.30),
        0.30,
        0.24,
        10,
        true,
        true,
        false,
        palette::CHARCOAL,
    );

    b.build()
}
