//! Unified exact solid colliders for structures, architecture, Hover Tanks, Starfighters,
//! Capital Cruisers (with hollow open hangar bay), and orbital asteroids.

use crate::math::{Quat, QuatExt, Vec3, clamp};
use crate::physics::primitives::{
    Contact, Obb, local_segment_box_contact, local_sphere_box_contact, ray_sphere,
    sphere_sphere_contact,
};
use crate::types::{Faction, MeshId};
use crate::world::{
    ArchBoxKind, CapitalShip, HoverTank, NaturalObstacle, NaturalObstacleKind, Starfighter,
    StructureProp, World,
};

/// Static composite local-space solid OBB boxes for `MeshId::CapitalCruiserHull` (`420m x 170m x 90m`),
/// leaving the mid-hull Port/Starboard landing hangar (`x in -43..+43, y in -15.5..+8.0, z in -15..+59`)
/// 100% open and flyable for Starfighters!
const CRUISER_SOLID_BOXES: [([f32; 3], [f32; 3]); 11] = [
    // 1. Forward bow mid-section (`z = -140..-22`)
    ([-52.0, -24.0, -140.0], [52.0, 22.0, -22.0]),
    // 2. Forward bow arrowhead tip (`z = -210..-140`)
    ([-26.0, -14.0, -210.0], [26.0, 16.0, -140.0]),
    // 3. Mid-hull hangar ceiling roof & overhang (`y = +8.0..+26.0`, `z = -22..+66`)
    ([-68.0, 8.0, -22.0], [68.0, 26.0, 66.0]),
    // 4. Mid-hull hangar deck floor slab (`y = -28.0..-15.5`, `z = -22..+66`)
    ([-56.0, -28.0, -22.0], [56.0, -15.5, 66.0]),
    // 5. Stern main armored hull & aft hangar bulkhead (`z = +66..+208`)
    ([-82.0, -26.0, 66.0], [82.0, 26.0, 208.0]),
    // 6. Dorsal citadel superstructure (`y = +22..+42`, `z = +16..+166`)
    ([-40.0, 22.0, 16.0], [40.0, 42.0, 166.0]),
    // 7. Command bridge tower & hammerhead (`y = +41..+62`, `z = +104..+148`)
    ([-30.0, 41.0, 104.0], [30.0, 62.0, 148.0]),
    // 8-11. Four hangar mouth corner arch buttresses (matching `ships.rs:536-545`)
    ([-52.0, -15.5, -22.0], [-43.0, 8.0, -15.0]),
    ([43.0, -15.5, -22.0], [52.0, 8.0, -15.0]),
    ([-62.0, -15.5, 59.0], [-51.0, 8.0, 66.0]),
    ([51.0, -15.5, 59.0], [62.0, 8.0, 66.0]),
];

/// Infantry-only invisible mag-con hangar containment fields at Port/Starboard mouths (`x = ±42m`)
/// so troopers on foot cannot walk off the hangar deck into space while Starfighters pass freely.
const HANGAR_INFANTRY_CONTAINMENT: [([f32; 3], [f32; 3]); 2] = [
    ([-48.0, -15.5, -22.0], [-42.0, 8.0, 66.0]),
    ([42.0, -15.5, -22.0], [48.0, 8.0, 66.0]),
];

/// Airtight walkable interior walls, split hangar bulkheads, floor slabs, and ceiling slabs
/// shared verbatim between cruiser interior physics (`cruiser_capsule_contact`,
/// `raycast_cruiser_interior`) and procedural interior rendering (PRD 024).
pub const CRUISER_INTERIOR_WALLS: [([f32; 3], [f32; 3]); 34] = [
    // Forward hangar bulkhead (`z = -23.5..-22.0`) split around 10m x 7m doorway (`x in -5..+5, y in -15.5..-8.5`)
    ([-52.0, -15.5, -23.5], [-5.0, 8.0, -22.0]),
    ([5.0, -15.5, -23.5], [52.0, 8.0, -22.0]),
    ([-5.0, -8.5, -23.5], [5.0, 8.0, -22.0]),
    // Aft hangar bulkhead (`z = +66.0..+67.5`) split around 10m x 7m doorway (`x in -5..+5, y in -15.5..-8.5`)
    ([-62.0, -15.5, 66.0], [-5.0, 8.0, 67.5]),
    ([5.0, -15.5, 66.0], [62.0, 8.0, 67.5]),
    ([-5.0, -8.5, 66.0], [5.0, 8.0, 67.5]),
    // Fore Wing floor & ceiling slabs (`y = -15.5` deck, `y = -7.5` ceiling -> 8.0m clear height)
    ([-34.0, -24.0, -114.0], [34.0, -15.5, -22.0]),
    ([-34.0, -7.5, -114.0], [34.0, 22.0, -22.0]),
    // Main Fore Corridor walls (`x = ±10`, `z = -80..-22`) with 10m x 7m side arches at `z = -60..-50`
    ([-11.5, -15.5, -50.0], [-10.0, -7.5, -22.0]),
    ([-11.5, -15.5, -80.0], [-10.0, -7.5, -60.0]),
    ([-11.5, -8.5, -60.0], [-10.0, -7.5, -50.0]),
    ([10.0, -15.5, -50.0], [11.5, -7.5, -22.0]),
    ([10.0, -15.5, -80.0], [11.5, -7.5, -60.0]),
    ([10.0, -8.5, -60.0], [11.5, -7.5, -50.0]),
    // Port Fore Shield Generator Chamber (`x in -32..-10, z in -72..-38`)
    ([-34.0, -15.5, -74.0], [-32.0, -7.5, -36.5]),
    ([-34.0, -15.5, -38.0], [-10.0, -7.5, -36.5]),
    ([-34.0, -15.5, -73.5], [-10.0, -7.5, -72.0]),
    // Starboard Fore Turret Mainframe Chamber (`x in +10..+32, z in -72..-38`)
    ([32.0, -15.5, -74.0], [34.0, -7.5, -36.5]),
    ([10.0, -15.5, -38.0], [34.0, -7.5, -36.5]),
    ([10.0, -15.5, -73.5], [34.0, -7.5, -72.0]),
    // Forward Command Vault (`x in -18..+18, z in -112..-80`, Bridge Core)
    ([-20.0, -15.5, -114.0], [20.0, -7.5, -112.0]),
    ([-20.0, -15.5, -114.0], [-18.0, -7.5, -78.5]),
    ([18.0, -15.5, -114.0], [20.0, -7.5, -78.5]),
    ([-20.0, -15.5, -80.0], [-10.0, -7.5, -78.5]),
    ([10.0, -15.5, -80.0], [20.0, -7.5, -78.5]),
    // Aft Reactor Wing floor & ceiling slabs (`z = +66..+132`)
    ([-26.0, -24.0, 66.0], [26.0, -15.5, 134.0]),
    ([-26.0, -7.5, 66.0], [26.0, 26.0, 134.0]),
    // Aft Armored Corridor walls (`x = ±10`, `z = +66..+86`)
    ([-11.5, -15.5, 66.0], [-10.0, -7.5, 86.0]),
    ([10.0, -15.5, 66.0], [11.5, -7.5, 86.0]),
    // Stern Engine Reactor Bay (`x in -24..+24, z in +86..+132`)
    ([-26.0, -15.5, 84.5], [-10.0, -7.5, 86.0]),
    ([10.0, -15.5, 84.5], [26.0, -7.5, 86.0]),
    ([-26.0, -15.5, 84.5], [-24.0, -7.5, 134.0]),
    ([24.0, -15.5, 84.5], [26.0, -7.5, 134.0]),
    ([-26.0, -15.5, 132.0], [26.0, -7.5, 134.0]),
];

/// Waist-high interior tactical cover barriers (`height = 1.25m`, `y in -15.5..-14.25`).
pub const CRUISER_INTERIOR_COVER: [([f32; 3], [f32; 3]); 8] = [
    ([-6.5, -15.5, -35.0], [-2.5, -14.25, -33.2]),
    ([2.5, -15.5, -51.0], [6.5, -14.25, -49.2]),
    ([-6.5, -15.5, -67.0], [-2.5, -14.25, -65.2]),
    ([-11.0, -15.5, -91.0], [-7.0, -14.25, -89.2]),
    ([7.0, -15.5, -91.0], [11.0, -14.25, -89.2]),
    ([2.5, -15.5, 75.0], [6.5, -14.25, 76.8]),
    ([-13.0, -15.5, 97.0], [-9.0, -14.25, 98.8]),
    ([9.0, -15.5, 97.0], [13.0, -14.25, 98.8]),
];

/// Solid core housing colliders around the 4 internal subsystem cores (`[Shield, Bridge, Engines, Turrets]`).
pub const CRUISER_CORE_COLLIDERS: [([f32; 3], [f32; 3]); 4] = [
    ([-25.5, -15.5, -57.5], [-20.5, -7.5, -52.5]),
    ([-3.2, -15.5, -103.2], [3.2, -7.5, -96.8]),
    ([-4.2, -15.5, 108.5], [4.2, -7.5, 115.5]),
    ([20.5, -15.5, -57.5], [25.5, -7.5, -52.5]),
];

/// Exact oriented OBB for a static `StructureProp` matching its procedural mesh.
#[inline]
pub fn structure_obb(prop: &StructureProp) -> Obb {
    match prop.mesh {
        MeshId::Bunker => Obb::from_center_half(
            prop.position + Vec3::new(0.0, 2.75, 0.0),
            Vec3::new(8.0, 2.8, 6.0),
            prop.rotation,
        ),
        MeshId::Tower => Obb::from_center_half(
            prop.position + Vec3::new(0.0, 13.0, 0.0),
            Vec3::new(4.1, 13.0, 4.1),
            prop.rotation,
        ),
        MeshId::Cube => Obb::from_center_half(prop.position, prop.scale * 0.5, prop.rotation),
        MeshId::Asteroid => {
            let h = prop.scale * 0.62;
            Obb::from_center_half(
                prop.position,
                Vec3::new(h.x.max(2.0), h.y.max(1.8), h.z.max(2.0)),
                prop.rotation,
            )
        }
        _ => Obb::from_center_half(
            (prop.aabb.min + prop.aabb.max) * 0.5,
            (prop.aabb.max - prop.aabb.min) * 0.5,
            Quat::IDENTITY,
        ),
    }
}

/// Exact oriented hull OBB for a `HoverTank` (`10m x 6.5m`), extending through its repulsor
/// cushion to ground level so troopers slide around the hull (or jump atop it) and never walk under.
#[inline]
pub fn hover_tank_obb(tank: &HoverTank) -> Obb {
    let rot = Quat::from_euler_yxz(
        tank.yaw,
        tank.slope_pitch,
        tank.slope_roll + tank.visual_bank,
    );
    let center = tank.position + rot.mul_vec3(Vec3::new(0.0, 0.45, -0.15));
    Obb::from_center_half(center, Vec3::new(3.15, 1.90, 4.75), rot)
}

/// Composite 2-OBB hull collider (fuselage + wings) for a `Starfighter` matching visual geometry.
/// When parked or hovering slowly, extends downward to the deck/pad so infantry cannot clip beneath.
#[inline]
pub fn starfighter_obbs(ship: &Starfighter) -> [Obb; 2] {
    let inv = ship.rotation.conjugate();
    let grounded_hull = ship.pilot == crate::world::PilotKind::Parked || ship.speed < 25.0;
    let belly_min_y = if grounded_hull { -2.45 } else { -1.25 };
    if ship.chassis_faction == Faction::Dominion {
        // Dominion twin-pylon aggressor (`11m` long, `9.5m` wide, `4.4m` wing-shield height)
        [
            Obb::from_local_min_max(
                ship.position,
                ship.rotation,
                inv,
                Vec3::new(-1.55, belly_min_y, -3.2),
                Vec3::new(1.55, 1.35, 3.6),
            ),
            Obb::from_local_min_max(
                ship.position,
                ship.rotation,
                inv,
                Vec3::new(-4.55, belly_min_y.min(-1.85), -4.6),
                Vec3::new(4.55, 1.85, 4.4),
            ),
        ]
    } else {
        // Vanguard X-wing needle starfighter (`13m` long, `11m` wide, `3.0m` wing height)
        [
            Obb::from_local_min_max(
                ship.position,
                ship.rotation,
                inv,
                Vec3::new(-1.55, belly_min_y, -6.4),
                Vec3::new(1.55, 1.35, 5.4),
            ),
            Obb::from_local_min_max(
                ship.position,
                ship.rotation,
                inv,
                Vec3::new(-5.15, belly_min_y.min(-1.35), -0.2),
                Vec3::new(5.15, 1.35, 4.2),
            ),
        ]
    }
}

/// Evaluates `CapitalShip` carved interior + hangar OBBs against an upright infantry capsule.
/// Splits the forward (`z = -22`) and aft (`z = +66`) bulkheads around the open `10m x 7m`
/// doorways and enforces airtight containment along all Fore/Aft corridors, chambers, cover & cores.
#[inline(never)]
pub fn cruiser_capsule_contact(
    ship: &CapitalShip,
    base: Vec3,
    height: f32,
    radius: f32,
    include_hangar_containment: bool,
) -> Option<Contact> {
    if base.distance_squared(ship.position) > 250.0 * 250.0 {
        return None;
    }
    let inv = ship.rotation.conjugate();
    let r = radius.min(height * 0.5);
    let a = inv.mul_vec3(base + Vec3::new(0.0, r, 0.0) - ship.position);
    let b = inv.mul_vec3(base + Vec3::new(0.0, (height - r).max(r), 0.0) - ship.position);

    let mut best: Option<Contact> = None;
    let mut test_slice = |boxes: &[([f32; 3], [f32; 3])]| {
        for &(mn, mx) in boxes {
            if let Some(c) =
                local_segment_box_contact(a, b, r, Vec3::from_array(mn), Vec3::from_array(mx))
                && best.is_none_or(|cur| c.depth > cur.depth)
            {
                best = Some(c);
            }
        }
    };
    // Hangar roof, hangar floor, and 4 corner hangar arch buttresses
    test_slice(&CRUISER_SOLID_BOXES[2..4]);
    test_slice(&CRUISER_SOLID_BOXES[7..11]);
    // Carved interior walls/floors/ceilings, cover barriers, and core housings
    test_slice(&CRUISER_INTERIOR_WALLS);
    test_slice(&CRUISER_INTERIOR_COVER);
    test_slice(&CRUISER_CORE_COLLIDERS);
    if include_hangar_containment {
        test_slice(&HANGAR_INFANTRY_CONTAINMENT);
    }
    best.map(|c| Contact {
        normal: ship.rotation.mul_vec3(c.normal).normalize_or_zero(),
        depth: c.depth,
    })
}

/// Evaluates `CapitalShip` composite hull OBBs against a sphere (for Starfighters).
/// Never includes infantry containment fields so Starfighters fly cleanly in/out of the hangar bay!
#[inline(never)]
pub fn cruiser_sphere_contact(ship: &CapitalShip, center: Vec3, radius: f32) -> Option<Contact> {
    if center.distance_squared(ship.position) > (245.0 + radius).powi(2) {
        return None;
    }
    let inv = ship.rotation.conjugate();
    let lp = inv.mul_vec3(center - ship.position);
    let mut best: Option<Contact> = None;
    for &(mn, mx) in &CRUISER_SOLID_BOXES {
        if let Some(c) =
            local_sphere_box_contact(lp, radius, Vec3::from_array(mn), Vec3::from_array(mx))
            && best.is_none_or(|b| c.depth > b.depth)
        {
            best = Some(c);
        }
    }
    best.map(|c| Contact {
        normal: ship.rotation.mul_vec3(c.normal).normalize_or_zero(),
        depth: c.depth,
    })
}

/// Raycast (or Minkowski swept-sphere when `inflate > 0`) against a `CapitalShip`'s composite hull.
#[inline(never)]
pub fn raycast_cruiser_hull(
    ship: &CapitalShip,
    origin: Vec3,
    dir: Vec3,
    max_t: f32,
    inflate: f32,
) -> Option<(f32, Vec3)> {
    let inv = ship.rotation.conjugate();
    let lo = inv.mul_vec3(origin - ship.position);
    let ld = inv.mul_vec3(dir);
    let pad = Vec3::splat(inflate);

    // Coarse outer hull AABB broadphase (`[-90..+90, -32..+68, -216..+214]`)
    crate::world::architecture::ray_aabb_with_normal(
        Vec3::new(-90.0, -32.0, -216.0) - pad,
        Vec3::new(90.0, 68.0, 214.0) + pad,
        lo,
        ld,
        max_t,
    )?;

    let mut best_t = max_t;
    let mut best_n = Vec3::Y;
    let mut hit = false;
    for &(mn, mx) in &CRUISER_SOLID_BOXES {
        if let Some((t, ln)) = crate::world::architecture::ray_aabb_with_normal(
            Vec3::from_array(mn) - pad,
            Vec3::from_array(mx) + pad,
            lo,
            ld,
            best_t,
        ) && t < best_t
        {
            best_t = t;
            best_n = ship.rotation.mul_vec3(ln).normalize_or_zero();
            hit = true;
        }
    }
    hit.then_some((best_t, best_n))
}

/// Raycast (or Minkowski swept-sphere when `inflate > 0`) against a `CapitalShip`'s carved
/// walkable interior corridors, bulkheads, cover barriers, and optional core housings.
#[inline(never)]
pub fn raycast_cruiser_interior(
    ship: &CapitalShip,
    origin: Vec3,
    dir: Vec3,
    max_t: f32,
    inflate: f32,
    include_cores: bool,
) -> Option<(f32, Vec3)> {
    let inv = ship.rotation.conjugate();
    let lo = inv.mul_vec3(origin - ship.position);
    let ld = inv.mul_vec3(dir);
    let pad = Vec3::splat(inflate);

    crate::world::architecture::ray_aabb_with_normal(
        Vec3::new(-90.0, -32.0, -216.0) - pad,
        Vec3::new(90.0, 68.0, 214.0) + pad,
        lo,
        ld,
        max_t,
    )?;

    let mut best_t = max_t;
    let mut best_n = Vec3::Y;
    let mut hit = false;
    let mut test_slice = |boxes: &[([f32; 3], [f32; 3])]| {
        for &(mn, mx) in boxes {
            if let Some((t, ln)) = crate::world::architecture::ray_aabb_with_normal(
                Vec3::from_array(mn) - pad,
                Vec3::from_array(mx) + pad,
                lo,
                ld,
                best_t,
            ) && t < best_t
            {
                best_t = t;
                best_n = ship.rotation.mul_vec3(ln).normalize_or_zero();
                hit = true;
            }
        }
    };
    test_slice(&CRUISER_SOLID_BOXES[2..4]);
    test_slice(&CRUISER_SOLID_BOXES[7..11]);
    test_slice(&CRUISER_INTERIOR_WALLS);
    test_slice(&CRUISER_INTERIOR_COVER);
    if include_cores {
        test_slice(&CRUISER_CORE_COLLIDERS);
    }
    hit.then_some((best_t, best_n))
}

/// Exact Landing Pad deck elevation at `(x, z)` including smooth sloped approach ramp (`0.0..+0.80m`)
/// matching `MeshId::LandingPad` (`r <= radius * 0.88` flat `+0.80m`, ramped down to `r = radius`).
#[inline]
pub fn landing_pad_support_y(world: &World, x: f32, z: f32) -> Option<f32> {
    let mut best: Option<f32> = None;
    for pad in &world.landing_pads {
        let dx = x - pad.position.x;
        let dz = z - pad.position.z;
        let d2 = dx * dx + dz * dz;
        let outer = pad.spec.radius;
        if d2 <= outer * outer {
            let d = d2.sqrt();
            let flat_r = outer * 0.88;
            let ramp = if d <= flat_r {
                1.0
            } else {
                1.0 - (d - flat_r) / (outer - flat_r).max(0.5)
            };
            let y = pad.position.y + 0.80 * ramp;
            best = Some(best.map_or(y, |cur| cur.max(y)));
        }
    }
    best
}

/// Iterates all solid `ArchBox`es in `world.arch` overlapping the query bounding box,
/// yielding exact capsule contacts for walls, window sills, and 3D roofs/floors.
#[inline(never)]
pub fn arch_capsule_deepest_contact(
    world: &World,
    base: Vec3,
    height: f32,
    radius: f32,
    include_ground_decks: bool,
) -> Option<Contact> {
    let r = radius.min(height * 0.5);
    let mut best: Option<Contact> = None;
    for b in &world.arch.buildings {
        if base.x + radius < b.world_aabb.min.x
            || base.x - radius > b.world_aabb.max.x
            || base.z + radius < b.world_aabb.min.z
            || base.z - radius > b.world_aabb.max.z
            || base.y > b.world_aabb.max.y + 0.25
            || base.y + height < b.world_aabb.min.y - 0.25
        {
            continue;
        }
        let a = b.inv_rot.mul_vec3(base + Vec3::new(0.0, r, 0.0) - b.origin);
        let bpt = b
            .inv_rot
            .mul_vec3(base + Vec3::new(0.0, (height - r).max(r), 0.0) - b.origin);
        let start = b.box_start as usize;
        let end = start + b.box_len as usize;
        let Some(boxes) = world.arch.boxes.get(start..end) else {
            continue;
        };
        for bx in boxes {
            if bx.kind == ArchBoxKind::FloorDeck && bx.max.y <= 0.8 && !include_ground_decks {
                continue;
            }
            if let Some(c) = local_segment_box_contact(a, bpt, r, bx.min, bx.max)
                && best.is_none_or(|cur| c.depth > cur.depth)
            {
                best = Some(Contact {
                    normal: b.rot.mul_vec3(c.normal).normalize_or_zero(),
                    depth: c.depth,
                });
            }
        }
    }
    // Live timed Blast Door leaves (world-space AABBs)
    let wa = base + Vec3::new(0.0, r, 0.0);
    let wb = base + Vec3::new(0.0, (height - r).max(r), 0.0);
    for door in &world.arch.blast_doors {
        let (aabbs, n) = door.solid_aabbs();
        for ab in aabbs.iter().take(n) {
            if let Some(c) = local_segment_box_contact(wa, wb, r, ab.min, ab.max)
                && best.is_none_or(|cur| c.depth > cur.depth)
            {
                best = Some(c);
            }
        }
    }
    best
}

/// Evaluates `world.arch` against a sphere (for Hover Tank hull spheres and Starfighters).
#[inline(never)]
pub fn arch_sphere_deepest_contact(
    world: &World,
    center: Vec3,
    radius: f32,
    include_ground_decks: bool,
) -> Option<Contact> {
    let mut best: Option<Contact> = None;
    for b in &world.arch.buildings {
        if center.x + radius < b.world_aabb.min.x
            || center.x - radius > b.world_aabb.max.x
            || center.z + radius < b.world_aabb.min.z
            || center.z - radius > b.world_aabb.max.z
            || center.y - radius > b.world_aabb.max.y
            || center.y + radius < b.world_aabb.min.y
        {
            continue;
        }
        let lp = b.inv_rot.mul_vec3(center - b.origin);
        let start = b.box_start as usize;
        let end = start + b.box_len as usize;
        let Some(boxes) = world.arch.boxes.get(start..end) else {
            continue;
        };
        for bx in boxes {
            if bx.kind == ArchBoxKind::HangarShield
                || (bx.kind == ArchBoxKind::FloorDeck && bx.max.y <= 0.8 && !include_ground_decks)
            {
                continue;
            }
            // Match terrain/landing-pad 2.35m belly clearance on ground floor decks so parked
            // Starfighters launch cleanly out of Indoor Base Hangar Bays with zero floor scrape!
            let eff_r = if bx.kind == ArchBoxKind::FloorDeck && bx.max.y <= 0.8 {
                radius.min(2.35)
            } else {
                radius
            };
            if let Some(c) = local_sphere_box_contact(lp, eff_r, bx.min, bx.max)
                && best.is_none_or(|cur| c.depth > cur.depth)
            {
                best = Some(Contact {
                    normal: b.rot.mul_vec3(c.normal).normalize_or_zero(),
                    depth: c.depth,
                });
            }
        }
    }
    // Live timed Blast Door leaves block vehicles/starfighters too
    for door in &world.arch.blast_doors {
        let (aabbs, n) = door.solid_aabbs();
        for ab in aabbs.iter().take(n) {
            if let Some(c) = local_sphere_box_contact(center, radius, ab.min, ab.max)
                && best.is_none_or(|cur| c.depth > cur.depth)
            {
                best = Some(c);
            }
        }
    }
    best
}

/// Exact upright infantry capsule contact against a vertical tree trunk cylinder (`cx, cz, y0..y1, r`).
#[inline]
fn trunk_capsule_contact(
    obs: &NaturalObstacle,
    base: Vec3,
    height: f32,
    radius: f32,
) -> Option<Contact> {
    let y0 = obs.position.y - 1.2;
    let y1 = obs.position.y + obs.trunk_height;
    if base.y >= y1 || base.y + height <= y0 {
        return None;
    }
    let dx = base.x - obs.position.x;
    let dz = base.z - obs.position.z;
    let sum_r = obs.trunk_radius + radius;
    let d2 = dx * dx + dz * dz;
    if d2 >= sum_r * sum_r {
        return None;
    }
    if d2 > 1e-8 {
        let d = d2.sqrt();
        let h_pen = sum_r - d;
        if base.y >= y1 - 0.55 {
            let top_pen = y1 - base.y;
            if top_pen > 0.0 && top_pen < h_pen {
                return Some(Contact {
                    normal: Vec3::Y,
                    depth: top_pen,
                });
            }
        }
        Some(Contact {
            normal: Vec3::new(dx / d, 0.0, dz / d),
            depth: h_pen,
        })
    } else {
        Some(Contact {
            normal: Vec3::X,
            depth: sum_r,
        })
    }
}

/// Exact sphere contact against a vertical tree trunk cylinder (`cx, cz, y0..y1, r`).
#[inline]
fn trunk_sphere_contact(obs: &NaturalObstacle, center: Vec3, radius: f32) -> Option<Contact> {
    let y0 = obs.position.y - 1.2;
    let y1 = obs.position.y + obs.trunk_height;
    let r_t = obs.trunk_radius;
    if center.y - radius > y1 || center.y + radius < y0 {
        return None;
    }
    let dx = center.x - obs.position.x;
    let dz = center.z - obs.position.z;
    let d_xz2 = dx * dx + dz * dz;
    if d_xz2 <= r_t * r_t {
        if center.y > y1 {
            let dy = center.y - y1;
            return (dy < radius).then_some(Contact {
                normal: Vec3::Y,
                depth: radius - dy,
            });
        }
        if center.y < y0 {
            let dy = y0 - center.y;
            return (dy < radius).then_some(Contact {
                normal: Vec3::new(0.0, -1.0, 0.0),
                depth: radius - dy,
            });
        }
        let d_xz = d_xz2.sqrt();
        let pen_rad = r_t - d_xz + radius;
        let pen_top = y1 - center.y + radius;
        if pen_top < pen_rad {
            Some(Contact {
                normal: Vec3::Y,
                depth: pen_top,
            })
        } else {
            let n = if d_xz > 1e-5 {
                Vec3::new(dx / d_xz, 0.0, dz / d_xz)
            } else {
                Vec3::X
            };
            Some(Contact {
                normal: n,
                depth: pen_rad,
            })
        }
    } else {
        let d_xz = d_xz2.sqrt();
        let inv = r_t / d_xz;
        let q = Vec3::new(
            obs.position.x + dx * inv,
            clamp(center.y, y0, y1),
            obs.position.z + dz * inv,
        );
        let diff = center - q;
        let dist2 = diff.length_squared();
        if dist2 >= radius * radius {
            return None;
        }
        let dist = dist2.sqrt();
        let n = if dist > 1e-6 {
            diff / dist
        } else {
            Vec3::new(dx / d_xz, 0.0, dz / d_xz)
        };
        Some(Contact {
            normal: n,
            depth: radius - dist,
        })
    }
}

/// Exact ray intersection against an inflated vertical capped cylinder (`y_min..y_max`, `r`).
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn ray_vertical_cylinder(
    cx: f32,
    cz: f32,
    y_min: f32,
    y_max: f32,
    r: f32,
    origin: Vec3,
    dir: Vec3,
    max_t: f32,
) -> Option<(f32, Vec3)> {
    let ox = origin.x - cx;
    let oz = origin.z - cz;
    let dx = dir.x;
    let dz = dir.z;
    let a = dx * dx + dz * dz;
    let b = ox * dx + oz * dz;
    let c = ox * ox + oz * oz - r * r;

    if c <= 0.0 {
        if origin.y >= y_min && origin.y <= y_max {
            let n = Vec3::new(ox, 0.0, oz).normalize_or_zero();
            return Some((0.0, if n.length_squared() > 0.5 { n } else { -dir }));
        }
        if dir.y.abs() > 1e-6 {
            let (cap_y, cap_n) = if origin.y > y_max && dir.y < 0.0 {
                (y_max, Vec3::Y)
            } else if origin.y < y_min && dir.y > 0.0 {
                (y_min, Vec3::new(0.0, -1.0, 0.0))
            } else {
                return None;
            };
            let t = (cap_y - origin.y) / dir.y;
            if t >= 0.0 && t <= max_t {
                let hx = ox + dx * t;
                let hz = oz + dz * t;
                if hx * hx + hz * hz <= r * r {
                    return Some((t, cap_n));
                }
            }
        }
        return None;
    }

    let mut best_t = max_t;
    let mut best_n = Vec3::Y;
    let mut hit = false;

    if a > 1e-8 && b < 0.0 {
        let disc = b * b - a * c;
        if disc >= 0.0 {
            let t = (-b - disc.sqrt()) / a;
            if t >= 0.0 && t <= best_t {
                let hy = origin.y + dir.y * t;
                if hy >= y_min && hy <= y_max {
                    let hx = ox + dx * t;
                    let hz = oz + dz * t;
                    best_t = t;
                    best_n = Vec3::new(hx, 0.0, hz).normalize_or_zero();
                    hit = true;
                }
            }
        } else {
            return None;
        }
    }

    if !hit && dir.y.abs() > 1e-6 {
        for &(cap_y, cap_n) in &[(y_max, Vec3::Y), (y_min, Vec3::new(0.0, -1.0, 0.0))] {
            let t = (cap_y - origin.y) / dir.y;
            if t >= 0.0 && t < best_t {
                let hx = ox + dx * t;
                let hz = oz + dz * t;
                if hx * hx + hz * hz <= r * r {
                    best_t = t;
                    best_n = cap_n;
                    hit = true;
                }
            }
        }
    }

    hit.then_some((best_t, best_n))
}

/// Evaluates upright infantry capsule contact against a `NaturalObstacle`
/// (solid trunk cylinder for `Tree` with soft overhead canopy; exact sub-rock OBBs for `RockFormation`).
#[inline(never)]
pub fn natural_obstacle_capsule_contact(
    obs: &NaturalObstacle,
    base: Vec3,
    height: f32,
    radius: f32,
) -> Option<Contact> {
    let mid = Vec3::new(base.x, base.y + height * 0.5, base.z);
    let max_r = obs.bound_radius + radius + height * 0.5;
    if mid.distance_squared(obs.bound_center) > max_r * max_r {
        return None;
    }
    match obs.kind {
        NaturalObstacleKind::Tree | NaturalObstacleKind::TreeStump => {
            trunk_capsule_contact(obs, base, height, radius)
        }
        NaturalObstacleKind::RockFormation | NaturalObstacleKind::FallenLog => {
            let mut best: Option<Contact> = None;
            for obb in obs.rock_colliders() {
                if let Some(c) = obb.capsule_contact(base, height, radius)
                    && best.is_none_or(|cur| c.depth > cur.depth)
                {
                    best = Some(c);
                }
            }
            best
        }
    }
}

/// Evaluates sphere contact against a `NaturalObstacle` (Hover Tanks use `include_canopy = false`;
/// Starfighters use `include_canopy = true` so overhead tree canopies block low-flying fighters!).
#[inline(never)]
pub fn natural_obstacle_sphere_contact(
    obs: &NaturalObstacle,
    center: Vec3,
    radius: f32,
    include_canopy: bool,
) -> Option<Contact> {
    let max_r = obs.bound_radius + radius;
    if center.distance_squared(obs.bound_center) > max_r * max_r {
        return None;
    }
    match obs.kind {
        NaturalObstacleKind::Tree | NaturalObstacleKind::TreeStump => {
            let mut best = trunk_sphere_contact(obs, center, radius);
            if include_canopy
                && obs.canopy_radius > 0.1
                && let Some(c) =
                    sphere_sphere_contact(center, radius, obs.canopy_center, obs.canopy_radius)
                && best.is_none_or(|cur| c.depth > cur.depth)
            {
                best = Some(c);
            }
            best
        }
        NaturalObstacleKind::RockFormation | NaturalObstacleKind::FallenLog => {
            let mut best: Option<Contact> = None;
            for obb in obs.rock_colliders() {
                if let Some(c) = obb.sphere_contact(center, radius)
                    && best.is_none_or(|cur| c.depth > cur.depth)
                {
                    best = Some(c);
                }
            }
            best
        }
    }
}

/// Exact raycast (or swept-sphere when `inflate > 0`) against a `NaturalObstacle`.
#[inline(never)]
pub fn raycast_natural_obstacle(
    obs: &NaturalObstacle,
    origin: Vec3,
    dir: Vec3,
    max_t: f32,
    inflate: f32,
    include_canopy: bool,
) -> Option<(f32, Vec3)> {
    // Fast coarse bounding-sphere broadphase along ray
    let oc = obs.bound_center - origin;
    let proj = clamp(oc.dot(dir), 0.0, max_t);
    let closest = origin + dir * proj;
    let coarse_r = obs.bound_radius + inflate + 0.5;
    if closest.distance_squared(obs.bound_center) > coarse_r * coarse_r {
        return None;
    }

    match obs.kind {
        NaturalObstacleKind::Tree | NaturalObstacleKind::TreeStump => {
            let mut best_t = max_t;
            let mut best_n = Vec3::Y;
            let mut hit = false;
            if let Some((t, n)) = ray_vertical_cylinder(
                obs.position.x,
                obs.position.z,
                obs.position.y - 1.2 - inflate,
                obs.position.y + obs.trunk_height + inflate,
                obs.trunk_radius + inflate,
                origin,
                dir,
                best_t,
            ) {
                best_t = t;
                best_n = n;
                hit = true;
            }
            if include_canopy
                && obs.canopy_radius > 0.1
                && let Some((t, n)) = ray_sphere(
                    origin,
                    dir,
                    best_t,
                    obs.canopy_center,
                    obs.canopy_radius + inflate,
                )
                && t < best_t
            {
                best_t = t;
                best_n = n;
                hit = true;
            }
            hit.then_some((best_t, best_n))
        }
        NaturalObstacleKind::RockFormation | NaturalObstacleKind::FallenLog => {
            let mut best_t = max_t;
            let mut best_n = Vec3::Y;
            let mut hit = false;
            for obb in obs.rock_colliders() {
                let res = if inflate > 0.0 {
                    obb.swept_sphere(origin, dir, best_t, inflate)
                } else {
                    obb.ray_intersect(origin, dir, best_t)
                };
                if let Some((t, n)) = res
                    && t <= best_t
                {
                    best_t = t;
                    best_n = n;
                    hit = true;
                }
            }
            hit.then_some((best_t, best_n))
        }
    }
}

/// Padded horizontal ray probe against a `NaturalObstacle` for AI infantry & Hover Tank feelers.
#[inline(never)]
pub fn probe_natural_obstacle_padded(
    obs: &NaturalObstacle,
    origin: Vec3,
    dir: Vec3,
    max_t: f32,
    inflate_r: f32,
    pad_y: f32,
) -> Option<(f32, Vec3)> {
    match obs.kind {
        NaturalObstacleKind::Tree | NaturalObstacleKind::TreeStump => ray_vertical_cylinder(
            obs.position.x,
            obs.position.z,
            obs.position.y - 1.2 - pad_y,
            obs.position.y + obs.trunk_height + pad_y,
            obs.trunk_radius + inflate_r,
            origin,
            dir,
            max_t,
        ),
        NaturalObstacleKind::RockFormation | NaturalObstacleKind::FallenLog => {
            let mut best_t = max_t;
            let mut best_n = Vec3::Y;
            let mut hit = false;
            for obb in obs.rock_colliders() {
                if let Some((t, n)) =
                    obb.ray_intersect_padded(origin, dir, best_t, inflate_r, pad_y)
                    && t < best_t
                {
                    best_t = t;
                    best_n = n;
                    hit = true;
                }
            }
            hit.then_some((best_t, best_n))
        }
    }
}
