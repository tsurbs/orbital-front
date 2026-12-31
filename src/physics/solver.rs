//! Unified Continuous Collision Detection (CCD) + iterative multi-pass `move_and_slide` solver
//! for Infantry, Hover Tanks, Starfighters, Safe Disembark, and Third-Person Spring-Arm Cameras.

use crate::math::{Quat, QuatExt, TAU, Vec2, Vec3, clamp};
use crate::physics::primitives::{Contact, ray_sphere, sphere_sphere_contact};
use crate::physics::world_colliders::{
    arch_capsule_deepest_contact, arch_sphere_deepest_contact, cruiser_capsule_contact,
    cruiser_sphere_contact, hover_tank_obb, landing_pad_support_y,
    natural_obstacle_capsule_contact, natural_obstacle_sphere_contact,
    probe_natural_obstacle_padded, raycast_cruiser_hull, raycast_cruiser_interior,
    raycast_natural_obstacle, starfighter_obbs, structure_obb,
};
use crate::world::World;

/// Walkable slope cosine limits: `46°` for infantry, `38°` for Hover Tanks.
pub const INFANTRY_MAX_SLOPE_COS: f32 = 0.694_658_4; // cos(46 deg)
pub const TANK_MAX_SLOPE_COS: f32 = 0.788_010_8; // cos(38 deg)
/// Downhill cliff-lip / slide-in hazard slope limits: `38°` for infantry, `32°` for Hover Tanks.
pub const INFANTRY_DROP_SLOPE_COS: f32 = 0.788_010_8; // cos(38 deg)
pub const TANK_DROP_SLOPE_COS: f32 = 0.848_048_1; // cos(32 deg)
const LAVA_RIM_SLOPE_COS: f32 = 0.829_037_6; // cos(34 deg)
const BASIN_CHECK_SLOPE_COS: f32 = 0.866_025_4; // cos(30 deg)
pub const INFANTRY_STEP_HEIGHT: f32 = 0.62;
pub const TANK_STEP_HEIGHT: f32 = 0.95;

/// Output from a unified `move_and_slide` physics step.
#[derive(Debug, Clone, Copy)]
pub struct MoveResult {
    pub position: Vec3,
    pub velocity: Vec3,
    pub grounded: bool,
    pub hit_wall: bool,
    pub hit_ceiling: bool,
    pub on_cruiser_hangar: Option<usize>,
    /// Peak inward impact speed along any solid normal (used for starfighter scrape damage).
    pub max_impact_speed: f32,
    pub impact_normal: Vec3,
    /// Multi-point terrain-aligned pitch & roll for Hover Tanks.
    pub slope_pitch: f32,
    pub slope_roll: f32,
}

/// Sanitizes any non-finite component cleanly to prevent NaN/Inf propagation.
#[inline]
fn sanitize_vec3(v: Vec3, fallback: Vec3) -> Vec3 {
    if v.x.is_finite() && v.y.is_finite() && v.z.is_finite() {
        v
    } else {
        fallback
    }
}

/// Projects velocity onto a contact plane with crease handling for 90-degree corners.
#[inline]
fn project_velocity_with_crease(vel: &mut Vec3, n: Vec3, prev_n: Option<Vec3>, bounce: f32) {
    let vn = vel.dot(n);
    if vn < 0.0 {
        *vel -= n * ((1.0 + bounce) * vn);
    }
    if let Some(pn) = prev_n
        && pn.dot(n) < 0.92
    {
        let crease = pn.cross(n);
        let c2 = crease.length_squared();
        if c2 > 1e-4 {
            let cdir = crease / c2.sqrt();
            // Keep only velocity along the crease when wedged between two opposing wall planes
            if pn.y.abs() < 0.35 && n.y.abs() < 0.35 && vel.dot(pn) <= 0.05 {
                let vy = vel.y;
                *vel = cdir * vel.dot(cdir);
                vel.y = vy;
            }
        }
    }
}

/// Computes the deepest contact for an upright infantry capsule against all solid world geometry
/// (architecture walls/sills/roofs, static structure OBBs, dynamic tanks, starfighters, cruisers).
#[inline(never)]
fn find_infantry_contact(
    world: &World,
    base: Vec3,
    height: f32,
    radius: f32,
    ignore_tank: Option<usize>,
    ignore_ship: Option<usize>,
) -> Option<Contact> {
    let mut best: Option<Contact> = None;
    let mut take = |c: Contact| {
        if c.depth > 1e-5 && best.is_none_or(|b| c.depth > b.depth) {
            best = Some(c);
        }
    };

    if base.y < 1400.0 {
        if let Some(c) = arch_capsule_deepest_contact(world, base, height, radius, false) {
            take(c);
        }
        for prop in &world.structures {
            if !prop.blocks_movement {
                continue;
            }
            if base.x + radius < prop.aabb.min.x - 1.5
                || base.x - radius > prop.aabb.max.x + 1.5
                || base.z + radius < prop.aabb.min.z - 1.5
                || base.z - radius > prop.aabb.max.z + 1.5
                || base.y > prop.aabb.max.y + 0.25
                || base.y + height < prop.aabb.min.y - 0.25
            {
                continue;
            }
            if let Some(c) = structure_obb(prop).capsule_contact(base, height, radius) {
                take(c);
            }
        }
        // Outdoor procedural trees (solid trunks) & multi-rock formations
        for obs in &world.natural_obstacles {
            if let Some(c) = natural_obstacle_capsule_contact(obs, base, height, radius) {
                take(c);
            }
        }
        // Solid battlefield & indoor dressing artifacts (crates, barriers, wrecks, consoles)
        let mid_inf = Vec3::new(base.x, base.y + height * 0.5, base.z);
        for col in &world.dressing.colliders {
            let max_r = col.bound_radius + radius + height * 0.5;
            if mid_inf.distance_squared(col.bound_center) > max_r * max_r {
                continue;
            }
            if let Some(c) = col.obb.capsule_contact(base, height, radius) {
                take(c);
            }
        }
        // Dynamic Hover Tanks (both parked & moving)
        for (ti, tank) in world.hover_tanks.iter().enumerate() {
            if !tank.alive || Some(ti) == ignore_tank {
                continue;
            }
            if base.distance_squared(tank.position) > (7.5 + radius).powi(2) {
                continue;
            }
            if let Some(c) = hover_tank_obb(tank).capsule_contact(base, height, radius) {
                take(c);
            }
        }
    } else if base.y > 2800.0 {
        // Capital Cruiser hollow hangar bulkheads, deck, ceiling, and infantry containment fields
        for ship in &world.capital_ships {
            if let Some(c) = cruiser_capsule_contact(ship, base, height, radius, true) {
                take(c);
            }
        }
    }

    // Dynamic Starfighters (parked on landing pads, in cruiser hangars, or hovering low)
    for (si, ship) in world.starfighters.iter().enumerate() {
        if !ship.alive || Some(si) == ignore_ship {
            continue;
        }
        if base.distance_squared(ship.position) > (9.0 + radius).powi(2) {
            continue;
        }
        for obb in &starfighter_obbs(ship) {
            if let Some(c) = obb.capsule_contact(base, height, radius) {
                take(c);
            }
        }
    }

    best
}

/// Checks whether an upright infantry capsule at `base` overlaps any solid static or dynamic body.
#[inline(never)]
pub fn overlaps_any_solid_capsule(
    world: &World,
    base: Vec3,
    height: f32,
    radius: f32,
    ignore_tank: Option<usize>,
    ignore_ship: Option<usize>,
) -> bool {
    find_infantry_contact(world, base, height, radius, ignore_tank, ignore_ship).is_some()
}

/// Unified CCD + 4-pass Gauss-Seidel `move_and_slide` for Infantry (both Player & AI).
/// Handles steep-slope blocking & contour sliding, exact rendered-mesh terrain heights,
/// multi-point footprints, ceilings, doorways, Hover Tanks, Starfighters, and Cruiser hangars.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub fn move_and_slide_infantry(
    world: &World,
    start_pos: Vec3,
    start_vel: Vec3,
    dt: f32,
    radius: f32,
    height: f32,
    was_grounded: bool,
    xy_bound: f32,
) -> MoveResult {
    let mut pos = sanitize_vec3(start_pos, Vec3::ZERO);
    let mut vel = sanitize_vec3(start_vel, Vec3::ZERO);
    let total_delta = vel * dt;
    let max_step = (0.35 * radius).max(0.15);
    let substeps = ((total_delta.length() / max_step).ceil() as usize).clamp(1, 12);
    let sub_dt = dt / (substeps as f32);

    let mut grounded = false;
    let mut hit_wall = false;
    let mut hit_ceiling = false;
    let mut wall_normal = Vec3::Y;
    let mut on_hangar: Option<usize> = None;

    for _ in 0..substeps {
        let prev_pos = pos;
        let mut solid_grounded = false;
        pos += vel * sub_dt;

        let in_orbit = pos.y > 2800.0;
        if !in_orbit {
            pos.x = clamp(pos.x, -xy_bound, xy_bound);
            pos.z = clamp(pos.z, -xy_bound, xy_bound);
        }

        // 1. Steep-slope terrain barrier & multi-point footprint support (ground regime)
        if !in_orbit {
            let fp = world
                .terrain
                .sample_circle(&world.map, pos.x, pos.z, radius * 0.92);
            let pad_y = landing_pad_support_y(world, pos.x, pos.z);
            let arch_y = world.arch.ground_floor_y(pos.x, pos.z);
            let on_artificial_deck = pad_y.is_some_and(|py| py >= fp.center_y - 0.15)
                || arch_y.is_some_and(|ay| ay >= fp.center_y - 0.15);

            let in_water_shore = matches!(
                world.map.liquid_kind,
                crate::terrain_math::LiquidKind::Water | crate::terrain_math::LiquidKind::IceWater
            ) && world.map.liquid_level.is_some_and(|ly| pos.y <= ly + 0.35);
            let slope_cos_lim = if in_water_shore {
                0.56 // ~56 deg exit climb so wading/swimming troopers never trap on riverbanks!
            } else {
                INFANTRY_MAX_SLOPE_COS
            };

            // Check steep hill intrusion: block uphill motion into cliffs > 46 deg & slide along contour!
            // Ignore steep drop-offs strictly BELOW flat rim ground so units can always step away from a cliff edge.
            let uphill_steep_wall =
                fp.center_normal.y < slope_cos_lim || fp.steepest_y >= fp.center_y - 0.02;
            if !on_artificial_deck
                && uphill_steep_wall
                && fp.steepest_normal.y < slope_cos_lim
                && (pos.y <= fp.max_y + 0.15 || pos.y <= fp.center_y + 0.15)
            {
                let h_rise = fp.max_y - prev_pos.y;
                let slide_n =
                    Vec3::new(fp.steepest_normal.x, 0.0, fp.steepest_normal.z).normalize_or_zero();
                let horiz_move = Vec3::new(pos.x - prev_pos.x, 0.0, pos.z - prev_pos.z);
                if slide_n.length_squared() > 0.5
                    && (horiz_move.dot(slide_n) < 0.0 || h_rise > 0.05)
                {
                    // Reject uphill component into the steep face so player slides along hill contour
                    let into = horiz_move.dot(slide_n);
                    if into < 0.0 {
                        pos.x -= slide_n.x * into;
                        pos.z -= slide_n.z * into;
                    }
                    // Push downhill if perimeter or center entered an unwalkable steep slope
                    let re_fp =
                        world
                            .terrain
                            .sample_circle(&world.map, pos.x, pos.z, radius * 0.92);
                    if re_fp.steepest_normal.y < INFANTRY_MAX_SLOPE_COS
                        && (re_fp.max_y > pos.y + 0.25
                            || re_fp.center_normal.y < INFANTRY_MAX_SLOPE_COS)
                    {
                        let push = clamp((re_fp.max_y - pos.y).max(0.10) * 0.45, 0.05, radius);
                        pos.x += slide_n.x * push;
                        pos.z += slide_n.z * push;
                    }
                    let vn = vel.dot(slide_n);
                    if vn < 0.0 {
                        vel.x -= slide_n.x * vn;
                        vel.z -= slide_n.z * vn;
                    }
                    hit_wall = true;
                    wall_normal = slide_n;
                }
            }
        }

        // 2. 4-pass Gauss-Seidel iterative contact resolution against ALL solid world & dynamic OBBs
        let mut prev_n: Option<Vec3> = None;
        for _ in 0..4 {
            let Some(c) = find_infantry_contact(world, pos, height, radius, None, None) else {
                break;
            };
            // Step-up check for low vertical ledges (e.g., floor slabs, low curbs <= 0.62m)
            pos += c.normal * c.depth;
            if c.normal.y >= INFANTRY_MAX_SLOPE_COS {
                grounded = true;
                solid_grounded = true;
                if vel.y < 0.0 {
                    vel.y = 0.0;
                }
            } else if c.normal.y <= -0.5 {
                hit_ceiling = true;
                if vel.y > 0.0 {
                    vel.y = 0.0;
                }
            } else {
                hit_wall = true;
                let hn = Vec3::new(c.normal.x, 0.0, c.normal.z);
                wall_normal = if hn.length_squared() > 1e-4 {
                    hn.normalize_or_zero()
                } else {
                    c.normal
                };
                project_velocity_with_crease(&mut vel, c.normal, prev_n, 0.0);
                prev_n = Some(c.normal);
            }
        }

        // 3. Final exact ground / hangar deck support clamping + buoyant water floor + downhill sticking
        let (raw_support_y, hangar_opt) = world.support_surface_y(pos);
        on_hangar = hangar_opt;
        // Buoyant wading floor in Water / IceWater keeps head above surface and prevents drowning traps
        let swim_floor = if hangar_opt.is_none()
            && matches!(
                world.map.liquid_kind,
                crate::terrain_math::LiquidKind::Water | crate::terrain_math::LiquidKind::IceWater
            ) {
            world
                .map
                .liquid_level
                .map_or(f32::NEG_INFINITY, |ly| ly - 1.15)
        } else {
            f32::NEG_INFINITY
        };
        let support_y = raw_support_y.max(swim_floor);
        let buoyant = swim_floor > raw_support_y + 0.05;

        if hangar_opt.is_none() && pos.y < 1400.0 {
            let fp = world
                .terrain
                .sample_circle(&world.map, pos.x, pos.z, radius * 0.92);
            let walkable = buoyant || fp.center_normal.y >= INFANTRY_MAX_SLOPE_COS;
            if pos.y <= support_y {
                pos.y = support_y;
                if vel.y < 0.0 {
                    vel.y = 0.0;
                }
                if walkable {
                    grounded = true;
                } else {
                    // Sliding down an unwalkable steep slope: push gently downhill!
                    let dn =
                        Vec3::new(fp.center_normal.x, 0.0, fp.center_normal.z).normalize_or_zero();
                    vel.x += dn.x * (14.0 * sub_dt);
                    vel.z += dn.z * (14.0 * sub_dt);
                }
            } else if !solid_grounded
                && (was_grounded || grounded)
                && walkable
                && vel.y <= 0.5
                && (pos.y - support_y) <= 0.85
            {
                // Smooth downhill slope sticking on walkable ramps
                pos.y = support_y;
                if vel.y < 0.0 {
                    vel.y = 0.0;
                }
                grounded = true;
            }
        } else if pos.y <= support_y {
            pos.y = support_y;
            if vel.y < 0.0 {
                vel.y = 0.0;
            }
            grounded = true;
        }

        // 4. Hard overhead ceiling clamp (prevents step-up or terrain rise from pushing head into roof)
        if let Some(ceil_y) = world.ceiling_limit_y(pos, radius)
            && pos.y + (height - 0.05) > ceil_y
        {
            pos.y = (ceil_y - (height - 0.05)).max(support_y);
            if vel.y > 0.0 {
                vel.y = 0.0;
            }
            hit_ceiling = true;
        }
    }

    MoveResult {
        position: sanitize_vec3(pos, start_pos),
        velocity: sanitize_vec3(vel, Vec3::ZERO),
        grounded,
        hit_wall,
        hit_ceiling,
        on_cruiser_hangar: on_hangar,
        max_impact_speed: 0.0,
        impact_normal: wall_normal,
        slope_pitch: 0.0,
        slope_roll: 0.0,
    }
}

/// Evaluates deepest solid contact for a Hover Tank's 3-sphere oriented chassis (`10m x 6.5m`)
/// against architecture, static structures, parked/low Starfighters, and other Hover Tanks.
#[inline(never)]
fn find_tank_contact(
    world: &World,
    tank_idx: usize,
    pos: Vec3,
    yaw: f32,
) -> Option<(Contact, Option<usize>)> {
    let (s, c) = yaw.sin_cos();
    let fwd = Vec3::new(-s, 0.0, -c);
    let r = 3.05f32;
    let probes = [
        pos + Vec3::new(0.0, 1.35, 0.0),
        pos + fwd * 2.25 + Vec3::new(0.0, 1.35, 0.0),
        pos - fwd * 2.25 + Vec3::new(0.0, 1.35, 0.0),
    ];

    let mut best: Option<(Contact, Option<usize>)> = None;
    let mut take = |ct: Contact, other_tank: Option<usize>| {
        if ct.depth > 1e-5 && best.is_none_or(|(b, _)| ct.depth > b.depth) {
            best = Some((ct, other_tank));
        }
    };

    for &probe in &probes {
        if let Some(ct) = arch_sphere_deepest_contact(world, probe, r, false) {
            take(ct, None);
        }
        for prop in &world.structures {
            if !prop.blocks_movement {
                continue;
            }
            if probe.x + r < prop.aabb.min.x - 1.5
                || probe.x - r > prop.aabb.max.x + 1.5
                || probe.z + r < prop.aabb.min.z - 1.5
                || probe.z - r > prop.aabb.max.z + 1.5
                || probe.y - r > prop.aabb.max.y
                || probe.y + r < prop.aabb.min.y
            {
                continue;
            }
            if let Some(ct) = structure_obb(prop).sphere_contact(probe, r) {
                take(ct, None);
            }
        }
        // Outdoor procedural trees (thick trunks) & rock formations
        for obs in &world.natural_obstacles {
            if let Some(ct) = natural_obstacle_sphere_contact(obs, probe, r, false) {
                take(ct, None);
            }
        }
        // Solid battlefield artifacts (crates, barriers, wrecks, containers)
        for col in &world.dressing.colliders {
            let max_r = col.bound_radius + r;
            if probe.distance_squared(col.bound_center) > max_r * max_r {
                continue;
            }
            if let Some(ct) = col.obb.sphere_contact(probe, r) {
                take(ct, None);
            }
        }
        // Parked / low-hovering Starfighters
        for ship in &world.starfighters {
            if !ship.alive || probe.distance_squared(ship.position) > (9.5 + r).powi(2) {
                continue;
            }
            for obb in &starfighter_obbs(ship) {
                if let Some(ct) = obb.sphere_contact(probe, r) {
                    take(ct, None);
                }
            }
        }
        // Other Hover Tanks
        for (oi, other) in world.hover_tanks.iter().enumerate() {
            if oi == tank_idx || !other.alive {
                continue;
            }
            if probe.distance_squared(other.position) > (8.5 + r).powi(2) {
                continue;
            }
            if let Some(ct) = hover_tank_obb(other).sphere_contact(probe, r) {
                take(ct, Some(oi));
            }
        }
    }

    best
}

/// Unified CCD + 4-pass `move_and_slide` for Player & AI Hover Tanks.
/// Features multi-point 4-corner hover suspension, steep-slope blocking (`38°`), thin-wall CCD,
/// structure/building/starfighter blocking, and symmetric tank-vs-tank impulse separation.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub fn move_and_slide_tank(
    world: &mut World,
    tank_idx: usize,
    start_pos: Vec3,
    start_vel: Vec3,
    yaw: f32,
    dt: f32,
    xy_bound: f32,
) -> MoveResult {
    let mut pos = sanitize_vec3(start_pos, Vec3::ZERO);
    let mut vel = sanitize_vec3(start_vel, Vec3::ZERO);
    vel.y = 0.0;

    let delta = vel * dt;
    let substeps = ((delta.length() / 0.65).ceil() as usize).clamp(1, 12);
    let sub_dt = dt / (substeps as f32);

    let mut hit_wall = false;
    let mut max_impact = 0.0f32;
    let mut impact_n = Vec3::Y;

    for _ in 0..substeps {
        let prev_pos = pos;
        pos.x = clamp(pos.x + vel.x * sub_dt, -xy_bound, xy_bound);
        pos.z = clamp(pos.z + vel.z * sub_dt, -xy_bound, xy_bound);

        // 1. Multi-point 4-corner terrain footprint & steep-slope (`> 38 deg`) blocking
        //    Hover Tanks glide amphibiously right over `liquid_level` (Water / IceWater / Lava)!
        let liq_floor = world.map.liquid_level.unwrap_or(f32::NEG_INFINITY);
        let fp = world
            .terrain
            .sample_oriented_hull(&world.map, pos.x, pos.z, yaw, 3.0, 4.5);
        let pad_y = landing_pad_support_y(world, pos.x, pos.z);
        let on_pad = pad_y.is_some_and(|py| py >= fp.center_y - 0.15);
        let over_liquid = fp.max_y <= liq_floor + 0.15;

        let tank_uphill_steep =
            fp.center_normal.y < TANK_MAX_SLOPE_COS || fp.steepest_y >= fp.center_y - 0.05;
        if !on_pad && !over_liquid && tank_uphill_steep && fp.steepest_normal.y < TANK_MAX_SLOPE_COS
        {
            let slide_n =
                Vec3::new(fp.steepest_normal.x, 0.0, fp.steepest_normal.z).normalize_or_zero();
            let step_h = Vec3::new(pos.x - prev_pos.x, 0.0, pos.z - prev_pos.z);
            let into = step_h.dot(slide_n);
            if slide_n.length_squared() > 0.5 && (into < 0.0 || fp.max_y > prev_pos.y - 0.5) {
                if into < 0.0 {
                    pos.x -= slide_n.x * into;
                    pos.z -= slide_n.z * into;
                }
                let vn = vel.dot(slide_n);
                if vn < 0.0 {
                    max_impact = max_impact.max(-vn);
                    impact_n = slide_n;
                    vel.x -= slide_n.x * vn;
                    vel.z -= slide_n.z * vn;
                }
                hit_wall = true;
            }
        }

        // Compute multi-point hover elevation so prow & skirts stay strictly above terrain & liquid!
        let base_g = world.ground_support_y(pos.x, pos.z).max(liq_floor);
        let lift_y = base_g.max(fp.avg_y).max(fp.max_y - 0.55) + 1.45;
        pos.y = clamp(lift_y, base_g + 1.35, base_g + 2.05);

        // 2. 4-pass Gauss-Seidel contact solver against arch, structures, ships, and other tanks
        let mut prev_n: Option<Vec3> = None;
        for _ in 0..4 {
            let Some((c, other_tank)) = find_tank_contact(world, tank_idx, pos, yaw) else {
                break;
            };
            // Flatten wall normal for repulsor hover tank horizontal sliding (unless pure ceiling)
            let h_n = Vec3::new(c.normal.x, 0.0, c.normal.z);
            let n = if h_n.length_squared() > 0.04 {
                h_n.normalize_or_zero()
            } else {
                // Overhead roof (e.g. trying to enter low doorway): push back opposite velocity
                let back = -Vec3::new(vel.x, 0.0, vel.z).normalize_or_zero();
                if back.length_squared() > 0.5 {
                    back
                } else {
                    Vec3::Z
                }
            };
            let push_depth = if h_n.length_squared() > 0.04 {
                c.depth
            } else {
                c.depth.max(0.35)
            };

            if let Some(oi) = other_tank
                && let Some(other) = world.hover_tanks.get_mut(oi)
            {
                // Symmetric tank-vs-tank separation + momentum-conserving impulse!
                let other_parked = other.pilot == crate::world::PilotKind::Parked;
                let (w_self, w_other) = if other_parked {
                    (0.85, 0.15)
                } else {
                    (0.5, 0.5)
                };
                pos.x = clamp(pos.x + n.x * (push_depth * w_self), -xy_bound, xy_bound);
                pos.z = clamp(pos.z + n.z * (push_depth * w_self), -xy_bound, xy_bound);
                other.position.x = clamp(
                    other.position.x - n.x * (push_depth * w_other),
                    -xy_bound,
                    xy_bound,
                );
                other.position.z = clamp(
                    other.position.z - n.z * (push_depth * w_other),
                    -xy_bound,
                    xy_bound,
                );
                let rel_v = vel - other.velocity;
                let vn = rel_v.dot(n);
                if vn < 0.0 {
                    let j = -(1.25) * vn;
                    vel.x += n.x * (j * w_self);
                    vel.z += n.z * (j * w_self);
                    if !other_parked {
                        other.velocity.x -= n.x * (j * w_other);
                        other.velocity.z -= n.z * (j * w_other);
                    }
                    max_impact = max_impact.max(-vn);
                    impact_n = n;
                }
            } else {
                pos.x = clamp(pos.x + n.x * push_depth, -xy_bound, xy_bound);
                pos.z = clamp(pos.z + n.z * push_depth, -xy_bound, xy_bound);
                let vn = vel.dot(n);
                if vn < 0.0 {
                    max_impact = max_impact.max(-vn);
                    impact_n = n;
                }
                project_velocity_with_crease(&mut vel, n, prev_n, 0.05);
                prev_n = Some(n);
            }
            hit_wall = true;
        }
    }

    let liq_floor = world.map.liquid_level.unwrap_or(f32::NEG_INFINITY);
    let final_fp = world
        .terrain
        .sample_oriented_hull(&world.map, pos.x, pos.z, yaw, 3.0, 4.5);
    let final_base = world.ground_support_y(pos.x, pos.z).max(liq_floor);
    let over_liq = final_fp.max_y <= liq_floor + 0.15;
    let target_y = final_base.max(final_fp.avg_y).max(final_fp.max_y - 0.55) + 1.45;
    let smooth_y = clamp(
        start_pos.y + (target_y - start_pos.y) * clamp(dt * 14.0, 0.0, 1.0),
        final_base.max(final_fp.max_y - 0.65) + 1.30,
        final_base + 2.15,
    );
    pos.y = smooth_y;

    MoveResult {
        position: sanitize_vec3(pos, start_pos),
        velocity: sanitize_vec3(vel, Vec3::ZERO),
        grounded: true,
        hit_wall,
        hit_ceiling: false,
        on_cruiser_hangar: None,
        max_impact_speed: max_impact,
        impact_normal: impact_n,
        slope_pitch: if over_liq { 0.0 } else { final_fp.slope_pitch },
        slope_roll: if over_liq { 0.0 } else { final_fp.slope_roll },
    }
}

/// Evaluates deepest 3D solid contact for a flying Starfighter sphere (`r = 4.4m`) against
/// terrain, landing pads, architecture, structures, hover tanks, other starfighters,
/// orbital asteroids, and Capital Cruiser composite hulls (leaving the open hangar flyable!).
#[inline(never)]
fn find_starfighter_contact(
    world: &World,
    ship_idx: usize,
    pos: Vec3,
    rot: Quat,
    radius: f32,
) -> Option<(Contact, Option<usize>)> {
    let mut best: Option<(Contact, Option<usize>)> = None;
    let mut take = |ct: Contact, other_ship: Option<usize>| {
        if ct.depth > 1e-5 && best.is_none_or(|(b, _)| ct.depth > b.depth) {
            best = Some((ct, other_ship));
        }
    };

    // 1. Ground regime: exact rendered terrain multi-point + landing pads + arch + structures + tanks
    if pos.y < 1400.0 {
        let right = rot.right();
        let fwd = rot.forward();
        // Check center, wingtips (±4.6m), and nose/tail (±4.6m) against exact rendered terrain!
        let sample_pts = [
            (pos, 2.35f32),
            (pos + right * 4.5, 1.45),
            (pos - right * 4.5, 1.45),
            (pos + fwd * 4.6, 1.45),
            (pos - fwd * 4.2, 1.45),
        ];
        for &(sp, min_clear) in &sample_pts {
            let (ty, tn) = world.terrain.sample(&world.map, sp.x, sp.z);
            let pad_y = landing_pad_support_y(world, sp.x, sp.z).unwrap_or(f32::NEG_INFINITY);
            let surf_y = ty.max(pad_y);
            let surf_n = if pad_y > ty { Vec3::Y } else { tn };
            let pen = (surf_y + min_clear) - sp.y;
            if pen > 0.0 {
                // Blend upward normal with terrain slope normal so hitting a mountain pushes outward!
                let n = if surf_n.y < 0.85 {
                    (surf_n + Vec3::new(0.0, 0.35, 0.0)).normalize_or_zero()
                } else {
                    surf_n
                };
                take(
                    Contact {
                        normal: n,
                        depth: pen,
                    },
                    None,
                );
            }
        }

        if let Some(ct) = arch_sphere_deepest_contact(world, pos, radius, true) {
            take(ct, None);
        }
        for prop in &world.structures {
            if !prop.blocks_movement {
                continue;
            }
            if pos.x + radius < prop.aabb.min.x - 1.5
                || pos.x - radius > prop.aabb.max.x + 1.5
                || pos.z + radius < prop.aabb.min.z - 1.5
                || pos.z - radius > prop.aabb.max.z + 1.5
                || pos.y - radius > prop.aabb.max.y + 1.0
                || pos.y + radius < prop.aabb.min.y - 1.0
            {
                continue;
            }
            if let Some(ct) = structure_obb(prop).sphere_contact(pos, radius) {
                take(ct, None);
            }
        }
        // Outdoor procedural rock formations & tall trees (including overhead canopy!)
        for obs in &world.natural_obstacles {
            if let Some(ct) = natural_obstacle_sphere_contact(obs, pos, radius, true) {
                take(ct, None);
            }
        }
        for col in &world.dressing.colliders {
            let max_r = col.bound_radius + radius;
            if pos.distance_squared(col.bound_center) > max_r * max_r {
                continue;
            }
            if let Some(ct) = col.obb.sphere_contact(pos, radius) {
                take(ct, None);
            }
        }
        for tank in &world.hover_tanks {
            if !tank.alive || pos.distance_squared(tank.position) > (8.5 + radius).powi(2) {
                continue;
            }
            if let Some(ct) = hover_tank_obb(tank).sphere_contact(pos, radius) {
                take(ct, None);
            }
        }
    }

    // 2. Orbital regime: Capital Cruiser solid composite hull (hollow open hangar!) + Asteroids
    if pos.y > 2200.0 {
        for cruiser in &world.capital_ships {
            if let Some(ct) = cruiser_sphere_contact(cruiser, pos, radius) {
                take(ct, None);
            }
        }
        for rock in &world.asteroids {
            let r_rock = rock.radius * 0.92;
            if let Some(ct) = sphere_sphere_contact(pos, radius, rock.position, r_rock) {
                take(ct, None);
            }
        }
    }

    // 3. Other Starfighters (parked or flying!)
    for (oi, other) in world.starfighters.iter().enumerate() {
        if oi == ship_idx || !other.alive {
            continue;
        }
        if pos.distance_squared(other.position) > (11.0 + radius).powi(2) {
            continue;
        }
        for obb in &starfighter_obbs(other) {
            if let Some(ct) = obb.sphere_contact(pos, radius * 0.72) {
                take(ct, Some(oi));
            }
        }
    }

    best
}

/// Swept-sphere guard for high-speed Starfighter steps (up to `380 m/s`) against Capital Cruisers,
/// Asteroids, Architecture, Structures, and Terrain so nothing can ever tunnel through a wall or hull.
#[inline(never)]
fn swept_starfighter_guard(
    world: &World,
    origin: Vec3,
    dir: Vec3,
    dist: f32,
    radius: f32,
) -> Option<(f32, Vec3)> {
    let mut best_t = dist;
    let mut best_n = Vec3::Y;
    let mut hit = false;

    if origin.y < 1400.0 || origin.y + dir.y * dist < 1400.0 {
        if let Some((t, n)) = world.terrain.raycast(&world.map, origin, dir, best_t, 2.35)
            && t < best_t
        {
            best_t = t;
            best_n = n;
            hit = true;
        }
        if let Some((t, n)) = world.arch.raycast(origin, dir, best_t, true)
            && t < best_t
        {
            best_t = t;
            best_n = n;
            hit = true;
        }
        for prop in &world.structures {
            if !prop.blocks_movement {
                continue;
            }
            if let Some((t, n)) =
                structure_obb(prop).swept_sphere(origin, dir, best_t, radius * 0.65)
                && t < best_t
            {
                best_t = t;
                best_n = n;
                hit = true;
            }
        }
        for obs in &world.natural_obstacles {
            if let Some((t, n)) =
                raycast_natural_obstacle(obs, origin, dir, best_t, radius * 0.65, true)
                && t < best_t
            {
                best_t = t;
                best_n = n;
                hit = true;
            }
        }
        for col in &world.dressing.colliders {
            let oc = col.bound_center - origin;
            let proj = clamp(oc.dot(dir), 0.0, best_t);
            let closest = origin + dir * proj;
            let cr = col.bound_radius + radius;
            if closest.distance_squared(col.bound_center) > cr * cr {
                continue;
            }
            if let Some((t, n)) = col.obb.swept_sphere(origin, dir, best_t, radius * 0.65)
                && t < best_t
            {
                best_t = t;
                best_n = n;
                hit = true;
            }
        }
    }

    if origin.y > 2200.0 || origin.y + dir.y * dist > 2200.0 {
        for cruiser in &world.capital_ships {
            if let Some((t, n)) = raycast_cruiser_hull(cruiser, origin, dir, best_t, radius * 0.75)
                && t < best_t
            {
                best_t = t;
                best_n = n;
                hit = true;
            }
        }
        for rock in &world.asteroids {
            if let Some((t, n)) = ray_sphere(
                origin,
                dir,
                best_t,
                rock.position,
                rock.radius * 0.92 + radius * 0.7,
            ) && t < best_t
            {
                best_t = t;
                best_n = n;
                hit = true;
            }
        }
    }

    hit.then_some((best_t, best_n))
}

/// Unified CCD + swept-sphere + 4-pass `move_and_slide` for Player & AI Starfighters.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub fn move_and_slide_starfighter(
    world: &mut World,
    ship_idx: usize,
    start_pos: Vec3,
    start_vel: Vec3,
    rot: Quat,
    dt: f32,
    xy_bound: f32,
    max_y: f32,
) -> MoveResult {
    let radius = 3.8f32;
    let mut pos = sanitize_vec3(start_pos, Vec3::ZERO);
    let mut vel = sanitize_vec3(start_vel, Vec3::ZERO);

    let total_dist = (vel * dt).length();
    let substeps = ((total_dist / 1.9).ceil() as usize).clamp(1, 16);
    let sub_dt = dt / (substeps as f32);

    let mut hit_wall = false;
    let mut max_impact = 0.0f32;
    let mut impact_n = Vec3::Y;

    for _ in 0..substeps {
        let step_delta = vel * sub_dt;
        let step_len = step_delta.length();
        if step_len > 1.5 {
            let dir = step_delta / step_len;
            if let Some((hit_t, hit_n)) = swept_starfighter_guard(world, pos, dir, step_len, radius)
            {
                pos += dir * (hit_t - 0.12).max(0.0);
                let vn = vel.dot(hit_n);
                if vn < 0.0 {
                    max_impact = max_impact.max(-vn);
                    impact_n = hit_n;
                    let bounce = if -vn > 40.0 { 0.32 } else { 0.08 };
                    vel -= hit_n * ((1.0 + bounce) * vn);
                }
                hit_wall = true;
            } else {
                pos += step_delta;
            }
        } else {
            pos += step_delta;
        }

        pos.x = clamp(pos.x, -xy_bound, xy_bound);
        pos.z = clamp(pos.z, -xy_bound, xy_bound);
        pos.y = clamp(pos.y, -200.0, max_y);

        // 4-pass Gauss-Seidel depenetration & deflection
        for _ in 0..4 {
            let Some((c, other_ship)) = find_starfighter_contact(world, ship_idx, pos, rot, radius)
            else {
                break;
            };
            if let Some(oi) = other_ship
                && let Some(other) = world.starfighters.get_mut(oi)
            {
                let other_parked = other.pilot == crate::world::PilotKind::Parked;
                let (ws, wo) = if other_parked { (1.0, 0.0) } else { (0.5, 0.5) };
                pos += c.normal * (c.depth * ws);
                if wo > 0.0 {
                    other.position -= c.normal * (c.depth * wo);
                }
                let rel_v = vel - other.velocity;
                let vn = rel_v.dot(c.normal);
                if vn < 0.0 {
                    max_impact = max_impact.max(-vn);
                    impact_n = c.normal;
                    let j = -1.35 * vn;
                    vel += c.normal * (j * ws);
                    if wo > 0.0 {
                        other.velocity -= c.normal * (j * wo);
                    }
                }
            } else {
                pos += c.normal * c.depth;
                let vn = vel.dot(c.normal);
                if vn < 0.0 {
                    max_impact = max_impact.max(-vn);
                    impact_n = c.normal;
                    let bounce = if -vn > 40.0 { 0.28 } else { 0.05 };
                    vel -= c.normal * ((1.0 + bounce) * vn);
                }
            }
            hit_wall = true;
        }
    }

    MoveResult {
        position: sanitize_vec3(pos, start_pos),
        velocity: sanitize_vec3(vel, Vec3::ZERO),
        grounded: false,
        hit_wall,
        hit_ceiling: false,
        on_cruiser_hangar: world.cruiser_hangar_containing(pos),
        max_impact_speed: max_impact,
        impact_normal: impact_n,
        slope_pitch: 0.0,
        slope_roll: 0.0,
    }
}

/// Computes gentle, fair speed-scaled scrape/crash damage for a player Starfighter impact.
/// Slow bumps / hangar landings (`<= 35 m/s`) take zero damage; high-speed crashes scale smoothly
/// up to `95` (never instakilling a healthy `340` total HP+shield ship!).
#[inline]
pub fn starfighter_impact_damage(impact_speed: f32) -> f32 {
    if impact_speed <= 35.0 {
        0.0
    } else {
        clamp((impact_speed - 35.0) * 0.45, 0.0, 95.0)
    }
}

/// Searches radial rings around `vehicle_pos` for a guaranteed non-penetrating, walkable,
/// clear disembark spot for a trooper (`r = 0.65m`, `h = 1.85m`), honoring Cruiser hangar bounds.
#[inline(never)]
pub fn find_safe_disembark_pos(
    world: &World,
    vehicle_pos: Vec3,
    right_flat: Vec3,
    fwd_flat: Vec3,
    base_dist: f32,
    hangar_cruiser: Option<usize>,
) -> Vec3 {
    let r_dir = if right_flat.length_squared() > 0.1 {
        right_flat.normalize_or_zero()
    } else {
        Vec3::X
    };
    let f_dir = if fwd_flat.length_squared() > 0.1 {
        fwd_flat.normalize_or_zero()
    } else {
        Vec3::NEG_Z
    };

    // Preferred order: +right, -right, -fwd, +fwd, plus 4 diagonals across three radial rings.
    use core::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};
    const ANGLES: [f32; 8] = [
        0.0,
        PI,
        -FRAC_PI_2,
        FRAC_PI_2,
        FRAC_PI_4,
        -FRAC_PI_4,
        3.0 * FRAC_PI_4,
        -3.0 * FRAC_PI_4,
    ];

    for &dist in &[base_dist, base_dist + 2.4, base_dist + 4.8] {
        for &ang in &ANGLES {
            let (sa, ca) = ang.sin_cos();
            let offset = (r_dir * ca + f_dir * sa) * dist;
            let mut cand = vehicle_pos + offset;

            if let Some(ci) = hangar_cruiser
                && let Some(cruiser) = world.capital_ships.get(ci)
            {
                let mut local = cruiser.world_to_local(cand);
                local.x = clamp(local.x, -38.0, 38.0);
                local.z = clamp(local.z, -18.0, 62.0);
                local.y = cruiser.hangar_deck_local_y;
                cand = cruiser.local_to_world(local);
            } else {
                cand.x = clamp(cand.x, -1140.0, 1140.0);
                cand.z = clamp(cand.z, -1140.0, 1140.0);
                let (ty, tn) = world.terrain.sample(&world.map, cand.x, cand.z);
                if tn.y < INFANTRY_MAX_SLOPE_COS {
                    continue;
                }
                cand.y = world.ground_support_y(cand.x, cand.z).max(ty);
            }

            if !overlaps_any_solid_capsule(world, cand, 1.85, 0.72, None, None) {
                return cand;
            }
        }
    }

    // Fallback: 12-spoke outer sweep or directly atop the vehicle/hangar deck center
    for k in 0..12 {
        let a = (k as f32) * (TAU / 12.0);
        let (sa, ca) = a.sin_cos();
        let mut cand = vehicle_pos + (r_dir * ca + f_dir * sa) * (base_dist + 6.5);
        if let Some(ci) = hangar_cruiser
            && let Some(cruiser) = world.capital_ships.get(ci)
        {
            let mut local = cruiser.world_to_local(cand);
            local.x = clamp(local.x, -38.0, 38.0);
            local.z = clamp(local.z, -18.0, 62.0);
            local.y = cruiser.hangar_deck_local_y;
            cand = cruiser.local_to_world(local);
        } else {
            cand.x = clamp(cand.x, -1140.0, 1140.0);
            cand.z = clamp(cand.z, -1140.0, 1140.0);
            cand.y = world.ground_support_y(cand.x, cand.z);
        }
        if !overlaps_any_solid_capsule(world, cand, 1.85, 0.68, None, None) {
            return cand;
        }
    }

    if let Some(ci) = hangar_cruiser
        && let Some(cruiser) = world.capital_ships.get(ci)
    {
        cruiser.local_to_world(Vec3::new(-10.5, cruiser.hangar_deck_local_y, 26.0))
    } else {
        let x = clamp(vehicle_pos.x, -1140.0, 1140.0);
        let z = clamp(vehicle_pos.z, -1140.0, 1140.0);
        Vec3::new(x, world.ground_support_y(x, z) + 2.8, z)
    }
}

/// Terrain-, Architecture-, Structure-, Capital Cruiser-, and Asteroid-aware spring-arm camera
/// pullback fraction in `[0.12..1.0]` from `pivot` to `desired_eye`.
#[inline(never)]
pub fn raycast_camera_fraction(world: &World, pivot: Vec3, desired_eye: Vec3) -> f32 {
    let delta = desired_eye - pivot;
    let dist = delta.length();
    if dist < 0.25 {
        return 1.0;
    }
    let dir = delta / dist;
    let mut best_t = dist;
    let mut hit = false;

    // 1. Ground regime: exact rendered terrain (+0.48m near-clip clearance), architecture, ALL structures
    if pivot.y < 1400.0 || desired_eye.y < 1400.0 {
        if let Some((t, _)) = world.terrain.raycast(&world.map, pivot, dir, best_t, 0.48)
            && t < best_t
        {
            best_t = t;
            hit = true;
        }
        if let Some((t, _)) = world.arch.raycast(pivot, dir, best_t, true)
            && t < best_t
        {
            best_t = t;
            hit = true;
        }
        for prop in &world.structures {
            if !prop.blocks_movement {
                continue;
            }
            if let Some((t, _)) = structure_obb(prop).ray_intersect(pivot, dir, best_t)
                && t < best_t
            {
                best_t = t;
                hit = true;
            }
        }
        for obs in &world.natural_obstacles {
            if let Some((t, _)) = raycast_natural_obstacle(obs, pivot, dir, best_t, 0.0, false)
                && t < best_t
            {
                best_t = t;
                hit = true;
            }
        }
        for col in &world.dressing.colliders {
            if !col.blocks_los {
                continue;
            }
            if let Some((t, _)) = col.obb.ray_intersect(pivot, dir, best_t)
                && t < best_t
            {
                best_t = t;
                hit = true;
            }
        }
    }

    // 2. Orbital regime: Capital Cruiser carved interior (when inside) OR composite hull + Asteroids
    if pivot.y > 2200.0 || desired_eye.y > 2200.0 {
        for cruiser in &world.capital_ships {
            let hit_res = if cruiser.is_in_interior(pivot) {
                raycast_cruiser_interior(cruiser, pivot, dir, best_t, 0.25, true)
            } else {
                raycast_cruiser_hull(cruiser, pivot, dir, best_t, 0.35)
            };
            if let Some((t, _)) = hit_res
                && t < best_t
            {
                best_t = t;
                hit = true;
            }
        }
        for rock in &world.asteroids {
            if let Some((t, _)) = ray_sphere(pivot, dir, best_t, rock.position, rock.radius * 0.94)
                && t < best_t
            {
                best_t = t;
                hit = true;
            }
        }
    }

    if hit {
        clamp((best_t - 0.38).max(0.42) / dist, 0.04, 1.0)
    } else {
        1.0
    }
}

/// Compact static-only depenetration used by spawn placement & initial unit placement.
#[inline(never)]
pub fn resolve_static_capsule(world: &World, pos: Vec3, radius: f32, height: f32) -> Vec3 {
    let mut out = pos;
    for _ in 0..4 {
        let mut best: Option<Contact> =
            arch_capsule_deepest_contact(world, out, height, radius, false);
        for prop in &world.structures {
            if !prop.blocks_movement {
                continue;
            }
            if out.x + radius < prop.aabb.min.x - 1.5
                || out.x - radius > prop.aabb.max.x + 1.5
                || out.z + radius < prop.aabb.min.z - 1.5
                || out.z - radius > prop.aabb.max.z + 1.5
                || out.y > prop.aabb.max.y + 0.25
                || out.y + height < prop.aabb.min.y - 0.25
            {
                continue;
            }
            if let Some(c) = structure_obb(prop).capsule_contact(out, height, radius)
                && best.is_none_or(|b| c.depth > b.depth)
            {
                best = Some(c);
            }
        }
        for obs in &world.natural_obstacles {
            if let Some(c) = natural_obstacle_capsule_contact(obs, out, height, radius)
                && best.is_none_or(|b| c.depth > b.depth)
            {
                best = Some(c);
            }
        }
        for col in &world.dressing.colliders {
            let max_r = col.bound_radius + radius + height;
            if out.distance_squared(col.bound_center) > max_r * max_r {
                continue;
            }
            if let Some(c) = col.obb.capsule_contact(out, height, radius)
                && best.is_none_or(|b| c.depth > b.depth)
            {
                best = Some(c);
            }
        }
        let Some(c) = best else {
            break;
        };
        let hn = Vec2::new(c.normal.x, c.normal.z);
        if hn.length_squared() > 1e-4 {
            let u = hn.normalize_or_zero();
            out.x += u.x * c.depth;
            out.z += u.y * c.depth;
        } else {
            out += c.normal * c.depth;
        }
    }
    out
}

/// Zero-allocation swept horizontal obstacle probe for AI navigation feelers.
/// Checks `ArchitectureWorld` (walls, window sills, and low roofs for vehicles),
/// all blocking `StructureProp` OBBs (Bunkers, Towers, Barricades, Boulders),
/// steep unwalkable terrain (`normal.y < min_slope_cos`), and dynamic Hover Tanks / low Starfighters.
/// Returns nearest `(hit_dist, outward_horizontal_normal)`.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub fn probe_ground_obstacle(
    world: &World,
    origin: Vec3,
    dir_xz: Vec3,
    max_t: f32,
    inflate_r: f32,
    min_slope_cos: f32,
    ignore_tank: Option<usize>,
) -> Option<(f32, Vec3)> {
    let dir = Vec3::new(dir_xz.x, 0.0, dir_xz.z).normalize_or_zero();
    if dir.length_squared() < 0.5 || max_t <= 0.05 {
        return None;
    }

    let is_vehicle = inflate_r > 1.8;
    let pad_y = if is_vehicle { 1.25 } else { 0.35 };
    let end = origin + dir * max_t;
    let rx_min = origin.x.min(end.x) - inflate_r;
    let rx_max = origin.x.max(end.x) + inflate_r;
    let rz_min = origin.z.min(end.z) - inflate_r;
    let rz_max = origin.z.max(end.z) + inflate_r;

    let mut best_t = max_t;
    let mut best_n = Vec3::Y;
    let mut hit = false;

    #[inline]
    fn record_hit(dir: Vec3, t: f32, n: Vec3, best_t: &mut f32, best_n: &mut Vec3, hit: &mut bool) {
        let hn = Vec3::new(n.x, 0.0, n.z);
        let wn = if hn.length_squared() > 1e-4 {
            hn.normalize_or_zero()
        } else {
            -dir
        };
        if t <= 1e-4 && dir.dot(wn) >= -0.15 {
            return;
        }
        if t < *best_t {
            *best_t = t;
            *best_n = wn;
            *hit = true;
        }
    }

    // 1. ArchitectureWorld walls, window sills, and low roofs (for Hover Tanks)
    for b in &world.arch.buildings {
        if rx_max < b.world_aabb.min.x
            || rx_min > b.world_aabb.max.x
            || rz_max < b.world_aabb.min.z
            || rz_min > b.world_aabb.max.z
        {
            continue;
        }
        let lo = b.inv_rot.mul_vec3(origin - b.origin);
        let ld = b.inv_rot.mul_vec3(dir);
        let start = b.box_start as usize;
        let end_idx = start + b.box_len as usize;
        let Some(boxes) = world.arch.boxes.get(start..end_idx) else {
            continue;
        };
        for bx in boxes {
            let (ymin, ymax) = match bx.kind {
                crate::world::ArchBoxKind::FloorDeck => {
                    if !is_vehicle || bx.max.y <= 0.8 || bx.min.y >= 5.6 {
                        continue;
                    }
                    (bx.min.y - 2.6, bx.max.y + 0.5)
                }
                crate::world::ArchBoxKind::HangarShield => {
                    if is_vehicle || bx.min.y >= lo.y + 1.1 || bx.max.y <= lo.y - 0.45 {
                        continue;
                    }
                    (bx.min.y - 0.5, bx.max.y + 0.45)
                }
                crate::world::ArchBoxKind::SolidWall | crate::world::ArchBoxKind::WindowSlit => {
                    let lo_hi = if is_vehicle { lo.y + 1.9 } else { lo.y + 1.1 };
                    let lo_lo = if is_vehicle { lo.y - 1.35 } else { lo.y - 0.45 };
                    if bx.min.y >= lo_hi || bx.max.y <= lo_lo {
                        continue;
                    }
                    if is_vehicle {
                        (bx.min.y - 1.35, bx.max.y + 1.25)
                    } else {
                        (bx.min.y - 0.5, bx.max.y + 0.45)
                    }
                }
            };
            let bmin = Vec3::new(bx.min.x - inflate_r, ymin, bx.min.z - inflate_r);
            let bmax = Vec3::new(bx.max.x + inflate_r, ymax, bx.max.z + inflate_r);
            if let Some((t, ln)) =
                crate::world::architecture::ray_aabb_with_normal(bmin, bmax, lo, ld, best_t)
            {
                let wn = b.rot.mul_vec3(ln).normalize_or_zero();
                record_hit(dir, t, wn, &mut best_t, &mut best_n, &mut hit);
            }
        }
    }

    // 2. Solid StructureProps (Bunkers, Command Towers, Barricades, Boulders)
    for prop in &world.structures {
        if !prop.blocks_movement {
            continue;
        }
        if rx_max < prop.aabb.min.x - 1.5
            || rx_min > prop.aabb.max.x + 1.5
            || rz_max < prop.aabb.min.z - 1.5
            || rz_min > prop.aabb.max.z + 1.5
            || origin.y - pad_y > prop.aabb.max.y
            || origin.y + pad_y < prop.aabb.min.y
        {
            continue;
        }
        if let Some((t, wn)) =
            structure_obb(prop).ray_intersect_padded(origin, dir, best_t, inflate_r, pad_y)
        {
            record_hit(dir, t, wn, &mut best_t, &mut best_n, &mut hit);
        }
    }

    // 2b. Procedural Outdoor Natural Obstacles (Tree Trunks, Logs, Stumps & Rock Formations)
    if origin.y < 1400.0 {
        for obs in &world.natural_obstacles {
            let br = obs.bound_radius + inflate_r;
            if obs.bound_center.x + br < rx_min
                || obs.bound_center.x - br > rx_max
                || obs.bound_center.z + br < rz_min
                || obs.bound_center.z - br > rz_max
                || origin.y - pad_y > obs.bound_center.y + obs.bound_radius
                || origin.y + pad_y < obs.bound_center.y - obs.bound_radius
            {
                continue;
            }
            if let Some((t, wn)) =
                probe_natural_obstacle_padded(obs, origin, dir, best_t, inflate_r, pad_y)
            {
                record_hit(dir, t, wn, &mut best_t, &mut best_n, &mut hit);
            }
        }
        // 2c. Solid Battlefield & Indoor Dressing Colliders (crates, barriers, wrecks, consoles)
        for col in &world.dressing.colliders {
            let br = col.bound_radius + inflate_r;
            if col.bound_center.x + br < rx_min
                || col.bound_center.x - br > rx_max
                || col.bound_center.z + br < rz_min
                || col.bound_center.z - br > rz_max
                || origin.y - pad_y > col.bound_center.y + col.bound_radius
                || origin.y + pad_y < col.bound_center.y - col.bound_radius
            {
                continue;
            }
            if let Some((t, wn)) =
                col.obb
                    .ray_intersect_padded(origin, dir, best_t, inflate_r, pad_y)
            {
                record_hit(dir, t, wn, &mut best_t, &mut best_n, &mut hit);
            }
        }
    }

    // 3. Dynamic Hover Tanks (parked or patrolling)
    for (ti, tank) in world.hover_tanks.iter().enumerate() {
        if !tank.alive || Some(ti) == ignore_tank {
            continue;
        }
        if tank.position.x + 6.0 < rx_min
            || tank.position.x - 6.0 > rx_max
            || tank.position.z + 6.0 < rz_min
            || tank.position.z - 6.0 > rz_max
        {
            continue;
        }
        if let Some((t, wn)) =
            hover_tank_obb(tank).ray_intersect_padded(origin, dir, best_t, inflate_r, pad_y)
        {
            record_hit(dir, t, wn, &mut best_t, &mut best_n, &mut hit);
        }
    }

    // 4. Parked / low-altitude Starfighters
    for ship in &world.starfighters {
        if !ship.alive || ship.position.y > origin.y + 6.5 {
            continue;
        }
        if ship.position.x + 7.5 < rx_min
            || ship.position.x - 7.5 > rx_max
            || ship.position.z + 7.5 < rz_min
            || ship.position.z - 7.5 > rz_max
        {
            continue;
        }
        for obb in &starfighter_obbs(ship) {
            if let Some((t, wn)) = obb.ray_intersect_padded(origin, dir, best_t, inflate_r, pad_y) {
                record_hit(dir, t, wn, &mut best_t, &mut best_n, &mut hit);
            }
        }
    }

    // 5. Steep unwalkable uphill cliffs, downhill pit/cliff drop-offs, and lava rim margins
    if min_slope_cos > 0.0
        && origin.y < 1400.0
        && best_t > 0.4
        && let Some((t, normal)) =
            probe_terrain_surface_hazard(world, origin, dir, best_t, inflate_r, min_slope_cos, true)
    {
        record_hit(dir, t, normal, &mut best_t, &mut best_n, &mut hit);
    }

    hit.then_some((best_t, best_n))
}

/// Evaluates whether a single terrain sample `(sx, sz)` along horizontal ray `dir` represents a
/// steep downhill cliff-lip / slide-in pit drop-off, an unclimbable steep-walled depression, or a
/// lava crater rim margin. Returns an outward horizontal rim normal pointing away from the hazard.
#[allow(clippy::too_many_arguments)]
#[inline]
fn eval_drop_or_lava_hazard(
    world: &World,
    orig_ty: f32,
    dir: Vec3,
    sx: f32,
    sz: f32,
    sy: f32,
    sn: Vec3,
    is_vehicle: bool,
    min_slope_cos: f32,
    submerged_water: bool,
    lava_level: Option<f32>,
) -> Option<Vec3> {
    let eff_sy = if is_vehicle {
        sy.max(world.map.liquid_level.unwrap_or(f32::NEG_INFINITY))
    } else {
        sy
    };
    let drop = orig_ty - eff_sy;
    let down_dot = dir.x * sn.x + dir.z * sn.z;

    let drop_thresh = if is_vehicle { 4.0 } else { 2.8 };
    let drop_slope_cos = if is_vehicle {
        TANK_DROP_SLOPE_COS
    } else {
        INFANTRY_DROP_SLOPE_COS
    };

    // 1. Touching ANY unwalkable cliff face (>46 deg inf / >38 deg tank) overlooking a real drop:
    //    triggers the moment the sample steps lower onto the unwalkable face (drop > 0.05m, even
    //    grazing a corner onto an adjacent pit wall!), or contour-skirting level with orig_ty.
    let unwalkable_lip = !submerged_water
        && sn.y < min_slope_cos
        && (drop > 0.05 || (down_dot >= -0.25 && eff_sy <= orig_ty + 0.25))
        && {
            let beyond = if is_vehicle { 6.5 } else { 3.5 };
            let sn_h = Vec3::new(sn.x, 0.0, sn.z).normalize_or_zero();
            let probe_dir = if sn_h.length_squared() > 0.25 {
                sn_h
            } else {
                dir
            };
            let (by, _) = world.terrain.sample(
                &world.map,
                sx + probe_dir.x * beyond,
                sz + probe_dir.z * beyond,
            );
            let eff_by = if is_vehicle {
                by.max(world.map.liquid_level.unwrap_or(f32::NEG_INFINITY))
            } else {
                by
            };
            orig_ty - eff_by >= drop_thresh || eff_sy - eff_by >= drop_thresh
        };

    // 2. Sharp steep downhill cliff lip / slide-in pit rim (>38 deg inf / >32 deg tank)
    let steep_drop = !unwalkable_lip
        && !submerged_water
        && drop >= drop_thresh
        && sn.y < drop_slope_cos
        && down_dot >= -0.25;

    // 3. Descending into a steep-walled depression whose continuation hits an unclimbable face
    let basin_drop = !unwalkable_lip
        && !steep_drop
        && !submerged_water
        && drop >= (if is_vehicle { 3.0 } else { 2.0 })
        && down_dot >= -0.15
        && sn.y < BASIN_CHECK_SLOPE_COS
        && {
            let beyond = if is_vehicle { 8.0 } else { 4.5 };
            let (by, bn) =
                world
                    .terrain
                    .sample(&world.map, sx + dir.x * beyond, sz + dir.z * beyond);
            bn.y < min_slope_cos && by < orig_ty - drop_thresh * 0.75
        };

    // 4. Molten lava & steep volcanic crater rim margin (never blocks climbing UPHILL out of lava!)
    let lava_rim = lava_level.is_some_and(|ly| {
        let moving_up_out = orig_ty < ly + 0.65 && sy > orig_ty + 0.15;
        !moving_up_out
            && (sy < ly + 0.85 || (sy < ly + 2.5 && sn.y < LAVA_RIM_SLOPE_COS && down_dot >= -0.15))
    });

    if !unwalkable_lip && !steep_drop && !basin_drop && !lava_rim {
        return None;
    }

    // Outward rim normal points BACK away from the pit/cliff/lava onto safe high ground.
    let horiz_sq = sn.x * sn.x + sn.z * sn.z;
    if horiz_sq > 0.02 {
        let away = Vec3::new(-sn.x, 0.0, -sn.z).normalize_or_zero();
        if away.dot(dir) < -0.05 {
            Some(away)
        } else {
            Some(-dir)
        }
    } else {
        Some(-dir)
    }
}

/// Shared zero-allocation terrain ray sampler for uphill cliffs (`include_uphill = true`),
/// downhill pit/cliff drop-offs, steep-walled depressions, and lava rim margins.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn probe_terrain_surface_hazard(
    world: &World,
    origin: Vec3,
    dir: Vec3,
    max_t: f32,
    inflate_r: f32,
    min_slope_cos: f32,
    include_uphill: bool,
) -> Option<(f32, Vec3)> {
    if origin.y >= 1400.0 || max_t <= 0.4 || world.arch.is_indoor_base {
        return None;
    }
    let is_vehicle = inflate_r > 1.8;
    let first_t = if is_vehicle { 1.8f32 } else { 0.35f32 };
    let step = if is_vehicle { 2.6f32 } else { 1.15f32 };
    let span = (max_t - first_t).max(0.0);
    let steps = ((span / step).ceil() as usize).clamp(0, 7) + 1;
    let dt_s = if steps > 1 {
        span / ((steps - 1) as f32)
    } else {
        0.0
    };
    let right = Vec3::new(-dir.z, 0.0, dir.x);
    let flank_off = if is_vehicle {
        inflate_r * 0.85
    } else {
        inflate_r * 0.95
    };
    let (orig_ty, _) = world.terrain.sample(&world.map, origin.x, origin.z);

    let water_bed_limit = if !is_vehicle
        && matches!(
            world.map.liquid_kind,
            crate::terrain_math::LiquidKind::Water | crate::terrain_math::LiquidKind::IceWater
        ) {
        world.map.liquid_level.map(|ly| ly + 0.25)
    } else {
        None
    };
    let lava_level =
        if !is_vehicle && world.map.liquid_kind == crate::terrain_math::LiquidKind::Lava {
            world.map.liquid_level
        } else {
            None
        };

    for i in 0..steps {
        let t = (first_t + (i as f32) * dt_s).min(max_t);
        let cx = origin.x + dir.x * t;
        let cz = origin.z + dir.z * t;
        let samples: [(f32, f32); 3] = [
            (cx, cz),
            (cx + right.x * flank_off, cz + right.z * flank_off),
            (cx - right.x * flank_off, cz - right.z * flank_off),
        ];
        for &(sx, sz) in &samples {
            let (sy, sn) = world.terrain.sample(&world.map, sx, sz);
            let submerged_water = water_bed_limit.is_some_and(|wl| sy < wl);
            let uphill_steep = include_uphill
                && !submerged_water
                && sn.y < min_slope_cos
                && (dir.x * sn.x + dir.z * sn.z) < -0.05;
            let drop_n = if uphill_steep {
                None
            } else {
                eval_drop_or_lava_hazard(
                    world,
                    orig_ty,
                    dir,
                    sx,
                    sz,
                    sy,
                    sn,
                    is_vehicle,
                    min_slope_cos,
                    submerged_water,
                    lava_level,
                )
            };
            if uphill_steep || drop_n.is_some() {
                let on_deck = landing_pad_support_y(world, sx, sz)
                    .is_some_and(|py| py >= sy - 0.15)
                    || world
                        .arch
                        .ground_floor_y(sx, sz)
                        .is_some_and(|ay| ay >= sy - 0.15);
                if !on_deck {
                    let normal = drop_n.unwrap_or(sn);
                    return Some((t, normal));
                }
            }
        }
    }
    None
}

/// Zero-allocation downhill cliff-lip, pit-rim, steep-basin, and lava-rim hazard probe.
/// Never triggers on gentle walkable downhill slopes, artificial decks, or shallow water.
/// Returns earliest `(hit_dist, outward_rim_normal)`.
#[inline(never)]
pub fn probe_terrain_drop_hazard(
    world: &World,
    origin: Vec3,
    dir_xz: Vec3,
    max_t: f32,
    inflate_r: f32,
    min_slope_cos: f32,
) -> Option<(f32, Vec3)> {
    let dir = Vec3::new(dir_xz.x, 0.0, dir_xz.z).normalize_or_zero();
    if dir.length_squared() < 0.5 || max_t <= 0.4 {
        return None;
    }
    probe_terrain_surface_hazard(world, origin, dir, max_t, inflate_r, min_slope_cos, false)
}
