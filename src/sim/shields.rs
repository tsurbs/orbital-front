//! Directional Forearm Riot Shields, Deployable Team Dome Shields, and
//! asymmetric faction elite class slot mapping (PRD 039).
//!
//! Zero new Metal shaders/pipelines: uses existing `MeshId::{Cube, Cylinder, ExplosionSphere}`
//! in the `opaque` and `additive` render passes.

use crate::math::{Mat4, Quat, Vec2, Vec3, clamp, lerp};
use crate::sim::combat::MatchState;
use crate::sim::weapons::FLAG_CHARGED;
use crate::types::{Faction, InfantryClass, MeshId, RenderInstance, SoundEvent};
use crate::world::{Explosion, Projectile, ProjectileKind, Trooper, World, push_explosion};

/// Forearm riot shield maximum integrity by carrier role.
pub const RIOT_SHIELD_HP_HEAVY: f32 = 180.0;
pub const RIOT_SHIELD_HP_MARINE: f32 = 160.0;
pub const RIOT_SHIELD_HP_AEGIS: f32 = 240.0;

/// Forearm riot shield regeneration parameters.
pub const RIOT_SHIELD_REGEN_DELAY: f32 = 3.5;
pub const RIOT_SHIELD_REGEN_RATE: f32 = 34.0;

/// Half-angle block cones (degrees): hip stance `+-58 deg`, ADS doorway breach `+-72 deg`.
pub const RIOT_SHIELD_CONE_HIP_DEG: f32 = 58.0;
pub const RIOT_SHIELD_CONE_ADS_DEG: f32 = 72.0;

/// EMP / Ion weapon bonus damage multiplier against both riot and dome shields.
pub const EMP_SHIELD_DAMAGE_MUL: f32 = 1.6;

/// Deployable team dome shield parameters.
pub const DOME_SHIELD_RADIUS: f32 = 5.2;
pub const DOME_SHIELD_MAX_HP: f32 = 380.0;
pub const DOME_SHIELD_TTL: f32 = 11.0;
pub const DOME_SHIELD_COOLDOWN: f32 = 14.0;
pub const DOME_SHATTER_SCORE: i32 = 60;
const MAX_ACTIVE_DOMES: usize = 12;

/// Deployable team dome bubble stored in `world.dome_shields`.
#[derive(Debug, Clone)]
pub struct DomeShield {
    pub id: u32,
    pub owner_id: u32,
    pub faction: Faction,
    pub position: Vec3,
    pub radius: f32,
    pub health: f32,
    pub max_health: f32,
    pub ttl: f32,
    pub max_ttl: f32,
    pub hit_flash: f32,
    pub owner_is_player: bool,
}

/// Returns the forearm riot shield max integrity for `class` / Cruiser Marine Defender status.
#[inline]
pub const fn riot_shield_max_for(class: InfantryClass, is_marine: bool) -> f32 {
    match class {
        InfantryClass::Aegis => RIOT_SHIELD_HP_AEGIS,
        InfantryClass::Heavy => RIOT_SHIELD_HP_HEAVY,
        _ if is_marine => RIOT_SHIELD_HP_MARINE,
        _ => 0.0,
    }
}

/// Maps faction + class slot index (`0..6`) to the faction's asymmetric infantry class.
#[inline]
pub const fn class_for_slot(faction: Faction, slot: usize) -> InfantryClass {
    match slot {
        0 => InfantryClass::Trooper,
        1 => InfantryClass::Heavy,
        2 => InfantryClass::Marksman,
        3 => InfantryClass::Engineer,
        4 => InfantryClass::Jet,
        5 => match faction {
            Faction::Dominion => InfantryClass::Infiltrator,
            Faction::Vanguard | Faction::Neutral => InfantryClass::Aegis,
        },
        _ => InfantryClass::Trooper,
    }
}

/// Returns the display name for `class` adjusted for faction-flavored elite identities.
#[inline]
pub const fn class_display_name(faction: Faction, class: InfantryClass) -> &'static str {
    match (faction, class) {
        (Faction::Dominion, InfantryClass::Jet) => "SIEGE JET",
        (_, InfantryClass::Jet) => "JET COMMANDO",
        (_, InfantryClass::Aegis) => "AEGIS WARDEN",
        (_, InfantryClass::Infiltrator) => "SHADOW INFILTRATOR",
        _ => class.name(),
    }
}

/// Returns the compact `[N]TAG` footer label for slot `0..6` (pure uppercase ASCII `32..=95`).
#[inline]
pub const fn class_short_tag(faction: Faction, slot: usize) -> &'static str {
    match slot {
        0 => "[1]TRP",
        1 => "[2]HVY",
        2 => "[3]MRK",
        3 => "[4]ENG",
        4 => "[5]JET",
        5 => match faction {
            Faction::Dominion => "[6]INF",
            Faction::Vanguard | Faction::Neutral => "[6]AEG",
        },
        _ => "[1]TRP",
    }
}

/// Returns the short role badge printed on Respawn `2x3` class cards.
#[inline]
pub const fn class_role_label(class: InfantryClass) -> &'static str {
    match class {
        InfantryClass::Trooper => "ASSAULT",
        InfantryClass::Heavy => "HEAVY AV",
        InfantryClass::Marksman => "SNIPER",
        InfantryClass::Engineer => "SUPPORT",
        InfantryClass::Jet => "AERIAL",
        InfantryClass::Infiltrator => "STEALTH",
        InfantryClass::Aegis => "WARDEN",
    }
}

/// Asymmetric Jet Specialist tuning: `(dash_burst_base, dash_burst_peak, rocket_splash_mul)`.
#[inline]
pub const fn jet_dash_params(faction: Faction) -> (f32, f32, f32) {
    match faction {
        // SIEGE JET: faster lateral dash burst + punchier EMP micro-rocket splash
        Faction::Dominion => (19.5, 20.5, 1.25),
        // JET COMMANDO: balanced precision flight
        Faction::Vanguard | Faction::Neutral => (16.0, 16.0, 1.0),
    }
}

/// True when the trooper's directional forearm riot shield is actively raised.
#[inline]
pub fn is_riot_shield_active(t: &Trooper) -> bool {
    t.alive
        && !t.in_vehicle()
        && !t.sprinting
        && t.dodge_timer <= 0.0
        && t.riot_shield_max_hp > 0.0
        && t.riot_shield_hp > 0.0
}

/// Advances riot shield flash decay and regeneration (`34 HP/s` after `3.5 s` + EMP stall).
#[inline]
pub fn tick_riot_shield(t: &mut Trooper, dt: f32) {
    t.riot_shield_flash = (t.riot_shield_flash - dt * 5.0).max(0.0);
    if t.riot_shield_max_hp <= 0.0 {
        return;
    }
    if t.riot_shield_regen_delay > 0.0 {
        t.riot_shield_regen_delay = (t.riot_shield_regen_delay - dt).max(0.0);
    } else if t.riot_shield_hp < t.riot_shield_max_hp {
        t.riot_shield_hp =
            (t.riot_shield_hp + RIOT_SHIELD_REGEN_RATE * dt).min(t.riot_shield_max_hp);
    }
}

/// True when `proj` pierces straight through forearm riot shields (`Charged Rail Rifle`).
#[inline]
pub const fn is_shield_bypassing_projectile(proj: &Projectile) -> bool {
    (proj.weapon_flags() & FLAG_CHARGED) != 0
}

/// True when `proj` is an EMP / Ion weapon dealing `1.6x` drain to physical shields.
#[inline]
pub fn is_emp_or_ion(proj: &Projectile) -> bool {
    matches!(proj.kind, ProjectileKind::EmpRocket)
        || matches!(proj.kind, ProjectileKind::WeaponShot { weapon_id: 7, .. })
        || proj.emp_stall_sec() > 0.0
}

/// Damage multiplier applied to physical riot and dome shields (`1.6x` for EMP / Ion).
#[inline]
pub fn emp_shield_damage_mul(proj: &Projectile) -> f32 {
    if is_emp_or_ion(proj) {
        EMP_SHIELD_DAMAGE_MUL
    } else {
        1.0
    }
}

/// Checks whether a horizontal projectile arriving with `incoming_vel` strikes inside the
/// trooper's frontal riot shield block cone (`+-58 deg` hip, `+-72 deg` ADS).
#[inline]
pub fn riot_shield_blocks_angle(trooper: &Trooper, incoming_vel: Vec3) -> bool {
    let to_src_xz = Vec2::new(-incoming_vel.x, -incoming_vel.z);
    if to_src_xz.length_squared() < 1e-6 {
        return false;
    }
    let aim = trooper.aim_dir();
    let aim_xz = Vec2::new(aim.x, aim.z);
    if aim_xz.length_squared() < 1e-6 {
        return false;
    }
    let dot = to_src_xz
        .normalize_or_zero()
        .dot(aim_xz.normalize_or_zero());
    let half_deg = if trooper.aiming {
        RIOT_SHIELD_CONE_ADS_DEG
    } else {
        RIOT_SHIELD_CONE_HIP_DEG
    };
    dot >= half_deg.to_radians().cos()
}

/// Attempts to absorb a direct projectile hit with the trooper's forearm riot shield.
/// Returns `Some(shield_broke)` if blocked (`0` HP/SHD damage to trooper), or `None` if bypassed.
#[inline(never)]
pub fn try_block_with_riot_shield(
    t: &mut Trooper,
    proj: &Projectile,
    hit_dmg: f32,
) -> Option<bool> {
    if !is_riot_shield_active(t) || is_shield_bypassing_projectile(proj) {
        return None;
    }
    if !riot_shield_blocks_angle(t, proj.velocity) {
        return None;
    }
    let drain = hit_dmg * emp_shield_damage_mul(proj);
    t.riot_shield_hp = (t.riot_shield_hp - drain).max(0.0);
    t.riot_shield_regen_delay = t
        .riot_shield_regen_delay
        .max(RIOT_SHIELD_REGEN_DELAY + proj.emp_stall_sec().max(0.0));
    t.riot_shield_flash = 1.0;
    Some(t.riot_shield_hp <= 0.0)
}

/// Deploys a team dome shield owned by `owner_id`, replacing any prior dome from the same unit.
#[inline(never)]
pub fn deploy_dome_shield(
    world: &mut World,
    owner_id: u32,
    faction: Faction,
    position: Vec3,
    owner_is_player: bool,
) -> u32 {
    world.dome_shields.retain(|d| d.owner_id != owner_id);
    while world.dome_shields.len() >= MAX_ACTIVE_DOMES {
        world.dome_shields.remove(0);
    }
    let id = world.next_entity_id;
    world.next_entity_id = world.next_entity_id.wrapping_add(1);
    world.dome_shields.push(DomeShield {
        id,
        owner_id,
        faction,
        position,
        radius: DOME_SHIELD_RADIUS,
        health: DOME_SHIELD_MAX_HP,
        max_health: DOME_SHIELD_MAX_HP,
        ttl: DOME_SHIELD_TTL,
        max_ttl: DOME_SHIELD_TTL,
        hit_flash: 0.35,
        owner_is_player,
    });
    id
}

/// Advances all active deployable dome shield lifetimes and hit flashes, expiring spent bubbles.
#[inline(never)]
pub fn tick_dome_shields(world: &mut World, dt: f32) {
    let mut i = 0usize;
    while i < world.dome_shields.len() {
        let expired = {
            let d = &mut world.dome_shields[i];
            d.ttl = (d.ttl - dt).max(0.0);
            d.hit_flash = (d.hit_flash - dt * 4.5).max(0.0);
            d.ttl <= 0.0 || d.health <= 0.0
        };
        if expired {
            let d = world.dome_shields.swap_remove(i);
            let col = faction_dome_tint(d.faction);
            push_explosion(&mut world.explosions, &d.position, 2.8, &col, 0.28);
        } else {
            i += 1;
        }
    }
}

/// Returns the player's currently active deployed dome shield, if any.
#[inline]
pub fn active_player_dome(domes: &[DomeShield]) -> Option<&DomeShield> {
    domes
        .iter()
        .find(|d| d.owner_is_player && d.ttl > 0.0 && d.health > 0.0)
}

/// Swept ray-sphere entry test returning the entry fraction `t in [0, 1]` when `prev_pos` is
/// outside the dome sphere (`dist_prev >= radius`).
#[inline]
fn segment_sphere_entry_t(prev_pos: Vec3, end_pos: Vec3, center: Vec3, radius: f32) -> Option<f32> {
    let m = prev_pos - center;
    let r_sq = radius * radius;
    if m.length_squared() < r_sq {
        // Already inside dome: allow outbound friendly shots & CQC combat inside!
        return None;
    }
    let seg = end_pos - prev_pos;
    let a = seg.length_squared();
    if a < 1e-8 {
        return None;
    }
    let b = m.dot(seg);
    let c = m.length_squared() - r_sq;
    if c > 0.0 && b > 0.0 {
        return None;
    }
    let disc = b * b - a * c;
    if disc < 0.0 {
        return None;
    }
    let t = (-b - disc.sqrt()) / a;
    if (0.0..=1.0).contains(&t) {
        Some(t)
    } else {
        None
    }
}

/// Checks whether an enemy projectile crosses from outside into any active enemy `DomeShield`.
/// Returns `true` if the dome intercepted and consumed the projectile.
#[inline(never)]
pub fn try_intercept_dome_shield(
    domes: &mut Vec<DomeShield>,
    explosions: &mut Vec<Explosion>,
    prev_pos: Vec3,
    end_pos: Vec3,
    proj: &Projectile,
    state: &mut MatchState<'_>,
) -> bool {
    if domes.is_empty() {
        return false;
    }
    let mut best: Option<(usize, f32)> = None;
    for (i, dome) in domes.iter().enumerate() {
        if dome.faction == proj.faction || dome.health <= 0.0 || dome.ttl <= 0.0 {
            continue;
        }
        if let Some(t) = segment_sphere_entry_t(prev_pos, end_pos, dome.position, dome.radius)
            && best.is_none_or(|(_, bt)| t < bt)
        {
            best = Some((i, t));
        }
    }
    let Some((idx, t)) = best else {
        return false;
    };

    let dome_pos = domes[idx].position;
    let dome_radius = domes[idx].radius;
    let dome_max = domes[idx].max_health;
    let dome_fac = domes[idx].faction;
    let impact_pos = prev_pos + (end_pos - prev_pos) * t;
    let drain = proj.effective_damage(impact_pos) * emp_shield_damage_mul(proj);
    let dome_hp = {
        let d = &mut domes[idx];
        d.health = (d.health - drain).max(0.0);
        d.hit_flash = 1.0;
        d.health
    };
    let shattered = dome_hp <= 0.0;
    let tint = faction_dome_tint(dome_fac);
    let flare = if is_emp_or_ion(proj) {
        [0.65, 0.92, 1.0, 0.95]
    } else {
        [1.0, 0.56, 0.24, 0.95]
    };

    push_explosion(explosions, &impact_pos, 1.65, &flare, 0.22);
    let pitch = 0.88 + 0.38 * (1.0 - dome_hp / dome_max.max(1.0));
    state.push_spatial_sound_pitched(SoundEvent::ShieldHit, impact_pos, 22.0, 140.0, pitch);

    if proj.owner_is_player {
        state.on_player_hit(true, 0.20, dome_hp, dome_max, shattered, false);
    }

    if shattered {
        push_explosion(explosions, &dome_pos, dome_radius * 1.45, &tint, 0.85);
        push_explosion(explosions, &dome_pos, dome_radius * 0.95, &flare, 0.65);
        state.push_spatial_sound(SoundEvent::Explosion, dome_pos, 32.0, 220.0);
        if proj.owner_is_player {
            state.push_score("DOME SHATTERED", DOME_SHATTER_SCORE, proj.faction);
            state.push_feed_parts(
                &["PLAYER SHATTERED ", dome_fac.name(), " DOME SHIELD"],
                proj.faction,
            );
        }
        domes.swap_remove(idx);
    }
    true
}

#[inline]
const fn faction_dome_tint(faction: Faction) -> [f32; 4] {
    match faction {
        Faction::Dominion => [1.0, 0.24, 0.28, 1.0],
        Faction::Vanguard | Faction::Neutral => [0.22, 0.82, 1.0, 1.0],
    }
}

/// Emits the forearm riot shield rig using existing `MeshId::Cube` in `opaque` + `additive` passes.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub fn emit_riot_shield_instance(
    t: &Trooper,
    torso_pos: Vec3,
    torso_rot: Quat,
    aim_rot: Quat,
    scale_w: f32,
    rolling: bool,
    cloaked: bool,
    opaque: &mut Vec<RenderInstance>,
    additive: &mut Vec<RenderInstance>,
) {
    if cloaked
        || rolling
        || t.sprinting
        || t.in_vehicle()
        || t.riot_shield_max_hp <= 0.0
        || t.riot_shield_hp <= 0.0
    {
        return;
    }
    let hp_frac = clamp(t.riot_shield_hp / t.riot_shield_max_hp.max(1.0), 0.0, 1.0);
    let flash = clamp(t.riot_shield_flash, 0.0, 1.0);
    let h_scale = lerp(0.76, 1.0, hp_frac);

    // Hip stance sits on left forearm; ADS stance centers and widens into doorway breach posture.
    let (local_off, plate_w, plate_h, depth) = if t.aiming {
        (
            Vec3::new(-0.14 * scale_w, 0.26, -0.56),
            0.72,
            1.06 * h_scale,
            0.065,
        )
    } else {
        (
            Vec3::new(-0.34 * scale_w, 0.23, -0.46),
            0.56,
            0.94 * h_scale,
            0.055,
        )
    };
    let shield_pos = torso_pos + torso_rot.mul_vec3(local_off);
    let shield_rot = aim_rot;

    let fwd = shield_rot.mul_vec3(Vec3::NEG_Z);
    let right = shield_rot.mul_vec3(Vec3::X);
    let up = shield_rot.mul_vec3(Vec3::Y);

    if t.faction == Faction::Dominion {
        // Rugged dark-charcoal armored riot plate + crimson glowing edge bars + spikes
        let plate_col = [
            lerp(0.14, 0.85, flash * 0.45),
            lerp(0.13, 0.24, flash * 0.35),
            lerp(0.16, 0.14, flash * 0.25),
            1.0,
        ];
        opaque.push(RenderInstance::new(
            MeshId::Cube,
            Mat4::from_scale_rotation_translation(
                Vec3::new(plate_w, plate_h, depth),
                shield_rot,
                shield_pos,
            ),
            plate_col,
            [0.65, 0.38, 0.0, 2.0],
            true,
        ));
        let edge_col = [
            lerp(1.0, 1.0, flash),
            lerp(0.18, 0.68, flash),
            lerp(0.18, 0.18, flash),
            lerp(0.55, 0.98, flash),
        ];
        let edge_mat = [0.0, 0.2, 2.2 + 3.2 * flash, 3.0];
        for sx in [-1.0f32, 1.0] {
            let ep = shield_pos + right * (sx * (plate_w * 0.5 + 0.015)) + fwd * 0.018;
            additive.push(RenderInstance::new(
                MeshId::Cube,
                Mat4::from_scale_rotation_translation(
                    Vec3::new(0.045, plate_h * 0.96, 0.04),
                    shield_rot,
                    ep,
                ),
                edge_col,
                edge_mat,
                false,
            ));
            // Upper & lower armored spike nubs
            for sy in [-0.36f32, 0.36] {
                let sp =
                    shield_pos + right * (sx * plate_w * 0.44) + up * (sy * plate_h) + fwd * 0.06;
                opaque.push(RenderInstance::new(
                    MeshId::Cube,
                    Mat4::from_scale_rotation_translation(
                        Vec3::new(0.05, 0.06, 0.10),
                        shield_rot,
                        sp,
                    ),
                    [0.24, 0.22, 0.24, 1.0],
                    [0.72, 0.30, 0.0, 2.0],
                    false,
                ));
            }
        }
    } else {
        // Vanguard sleek armored frame + translucent glowing cyan energy plate
        let frame_col = [0.64, 0.74, 0.86, 1.0];
        let frame_mat = [0.58, 0.34, 0.0, 2.0];
        for sx in [-1.0f32, 1.0] {
            let fp = shield_pos + right * (sx * (plate_w * 0.48));
            opaque.push(RenderInstance::new(
                MeshId::Cube,
                Mat4::from_scale_rotation_translation(
                    Vec3::new(0.065, plate_h * 1.02, depth * 1.25),
                    shield_rot,
                    fp,
                ),
                frame_col,
                frame_mat,
                true,
            ));
        }
        let bar_p = shield_pos + up * (plate_h * 0.48);
        opaque.push(RenderInstance::new(
            MeshId::Cube,
            Mat4::from_scale_rotation_translation(
                Vec3::new(plate_w, 0.075, depth * 1.3),
                shield_rot,
                bar_p,
            ),
            frame_col,
            frame_mat,
            true,
        ));
        let plate_alpha = lerp(0.32, 0.56, hp_frac) + flash * 0.34;
        let plate_col = [
            lerp(0.20, 0.92, flash),
            lerp(0.84, 0.98, flash),
            1.0,
            plate_alpha.min(0.95),
        ];
        let plate_mat = [0.0, 0.15, 1.8 + 3.8 * flash, 3.0];
        additive.push(RenderInstance::new(
            MeshId::Cube,
            Mat4::from_scale_rotation_translation(
                Vec3::new(plate_w * 0.90, plate_h * 0.90, 0.032),
                shield_rot,
                shield_pos,
            ),
            plate_col,
            plate_mat,
            false,
        ));
    }
}

/// Emits translucent pulsing Dome Shield bubbles and floor emitter ring pedestals using
/// existing `MeshId::{Cylinder, ExplosionSphere, ShieldDome}` (zero new shaders).
#[inline(never)]
pub fn emit_dome_shield_instances(
    domes: &[DomeShield],
    time: f32,
    opaque: &mut Vec<RenderInstance>,
    additive: &mut Vec<RenderInstance>,
) {
    for dome in domes {
        if dome.health <= 0.0 || dome.ttl <= 0.0 {
            continue;
        }
        let hp_frac = clamp(dome.health / dome.max_health.max(1.0), 0.0, 1.0);
        let flash = clamp(dome.hit_flash, 0.0, 1.0);
        let pulse = 0.5 + 0.5 * (time * 5.2 + dome.id as f32).sin();
        let expiry_fade = if dome.ttl < 2.0 {
            clamp(0.45 + 0.55 * (time * 18.0).sin().abs(), 0.25, 1.0)
                * clamp(dome.ttl * 0.5, 0.15, 1.0)
        } else {
            1.0
        };
        let low_hp = clamp((0.35 - hp_frac) / 0.35, 0.0, 1.0);
        let base_tint = if dome.faction == Faction::Dominion {
            [1.0, 0.14, 0.18, 1.0]
        } else {
            [0.08, 0.78, 1.0, 1.0]
        };
        let alert_t = (flash * 0.42 + low_hp * 0.70).min(0.85);
        let bubble_col = [
            lerp(base_tint[0], 1.0, alert_t),
            lerp(base_tint[1], 0.32, alert_t),
            lerp(base_tint[2], 0.12, alert_t),
            clamp(lerp(0.16, 0.24, pulse) + flash * 0.08, 0.10, 0.34) * expiry_fade,
        ];
        let bubble_mat = [
            0.0,
            0.2,
            (0.72 + 0.18 * pulse + 0.85 * flash) * expiry_fade,
            3.0,
        ];

        // Floor emitter ring pedestal + glowing emitter node
        let ped_pos = dome.position + Vec3::new(0.0, 0.08, 0.0);
        opaque.push(RenderInstance::new(
            MeshId::Cylinder,
            Mat4::from_scale_rotation_translation(
                Vec3::new(1.05, 0.16, 1.05),
                Quat::IDENTITY,
                ped_pos,
            ),
            [0.24, 0.28, 0.34, 1.0],
            [0.62, 0.35, 0.0, 2.0],
            true,
        ));
        let core_pos = dome.position + Vec3::new(0.0, 0.24, 0.0);
        additive.push(RenderInstance::new(
            MeshId::ExplosionSphere,
            Mat4::from_scale_rotation_translation(
                Vec3::new(0.42, 0.28, 0.42),
                Quat::IDENTITY,
                core_pos,
            ),
            [
                bubble_col[0],
                bubble_col[1],
                bubble_col[2],
                0.85 * expiry_fade,
            ],
            [0.0, 1.0, (2.6 + 1.4 * pulse) * expiry_fade, 3.0],
            false,
        ));

        // Translucent pulsing outer dome bubble (`MeshId::ShieldDome` geodesic UV sphere)
        let r = dome.radius * (1.0 + 0.012 * pulse + 0.016 * flash);
        additive.push(RenderInstance::new(
            MeshId::ShieldDome,
            Mat4::from_scale_rotation_translation(
                Vec3::new(r, r * 0.90, r),
                Quat::IDENTITY,
                dome.position,
            ),
            bubble_col,
            bubble_mat,
            false,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::combat::{MatchState, step_projectiles_and_explosions};
    use crate::sim::weapons::FLAG_CHARGED;
    use crate::types::{KillFeedEntry, ScorePopup};

    fn make_bolt(
        origin: Vec3,
        velocity: Vec3,
        faction: Faction,
        kind: ProjectileKind,
        damage: f32,
        owner_is_player: bool,
    ) -> Projectile {
        Projectile {
            position: origin,
            origin,
            velocity,
            faction,
            kind,
            owner_is_player,
            source: crate::world::ProjectileSource::Inferred,
            damage,
            splash_radius: 0.0,
            ttl: 2.0,
            max_ttl: 2.0,
            scale: Vec3::new(0.7, 0.7, 1.5),
            color: [1.0, 0.25, 0.25, 1.0],
            homing_target: None,
        }
    }

    #[test]
    fn riot_shield_angles_bypass_emp_rail_and_regen_work() {
        let pos = Vec3::new(0.0, 10.0, 0.0);
        let mut t = Trooper::new(10, false, Faction::Vanguard, InfantryClass::Aegis, pos);
        t.yaw = 0.0; // faces -Z
        t.pitch = 0.0;
        assert_eq!(t.riot_shield_max_hp, RIOT_SHIELD_HP_AEGIS);
        assert_eq!(
            riot_shield_max_for(InfantryClass::Heavy, false),
            RIOT_SHIELD_HP_HEAVY
        );
        assert_eq!(
            riot_shield_max_for(InfantryClass::Trooper, true),
            RIOT_SHIELD_HP_MARINE
        );
        assert_eq!(riot_shield_max_for(InfantryClass::Trooper, false), 0.0);

        // Frontal 0 deg and 50 deg blocked in hip stance (+-58 deg)
        let straight_vel = Vec3::new(0.0, 0.0, 120.0);
        let ang_50 = 50.0_f32.to_radians();
        let vel_50 = Vec3::new(-ang_50.sin() * 120.0, 0.0, ang_50.cos() * 120.0);
        let ang_65 = 65.0_f32.to_radians();
        let vel_65 = Vec3::new(-ang_65.sin() * 120.0, 0.0, ang_65.cos() * 120.0);
        let ang_80 = 80.0_f32.to_radians();
        let vel_80 = Vec3::new(-ang_80.sin() * 120.0, 0.0, ang_80.cos() * 120.0);

        assert!(riot_shield_blocks_angle(&t, straight_vel));
        assert!(riot_shield_blocks_angle(&t, vel_50));
        assert!(!riot_shield_blocks_angle(&t, vel_65));
        assert!(!riot_shield_blocks_angle(&t, Vec3::new(0.0, 0.0, -120.0)));

        // ADS stance widens cone to +-72 deg
        t.aiming = true;
        assert!(riot_shield_blocks_angle(&t, vel_65));
        assert!(!riot_shield_blocks_angle(&t, vel_80));

        // Standard hit absorbed with 0 HP/SHD damage
        let blaster = make_bolt(
            pos + Vec3::new(0.0, 1.1, -5.0),
            straight_vel,
            Faction::Dominion,
            ProjectileKind::InfantryBlaster,
            40.0,
            false,
        );
        assert_eq!(
            try_block_with_riot_shield(&mut t, &blaster, 40.0),
            Some(false)
        );
        assert!((t.riot_shield_hp - 200.0).abs() < 1e-3);
        assert_eq!(t.health, t.max_health);
        assert_eq!(t.shield, t.max_shield);
        assert!((t.riot_shield_regen_delay - RIOT_SHIELD_REGEN_DELAY).abs() < 1e-3);

        // Charged Rail Rifle beam (FLAG_CHARGED) pierces straight through!
        let rail = make_bolt(
            pos + Vec3::new(0.0, 1.1, -5.0),
            straight_vel,
            Faction::Dominion,
            ProjectileKind::WeaponShot {
                weapon_id: 4,
                tier: 0,
                bounces_left: 0,
                pierce_left: 3,
                flags: FLAG_CHARGED,
                last_hit_id: u8::MAX,
            },
            100.0,
            false,
        );
        assert_eq!(try_block_with_riot_shield(&mut t, &rail, 100.0), None);
        assert!((t.riot_shield_hp - 200.0).abs() < 1e-3);

        // EMP / Ion weapon deals 1.6x drain (`50 * 1.6 = 80`)!
        let emp = make_bolt(
            pos + Vec3::new(0.0, 1.1, -5.0),
            straight_vel,
            Faction::Dominion,
            ProjectileKind::EmpRocket,
            50.0,
            false,
        );
        assert_eq!(try_block_with_riot_shield(&mut t, &emp, 50.0), Some(false));
        assert!((t.riot_shield_hp - 120.0).abs() < 1e-3);

        // Sprinting and dodge-rolling lower the riot shield cleanly
        t.sprinting = true;
        assert!(!is_riot_shield_active(&t));
        assert_eq!(try_block_with_riot_shield(&mut t, &blaster, 20.0), None);
        t.sprinting = false;
        t.dodge_timer = 0.2;
        assert!(!is_riot_shield_active(&t));
        t.dodge_timer = 0.0;

        // Break at 0 HP
        assert_eq!(
            try_block_with_riot_shield(&mut t, &blaster, 150.0),
            Some(true)
        );
        assert_eq!(t.riot_shield_hp, 0.0);
        assert!(!is_riot_shield_active(&t));

        // Wait 3.5 s delay -> no regen yet, then 1.0 s -> +34 HP
        tick_riot_shield(&mut t, 3.0);
        assert_eq!(t.riot_shield_hp, 0.0);
        tick_riot_shield(&mut t, 0.5);
        assert_eq!(t.riot_shield_hp, 0.0);
        tick_riot_shield(&mut t, 1.0);
        assert!((t.riot_shield_hp - RIOT_SHIELD_REGEN_RATE).abs() < 1e-2);
    }

    #[test]
    fn dome_shield_intercepts_outside_passes_friendly_emp_shatters_and_expires() {
        let mut world = World::new(42);
        world.troopers.iter_mut().skip(1).for_each(|t| {
            t.alive = false;
            t.respawn_timer = 999.0;
        });
        let center = Vec3::new(0.0, world.map.terrain_height(0.0, 0.0) + 1.0, 0.0);
        let id1 = deploy_dome_shield(&mut world, 1, Faction::Dominion, center, false);
        assert_eq!(world.dome_shields.len(), 1);
        // Deploying a second dome from the same owner replaces the old one (max 1 per unit)
        let id2 = deploy_dome_shield(&mut world, 1, Faction::Dominion, center, false);
        assert_ne!(id1, id2);
        assert_eq!(world.dome_shields.len(), 1);

        let (mut vt, mut dt_t, mut pk, mut pc, mut ps, mut sc) = (150, 150, 0, 0, 0, 0u32);
        let (mut hm, mut km, mut df) = (0.0, 0.0, 0.0);
        let mut feed: Vec<KillFeedEntry> = Vec::new();
        let mut dmg_src = Vec::new();
        let mut popups: Vec<ScorePopup> = Vec::new();
        let mut sounds = Vec::new();
        let mut pending_haptic = crate::platform::PendingHaptics::default();
        let mut death_info = crate::types::DeathAttribution::default();
        let mut state = MatchState {
            vanguard_tickets: &mut vt,
            dominion_tickets: &mut dt_t,
            player_kills: &mut pk,
            player_captures: &mut pc,
            player_subsystems_destroyed: &mut ps,
            player_score: &mut sc,
            hit_marker: &mut hm,
            kill_marker: &mut km,
            damage_flash: &mut df,
            kill_feed: &mut feed,
            damage_sources: &mut dmg_src,
            score_popups: &mut popups,
            listener_pos: center,
            listener_right: Vec3::X,
            sounds: &mut sounds,
            pending_haptic: &mut pending_haptic,
            death_info: &mut death_info,
        };

        // 1. Friendly Dominion bolt fired inside -> passes cleanly out!
        let friendly = make_bolt(
            center + Vec3::new(0.0, 0.5, 0.0),
            Vec3::new(0.0, 0.0, 200.0),
            Faction::Dominion,
            ProjectileKind::InfantryBlaster,
            100.0,
            false,
        );
        assert!(!try_intercept_dome_shield(
            &mut world.dome_shields,
            &mut world.explosions,
            center + Vec3::new(0.0, 0.5, 0.0),
            center + Vec3::new(0.0, 0.5, 8.0),
            &friendly,
            &mut state,
        ));
        assert_eq!(world.dome_shields[0].health, DOME_SHIELD_MAX_HP);

        // 2. Enemy Vanguard bolt already inside -> CQC bypass!
        let inside_enemy = make_bolt(
            center + Vec3::new(0.0, 0.5, 0.0),
            Vec3::new(0.0, 0.0, 200.0),
            Faction::Vanguard,
            ProjectileKind::InfantryBlaster,
            100.0,
            true,
        );
        assert!(!try_intercept_dome_shield(
            &mut world.dome_shields,
            &mut world.explosions,
            center + Vec3::new(0.0, 0.5, 1.0),
            center + Vec3::new(0.0, 0.5, 4.0),
            &inside_enemy,
            &mut state,
        ));

        // 3. Enemy EMP Rocket outside -> inside deals 1.6x drain (`100 * 1.6 = 160`)!
        let emp_in = make_bolt(
            center + Vec3::new(0.0, 0.5, -10.0),
            Vec3::new(0.0, 0.0, 200.0),
            Faction::Vanguard,
            ProjectileKind::EmpRocket,
            100.0,
            true,
        );
        assert!(try_intercept_dome_shield(
            &mut world.dome_shields,
            &mut world.explosions,
            center + Vec3::new(0.0, 0.5, -10.0),
            center + Vec3::new(0.0, 0.5, -2.0),
            &emp_in,
            &mut state,
        ));
        assert!((world.dome_shields[0].health - (DOME_SHIELD_MAX_HP - 160.0)).abs() < 1e-3);

        // 4. Lethal shot shatters dome and awards +60 DOME SHATTERED!
        let finish = make_bolt(
            center + Vec3::new(0.0, 0.5, -12.0),
            Vec3::new(0.0, 0.0, 400.0),
            Faction::Vanguard,
            ProjectileKind::InfantryBlaster,
            250.0,
            true,
        );
        assert!(try_intercept_dome_shield(
            &mut world.dome_shields,
            &mut world.explosions,
            center + Vec3::new(0.0, 0.5, -12.0),
            center + Vec3::new(0.0, 0.5, 12.0),
            &finish,
            &mut state,
        ));
        assert!(world.dome_shields.is_empty());
        assert_eq!(*state.player_score, DOME_SHATTER_SCORE as u32);
        assert!(
            state
                .score_popups
                .iter()
                .any(|p| p.text == "DOME SHATTERED" && p.points == 60)
        );

        // 5. Expiry after 11.0 s
        deploy_dome_shield(&mut world, 2, Faction::Vanguard, center, false);
        tick_dome_shields(&mut world, 10.5);
        assert_eq!(world.dome_shields.len(), 1);
        tick_dome_shields(&mut world, 0.6);
        assert!(world.dome_shields.is_empty());

        // 6. Full projectile step test: splash bypasses riot shield!
        let p_pos = center + Vec3::new(0.0, 0.0, 0.0);
        let p = world.player_mut();
        p.alive = true;
        p.position = p_pos;
        p.yaw = 0.0;
        p.aiming = true;
        p.spawn_invuln_timer = 0.0;
        p.apply_class(InfantryClass::Aegis);
        let mut gren = make_bolt(
            p_pos + Vec3::new(0.0, 0.3, -1.0),
            Vec3::new(0.0, -5.0, 0.0),
            Faction::Dominion,
            ProjectileKind::Grenade,
            80.0,
            false,
        );
        gren.splash_radius = 8.0;
        gren.ttl = 0.01;
        world.projectiles.push(gren);
        step_projectiles_and_explosions(1.0 / 60.0, &mut world, &mut state);
        assert!(
            world.player().shield < world.player().max_shield,
            "area splash must bypass riot shield and damage trooper shield/HP"
        );
        assert_eq!(world.player().riot_shield_hp, RIOT_SHIELD_HP_AEGIS);
    }

    #[test]
    fn faction_elite_slot_mapping_labels_and_ascii_are_valid() {
        assert_eq!(class_for_slot(Faction::Vanguard, 5), InfantryClass::Aegis);
        assert_eq!(
            class_for_slot(Faction::Dominion, 5),
            InfantryClass::Infiltrator
        );
        assert_eq!(
            class_display_name(Faction::Vanguard, InfantryClass::Jet),
            "JET COMMANDO"
        );
        assert_eq!(
            class_display_name(Faction::Dominion, InfantryClass::Jet),
            "SIEGE JET"
        );
        assert_eq!(
            class_display_name(Faction::Vanguard, InfantryClass::Aegis),
            "AEGIS WARDEN"
        );
        assert_eq!(
            class_display_name(Faction::Dominion, InfantryClass::Infiltrator),
            "SHADOW INFILTRATOR"
        );
        let (vb, vp, vs) = jet_dash_params(Faction::Vanguard);
        let (db, dp, ds) = jet_dash_params(Faction::Dominion);
        assert!(db > vb && dp > vp && ds > vs);
        assert_eq!(InfantryClass::Aegis.slot_index(), 5);
        assert_eq!(InfantryClass::Infiltrator.slot_index(), 5);

        for fac in [Faction::Vanguard, Faction::Dominion] {
            for slot in 0..6 {
                let cls = class_for_slot(fac, slot);
                for txt in [
                    class_display_name(fac, cls),
                    class_short_tag(fac, slot),
                    class_role_label(cls),
                    cls.name(),
                    cls.secondary_name(),
                ] {
                    assert!(
                        !txt.is_empty() && txt.bytes().all(|b| (32..=95).contains(&b)),
                        "non-uppercase-ASCII label '{txt}'"
                    );
                }
            }
        }
    }

    #[test]
    fn riot_and_dome_visuals_emit_zero_shader_instances() {
        let mut t = Trooper::new(
            7,
            false,
            Faction::Vanguard,
            InfantryClass::Aegis,
            Vec3::ZERO,
        );
        let (mut op, mut ad) = (Vec::new(), Vec::new());
        emit_riot_shield_instance(
            &t,
            Vec3::new(0.0, 0.95, 0.0),
            Quat::IDENTITY,
            Quat::IDENTITY,
            1.16,
            false,
            false,
            &mut op,
            &mut ad,
        );
        assert!(!op.is_empty() && !ad.is_empty());

        op.clear();
        ad.clear();
        t.sprinting = true;
        emit_riot_shield_instance(
            &t,
            Vec3::new(0.0, 0.95, 0.0),
            Quat::IDENTITY,
            Quat::IDENTITY,
            1.16,
            false,
            false,
            &mut op,
            &mut ad,
        );
        assert!(op.is_empty() && ad.is_empty());

        let domes = [DomeShield {
            id: 1,
            owner_id: 7,
            faction: Faction::Vanguard,
            position: Vec3::ZERO,
            radius: DOME_SHIELD_RADIUS,
            health: DOME_SHIELD_MAX_HP,
            max_health: DOME_SHIELD_MAX_HP,
            ttl: DOME_SHIELD_TTL,
            max_ttl: DOME_SHIELD_TTL,
            hit_flash: 0.0,
            owner_is_player: true,
        }];
        emit_dome_shield_instances(&domes, 1.0, &mut op, &mut ad);
        assert_eq!(op.len(), 1);
        assert_eq!(ad.len(), 2);
        let bubble_alpha = ad[1].color[3];
        assert!(
            (0.16..=0.24).contains(&bubble_alpha),
            "bubble edge alpha must stay translucent 0.16..0.24, got {bubble_alpha}"
        );
    }
}
