//! Populating `HudState` from `Simulation`: world-to-screen markers, heading-rotated radar,
//! tactical maps, contextual combat alerts, off-screen chevrons, optical rangefinder & IFF.

use crate::math::{Mat4, Quat, Vec2, Vec3, clamp, world_to_screen};
use crate::terrain_math::{MAX_CORRIDORS, MAX_CPS};
use crate::types::{
    ActiveCaptureHud, AlertSeverity, AltitudeRegime, BlastDoorHud, CapitalShipHud, CombatAlert,
    CommandPostHud, DamageIndicator, Faction, FloorplanRect, GamePhase, IffMarker, InfantryClass,
    MinimapBox, OffscreenMarker, OffscreenMarkerKind, RadarBlip, RadarBlipKind, RespawnMapDot,
    SceneSnapshot, SubsystemHud, TargetInfoHud, TelemetrySnapshot,
};
use crate::world::{BlastDoorState, CapitalShip, LockTarget, PilotKind, Trooper, World};

use super::combat::trooper_ground_pos;
use super::flight::{
    build_target_info, compute_locked_target_info_for, compute_target_screen_pips_for,
    locked_target_pos,
};
use super::{
    CAPTURE_ZONE_RADIUS, DAMAGE_INDICATOR_DURATION, Simulation, shields, vehicle_specs, weapons,
};

/// Computes signed clockwise bearing in radians (`0` = ahead, `+PI/2` = right, `+-PI` = behind, `-PI/2` = left).
#[inline]
pub(crate) fn relative_bearing_xz(world_dir_xz: Vec2, fwd_xz: Vec3, right_xz: Vec3) -> f32 {
    let fwd_comp = world_dir_xz.x * fwd_xz.x + world_dir_xz.y * fwd_xz.z;
    let right_comp = world_dir_xz.x * right_xz.x + world_dir_xz.y * right_xz.z;
    right_comp.atan2(fwd_comp)
}

struct RadarCtx {
    ref_pos: Vec3,
    fwd_xz: Vec3,
    right_xz: Vec3,
    max_sq: f32,
}

impl RadarCtx {
    #[inline(never)]
    fn push(&self, blips: &mut Vec<RadarBlip>, pos: Vec3, fac: Faction, kind: RadarBlipKind) {
        push_radar_blip(blips, self, &pos, fac, kind);
    }
}

#[inline(never)]
fn push_radar_blip(
    blips: &mut Vec<RadarBlip>,
    ctx: &RadarCtx,
    world_pos: &Vec3,
    faction: Faction,
    kind: RadarBlipKind,
) {
    let d = *world_pos - ctx.ref_pos;
    if d.x * d.x + d.z * d.z > ctx.max_sq {
        return;
    }
    blips.push(RadarBlip {
        rel_x: d.x * ctx.right_xz.x + d.z * ctx.right_xz.z,
        rel_z: -(d.x * ctx.fwd_xz.x + d.z * ctx.fwd_xz.z),
        rel_y: d.y,
        faction,
        kind,
    });
}

#[inline]
fn project_minimap_box(
    world_center: Vec3,
    rot: Quat,
    half_x: f32,
    half_z: f32,
    kind: u8,
    ctx: &RadarCtx,
) -> MinimapBox {
    let d = world_center - ctx.ref_pos;
    let lx_w = rot.mul_vec3(Vec3::X);
    let mut ux = lx_w.x * ctx.right_xz.x + lx_w.z * ctx.right_xz.z;
    let mut uy = -(lx_w.x * ctx.fwd_xz.x + lx_w.z * ctx.fwd_xz.z);
    let ul = (ux * ux + uy * uy).sqrt().max(1e-4);
    ux /= ul;
    uy /= ul;
    MinimapBox {
        rel_x: d.x * ctx.right_xz.x + d.z * ctx.right_xz.z,
        rel_z: -(d.x * ctx.fwd_xz.x + d.z * ctx.fwd_xz.z),
        half_x,
        half_z,
        ux,
        uy,
        kind,
    }
}

#[inline(never)]
fn push_alert(dst: &mut Vec<CombatAlert>, text: &'static str, severity: AlertSeverity, pulse: f32) {
    if dst.len() < 3 {
        dst.push(CombatAlert {
            text,
            severity,
            pulse,
        });
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn push_offscreen(
    dst: &mut Vec<OffscreenMarker>,
    view_proj: &Mat4,
    axes: &[Vec3; 3],
    world_pos: &Vec3,
    faction: Faction,
    kind: OffscreenMarkerKind,
    label: &'static str,
    distance_m: f32,
) -> bool {
    let Some(angle_rad) = offscreen_angle(view_proj, axes[0], axes[1], axes[2], *world_pos) else {
        return false;
    };
    if dst.len() < 4 {
        dst.push(OffscreenMarker {
            angle_rad,
            faction,
            kind,
            label,
            distance_m,
        });
    }
    true
}

/// Returns `Some(angle_rad)` (clockwise from top) if `world_pos` lies outside the central screen
/// margin (`[0.06..0.94] x [0.10..0.90]`) or behind the camera; returns `None` when on-screen.
pub(crate) fn offscreen_angle(
    view_proj: &Mat4,
    cam_eye: Vec3,
    cam_right: Vec3,
    cam_fwd: Vec3,
    world_pos: Vec3,
) -> Option<f32> {
    if let Some(sp) = world_to_screen(view_proj, world_pos, 1.0, 1.0) {
        if (0.06..=0.94).contains(&sp.x) && (0.10..=0.90).contains(&sp.y) {
            return None;
        }
        let dx = sp.x - 0.5;
        let dy = sp.y - 0.5;
        return Some(dx.atan2(-dy));
    }
    let rel = world_pos - cam_eye;
    let rx = rel.dot(cam_right);
    let rz = rel.dot(cam_fwd).min(-1e-4);
    Some(rx.atan2(rz))
}

const fn cp_short_label(cp_id: usize) -> &'static str {
    const LABELS: [&str; 9] = [
        "CP A", "CP B", "CP C", "CP D", "CP E", "CP F", "CP G", "CP H", "CP I",
    ];
    LABELS[if cp_id < 9 { cp_id } else { 8 }]
}

pub(crate) fn trooper_target_name(faction: Faction, class: InfantryClass) -> &'static str {
    if class == InfantryClass::Aegis {
        return match faction {
            Faction::Dominion => "DOMINION AEGIS WARDEN",
            Faction::Vanguard => "VANGUARD AEGIS WARDEN",
            Faction::Neutral => class.name(),
        };
    }
    const PACKED: &str = "DOMINION TROOPERDOMINION HEAVYDOMINION MARKSMANDOMINION ENGINEERDOMINION JETDOMINION INFILTRATORVANGUARD TROOPERVANGUARD HEAVYVANGUARD MARKSMANVANGUARD ENGINEERVANGUARD JETVANGUARD INFILTRATOR";
    const SPAN: [(u8, u8); 12] = [
        (0, 16),
        (16, 30),
        (30, 47),
        (47, 64),
        (64, 76),
        (76, 96),
        (96, 112),
        (112, 126),
        (126, 143),
        (143, 160),
        (160, 172),
        (172, 192),
    ];
    let idx = match faction {
        Faction::Dominion => class as usize,
        Faction::Vanguard => 6 + class as usize,
        Faction::Neutral => return class.name(),
    };
    let (a, b) = SPAN[idx];
    &PACKED[a as usize..b as usize]
}

#[inline(never)]
fn build_capital_ship_hud(
    ship: &CapitalShip,
    view_proj: &Mat4,
    internal_cores: bool,
) -> CapitalShipHud {
    let mut subsystems = Vec::with_capacity(ship.subsystems.len());
    for (si, sub) in ship.subsystems.iter().enumerate() {
        let world_pos = if internal_cores {
            ship.internal_subsystem_world_pos_idx(si)
        } else {
            ship.subsystem_world_pos(si)
        };
        subsystems.push(SubsystemHud {
            kind: sub.kind,
            faction: sub.faction,
            world_pos,
            screen_pos: world_to_screen(view_proj, world_pos, 1.0, 1.0),
            health: sub.health,
            max_health: sub.max_health,
            destroyed: sub.destroyed,
        });
    }

    CapitalShipHud {
        name: ship.name,
        faction: ship.faction,
        hull: ship.hull,
        max_hull: ship.max_hull,
        shield: ship.shield,
        max_shield: ship.max_shield,
        subsystems,
    }
}

#[inline(never)]
fn compute_active_capture(world: &World, player: &Trooper) -> Option<ActiveCaptureHud> {
    let p_pos = trooper_ground_pos(world, player)?;
    let r_sq = CAPTURE_ZONE_RADIUS * CAPTURE_ZONE_RADIUS;
    for cp in &world.command_posts {
        let dx = p_pos.x - cp.position.x;
        let dz = p_pos.z - cp.position.z;
        let dy = (p_pos.y - cp.position.y).abs();
        if dx * dx + dz * dz <= r_sq && dy < 14.0 {
            let mut friendly = 0u8;
            let mut enemy = 0u8;
            for t in &world.troopers {
                let Some(pos) = trooper_ground_pos(world, t) else {
                    continue;
                };
                let tx = pos.x - cp.position.x;
                let tz = pos.z - cp.position.z;
                let ty = (pos.y - cp.position.y).abs();
                if tx * tx + tz * tz <= r_sq && ty < 14.0 {
                    if t.faction == player.faction {
                        friendly = friendly.saturating_add(1);
                    } else if t.faction != Faction::Neutral {
                        enemy = enemy.saturating_add(1);
                    }
                }
            }
            return Some(ActiveCaptureHud {
                cp_id: cp.spec.id,
                name: cp.spec.name,
                owner: cp.owner,
                progress: cp.capture_progress,
                contested: cp.contested || (friendly > 0 && enemy > 0),
                friendly_count: friendly,
                enemy_count: enemy,
            });
        }
    }
    None
}

#[inline(never)]
fn find_nearest_friendly_pad(world: &World, pos: Vec3, faction: Faction) -> Option<(Vec3, f32)> {
    let mut best: Option<(Vec3, f32)> = None;
    for ship in &world.starfighters {
        if !ship.alive || ship.pilot != PilotKind::Parked || ship.position.y >= 1400.0 {
            continue;
        }
        if ship.faction != faction && ship.faction != Faction::Neutral {
            continue;
        }
        let d = Vec2::new(ship.position.x - pos.x, ship.position.z - pos.z).length();
        if best.is_none_or(|(_, bd)| d < bd) {
            best = Some((ship.position, d));
        }
    }
    if best.is_some() {
        return best;
    }
    for pad in &world.landing_pads {
        let owner = world.command_posts[pad.spec.owner_cp].owner;
        if owner != faction && owner != Faction::Neutral {
            continue;
        }
        let d = Vec2::new(pad.position.x - pos.x, pad.position.z - pos.z).length();
        if best.is_none_or(|(_, bd)| d < bd) {
            best = Some((pad.position, d));
        }
    }
    best
}

#[inline]
fn ray_sphere_dist(origin: Vec3, dir: Vec3, center: Vec3, radius: f32, max_t: f32) -> Option<f32> {
    let oc = center - origin;
    let proj = oc.dot(dir);
    if proj < 0.0 || proj > max_t + radius {
        return None;
    }
    let d2 = oc.length_squared() - proj * proj;
    let r2 = radius * radius;
    if d2 > r2 {
        return None;
    }
    let t = (proj - (r2 - d2).sqrt()).max(0.0);
    (t > 0.5 && t <= max_t).then_some(t)
}

/// Zero-allocation optical rangefinder raycast (`0.0` = no target/surface within `600 m`).
/// Checks enemy targets along the exact optical aim ray first, then solid world/terrain/cruiser
/// geometry up to `best_t` so ridges and walls properly occlude distant targets.
#[inline(never)]
fn compute_scope_range_m(world: &World, origin: Vec3, dir: Vec3, player: &Trooper) -> f32 {
    const MAX_RANGE: f32 = 600.0;
    let mut best_t = MAX_RANGE;
    let mut hit = false;

    for t in &world.troopers {
        if !t.alive || t.is_player || t.in_vehicle() || t.faction == Faction::Neutral {
            continue;
        }
        if t.faction != player.faction && t.is_hidden_from_at(t.position.distance(player.position))
        {
            continue;
        }
        for (oy, r) in [(0.95f32, 0.58f32), (1.58, 0.36)] {
            if let Some(d) = ray_sphere_dist(origin, dir, t.position + Vec3::Y * oy, r, best_t) {
                best_t = d;
                hit = true;
            }
        }
    }
    for tank in &world.hover_tanks {
        if tank.alive
            && tank.faction != Faction::Neutral
            && Some(tank.id) != player.in_tank_id
            && let Some(d) =
                ray_sphere_dist(origin, dir, tank.position + Vec3::Y * 1.4, 3.2, best_t)
        {
            best_t = d;
            hit = true;
        }
    }
    for ship in &world.starfighters {
        if ship.alive
            && ship.faction != Faction::Neutral
            && Some(ship.id) != player.in_ship_id
            && let Some(d) = ray_sphere_dist(origin, dir, ship.position, 4.5, best_t)
        {
            best_t = d;
            hit = true;
        }
    }
    if let Some(ci) = player.on_cruiser_hangar
        && let Some(cruiser) = world.capital_ships.get(ci)
    {
        for (si, sub) in cruiser.subsystems.iter().enumerate() {
            if !sub.destroyed
                && let Some(d) = ray_sphere_dist(
                    origin,
                    dir,
                    cruiser.internal_subsystem_world_pos_idx(si),
                    2.2,
                    best_t,
                )
            {
                best_t = d;
                hit = true;
            }
        }
        if let Some((d, _)) =
            crate::physics::raycast_cruiser_interior(cruiser, origin, dir, best_t, 0.0, true)
            && d > 0.5
            && d <= best_t
        {
            best_t = d;
            hit = true;
        }
    } else {
        if let Some((hp, _)) = world.raycast_solid_hit(origin, origin + dir * best_t) {
            let d = (hp - origin).length();
            if d > 0.5 && d <= best_t {
                best_t = d;
                hit = true;
            }
        }
        if let Some((d, _)) = world.terrain.raycast(&world.map, origin, dir, best_t, 0.0)
            && d > 0.5
            && d <= best_t
        {
            best_t = d;
            hit = true;
        }
        for cruiser in &world.capital_ships {
            if let Some((d, _)) =
                crate::physics::raycast_cruiser_hull(cruiser, origin, dir, best_t, 0.0)
                && d > 0.5
                && d <= best_t
            {
                best_t = d;
                hit = true;
            }
        }
    }

    if hit { best_t } else { 0.0 }
}

#[cfg(test)]
pub(super) fn compute_infantry_target_info(
    world: &World,
    cam_eye: Vec3,
    cam_fwd: Vec3,
    player: &Trooper,
) -> Option<TargetInfoHud> {
    compute_infantry_target_info_ex(world, cam_eye, cam_fwd, player, false)
}

#[inline(never)]
fn compute_infantry_target_info_ex(
    world: &World,
    cam_eye: Vec3,
    cam_fwd: Vec3,
    player: &Trooper,
    scoped: bool,
) -> Option<TargetInfoHud> {
    let mut best: Option<(f32, TargetInfoHud)> = None;
    let mut consider = |pos: Vec3,
                        vel: &Vec3,
                        name: &'static str,
                        faction: Faction,
                        hp_sh: &[f32; 4],
                        max_dist: f32,
                        min_align: f32| {
        let delta = pos - cam_eye;
        let dist = delta.length();
        if dist < 1.0 || dist > max_dist {
            return;
        }
        let align = (delta / dist).dot(cam_fwd);
        if align <= min_align {
            return;
        }
        if scoped {
            let dir = delta / dist;
            if !world.has_line_of_sight(cam_eye, pos)
                || (cam_eye.y < 1400.0
                    && pos.y < 1400.0
                    && world
                        .terrain
                        .raycast(&world.map, cam_eye, dir, (dist - 0.1).max(0.0), 0.0)
                        .is_some())
            {
                return;
            }
        }
        let enemy_bias = if faction != player.faction {
            0.045
        } else {
            0.0
        };
        let score = align * 3.0 - dist * 0.0018 + enemy_bias;
        if best.is_none_or(|(bs, _)| score > bs) {
            best = Some((
                score,
                build_target_info(
                    &player.position,
                    &player.velocity,
                    &pos,
                    vel,
                    name,
                    faction,
                    hp_sh,
                    false,
                ),
            ));
        }
    };

    let (trooper_dist, trooper_align) = if scoped {
        (600.0, 0.996)
    } else {
        (220.0, 0.965)
    };
    let (tank_dist, tank_align) = if scoped {
        (600.0, 0.993)
    } else {
        (300.0, 0.955)
    };
    let (ship_dist, ship_align) = if scoped {
        (600.0, 0.993)
    } else {
        (380.0, 0.96)
    };

    for t in &world.troopers {
        if t.alive
            && !t.is_player
            && !t.in_vehicle()
            && t.faction != Faction::Neutral
            && (t.faction == player.faction
                || !t.is_hidden_from_at(t.position.distance(player.position)))
        {
            consider(
                t.position + Vec3::new(0.0, 1.1, 0.0),
                &t.velocity,
                trooper_target_name(t.faction, t.class),
                t.faction,
                &[t.health, t.max_health, t.shield, t.max_shield],
                trooper_dist,
                trooper_align,
            );
        }
    }
    for tank in &world.hover_tanks {
        if tank.alive && tank.faction != Faction::Neutral && Some(tank.id) != player.in_tank_id {
            consider(
                tank.position + Vec3::new(0.0, 1.5, 0.0),
                &tank.velocity,
                vehicle_specs::tank_display_name(tank.chassis_faction),
                tank.faction,
                &[tank.health, tank.max_health, tank.shield, tank.max_shield],
                tank_dist,
                tank_align,
            );
        }
    }
    for ship in &world.starfighters {
        if ship.alive
            && ship.faction != Faction::Neutral
            && Some(ship.id) != player.in_ship_id
            && ship.position.y <= 900.0
        {
            consider(
                ship.position,
                &ship.velocity,
                vehicle_specs::fighter_display_name(ship.class, ship.chassis_faction),
                ship.faction,
                &[ship.health, ship.max_health, ship.shield, ship.max_shield],
                ship_dist,
                ship_align,
            );
        }
    }
    if let Some(ci) = player.on_cruiser_hangar
        && let Some(cruiser) = world.capital_ships.get(ci)
    {
        for (si, sub) in cruiser.subsystems.iter().enumerate() {
            if sub.destroyed {
                continue;
            }
            let cpos = cruiser.internal_subsystem_world_pos_idx(si);
            let delta = cpos - cam_eye;
            let dist = delta.length();
            if dist > 1.0 && dist <= 110.0 {
                let align = (delta / dist).dot(cam_fwd);
                if align > 0.94 {
                    let score = align * 3.0 - dist * 0.0018
                        + if cruiser.faction != player.faction {
                            0.05
                        } else {
                            0.0
                        };
                    if best.is_none_or(|(bs, _)| score > bs) {
                        best = Some((
                            score,
                            build_target_info(
                                &player.position,
                                &player.velocity,
                                &cpos,
                                &Vec3::ZERO,
                                sub.kind.core_label(),
                                cruiser.faction,
                                &[sub.health, sub.max_health, 0.0, 0.0],
                                true,
                            ),
                        ));
                    }
                }
            }
        }
    }
    best.map(|(_, info)| info)
}

#[inline(never)]
fn push_iff_marker(out: &mut Vec<IffMarker>, marker: IffMarker) {
    if out.len() < 12 {
        out.push(marker);
        return;
    }
    let mut worst_idx = None;
    let mut worst_dist = -1.0f32;
    for (i, m) in out.iter().enumerate() {
        if !m.is_aimed && m.distance_m > worst_dist {
            worst_dist = m.distance_m;
            worst_idx = Some(i);
        }
    }
    if let Some(wi) = worst_idx
        && (marker.is_aimed || marker.distance_m < worst_dist)
    {
        out[wi] = marker;
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn populate_iff_markers(
    world: &World,
    view_proj: &Mat4,
    cam_eye: Vec3,
    cam_fwd: Vec3,
    ref_pos: Vec3,
    player: &Trooper,
    in_ship: bool,
    target_info: Option<TargetInfoHud>,
    out: &mut Vec<IffMarker>,
) {
    let mut consider = |pos: Vec3,
                        head_off_y: f32,
                        los_off_y: f32,
                        faction: Faction,
                        hp: f32,
                        max_hp: f32,
                        is_vehicle: bool,
                        close_dist: f32,
                        max_dist: f32| {
        let dist = pos.distance(ref_pos);
        if dist < 1.5 || dist > max_dist {
            return;
        }
        let anchor = pos + Vec3::new(0.0, head_off_y, 0.0);
        let to_anchor = anchor - cam_eye;
        let alen = to_anchor.length();
        if alen < 1.0 || (to_anchor / alen).dot(cam_fwd) <= 0.35 {
            return;
        }
        let los_pt = pos + Vec3::new(0.0, los_off_y, 0.0);
        if faction != player.faction
            && dist > close_dist
            && !world.has_line_of_sight(cam_eye, los_pt)
        {
            return;
        }
        let Some(sp) = world_to_screen(view_proj, anchor, 1.0, 1.0) else {
            return;
        };
        if !(0.03..=0.97).contains(&sp.x) || !(0.12..=0.92).contains(&sp.y) {
            return;
        }
        let align = (los_pt - cam_eye).normalize_or_zero().dot(cam_fwd);
        let is_aimed = target_info.is_some_and(|ti| {
            ti.faction == faction && (dist - ti.distance_m).abs() < 4.5 && align > 0.955
        });
        push_iff_marker(
            out,
            IffMarker {
                screen_pos: Vec2::new(sp.x, sp.y),
                faction,
                health_frac: clamp(hp / max_hp.max(1.0), 0.0, 1.0),
                distance_m: dist,
                is_vehicle,
                is_aimed,
            },
        );
    };

    for t in &world.troopers {
        if !t.alive || t.is_player || t.in_vehicle() || t.faction == Faction::Neutral {
            continue;
        }
        if t.faction != player.faction && t.is_hidden_from_at(t.position.distance(ref_pos)) {
            continue;
        }
        let (close_d, max_d) = if t.faction != player.faction {
            (85.0, 200.0)
        } else {
            (95.0, 95.0)
        };
        consider(
            t.position,
            2.15,
            1.35,
            t.faction,
            t.health,
            t.max_health,
            false,
            close_d,
            max_d,
        );
    }
    for tank in &world.hover_tanks {
        if !tank.alive || tank.faction == Faction::Neutral || Some(tank.id) == player.in_tank_id {
            continue;
        }
        let (close_d, max_d) = if tank.faction != player.faction {
            (320.0, 460.0)
        } else {
            (280.0, 280.0)
        };
        consider(
            tank.position,
            3.4,
            1.8,
            tank.faction,
            tank.health,
            tank.max_health,
            true,
            close_d,
            max_d,
        );
    }
    for ship in &world.starfighters {
        if !ship.alive
            || ship.pilot == PilotKind::Parked
            || ship.faction == Faction::Neutral
            || Some(ship.id) == player.in_ship_id
        {
            continue;
        }
        let (close_d, max_d) = if ship.faction != player.faction {
            (320.0, if in_ship { 780.0 } else { 420.0 })
        } else {
            (280.0, 280.0)
        };
        consider(
            ship.position,
            6.0,
            0.0,
            ship.faction,
            ship.health,
            ship.max_health,
            true,
            close_d,
            max_d,
        );
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn populate_lock_target_hud(
    world: &World,
    hud: &mut crate::types::HudState,
    pip_origin: Vec3,
    info_origin: Vec3,
    vel: Vec3,
    target: Option<LockTarget>,
    proj_speed: f32,
    view_proj: &Mat4,
) {
    let (t_sp, lead_sp) =
        compute_target_screen_pips_for(world, pip_origin, vel, target, proj_speed, view_proj);
    hud.target_screen_pos = t_sp;
    hud.lead_pip_screen_pos = lead_sp;
    hud.target_info = compute_locked_target_info_for(world, info_origin, vel, target);
}

impl Simulation {
    #[inline(never)]
    pub(super) fn populate_hud(
        &self,
        snap: &mut SceneSnapshot,
        view_proj: &Mat4,
        telemetry: &TelemetrySnapshot,
    ) {
        let cam_eye = snap.camera_eye;
        let cam_target = snap.camera_target;
        let cam_up_hint = snap.camera_up;
        let reentry_intensity = snap.reentry_intensity;

        let cam_fwd = (cam_target - cam_eye).normalize_or_zero();
        let mut cam_right = cam_fwd.cross(cam_up_hint);
        if cam_right.length_squared() < 1e-6 {
            let alt_up = if cam_fwd.y.abs() > 0.9 {
                Vec3::X
            } else {
                Vec3::Y
            };
            cam_right = cam_fwd.cross(alt_up);
        }
        cam_right = cam_right.normalize_or_zero();

        let mut fwd_xz = Vec3::new(cam_fwd.x, 0.0, cam_fwd.z).normalize_or_zero();
        if fwd_xz.length_squared() < 1e-4 {
            fwd_xz = Vec3::NEG_Z;
        }
        // Right-handed: fwd x UP = (-fwd.z, 0, fwd.x)
        let right_xz = Vec3::new(-fwd_xz.z, 0.0, fwd_xz.x);

        let hud = &mut snap.hud;
        hud.game_phase = self.game_phase;
        hud.gamepad_connected = self.gamepad_connected;
        hud.using_gamepad = self.using_gamepad;
        hud.using_touch = self.using_touch;
        hud.has_hardware_keyboard = self.has_hardware_keyboard;
        hud.show_telemetry = self.show_telemetry;
        hud.telemetry_snapshot = *telemetry;
        hud.haptics_enabled = self.haptics_enabled;
        hud.campaign_has_save = self.has_saved_campaign();
        hud.campaign_patrol = self.campaign.active && self.campaign_patrol;
        hud.warp_alpha = self.campaign.warp.alpha;
        if self.game_phase == GamePhase::Campaign || self.campaign.active {
            hud.campaign_hud = Some(Box::new(self.build_campaign_hud(Some(view_proj))));
        } else {
            hud.campaign_hud = None;
        }
        if self.game_phase == GamePhase::Campaign {
            return;
        }
        hud.vanguard_tickets = self.vanguard_tickets;
        hud.dominion_tickets = self.dominion_tickets;
        hud.max_tickets = self.starting_tickets;
        hud.player_faction = self.world.player().faction;
        hud.game_phase = self.game_phase;
        hud.first_person = self.first_person;
        hud.hit_marker = self.hit_marker;
        hud.kill_marker = self.kill_marker;
        hud.kill_feed = self.kill_feed.clone();
        hud.selected_spawn_cp = self.selected_spawn_cp;
        hud.player_kills = self.player_kills;
        hud.player_captures = self.player_captures;
        hud.player_subsystems_destroyed = self.player_subsystems_destroyed;
        hud.player_score = self.player_score;
        hud.unlocked_jet = self.unlocked_jet;
        hud.unlocked_infiltrator = self.unlocked_infiltrator;
        hud.interact_prompt = self.interact_prompt.clone();
        hud.show_telemetry = self.show_telemetry;
        hud.haptics_enabled = self.haptics_enabled;
        hud.death_info = self.death_info;
        hud.telemetry_snapshot = *telemetry;
        hud.camera_yaw_rad = fwd_xz.x.atan2(-fwd_xz.z);
        hud.fire_bloom = self.fire_bloom;
        hud.cursor_locked = self.cursor_locked;
        hud.gamepad_connected = self.gamepad_connected;
        hud.using_gamepad = self.using_gamepad;
        hud.using_touch = self.using_touch;
        hud.has_hardware_keyboard = self.has_hardware_keyboard;
        hud.score_popups = self.score_popups.clone();
        hud.map_seed = self.world.map.seed;
        hud.sector_code = self.world.map.sector_code;
        hud.sector_num = self.world.map.sector_num;
        hud.biome_label = self.world.map.biome.label();
        hud.archetype_label = if self.world.arch.is_indoor_base {
            "INDOOR BASE"
        } else {
            self.world.map.archetype.label()
        };
        hud.layout_label = if self.world.arch.is_indoor_base {
            self.world.map.indoor_layout.label()
        } else {
            ""
        };
        hud.weather_label = self.world.weather.kind.label();
        hud.density_label = self.world.map.building_density.label();
        hud.map_size_label = self.world.map.map_size.label();

        // Interactive Tactical Map state (populated during Respawn OR live Playing expanded map)
        let expanded_live = self.game_phase == GamePhase::Playing && self.map_expanded;
        hud.map_expanded = expanded_live;
        let ext = self.respawn_map_extent();
        hud.map_extent = ext;
        hud.respawn_dots.clear();
        hud.respawn_floorplan.clear();
        hud.map_buildings.clear();
        hud.hangar_mouths = [None, None];
        hud.is_indoor_base = self.world.arch.is_indoor_base;
        hud.hovered_spawn_id = None;
        hud.hovered_menu_btn = if matches!(
            self.game_phase,
            GamePhase::Title
                | GamePhase::Paused
                | GamePhase::Respawn
                | GamePhase::Victory
                | GamePhase::Defeat
        ) {
            self.hovered_menu_btn
        } else {
            None
        };
        hud.controls = self.controls;
        hud.controls.set_look_sensitivity(self.look_sensitivity);
        hud.controls.invert_y = self.invert_flight_pitch || self.controls.invert_y;
        hud.controls_open =
            self.controls_open && matches!(self.game_phase, GamePhase::Title | GamePhase::Paused);
        hud.controls_tab = self.controls_tab;
        hud.controls_selected_row = self.controls_selected_row;
        hud.controls_listening = self.controls_listening.map(|a| a as u8);
        hud.controls_hovered = self.controls_hovered;
        hud.controls_notice = if self.controls_notice_timer > 0.0 {
            self.controls_notice
        } else {
            ""
        };
        hud.orbital_spawn_available = false;
        hud.respawn_cp_count = self.world.command_posts.len().min(MAX_CPS);
        hud.respawn_corridor_count = self.world.map.corridor_count.min(MAX_CORRIDORS);
        if self.game_phase == GamePhase::Respawn || expanded_live {
            hud.respawn_cp_map_pos = self.compute_respawn_cp_map_pos();
            for r in &self.world.arch.floorplan_rects {
                let p0 = Self::project_world_to_map(r.min_x, r.min_z, ext);
                let p1 = Self::project_world_to_map(r.max_x, r.max_z, ext);
                hud.respawn_floorplan.push(FloorplanRect {
                    min_x: p0.x,
                    min_z: p0.y,
                    max_x: p1.x,
                    max_z: p1.y,
                    kind: r.kind,
                });
            }
            if self.world.arch.is_indoor_base {
                for (slot, bay_opt) in hud
                    .hangar_mouths
                    .iter_mut()
                    .zip(self.world.arch.hangar_bays.iter())
                {
                    if let Some(bay) = bay_opt {
                        let mc = bay.mouth_center;
                        let hw = bay.mouth_half_w;
                        *slot = Some((
                            Self::project_world_to_map(mc.x - hw, mc.z, ext),
                            Self::project_world_to_map(mc.x + hw, mc.z, ext),
                            bay.faction,
                        ));
                    }
                }
            } else {
                for b in &self.world.arch.buildings {
                    if b.is_compound {
                        continue;
                    }
                    let p0 =
                        Self::project_world_to_map(b.world_aabb.min.x, b.world_aabb.min.z, ext);
                    let p1 =
                        Self::project_world_to_map(b.world_aabb.max.x, b.world_aabb.max.z, ext);
                    hud.map_buildings.push(FloorplanRect {
                        min_x: p0.x,
                        min_z: p0.y,
                        max_x: p1.x,
                        max_z: p1.y,
                        kind: 5,
                    });
                }
            }
            for (slot, corr) in hud
                .respawn_corridors
                .iter_mut()
                .zip(self.world.map.corridors().iter())
            {
                *slot = (
                    Self::project_world_to_map(corr.a.x, corr.a.y, ext),
                    Self::project_world_to_map(corr.b.x, corr.b.y, ext),
                );
            }
            for pad in &self.world.landing_pads {
                let owner = self
                    .world
                    .command_posts
                    .get(pad.spec.owner_cp)
                    .map_or(Faction::Neutral, |cp| cp.owner);
                hud.respawn_dots.push(RespawnMapDot {
                    map_pos: Self::project_world_to_map(pad.position.x, pad.position.z, ext),
                    faction: owner,
                    kind: RadarBlipKind::Starfighter,
                });
            }
            for t in &self.world.troopers {
                if t.alive
                    && !t.in_vehicle()
                    && !(expanded_live && t.is_player)
                    && t.position.y < 1200.0
                    && (t.faction == self.world.player().faction || !t.is_cloaked())
                {
                    hud.respawn_dots.push(RespawnMapDot {
                        map_pos: Self::project_world_to_map(t.position.x, t.position.z, ext),
                        faction: t.faction,
                        kind: RadarBlipKind::Infantry,
                    });
                }
            }
            for tank in &self.world.hover_tanks {
                if tank.alive {
                    hud.respawn_dots.push(RespawnMapDot {
                        map_pos: Self::project_world_to_map(tank.position.x, tank.position.z, ext),
                        faction: tank.faction,
                        kind: RadarBlipKind::HoverTank,
                    });
                }
            }
            if expanded_live {
                let sf_lim = ext * 1.1;
                for f in &self.world.starfighters {
                    if f.alive
                        && f.pilot != PilotKind::Player
                        && f.position.y < 1400.0
                        && (!self.world.arch.is_indoor_base
                            || (f.position.x.abs() <= sf_lim && f.position.z.abs() <= sf_lim))
                    {
                        hud.respawn_dots.push(RespawnMapDot {
                            map_pos: Self::project_world_to_map(f.position.x, f.position.z, ext),
                            faction: f.faction,
                            kind: RadarBlipKind::Starfighter,
                        });
                    }
                }
            } else {
                hud.hovered_spawn_id = self.hovered_spawn_id;
                hud.orbital_spawn_available = self.orbital_spawn_available();
            }
        }

        // Command Post markers (normalized [0..1] top-left screen coords) & ticket bleed flags
        hud.command_posts.clear();
        let mut van_posts = 0usize;
        let mut dom_posts = 0usize;
        for cp in &self.world.command_posts {
            match cp.owner {
                Faction::Vanguard => van_posts += 1,
                Faction::Dominion => dom_posts += 1,
                Faction::Neutral => {}
            }
            hud.command_posts.push(CommandPostHud {
                id: cp.spec.id,
                name: cp.spec.name,
                world_pos: cp.position,
                screen_pos: world_to_screen(
                    view_proj,
                    cp.position + Vec3::new(0.0, 16.0, 0.0),
                    1.0,
                    1.0,
                ),
                owner: cp.owner,
                capture_progress: cp.capture_progress,
                contested: cp.contested,
            });
        }
        let van_bridge_down = self
            .world
            .capital_ships
            .first()
            .is_some_and(|c| !c.bridge_alive());
        let dom_bridge_down = self
            .world
            .capital_ships
            .get(1)
            .is_some_and(|c| !c.bridge_alive());
        let majority = (self.world.command_posts.len() / 2 + 1).max(2);
        let van_maj = van_posts >= majority && van_posts > dom_posts;
        let dom_maj = dom_posts >= majority && dom_posts > van_posts;
        if self.campaign_patrol {
            hud.dominion_ticket_bleed = false;
            hud.vanguard_ticket_bleed = false;
        } else {
            hud.dominion_ticket_bleed =
                van_maj || (!dom_maj && dom_bridge_down && !van_bridge_down);
            hud.vanguard_ticket_bleed =
                dom_maj || (!van_maj && van_bridge_down && !dom_bridge_down);
        }

        // Capital Cruiser HUD & projected subsystem markers (switch to internal cores when boarded on foot)
        let boarded_ci = if self.world.player().in_ship_id.is_none() {
            self.world.player().on_cruiser_hangar
        } else {
            None
        };
        if let Some(van) = self.world.capital_ships.first() {
            hud.vanguard_cruiser = build_capital_ship_hud(van, view_proj, boarded_ci == Some(0));
        }
        if let Some(dom) = self.world.capital_ships.get(1) {
            hud.dominion_cruiser = build_capital_ship_hud(dom, view_proj, boarded_ci == Some(1));
        }

        // Player / Ship HUD vitals & flight telemetry
        let player = self.world.player();
        hud.player_faction = player.faction;
        hud.player_class = self.selected_class;
        hud.class_weapon_variants = self.selected_weapon_variant;
        hud.class_mastery = self.class_mastery;
        let w_var = self.active_weapon_variant(self.selected_class);
        let w_spec = weapons::weapon_spec(self.selected_class, w_var);
        hud.weapon_variant = w_var;
        hud.weapon_name = w_spec.name;
        hud.weapon_tier = self.active_weapon_tier(self.selected_class);
        hud.weapon_mastery_pts = self.class_mastery[self.selected_class.slot_index()];
        hud.riot_shield_hp = player.riot_shield_hp;
        hud.riot_shield_max_hp = player.riot_shield_max_hp;
        hud.riot_shield_active = shields::is_riot_shield_active(player);
        if let Some(dome) = shields::active_player_dome(&self.world.dome_shields) {
            hud.dome_shield_hp = dome.health;
            hud.dome_shield_max_hp = dome.max_health;
            hud.dome_shield_ttl = dome.ttl;
            hud.dome_shield_max_ttl = dome.max_ttl;
        } else {
            hud.dome_shield_hp = 0.0;
            hud.dome_shield_max_hp = 0.0;
            hud.dome_shield_ttl = 0.0;
            hud.dome_shield_max_ttl = 0.0;
        }
        hud.weapon_charge_is_spool = w_spec.behavior == weapons::FireBehavior::SpoolRotary;
        hud.weapon_charge = if hud.weapon_charge_is_spool {
            player.spool_frac
        } else if w_spec.behavior == weapons::FireBehavior::ChargeRail {
            player.charge_frac
        } else {
            0.0
        };
        hud.respawn_timer = player.respawn_timer;
        hud.jet_fuel = player.jet_fuel;
        hud.cloak_frac = clamp(
            player.cloak_timer / crate::world::MAX_CLOAK_DURATION,
            0.0,
            1.0,
        );
        let mut nearest_pad_world: Option<(Vec3, f32)> = None;
        let mut piloted_ship = None;
        let mut piloted_tank = None;

        if let Some(ship_id) = player.in_ship_id
            && let Some(ship) = self.world.fighter_by_id(ship_id)
        {
            piloted_ship = Some(ship);
            hud.in_ship = true;
            hud.player_health = ship.health;
            hud.player_max_health = ship.max_health;
            hud.player_shield = ship.shield;
            hud.player_max_shield = ship.max_shield;
            hud.weapon_heat = ship.weapon_heat;
            hud.weapon_overheated = ship.overheated;
            let fspec = vehicle_specs::fighter_class_spec(ship.class);
            hud.ammo = if ship.missile_cooldown <= 0.0 {
                i32::from(fspec.ordnance_salvo)
            } else {
                0
            };
            hud.secondary_cooldown = ship.missile_cooldown;
            hud.speed = ship.speed;
            hud.altitude = ship.position.y;
            hud.boost = ship.boost;
            hud.missile_lock = ship.missile_lock;
            hud.has_manual_lock = ship.locked_target.is_some();
            hud.camera_pitch_rad = ship.pitch;
            hud.ship_roll_rad = ship.roll;
            hud.vertical_speed = ship.velocity.y;
            hud.throttle = ship.throttle;
            hud.is_boosting = ship.boosting;
            hud.in_hangar = self
                .world
                .cruiser_hangar_containing(ship.position)
                .is_some();
            hud.stamina = ship.boost;
            hud.weapon_name = vehicle_specs::fighter_display_name(ship.class, ship.chassis_faction);
            hud.secondary_name = fspec.ordnance_name;
            if ship.velocity.length_squared() > 25.0 {
                let vel_dir = ship.velocity.normalize_or_zero();
                hud.velocity_screen_pos =
                    world_to_screen(view_proj, cam_eye + vel_dir * 120.0, 1.0, 1.0)
                        .map(|v| Vec2::new(v.x, v.y));
            }
            populate_lock_target_hud(
                &self.world,
                hud,
                ship.position,
                ship.position,
                ship.velocity,
                ship.locked_target,
                640.0,
                view_proj,
            );
        } else if let Some(tank_id) = player.in_tank_id
            && let Some(tank) = self.world.tank_by_id(tank_id)
        {
            piloted_tank = Some(tank);
            hud.in_tank = true;
            hud.player_health = tank.health;
            hud.player_max_health = tank.max_health;
            hud.player_shield = tank.shield;
            hud.player_max_shield = tank.max_shield;
            hud.weapon_heat = tank.weapon_heat;
            hud.weapon_overheated = tank.overheated;
            hud.ammo = i32::from(tank.fire_cooldown <= 0.05);
            hud.secondary_cooldown = tank.fire_cooldown;
            hud.speed = Vec2::new(tank.velocity.x, tank.velocity.z).length();
            hud.altitude = tank.position.y;
            hud.boost = tank.boost;
            hud.missile_lock = self.ground_lock.progress;
            hud.has_manual_lock = self.ground_lock.target.is_some();
            hud.is_boosting = tank.boosting;
            hud.camera_pitch_rad = tank.turret_pitch;
            hud.vertical_speed = tank.velocity.y;
            let tspec = vehicle_specs::tank_spec(tank.chassis_faction);
            hud.stamina = tank.boost;
            hud.weapon_name = tspec.name;
            hud.secondary_name = if self.ground_lock.is_locked() && tank.missile_cooldown <= 0.0 {
                "GUIDED"
            } else {
                tspec.cannon_short
            };
            if self.game_phase == GamePhase::Playing && player.alive {
                if self.ground_lock.target.is_some() {
                    populate_lock_target_hud(
                        &self.world,
                        hud,
                        tank.position + Vec3::new(0.0, 2.52, 0.0),
                        tank.position,
                        tank.velocity,
                        self.ground_lock.target,
                        285.0,
                        view_proj,
                    );
                } else {
                    hud.target_info = compute_infantry_target_info_ex(
                        &self.world,
                        cam_eye,
                        cam_fwd,
                        player,
                        false,
                    );
                }
            }
        } else {
            hud.player_health = player.health;
            hud.player_max_health = player.max_health;
            hud.player_shield = player.shield;
            hud.player_max_shield = player.max_shield;
            hud.weapon_heat = player.weapon_heat;
            hud.weapon_overheated = player.overheated;
            hud.ammo = player.ammo;
            hud.secondary_cooldown = player.secondary_cooldown;
            hud.speed = Vec2::new(player.velocity.x, player.velocity.z).length();
            hud.altitude = player.position.y;
            hud.boost = player.jet_fuel;
            hud.missile_lock = self.ground_lock.progress;
            hud.has_manual_lock = self.ground_lock.target.is_some();
            hud.camera_pitch_rad = clamp(cam_fwd.y, -1.0, 1.0).asin();
            hud.vertical_speed = player.velocity.y;
            hud.in_hangar = player.on_cruiser_hangar.is_some();
            hud.stamina = self.stamina;
            hud.ads_factor = self.ads_factor;
            hud.secondary_name = self.selected_class.secondary_name();
            hud.can_switch_class = self.player_can_switch_class();
            let marksman_scoped = self.game_phase == GamePhase::Playing
                && player.alive
                && player.class == InfantryClass::Marksman
                && self.ads_factor > 0.35;
            hud.recon_overcharge_active =
                player.class == InfantryClass::Marksman && self.recon_overcharge_timer > 0.0;
            hud.scope_range_m = if marksman_scoped {
                compute_scope_range_m(&self.world, cam_eye, cam_fwd, player)
            } else {
                0.0
            };

            if self.game_phase == GamePhase::Playing && player.alive {
                if self.ground_lock.target.is_some() {
                    populate_lock_target_hud(
                        &self.world,
                        hud,
                        player.eye_pos(),
                        player.position,
                        player.velocity,
                        self.ground_lock.target,
                        220.0,
                        view_proj,
                    );
                } else {
                    hud.target_info = compute_infantry_target_info_ex(
                        &self.world,
                        cam_eye,
                        cam_fwd,
                        player,
                        marksman_scoped,
                    );
                }
            }

            if !hud.in_hangar && player.alive {
                nearest_pad_world =
                    find_nearest_friendly_pad(&self.world, player.position, player.faction);
            }
            if let Some((pad_pos, dist)) = nearest_pad_world {
                let d_xz = Vec2::new(pad_pos.x - player.position.x, pad_pos.z - player.position.z);
                hud.nearest_pad_dist = Some(dist);
                hud.nearest_pad_angle_rad = relative_bearing_xz(d_xz, fwd_xz, right_xz);
            }
        }
        hud.regime = AltitudeRegime::from_altitude(hud.altitude);
        hud.orbital_escape_charge =
            if self.campaign.active && hud.in_ship && !self.campaign.warp.active {
                self.orbital_escape_charge
            } else {
                0.0
            };
        hud.orbital_escape_ready = self.game_phase == GamePhase::Playing
            && self.campaign.active
            && !self.campaign.warp.active
            && hud.in_ship
            && hud.altitude >= super::HIGH_ORBIT_READY_ALT_M;

        // In-world Friend-or-Foe overhead IFF markers (up to 12 closest units in forward cone)
        hud.iff_markers.clear();
        if self.game_phase == GamePhase::Playing && player.alive {
            let ref_pos = piloted_ship
                .map(|s| s.position)
                .or_else(|| piloted_tank.map(|t| t.position))
                .unwrap_or(player.position);
            populate_iff_markers(
                &self.world,
                view_proj,
                cam_eye,
                cam_fwd,
                ref_pos,
                player,
                hud.in_ship,
                hud.target_info,
                &mut hud.iff_markers,
            );
        }

        // Active Command Post Capture Ring/Banner (when standing inside a capture zone on foot)
        hud.active_capture = if !hud.in_ship && player.alive && !hud.in_hangar {
            compute_active_capture(&self.world, player)
        } else {
            None
        };

        // Live Directional Damage Indicators (rotated dynamically into current camera heading)
        hud.damage_indicators.clear();
        for ds in &self.damage_sources {
            hud.damage_indicators.push(DamageIndicator {
                rel_angle_rad: relative_bearing_xz(ds.world_dir_xz, fwd_xz, right_xz),
                intensity: clamp(ds.remaining_sec / DAMAGE_INDICATOR_DURATION, 0.0, 1.0),
            });
        }

        // Off-screen Directional Edge Chevrons (Playing phase)
        hud.offscreen_markers.clear();
        if self.game_phase == GamePhase::Playing {
            let axes = [cam_eye, cam_right, cam_fwd];
            let mut emit_off = |pos: Vec3,
                                fac: Faction,
                                kind: OffscreenMarkerKind,
                                lbl: &'static str,
                                dist: f32| {
                push_offscreen(
                    &mut hud.offscreen_markers,
                    view_proj,
                    &axes,
                    &pos,
                    fac,
                    kind,
                    lbl,
                    dist,
                )
            };
            let mut locked_offscreen_emitted = false;
            let active_lock_target = piloted_ship
                .and_then(|s| s.locked_target)
                .or(self.ground_lock.target);
            let active_ref_pos = piloted_ship
                .map(|s| s.position)
                .or_else(|| piloted_tank.map(|t| t.position))
                .unwrap_or(player.position);
            if let Some(t_pos) = locked_target_pos(&self.world, active_lock_target) {
                let faction = hud
                    .target_info
                    .map(|ti| ti.faction)
                    .unwrap_or(player.faction.enemy());
                locked_offscreen_emitted = emit_off(
                    t_pos,
                    faction,
                    OffscreenMarkerKind::LockedTarget,
                    "TARGET",
                    active_ref_pos.distance(t_pos),
                );
            }

            if hud.in_ship && hud.altitude > 1700.0 && !locked_offscreen_emitted {
                let mut best_hostile: Option<(Vec3, f32, Faction)> = None;
                for f in &self.world.starfighters {
                    if !f.alive
                        || f.faction == player.faction
                        || f.faction == Faction::Neutral
                        || f.position.y <= 1600.0
                    {
                        continue;
                    }
                    let dist = f.position.distance(player.position);
                    if dist <= 1500.0
                        && offscreen_angle(view_proj, cam_eye, cam_right, cam_fwd, f.position)
                            .is_some()
                        && best_hostile.is_none_or(|(_, bd, _)| dist < bd)
                    {
                        best_hostile = Some((f.position, dist, f.faction));
                    }
                }
                if let Some((fpos, dist, faction)) = best_hostile {
                    emit_off(
                        fpos,
                        faction,
                        OffscreenMarkerKind::LockedTarget,
                        "HOSTILE FIGHTER",
                        dist,
                    );
                }
            }

            if hud.altitude > 1700.0 && !self.campaign_patrol {
                for cruiser in &self.world.capital_ships {
                    if cruiser.faction != player.faction {
                        emit_off(
                            cruiser.position,
                            cruiser.faction,
                            OffscreenMarkerKind::CapitalCruiser,
                            cruiser.name,
                            cruiser.position.distance(player.position),
                        );
                    }
                }
            } else {
                let mut contested_added = 0usize;
                for cp in &self.world.command_posts {
                    if !cp.contested || contested_added >= 2 {
                        continue;
                    }
                    if emit_off(
                        cp.position + Vec3::new(0.0, 14.0, 0.0),
                        cp.owner,
                        OffscreenMarkerKind::ContestedCp,
                        cp_short_label(cp.spec.id),
                        cp.position.distance(player.position),
                    ) {
                        contested_added += 1;
                    }
                }
            }

            if let Some((pad_pos, dist)) = nearest_pad_world
                && dist <= 950.0
            {
                emit_off(
                    pad_pos + Vec3::new(0.0, 3.0, 0.0),
                    player.faction,
                    OffscreenMarkerKind::NearestPad,
                    "STARFIGHTER PAD",
                    dist,
                );
            }
        }

        // Contextual Dynamic Alerts (Critical -> Warning -> Info priority, max 3)
        hud.combat_alerts.clear();
        if self.game_phase == GamePhase::Playing {
            let alerts = &mut hud.combat_alerts;
            if let Some(ship) = piloted_ship
                && !hud.in_hangar
                && ship.position.y < 600.0
                && ship.velocity.y < -35.0
            {
                let agl = (ship.position.y
                    - self
                        .world
                        .ground_support_y(ship.position.x, ship.position.z))
                .max(0.0);
                if agl < 140.0 {
                    push_alert(
                        alerts,
                        "PULL UP",
                        AlertSeverity::Critical,
                        clamp((-ship.velocity.y - 35.0) / 80.0, 0.35, 1.0),
                    );
                }
            }
            if player.alive
                && !player.in_vehicle()
                && self.world.map.liquid_kind == crate::terrain_math::LiquidKind::Lava
                && self
                    .world
                    .map
                    .liquid_level
                    .is_some_and(|ly| player.position.y < ly + 0.35)
            {
                push_alert(alerts, "LAVA HAZARD", AlertSeverity::Critical, 1.0);
            }
            let hp_frac = hud.player_health / hud.player_max_health.max(1.0);
            if player.alive && hp_frac < 0.25 {
                push_alert(
                    alerts,
                    "CRITICAL HEALTH",
                    AlertSeverity::Critical,
                    clamp(1.0 - hp_frac * 3.0, 0.5, 1.0),
                );
            }
            if hud.weapon_overheated {
                push_alert(alerts, "WEAPON OVERHEAT", AlertSeverity::Critical, 1.0);
            }
            if hud.in_ship && reentry_intensity > 0.25 {
                push_alert(
                    alerts,
                    "ATMOSPHERIC RE-ENTRY",
                    AlertSeverity::Warning,
                    clamp(reentry_intensity, 0.25, 1.0),
                );
            }
            let shield_frac = hud.player_shield / hud.player_max_shield.max(1.0);
            let recently_damaged = hud.player_health < hud.player_max_health
                || self.damage_flash > 0.01
                || !self.damage_sources.is_empty();
            if hud.player_max_shield > 0.0 && shield_frac < 0.15 && recently_damaged {
                push_alert(alerts, "SHIELD LOW", AlertSeverity::Warning, 0.85);
            }
            let my_bleed = if player.faction == Faction::Dominion {
                hud.dominion_ticket_bleed
            } else {
                hud.vanguard_ticket_bleed
            };
            if my_bleed {
                push_alert(alerts, "TICKET BLEED", AlertSeverity::Warning, 0.70);
            }
            if let Some(ship) = piloted_ship
                && ship.position.y > 2800.0
            {
                let near_hangar = hud.in_hangar
                    || self
                        .world
                        .capital_ships
                        .iter()
                        .any(|c| c.hangar_center_world().distance(ship.position) < 160.0);
                if near_hangar {
                    push_alert(
                        alerts,
                        "HANGAR APPROACH - [E] LAND",
                        AlertSeverity::Info,
                        if hud.in_hangar { 0.90 } else { 0.55 },
                    );
                }
            }
            if self.orbit_achieved_timer > 0.0 && hud.regime == AltitudeRegime::LowOrbit {
                push_alert(
                    alerts,
                    "ORBIT ACHIEVED",
                    AlertSeverity::Info,
                    clamp(self.orbit_achieved_timer / 3.2, 0.20, 1.0),
                );
            }
            if self.upgrade_alert_timer > 0.0 && !self.upgrade_alert_text.is_empty() {
                push_alert(
                    alerts,
                    self.upgrade_alert_text,
                    AlertSeverity::Award,
                    clamp(self.upgrade_alert_timer / 3.8, 0.35, 1.0),
                );
            }
            if self.control_alert_timer > 0.0 && !self.control_alert_text.is_empty() {
                push_alert(
                    alerts,
                    self.control_alert_text,
                    AlertSeverity::Info,
                    clamp(self.control_alert_timer / 1.8, 0.25, 1.0),
                );
            }
        }

        // Dynamic auto-scaling Tactical Radar (`110m` indoor base, `140m` cruiser interior, `360m` ground, `2200m` orbit)
        let ref_pos =
            if !hud.in_ship && matches!(self.game_phase, GamePhase::Title | GamePhase::Lobby) {
                cam_eye
            } else {
                player.position
            };
        let interior_ci = if !hud.in_ship {
            player.on_cruiser_hangar
        } else {
            None
        };
        let orbital_mode = interior_ci.is_none() && ref_pos.y > 1800.0;
        let radar_range = if interior_ci.is_some() {
            140.0
        } else if orbital_mode {
            2200.0
        } else if self.world.arch.is_indoor_base {
            110.0
        } else {
            360.0
        };
        hud.radar_range = radar_range;
        hud.radar_player_pos = Vec2::new(ref_pos.x, ref_pos.z);
        hud.player_map_pos = Self::project_world_to_map(ref_pos.x, ref_pos.z, hud.map_extent);
        let radar_ctx = RadarCtx {
            ref_pos,
            fwd_xz,
            right_xz,
            max_sq: (radar_range * 1.15).powi(2),
        };

        hud.floorplan_rects.clear();
        hud.blast_doors.clear();
        hud.minimap_boxes.clear();
        for d in &self.world.arch.blast_doors {
            hud.blast_doors.push(BlastDoorHud {
                x: d.center.x,
                z: d.center.z,
                half_w: d.opening_width * 0.5,
                axis_x: d.axis_x,
                status: match d.state {
                    BlastDoorState::Closed => 0,
                    BlastDoorState::Opening | BlastDoorState::Closing => 1,
                    BlastDoorState::Open => 2,
                },
                open_frac: d.open_frac,
            });
        }

        hud.radar_blips.clear();
        if let Some(ci) = interior_ci
            && let Some(ship) = self.world.capital_ships.get(ci)
        {
            const CRUISER_ROOMS: [(f32, f32, f32, f32, u8); 7] = [
                (0.0, 22.0, 24.0, 44.0, 2),    // Hangar Bay
                (0.0, -51.0, 10.5, 29.5, 0),   // Fore Spine Corridor
                (-21.0, -55.0, 11.5, 17.5, 3), // Port Shield Chamber
                (21.0, -55.0, 11.5, 17.5, 3),  // Starboard Turret Chamber
                (0.0, -96.0, 18.5, 16.5, 1),   // Fore Bridge Core
                (0.0, 76.0, 10.5, 10.5, 0),    // Aft Corridor
                (0.0, 109.0, 24.5, 23.5, 1),   // Aft Engine Reactor Room
            ];
            for &(lcx, lcz, hx, hz, kind) in &CRUISER_ROOMS {
                let wp = ship.local_to_world(Vec3::new(lcx, -12.0, lcz));
                hud.minimap_boxes.push(project_minimap_box(
                    wp,
                    ship.rotation,
                    hx,
                    hz,
                    kind,
                    &radar_ctx,
                ));
            }
            for (si, sub) in ship.subsystems.iter().enumerate() {
                if !sub.destroyed {
                    radar_ctx.push(
                        &mut hud.radar_blips,
                        ship.internal_subsystem_world_pos_idx(si),
                        ship.faction,
                        RadarBlipKind::Subsystem,
                    );
                }
            }
            for t in &self.world.troopers {
                if t.alive
                    && !t.is_player
                    && !t.in_vehicle()
                    && t.on_cruiser_hangar == Some(ci)
                    && (t.faction == player.faction
                        || !t.is_hidden_from_at(t.position.distance(ref_pos)))
                {
                    radar_ctx.push(
                        &mut hud.radar_blips,
                        t.position,
                        t.faction,
                        RadarBlipKind::Infantry,
                    );
                }
            }
            for f in &self.world.starfighters {
                if f.alive && f.pilot != PilotKind::Player && ship.is_in_hangar(f.position) {
                    radar_ctx.push(
                        &mut hud.radar_blips,
                        f.position,
                        f.faction,
                        RadarBlipKind::Starfighter,
                    );
                }
            }
        } else if orbital_mode {
            for ship in &self.world.capital_ships {
                if self.campaign_patrol && ship.faction != player.faction {
                    continue;
                }
                radar_ctx.push(
                    &mut hud.radar_blips,
                    ship.position,
                    ship.faction,
                    RadarBlipKind::CapitalShip,
                );
                for (si, sub) in ship.subsystems.iter().enumerate() {
                    if !sub.destroyed {
                        radar_ctx.push(
                            &mut hud.radar_blips,
                            ship.subsystem_world_pos(si),
                            ship.faction,
                            RadarBlipKind::Subsystem,
                        );
                    }
                }
            }
            for f in &self.world.starfighters {
                if f.alive && f.pilot != PilotKind::Player && f.position.y > 1600.0 {
                    radar_ctx.push(
                        &mut hud.radar_blips,
                        f.position,
                        f.faction,
                        RadarBlipKind::Starfighter,
                    );
                }
            }
        } else {
            if !self.world.arch.floorplan_rects.is_empty() {
                hud.floorplan_rects
                    .extend_from_slice(&self.world.arch.floorplan_rects);
            }
            if !self.world.arch.is_indoor_base {
                let b_max_sq = (radar_range + 42.0).powi(2);
                for b in &self.world.arch.buildings {
                    if b.is_compound {
                        continue;
                    }
                    let dx0 = b.origin.x - ref_pos.x;
                    let dz0 = b.origin.z - ref_pos.z;
                    if dx0 * dx0 + dz0 * dz0 > b_max_sq {
                        continue;
                    }
                    let start = b.box_start as usize;
                    let end = (start + b.box_len as usize).min(self.world.arch.boxes.len());
                    if start >= end {
                        continue;
                    }
                    let (mut lx0, mut lx1) = (f32::INFINITY, f32::NEG_INFINITY);
                    let (mut lz0, mut lz1) = (f32::INFINITY, f32::NEG_INFINITY);
                    for bx in &self.world.arch.boxes[start..end] {
                        lx0 = lx0.min(bx.min.x);
                        lx1 = lx1.max(bx.max.x);
                        lz0 = lz0.min(bx.min.z);
                        lz1 = lz1.max(bx.max.z);
                    }
                    let hx = (lx1 - lx0) * 0.5;
                    let hz = (lz1 - lz0) * 0.5;
                    if hx < 1.0 || hz < 1.0 {
                        continue;
                    }
                    let wc = b.origin
                        + b.rot
                            .mul_vec3(Vec3::new((lx0 + lx1) * 0.5, 0.0, (lz0 + lz1) * 0.5));
                    hud.minimap_boxes
                        .push(project_minimap_box(wc, b.rot, hx, hz, 5, &radar_ctx));
                }
                for pad in &self.world.landing_pads {
                    let d = pad.position - ref_pos;
                    if d.x * d.x + d.z * d.z <= radar_ctx.max_sq {
                        hud.minimap_boxes.push(MinimapBox {
                            rel_x: d.x * right_xz.x + d.z * right_xz.z,
                            rel_z: -(d.x * fwd_xz.x + d.z * fwd_xz.z),
                            half_x: 10.0,
                            half_z: 10.0,
                            ux: 1.0,
                            uy: 0.0,
                            kind: 6,
                        });
                    }
                }
            }
            for cp in &self.world.command_posts {
                radar_ctx.push(
                    &mut hud.radar_blips,
                    cp.position,
                    cp.owner,
                    RadarBlipKind::CommandPost,
                );
            }
            for t in &self.world.troopers {
                if t.alive
                    && !t.is_player
                    && !t.in_vehicle()
                    && (t.faction == player.faction
                        || !t.is_hidden_from_at(t.position.distance(ref_pos)))
                {
                    radar_ctx.push(
                        &mut hud.radar_blips,
                        t.position,
                        t.faction,
                        RadarBlipKind::Infantry,
                    );
                }
            }
            for tank in &self.world.hover_tanks {
                if tank.alive && tank.pilot != PilotKind::Player {
                    radar_ctx.push(
                        &mut hud.radar_blips,
                        tank.position,
                        tank.faction,
                        RadarBlipKind::HoverTank,
                    );
                }
            }
            for f in &self.world.starfighters {
                if f.alive && f.pilot != PilotKind::Player && f.position.y < 1400.0 {
                    radar_ctx.push(
                        &mut hud.radar_blips,
                        f.position,
                        f.faction,
                        RadarBlipKind::Starfighter,
                    );
                }
            }
        }

        // Populate Google Cloud Multiplayer HUD state, nametags, scoreboard & remote radar blips
        self.mp.populate_hud(
            hud,
            view_proj,
            cam_eye,
            cam_fwd,
            ref_pos,
            fwd_xz,
            right_xz,
            player.faction,
        );

        // Subtle pulsing low-health crimson heartbeat edge glow via damage_flash floor
        let hp_frac = snap.hud.player_health / snap.hud.player_max_health.max(1.0);
        if self.game_phase == GamePhase::Playing && player.alive && hp_frac < 0.28 {
            let hb = 0.35 + 0.65 * (0.5 + 0.5 * (self.time * 6.5).sin());
            snap.damage_flash = snap.damage_flash.max(0.22 * hb);
        }
    }
}
