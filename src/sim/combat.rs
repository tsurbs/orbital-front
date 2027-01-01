use crate::math::{Rng, Vec2, Vec3, clamp};
use crate::platform::{HapticCue, PendingHaptics};
use crate::sim::weapons::{
    FLAG_AMBUSH, FLAG_MK3_AERIAL_SURGE, FLAG_MK3_PHANTOM_RESET, FLAG_MK3_RAPID_VENT,
    FLAG_MK3_SPARK_SPLASH, FLAG_SHIELD_BYPASS_HS,
};
use crate::types::{
    AudioCue, DeathAttribution, Faction, InfantryClass, KillFeedEntry, ScorePopup, SoundEvent,
};
use crate::world::{
    EXTERIOR_TURRET_COUNT, EXTERIOR_TURRET_HIT_RADIUS, ExteriorTurretKind, PilotKind, Projectile,
    ProjectileKind, ProjectileSource, World, push_explosion as push_exp,
};

use super::flight::locked_target_pos;
use super::{DAMAGE_INDICATOR_DURATION, DamageSource};

/// Computes a rising hit-confirmation pitch multiplier driven by target remaining vitality.
///
/// Rises smoothly from `0.92x` (full vitality) to `1.55x` (near-death), bumps `+0.12` on
/// non-lethal headshots (clamped `<= 1.72`), and jumps to `1.75x` on kill (`1.85x` on
/// headshot kill).
#[inline(never)]
pub fn hit_confirm_pitch(remaining_frac: f32, killed: bool, headshot: bool) -> f32 {
    if killed {
        return if headshot { 1.85 } else { 1.75 };
    }
    let rem = if remaining_frac.is_finite() {
        clamp(remaining_frac, 0.0, 1.0)
    } else {
        1.0
    };
    let base = 1.55 - 0.63 * rem;
    if headshot {
        (base + 0.12).min(1.72)
    } else {
        base
    }
}

/// Spatializes a world-space sound event using 3D Euclidean quadratic rolloff and stereo panning.
#[inline(never)]
pub fn spatialize_cue(
    event: SoundEvent,
    world_pos: Vec3,
    listener_pos: Vec3,
    listener_right: Vec3,
    ref_dist: f32,
    max_dist: f32,
) -> Option<AudioCue> {
    let delta = world_pos - listener_pos;
    let dist = delta.length();
    if dist >= max_dist {
        return None;
    }
    let t = clamp((dist - ref_dist) / (max_dist - ref_dist).max(1.0), 0.0, 1.0);
    let atten = (1.0 - t) * (1.0 - t);
    if atten <= 0.015 {
        return None;
    }
    let to_src = delta.normalize_or_zero();
    let pan = clamp(to_src.dot(listener_right) * 0.85, -0.85, 0.85);
    Some(AudioCue::spatial(event, atten, pan))
}

const HEAVY_DAMAGE_THRESHOLD: f32 = 24.0;

#[inline]
fn is_heavy_projectile(proj: &Projectile) -> bool {
    proj.splash_radius >= 3.5
        || matches!(
            proj.kind,
            ProjectileKind::TankShell
                | ProjectileKind::Missile
                | ProjectileKind::ProtonTorpedo
                | ProjectileKind::Rocket
                | ProjectileKind::EmpRocket
                | ProjectileKind::Grenade
                | ProjectileKind::Turbolaser
                | ProjectileKind::FighterLaser
                | ProjectileKind::SniperBolt
        )
}

/// Distance threshold (m) for seismic `ExplosionNear` rumble from ground blasts & tank kills.
pub const EXPLOSION_NEAR_RADIUS: f32 = 24.0;

/// Distance threshold (m) for `ExplosionNear` rumble from dogfight starfighter kills while flying.
pub const EXPLOSION_NEAR_FLIGHT_RADIUS: f32 = 40.0;

/// Mutable match-level scoring & feedback passed into combat & conquest updates.
pub struct MatchState<'a> {
    pub vanguard_tickets: &'a mut i32,
    pub dominion_tickets: &'a mut i32,
    pub player_kills: &'a mut u32,
    pub player_captures: &'a mut u32,
    pub player_subsystems_destroyed: &'a mut u32,
    pub player_score: &'a mut u32,
    pub hit_marker: &'a mut f32,
    pub kill_marker: &'a mut f32,
    pub damage_flash: &'a mut f32,
    pub kill_feed: &'a mut Vec<KillFeedEntry>,
    pub damage_sources: &'a mut Vec<DamageSource>,
    pub score_popups: &'a mut Vec<ScorePopup>,
    pub listener_pos: Vec3,
    pub listener_right: Vec3,
    pub sounds: &'a mut Vec<AudioCue>,
    pub pending_haptic: &'a mut PendingHaptics,
    pub death_info: &'a mut DeathAttribution,
}

/// Derives zero-alloc killer attribution (name, weapon/ordnance cause, faction, headshot)
/// from any lethal `Projectile` (PRD 049).
#[inline(never)]
pub fn death_attribution_from_projectile(proj: &Projectile, headshot: bool) -> DeathAttribution {
    let cause_for_kind = |kind: ProjectileKind| -> &'static str {
        match kind {
            ProjectileKind::WeaponShot { weapon_id, .. } => {
                crate::sim::weapons::spec_by_id(weapon_id).name
            }
            ProjectileKind::InfantryBlaster => "BLASTER FIRE",
            ProjectileKind::HeavyBolt => "HEAVY BLASTER",
            ProjectileKind::SniperBolt => "LONGSHOT RIFLE",
            ProjectileKind::ScatterPellet => "ARC SCATTERGUN",
            ProjectileKind::SuppressedBolt => "SUPPRESSED SMG",
            ProjectileKind::Grenade => "THERMAL FRAG",
            ProjectileKind::Rocket => "AV ROCKET",
            ProjectileKind::EmpRocket => "EMP ROCKET",
            ProjectileKind::FighterLaser => "LASER CANNONS",
            ProjectileKind::Missile => "CONCUSSION MISSILE",
            ProjectileKind::ProtonTorpedo => "PROTON TORPEDO",
            ProjectileKind::TankShell => "MAIN CANNON",
            ProjectileKind::Turbolaser => "TURBOLASER TURRET",
        }
    };

    if proj.source == ProjectileSource::SelfPlayer || proj.owner_is_player {
        return DeathAttribution::new(
            "SELF",
            cause_for_kind(proj.kind),
            Faction::Neutral,
            headshot,
            false,
        );
    }

    let fac = proj.faction;
    match proj.source {
        ProjectileSource::CruiserTurretHeavy => DeathAttribution::new(
            crate::world::flagship_name(fac),
            "TURBOLASER TURRET",
            fac,
            false,
            false,
        ),
        ProjectileSource::CruiserTurretPointDef => DeathAttribution::new(
            crate::world::flagship_name(fac),
            "POINT DEFENSE TURRET",
            fac,
            false,
            false,
        ),
        ProjectileSource::CruiserBroadside => DeathAttribution::new(
            crate::world::flagship_name(fac),
            "HEAVY TURBOLASER",
            fac,
            false,
            false,
        ),
        ProjectileSource::CruiserMarine => {
            let cause = if proj.kind == ProjectileKind::HeavyBolt {
                "HEAVY BLASTER"
            } else {
                "BLASTER RIFLE"
            };
            DeathAttribution::from_parts(
                &[crate::world::flagship_name(fac), " MARINE"],
                &[cause],
                fac,
                headshot,
                false,
            )
        }
        ProjectileSource::HoverTank => {
            let cause = match proj.kind {
                ProjectileKind::TankShell => "MAIN CANNON",
                ProjectileKind::Missile => "GUIDED MISSILE",
                _ => "COAXIAL BLASTER",
            };
            DeathAttribution::from_parts(&[fac.name(), " HOVER TANK"], &[cause], fac, false, false)
        }
        ProjectileSource::StarfighterInterceptor => DeathAttribution::from_parts(
            &[fac.name(), " INTERCEPTOR"],
            &[cause_for_kind(proj.kind)],
            fac,
            false,
            false,
        ),
        ProjectileSource::StarfighterStriker => DeathAttribution::from_parts(
            &[fac.name(), " STARFIGHTER"],
            &[cause_for_kind(proj.kind)],
            fac,
            false,
            false,
        ),
        ProjectileSource::StarfighterBomber => DeathAttribution::from_parts(
            &[fac.name(), " BOMBER"],
            &[cause_for_kind(proj.kind)],
            fac,
            false,
            false,
        ),
        ProjectileSource::InfantryTrooper
        | ProjectileSource::InfantryHeavy
        | ProjectileSource::InfantryMarksman
        | ProjectileSource::InfantryEngineer
        | ProjectileSource::InfantryJet
        | ProjectileSource::InfantryInfiltrator
        | ProjectileSource::InfantryAegis => {
            let class = match proj.source {
                ProjectileSource::InfantryTrooper => InfantryClass::Trooper,
                ProjectileSource::InfantryHeavy => InfantryClass::Heavy,
                ProjectileSource::InfantryMarksman => InfantryClass::Marksman,
                ProjectileSource::InfantryEngineer => InfantryClass::Engineer,
                ProjectileSource::InfantryJet => InfantryClass::Jet,
                ProjectileSource::InfantryInfiltrator => InfantryClass::Infiltrator,
                _ => InfantryClass::Aegis,
            };
            let cls_name = crate::sim::shields::class_display_name(fac, class);
            DeathAttribution::from_parts(
                &[fac.name(), " ", cls_name],
                &[cause_for_kind(proj.kind)],
                fac,
                headshot,
                false,
            )
        }
        ProjectileSource::Inferred | ProjectileSource::SelfPlayer => match proj.kind {
            ProjectileKind::Turbolaser => DeathAttribution::new(
                crate::world::flagship_name(fac),
                "TURBOLASER TURRET",
                fac,
                false,
                false,
            ),
            ProjectileKind::TankShell => DeathAttribution::from_parts(
                &[fac.name(), " HOVER TANK"],
                &["MAIN CANNON"],
                fac,
                false,
                false,
            ),
            ProjectileKind::FighterLaser
            | ProjectileKind::Missile
            | ProjectileKind::ProtonTorpedo => DeathAttribution::from_parts(
                &[fac.name(), " STARFIGHTER"],
                &[cause_for_kind(proj.kind)],
                fac,
                false,
                false,
            ),
            ProjectileKind::WeaponShot { weapon_id, .. } => {
                let spec = crate::sim::weapons::spec_by_id(weapon_id);
                let cls_name = crate::sim::shields::class_display_name(fac, spec.class);
                DeathAttribution::from_parts(
                    &[fac.name(), " ", cls_name],
                    &[spec.name],
                    fac,
                    headshot,
                    false,
                )
            }
            _ => {
                let class = match proj.kind {
                    ProjectileKind::SniperBolt => InfantryClass::Marksman,
                    ProjectileKind::HeavyBolt | ProjectileKind::Rocket => InfantryClass::Heavy,
                    ProjectileKind::ScatterPellet => InfantryClass::Engineer,
                    ProjectileKind::SuppressedBolt => InfantryClass::Infiltrator,
                    ProjectileKind::EmpRocket => InfantryClass::Jet,
                    _ => InfantryClass::Trooper,
                };
                let cls_name = crate::sim::shields::class_display_name(fac, class);
                DeathAttribution::from_parts(
                    &[fac.name(), " ", cls_name],
                    &[cause_for_kind(proj.kind)],
                    fac,
                    headshot,
                    false,
                )
            }
        },
    }
}

impl MatchState<'_> {
    #[inline(never)]
    pub fn push_feed(&mut self, text: String, faction: Faction) {
        self.kill_feed.push(KillFeedEntry {
            text,
            faction,
            age_sec: 0.0,
        });
        while self.kill_feed.len() > 4 {
            self.kill_feed.remove(0);
        }
    }

    #[inline(never)]
    pub fn push_feed_parts(&mut self, parts: &[&str], faction: Faction) {
        let len: usize = parts.iter().map(|s| s.len()).sum();
        let mut s = String::with_capacity(len);
        for &p in parts {
            s.push_str(p);
        }
        self.push_feed(s, faction);
    }

    pub fn push_damage_direction(&mut self, from_world_dir: Vec3) {
        let mut xz = Vec2::new(from_world_dir.x, from_world_dir.z);
        if xz.length_squared() < 1e-6 {
            xz = Vec2::new(0.0, -1.0);
        } else {
            xz = xz.normalize_or_zero();
        }
        // Merge hits arriving from nearly the same bearing so rapid fire refreshes smoothly.
        for existing in self.damage_sources.iter_mut() {
            if existing.world_dir_xz.dot(xz) >= 0.93 {
                existing.world_dir_xz = xz;
                existing.remaining_sec = DAMAGE_INDICATOR_DURATION;
                return;
            }
        }
        if self.damage_sources.len() >= 6 {
            self.damage_sources.remove(0);
        }
        self.damage_sources.push(DamageSource {
            world_dir_xz: xz,
            remaining_sec: DAMAGE_INDICATOR_DURATION,
        });
    }

    pub fn push_score(&mut self, text: &'static str, points: i32, faction: Faction) {
        if text == "SUBSYSTEM HIT"
            && self
                .score_popups
                .iter()
                .any(|p| p.text == "SUBSYSTEM HIT" && p.age_sec < 0.65)
        {
            return;
        }
        if points > 0 {
            *self.player_score = self.player_score.saturating_add(points as u32);
        }
        self.score_popups.push(ScorePopup {
            text,
            points,
            age_sec: 0.0,
            faction,
        });
        while self.score_popups.len() > 5 {
            self.score_popups.remove(0);
        }
    }

    pub fn penalize_faction(&mut self, faction: Faction, tickets: i32) {
        match faction {
            Faction::Vanguard => *self.vanguard_tickets = (*self.vanguard_tickets - tickets).max(0),
            Faction::Dominion => *self.dominion_tickets = (*self.dominion_tickets - tickets).max(0),
            Faction::Neutral => {}
        }
    }

    #[inline]
    pub fn push_ui_sound(&mut self, event: SoundEvent) {
        AudioCue::push_ui(self.sounds, event);
    }

    #[inline(never)]
    pub fn push_haptic(&mut self, cue: HapticCue) {
        self.pending_haptic.push(cue);
    }

    #[inline(never)]
    pub fn push_rumble_haptic(&mut self, cue: HapticCue) {
        self.pending_haptic.push_rumble_only(cue);
    }

    #[inline(never)]
    pub fn push_dual_haptic(&mut self, trackpad_cue: HapticCue, rumble_cue: HapticCue) {
        self.pending_haptic.push_dual(trackpad_cue, rumble_cue);
    }

    #[inline(never)]
    pub fn push_dual_override_haptic(&mut self, trackpad_cue: HapticCue, rumble_cue: HapticCue) {
        self.pending_haptic
            .push_dual_override(trackpad_cue, rumble_cue);
    }

    #[inline]
    fn push_explosion_near_at(
        &mut self,
        player_alive: bool,
        player_pos: Vec3,
        blast_pos: Vec3,
        radius: f32,
    ) {
        if player_alive && blast_pos.distance_squared(player_pos) < radius * radius {
            self.push_rumble_haptic(HapticCue::ExplosionNear);
        }
    }

    #[inline]
    pub fn push_spatial_sound(
        &mut self,
        event: SoundEvent,
        world_pos: Vec3,
        ref_dist: f32,
        max_dist: f32,
    ) {
        self.push_spatial_sound_pitched(event, world_pos, ref_dist, max_dist, 1.0);
    }

    #[inline(never)]
    pub fn push_spatial_sound_pitched(
        &mut self,
        event: SoundEvent,
        world_pos: Vec3,
        ref_dist: f32,
        max_dist: f32,
        pitch_mul: f32,
    ) {
        if let Some(mut cue) = spatialize_cue(
            event,
            world_pos,
            self.listener_pos,
            self.listener_right,
            ref_dist,
            max_dist,
        ) {
            cue.pitch_mul = pitch_mul;
            self.sounds.push(cue);
        }
    }

    #[inline]
    fn push_splash_explosion(&mut self, world_pos: Vec3, owner_is_player: bool) {
        let (ref_d, max_d) = if owner_is_player {
            (45.0, 320.0)
        } else {
            (24.0, 190.0)
        };
        self.push_spatial_sound(SoundEvent::Explosion, world_pos, ref_d, max_d);
    }

    #[inline(never)]
    pub(crate) fn on_player_hit(
        &mut self,
        shield_hit: bool,
        marker: f32,
        cur_vitality: f32,
        max_vitality: f32,
        killed: bool,
        headshot: bool,
    ) {
        *self.hit_marker = (*self.hit_marker).max(marker);
        let rem = if max_vitality > 0.0 {
            cur_vitality / max_vitality
        } else {
            0.0
        };
        let pitch = hit_confirm_pitch(rem, killed, headshot);
        let event = if shield_hit && !killed {
            SoundEvent::ShieldHit
        } else {
            SoundEvent::HitConfirm
        };
        AudioCue::push_ui_pitched(self.sounds, event, pitch);
        if headshot {
            self.push_dual_haptic(HapticCue::HitConfirm, HapticCue::HeadshotConfirm);
        } else {
            self.push_haptic(HapticCue::HitConfirm);
        }
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn on_player_damaged(
        &mut self,
        flash: f32,
        from_dir: Vec3,
        shield_hit: bool,
        prev_shield: f32,
        cur_shield: f32,
        dmg: f32,
        proj: &Projectile,
    ) {
        *self.damage_flash = flash;
        self.push_damage_direction(from_dir);
        if shield_hit {
            self.push_ui_sound(SoundEvent::ShieldHit);
        }
        if prev_shield > 0.0 && cur_shield <= 0.0 {
            self.push_haptic(HapticCue::ShieldBreak);
        } else if dmg >= HEAVY_DAMAGE_THRESHOLD || is_heavy_projectile(proj) {
            self.push_haptic(HapticCue::HeavyDamage);
        } else if dmg > 0.0 {
            self.push_rumble_haptic(HapticCue::LightDamage);
        }
    }

    #[inline(never)]
    fn on_player_kill(&mut self, marker: f32, score_lbl: &'static str, pts: i32, faction: Faction) {
        *self.player_kills += 1;
        *self.kill_marker = marker;
        self.push_score(score_lbl, pts, faction);
        self.push_haptic(HapticCue::KillConfirm);
    }
}

/// Integrates all active projectiles, resolves hits, splash damage, explosions, and subsystem kills.
#[inline(never)]
pub fn step_projectiles_and_explosions(dt: f32, world: &mut World, state: &mut MatchState<'_>) {
    const ORANGE: [f32; 4] = [1.0, 0.52, 0.14, 1.0];
    // Advance and expire explosions
    for exp in &mut world.explosions {
        exp.age += dt;
    }
    world.explosions.retain(|e| e.age < e.duration);

    let mut survivors = Vec::with_capacity(world.projectiles.len());
    let projectiles = core::mem::take(&mut world.projectiles);
    let player_is_infiltrator = world.player().class == crate::types::InfantryClass::Infiltrator;

    for mut proj in projectiles {
        proj.ttl -= dt;
        if proj.ttl <= 0.0 {
            if proj.splash_radius > 0.0
                && (matches!(
                    proj.kind,
                    ProjectileKind::Grenade
                        | ProjectileKind::Missile
                        | ProjectileKind::ProtonTorpedo
                ) || proj.is_arc_mortar())
            {
                detonate_splash(
                    world,
                    &proj,
                    proj.position,
                    1.0,
                    proj.splash_radius * 1.15,
                    0.75,
                    true,
                    state,
                );
            }
            continue;
        }

        // Ballistic gravity for thermal grenades & Heavy Plasma Mortar shells
        let grav = proj.gravity();
        if grav > 0.0 {
            proj.velocity.y -= grav * dt;
        }

        // Calibrated angularly-clamped homing guidance for locked missiles, torpedoes & rockets (PRD 032 / PRD 040)
        if proj.homing_target.is_some()
            && matches!(
                proj.kind,
                ProjectileKind::Missile
                    | ProjectileKind::ProtonTorpedo
                    | ProjectileKind::Rocket
                    | ProjectileKind::EmpRocket
            )
        {
            steer_homing_projectile(&mut proj, dt, world);
        }

        let prev_pos = proj.position;
        let next_pos = prev_pos + proj.velocity * dt;
        proj.position = next_pos;

        // Precompute nearest solid architectural/fortification OR cruiser interior wall hit along
        // [prev_pos, next_pos] so fast bolts never tunnel through thin walls or cruiser bulkheads.
        let mut solid_hit = if prev_pos.y < 300.0 || next_pos.y < 300.0 {
            world.raycast_solid_hit(prev_pos, next_pos)
        } else {
            None
        };
        if solid_hit.is_none() && (prev_pos.y > 2800.0 || next_pos.y > 2800.0) {
            let delta = next_pos - prev_pos;
            let dist = delta.length();
            if dist > 1e-5 {
                let dir = delta / dist;
                for ship in &world.capital_ships {
                    if (ship.is_in_interior(prev_pos) || ship.is_in_interior(next_pos))
                        && let Some((t, n)) = crate::physics::raycast_cruiser_interior(
                            ship, prev_pos, dir, dist, 0.0, false,
                        )
                    {
                        solid_hit = Some((prev_pos + dir * t, n));
                        break;
                    }
                }
            }
        }
        let seg_end = solid_hit.map_or(next_pos, |(hp, _)| hp);

        // 1. Check terrain impact (only if terrain is hit before an overhead roof or wall)
        if next_pos.y < 1400.0 {
            let ground_y = world.map.terrain_height(next_pos.x, next_pos.z);
            if next_pos.y <= ground_y {
                let hit_pos = Vec3::new(next_pos.x, ground_y + 0.35, next_pos.z);
                let solid_earlier = solid_hit.is_some_and(|(hp, _)| {
                    hp.distance_squared(prev_pos) + 1e-3 < hit_pos.distance_squared(prev_pos)
                });
                if !solid_earlier {
                    if try_bounce_weapon_shot(&mut proj, hit_pos, Vec3::Y, &mut world.explosions) {
                        survivors.push(proj);
                        continue;
                    }
                    if proj.splash_radius > 0.0 {
                        let scale = if (proj.weapon_flags() & FLAG_MK3_SPARK_SPLASH) != 0 {
                            0.45
                        } else {
                            1.0
                        };
                        detonate_splash(
                            world,
                            &proj,
                            hit_pos,
                            scale,
                            proj.splash_radius.max(3.0),
                            0.65,
                            proj.owner_is_player || proj.splash_radius >= 4.5,
                            state,
                        );
                    } else {
                        push_exp(&mut world.explosions, &hit_pos, 1.1, &proj.color, 0.22);
                    }
                    continue;
                }
            }
        }

        // Visual-only remote multiplayer projectiles (`damage <= 0.0`) skip local entity damage
        // (server HitConfirm is authoritative!) and only collide with terrain & solid walls.
        if proj.damage <= 0.0 {
            if let Some((hit_point, _)) = solid_hit {
                push_exp(&mut world.explosions, &hit_point, 1.0, &proj.color, 0.18);
                continue;
            }
            survivors.push(proj);
            continue;
        }

        // 2. Check Capital Cruiser Subsystems (Internal Cores & External Hardpoints), Exterior Turrets + Hull/Shields
        if next_pos.y > 2800.0 || prev_pos.y > 2800.0 {
            let mut hit_sub: Option<(usize, usize, Vec3, bool)> = None;
            let mut hit_turret: Option<(usize, usize, Vec3)> = None;
            let mut hit_cruiser = false;
            for (ci, ship) in world.capital_ships.iter_mut().enumerate() {
                let inside_ship = ship.is_in_interior(prev_pos) || ship.is_in_interior(next_pos);
                if ship.faction == proj.faction {
                    continue;
                }

                if inside_ship {
                    // Inside enemy cruiser: check walkable Internal Subsystem Cores directly!
                    // Completely bypasses the external shield dome (classic Battlefront II boarding).
                    for (si, sub) in ship.subsystems.iter().enumerate() {
                        if sub.destroyed {
                            continue;
                        }
                        let core_pos = ship.internal_subsystem_world_pos_idx(si);
                        let core_r =
                            crate::world::CapitalShip::internal_subsystem_hit_radius(sub.kind);
                        if segment_sphere_hit(prev_pos, seg_end, core_pos, core_r) {
                            hit_sub = Some((ci, si, core_pos, true));
                            break;
                        }
                    }
                    if hit_sub.is_some() {
                        hit_cruiser = true;
                        break;
                    }
                    // Never let the exterior shield ellipsoid swallow infantry fire inside the ship!
                    continue;
                }

                // Exterior orbital attack: check protruding hull-mounted exterior auto-turrets first!
                for ti in 0..EXTERIOR_TURRET_COUNT {
                    if ship.turrets[ti].destroyed {
                        continue;
                    }
                    let t_pos = ship.turret_world_pos(ti) + ship.turret_world_normal(ti) * 1.6;
                    if segment_sphere_hit(prev_pos, next_pos, t_pos, EXTERIOR_TURRET_HIT_RADIUS) {
                        hit_turret = Some((ci, ti, t_pos));
                        break;
                    }
                }
                if hit_turret.is_some() {
                    hit_cruiser = true;
                    break;
                }

                // Check external destructible subsystems
                for (si, sub) in ship.subsystems.iter().enumerate() {
                    if sub.destroyed {
                        continue;
                    }
                    let sub_pos = ship.subsystem_world_pos(si);
                    if segment_sphere_hit(prev_pos, next_pos, sub_pos, sub.radius + 4.5) {
                        hit_sub = Some((ci, si, sub_pos, false));
                        break;
                    }
                }
                if hit_sub.is_some() {
                    hit_cruiser = true;
                    break;
                }

                // Exterior Capital Ship shield bubble / main hull
                let local = ship.world_to_local(next_pos);
                let in_shield = ship.shield > 0.0
                    && (local.x / 115.0).powi(2)
                        + (local.y / 70.0).powi(2)
                        + (local.z / 235.0).powi(2)
                        <= 1.0;
                let in_hull = local.x.abs() < 86.0 && local.y.abs() < 46.0 && local.z.abs() < 212.0;

                if in_shield {
                    if proj.owner_is_player {
                        ship.player_contributed = true;
                    }
                    ship.shield = (ship.shield - proj.damage * proj.shield_multiplier()).max(0.0);
                    ship.shield_regen_delay =
                        ship.shield_regen_delay.max(4.0 + proj.emp_stall_sec());
                    ship.shield_flash = 0.28;
                    let fc = ship.faction.color();
                    push_exp(&mut world.explosions, &next_pos, 10.0, &fc, 0.42);
                    if proj.owner_is_player {
                        state.on_player_hit(
                            true,
                            0.25,
                            ship.shield,
                            ship.max_shield,
                            ship.shield <= 0.0,
                            false,
                        );
                    }
                    hit_cruiser = true;
                    break;
                } else if in_hull {
                    if proj.owner_is_player {
                        ship.player_contributed = true;
                    }
                    let was_alive = ship.hull > 0.0;
                    ship.hull = (ship.hull - proj.damage * 0.5).max(0.0);
                    push_exp(&mut world.explosions, &next_pos, 12.0, &ORANGE, 0.55);
                    if proj.owner_is_player {
                        state.on_player_hit(
                            false,
                            0.25,
                            ship.hull,
                            ship.max_hull,
                            was_alive && ship.hull <= 0.0,
                            false,
                        );
                    }
                    hit_cruiser = true;
                    break;
                }
            }
            if let Some((ci, ti, impact_pos)) = hit_turret {
                let turret_dmg = proj.effective_damage(impact_pos) * proj.subsystem_multiplier();
                damage_cruiser_turret(
                    world,
                    ci,
                    ti,
                    turret_dmg,
                    proj.owner_is_player,
                    impact_pos,
                    state,
                );
                if proj.splash_radius > 0.0 {
                    detonate_splash(
                        world,
                        &proj,
                        impact_pos,
                        0.55,
                        proj.splash_radius,
                        0.50,
                        true,
                        state,
                    );
                }
            } else if let Some((ci, si, impact_pos, is_internal)) = hit_sub {
                let mut sub_mul = proj.subsystem_multiplier();
                if proj.owner_is_player && player_is_infiltrator && !proj.is_suppressed() {
                    sub_mul *= 1.35;
                }
                let sub_dmg = proj.effective_damage(impact_pos) * sub_mul;
                damage_cruiser_subsystem_at(
                    world,
                    ci,
                    si,
                    sub_dmg,
                    proj.owner_is_player,
                    impact_pos,
                    is_internal,
                    state,
                );
                if is_internal && proj.splash_radius > 0.0 {
                    detonate_splash(
                        world,
                        &proj,
                        next_pos,
                        0.65,
                        proj.splash_radius,
                        0.50,
                        true,
                        state,
                    );
                }
            }
            if hit_cruiser {
                continue;
            }
        }

        // 2b. Check Deployable Team Dome Shields (enemy projectiles entering from outside!)
        if crate::sim::shields::try_intercept_dome_shield(
            &mut world.dome_shields,
            &mut world.explosions,
            prev_pos,
            seg_end,
            &proj,
            state,
        ) {
            continue;
        }

        // 3. Check Starfighters
        let (player_alive, player_pos, player_in_ship) = {
            let p = world.player();
            (p.alive, p.position, p.in_ship_id.is_some())
        };
        let mut hit_entity = false;
        let hit_r_ship = if proj.kind == ProjectileKind::Turbolaser {
            12.0
        } else {
            8.5
        };
        for ship in &mut world.starfighters {
            if !ship.alive
                || ship.faction == proj.faction
                || (proj.owner_is_player && ship.pilot == PilotKind::Player)
            {
                continue;
            }
            if segment_sphere_hit(prev_pos, next_pos, ship.position, hit_r_ship) {
                let is_player_ship = ship.pilot == PilotKind::Player;
                let victim_fac = ship.faction;
                let ship_pos = ship.position;
                let ship_dmg = proj.effective_damage(next_pos) * proj.armor_multiplier_ship();
                let prev_shield = ship.shield;
                let (shield_hit, killed) = ship.take_damage(ship_dmg);

                if is_player_ship {
                    state.on_player_damaged(
                        0.42,
                        -proj.velocity,
                        shield_hit,
                        prev_shield,
                        ship.shield,
                        ship_dmg,
                        &proj,
                    );
                }
                if proj.owner_is_player {
                    state.on_player_hit(
                        shield_hit,
                        0.25,
                        ship.health + ship.shield,
                        ship.max_health + ship.max_shield,
                        killed,
                        false,
                    );
                }

                if killed {
                    if is_player_ship {
                        *state.death_info = death_attribution_from_projectile(&proj, false);
                    }
                    push_exp(&mut world.explosions, &ship_pos, 18.0, &ORANGE, 0.95);
                    state.push_spatial_sound(SoundEvent::Explosion, ship_pos, 65.0, 480.0);
                    state.penalize_faction(victim_fac, 2);
                    if proj.owner_is_player {
                        state.on_player_kill(0.45, "STARFIGHTER DOWN", 150, proj.faction);
                        state.push_feed_parts(
                            &["PLAYER DOWNED ", victim_fac.name(), " STARFIGHTER"],
                            proj.faction,
                        );
                    } else {
                        state.push_feed_parts(
                            &[
                                proj.faction.name(),
                                " FIGHTER DESTROYED ",
                                victim_fac.name(),
                                " SHIP",
                            ],
                            proj.faction,
                        );
                    }
                    let near_r = if player_in_ship {
                        EXPLOSION_NEAR_FLIGHT_RADIUS
                    } else {
                        EXPLOSION_NEAR_RADIUS
                    };
                    state.push_explosion_near_at(player_alive, player_pos, ship_pos, near_r);
                } else {
                    push_exp(&mut world.explosions, &next_pos, 3.2, &proj.color, 0.26);
                }
                hit_entity = true;
                break;
            }
        }
        if hit_entity {
            continue;
        }

        // 4. Check Hover Tanks
        for tank in &mut world.hover_tanks {
            if !tank.alive
                || tank.faction == proj.faction
                || (proj.owner_is_player && tank.pilot == PilotKind::Player)
            {
                continue;
            }
            let center = tank.position + Vec3::new(0.0, 1.4, 0.0);
            if segment_sphere_hit(prev_pos, seg_end, center, 5.2) {
                let is_player_tank = tank.pilot == PilotKind::Player;
                let victim_fac = tank.faction;
                let mut tank_mul = proj.armor_multiplier_tank();
                if proj.owner_is_player && player_is_infiltrator && !proj.is_suppressed() {
                    tank_mul *= 1.35;
                }
                let tank_dmg = proj.effective_damage(center) * tank_mul;
                let prev_shield = tank.shield;
                let (shield_hit, killed) = tank.take_damage(tank_dmg);
                if proj.emp_stall_sec() > 0.0 {
                    tank.shield_regen_delay =
                        tank.shield_regen_delay.max(4.0 + proj.emp_stall_sec());
                }
                if is_player_tank {
                    state.on_player_damaged(
                        0.42,
                        -proj.velocity,
                        shield_hit,
                        prev_shield,
                        tank.shield,
                        tank_dmg,
                        &proj,
                    );
                }
                if proj.owner_is_player {
                    state.on_player_hit(
                        shield_hit,
                        0.25,
                        tank.health + tank.shield,
                        tank.max_health + tank.max_shield,
                        killed,
                        false,
                    );
                }
                if killed {
                    if is_player_tank {
                        *state.death_info = death_attribution_from_projectile(&proj, false);
                    }
                    on_tank_destroyed(
                        &mut world.explosions,
                        center,
                        victim_fac,
                        proj.faction,
                        proj.owner_is_player,
                        is_player_tank,
                        state,
                    );
                    state.push_explosion_near_at(
                        player_alive,
                        player_pos,
                        center,
                        EXPLOSION_NEAR_RADIUS,
                    );
                } else {
                    push_exp(&mut world.explosions, &next_pos, 2.8, &proj.color, 0.25);
                }
                hit_entity = true;
                break;
            }
        }
        if hit_entity {
            continue;
        }

        // 5. Check Infantry Troopers (with multi-target corridor piercing for charged Rail Beams!)
        if next_pos.y < 1400.0 || next_pos.y > 3100.0 {
            let mut splash_center: Option<Vec3> = None;
            let hit_r = if proj.splash_radius > 0.0 && !proj.can_headshot() {
                1.6
            } else {
                1.15
            };
            let (mut pierce_left, mut last_hit_id) = match proj.kind {
                ProjectileKind::WeaponShot {
                    pierce_left,
                    last_hit_id,
                    ..
                } => (pierce_left, last_hit_id),
                _ => (0, u8::MAX),
            };
            let mut hits: [(usize, f32, bool); 4] = [(0, 0.0, false); 4];
            let mut hit_n = 0usize;
            for (ti, t) in world.troopers.iter().enumerate() {
                if !t.alive || t.in_vehicle() || t.faction == proj.faction {
                    continue;
                }
                if last_hit_id != u8::MAX && (t.id as u8) == last_hit_id {
                    continue;
                }
                let head = t.position + Vec3::new(0.0, 1.62, 0.0);
                let chest = t.position + Vec3::new(0.0, 1.05, 0.0);
                let headshot =
                    proj.can_headshot() && segment_sphere_hit(prev_pos, seg_end, head, 0.36);
                if headshot || segment_sphere_hit(prev_pos, seg_end, chest, hit_r) {
                    let d2 = prev_pos.distance_squared(if headshot { head } else { chest });
                    if hit_n < hits.len() {
                        hits[hit_n] = (ti, d2, headshot);
                        hit_n += 1;
                    }
                    if pierce_left == 0 {
                        break;
                    }
                }
            }
            if hit_n > 1 {
                hits[..hit_n].sort_by(|a, b| a.1.total_cmp(&b.1));
            }
            let flags = proj.weapon_flags();
            let emp_stall = proj.emp_stall_sec();
            let shield_mul = proj.shield_multiplier();
            let mut player_got_kill = false;
            let max_hits = if pierce_left > 0 {
                (pierce_left as usize).min(hit_n)
            } else {
                hit_n.min(1)
            };
            for &(ti, _, headshot) in &hits[..max_hits] {
                let t = &mut world.troopers[ti];
                let head = t.position + Vec3::new(0.0, 1.62, 0.0);
                let chest = t.position + Vec3::new(0.0, 1.05, 0.0);
                let hit_pt = if headshot { head } else { chest };
                let mut dmg = proj.effective_damage(hit_pt);
                if headshot {
                    let f_hs_bonus = if matches!(proj.kind, ProjectileKind::WeaponShot { .. }) {
                        crate::world::factions::FactionProfile::for_faction(proj.faction)
                            .headshot_bonus
                    } else {
                        0.0
                    };
                    dmg *= proj.headshot_multiplier() + f_hs_bonus;
                }
                let is_player_victim = t.is_player;
                let was_protected = t.spawn_invuln_timer > 0.0;
                // Directional Forearm Riot Shield (PRD 039): blocks frontal cone direct hits
                // (`+-58 deg` hip / `+-72 deg` ADS), bypassed by flanks, splash, & Charged Rail!
                if !was_protected
                    && let Some(broke) =
                        crate::sim::shields::try_block_with_riot_shield(t, &proj, dmg)
                {
                    let aim_xz = Vec3::new(t.aim_dir().x, 0.0, t.aim_dir().z).normalize_or_zero();
                    let spark_pos = t.position + aim_xz * 0.68 + Vec3::new(0.0, 1.15, 0.0);
                    let spark_col = if broke {
                        [1.0, 0.42, 0.16, 1.0]
                    } else if t.faction == Faction::Dominion {
                        [1.0, 0.54, 0.20, 1.0]
                    } else {
                        [0.58, 0.96, 1.0, 1.0]
                    };
                    push_exp(
                        &mut world.explosions,
                        &spark_pos,
                        if broke { 2.4 } else { 1.35 },
                        &spark_col,
                        if broke { 0.30 } else { 0.18 },
                    );
                    let pitch = if broke {
                        1.52
                    } else {
                        0.96 + 0.32 * (t.riot_shield_hp / t.riot_shield_max_hp.max(1.0))
                    };
                    state.push_spatial_sound_pitched(
                        SoundEvent::ShieldHit,
                        spark_pos,
                        18.0,
                        120.0,
                        pitch,
                    );
                    if is_player_victim {
                        state.push_damage_direction(-proj.velocity);
                        if broke {
                            state.push_haptic(HapticCue::ShieldBreak);
                        } else {
                            state.push_rumble_haptic(HapticCue::LightDamage);
                        }
                    }
                    if proj.owner_is_player {
                        state.on_player_hit(
                            true,
                            0.18,
                            t.riot_shield_hp,
                            t.riot_shield_max_hp,
                            false,
                            false,
                        );
                    }
                    hit_entity = true;
                    continue;
                }
                let bypass_shield = headshot
                    && (flags & (FLAG_AMBUSH | FLAG_SHIELD_BYPASS_HS))
                        == (FLAG_AMBUSH | FLAG_SHIELD_BYPASS_HS);
                let victim_fac = t.faction;
                let victim_class = t.class.name();
                let prev_shield = t.shield;
                let (shield_hit, killed) =
                    t.take_damage_with_effects(dmg, shield_mul, bypass_shield, emp_stall);
                last_hit_id = t.id as u8;

                if !was_protected {
                    if is_player_victim {
                        state.on_player_damaged(
                            if headshot { 0.48 } else { 0.36 },
                            -proj.velocity,
                            shield_hit,
                            prev_shield,
                            t.shield,
                            dmg,
                            &proj,
                        );
                    }
                    if proj.owner_is_player {
                        state.on_player_hit(
                            shield_hit,
                            if headshot { 0.36 } else { 0.22 },
                            t.health + t.shield,
                            t.max_health + t.max_shield,
                            killed,
                            headshot,
                        );
                    }
                }

                if killed {
                    if is_player_victim {
                        *state.death_info = death_attribution_from_projectile(&proj, headshot);
                    }
                    push_exp(
                        &mut world.explosions,
                        &hit_pt,
                        if headshot { 3.0 } else { 2.4 },
                        &ORANGE,
                        0.35,
                    );
                    if proj.owner_is_player {
                        player_got_kill = true;
                        let (km, lbl, pts, verb) = if headshot {
                            (0.58, "HEADSHOT", 125, "PLAYER HEADSHOT ")
                        } else {
                            (0.4, "ELIMINATION", 100, "PLAYER ELIMINATED ")
                        };
                        state.on_player_kill(km, lbl, pts, proj.faction);
                        state.push_feed_parts(
                            &[verb, victim_fac.name(), " ", victim_class],
                            proj.faction,
                        );
                    }
                } else {
                    push_exp(
                        &mut world.explosions,
                        &hit_pt,
                        if headshot { 1.4 } else { 0.9 },
                        &proj.color,
                        0.16,
                    );
                }

                if proj.splash_radius > 0.0 {
                    splash_center = Some(chest);
                }
                if pierce_left > 0 {
                    pierce_left -= 1;
                } else {
                    hit_entity = true;
                }
            }
            if player_got_kill {
                apply_player_kill_perks(world, flags);
            }
            if let ProjectileKind::WeaponShot {
                pierce_left: ref mut pl,
                last_hit_id: ref mut lid,
                ..
            } = proj.kind
            {
                *pl = pierce_left;
                *lid = last_hit_id;
            }
            if max_hits > 0 && pierce_left == 0 {
                hit_entity = true;
            }
            if let Some(chest) = splash_center {
                let scale = if (flags & FLAG_MK3_SPARK_SPLASH) != 0 {
                    0.45
                } else {
                    0.65
                };
                detonate_splash(
                    world,
                    &proj,
                    chest,
                    scale,
                    proj.splash_radius,
                    if (flags & FLAG_MK3_SPARK_SPLASH) != 0 {
                        0.28
                    } else {
                        0.55
                    },
                    (flags & FLAG_MK3_SPARK_SPLASH) == 0,
                    state,
                );
            }
            if hit_entity {
                continue;
            }
        }

        // 6. Swept Fortification & Indoor Architecture Wall/Roof Hits (plus Grenade/Mortar/MK III Flechette bounce!)
        if let Some((hit_point, hit_normal)) = solid_hit {
            if proj.kind == ProjectileKind::Grenade && hit_normal.y.abs() < 0.65 && proj.ttl > 0.15
            {
                proj.velocity = proj.velocity.reflect(hit_normal) * 0.46;
                proj.position = hit_point + hit_normal * 0.16;
                survivors.push(proj);
                continue;
            }
            if try_bounce_weapon_shot(&mut proj, hit_point, hit_normal, &mut world.explosions) {
                survivors.push(proj);
                continue;
            }
            if proj.splash_radius > 0.0 {
                let blast_pt = hit_point + hit_normal * 0.12;
                let scale = if (proj.weapon_flags() & FLAG_MK3_SPARK_SPLASH) != 0 {
                    0.45
                } else {
                    1.0
                };
                detonate_splash(
                    world,
                    &proj,
                    blast_pt,
                    scale,
                    proj.splash_radius,
                    if (proj.weapon_flags() & FLAG_MK3_SPARK_SPLASH) != 0 {
                        0.28
                    } else {
                        0.55
                    },
                    (proj.weapon_flags() & FLAG_MK3_SPARK_SPLASH) == 0
                        && (proj.owner_is_player || proj.splash_radius >= 4.5),
                    state,
                );
            } else {
                push_exp(&mut world.explosions, &hit_point, 1.0, &proj.color, 0.18);
            }
            continue;
        }

        survivors.push(proj);
    }

    world.projectiles = survivors;
}

/// Applies signature `MK III` on-kill mechanical perks to the player trooper.
#[inline(never)]
fn apply_player_kill_perks(world: &mut World, flags: u8) {
    if flags == 0 {
        return;
    }
    let p = world.player_mut();
    if (flags & FLAG_MK3_RAPID_VENT) != 0 {
        p.weapon_heat = (p.weapon_heat - 0.35).max(0.0);
        if p.weapon_heat <= 0.12 {
            p.overheated = false;
        }
    }
    if (flags & FLAG_MK3_AERIAL_SURGE) != 0 {
        p.jet_fuel = (p.jet_fuel + 0.35).min(1.0);
    }
    if (flags & FLAG_MK3_PHANTOM_RESET) != 0 && (flags & FLAG_AMBUSH) != 0 {
        p.secondary_cooldown *= 0.5;
    }
}

/// Handles single wall/floor bounce for Plasma Mortar shells and `MK III` Scattergun Ricochet Flechettes.
#[inline(never)]
fn try_bounce_weapon_shot(
    proj: &mut crate::world::Projectile,
    hit_point: Vec3,
    hit_normal: Vec3,
    explosions: &mut Vec<crate::world::Explosion>,
) -> bool {
    if proj.ttl <= 0.12 {
        return false;
    }
    let is_mortar = proj.is_arc_mortar();
    let ProjectileKind::WeaponShot {
        bounces_left: ref mut b,
        ..
    } = proj.kind
    else {
        return false;
    };
    if *b == 0 {
        return false;
    }
    *b -= 1;
    let restitution = if is_mortar { 0.58 } else { 0.85 };
    proj.velocity = proj.velocity.reflect(hit_normal) * restitution;
    proj.position = hit_point + hit_normal * 0.18;
    if !is_mortar {
        proj.damage *= 0.85;
    }
    push_exp(explosions, &hit_point, 0.9, &proj.color, 0.14);
    true
}

/// Calibrated angularly-clamped homing guidance (exact unit-sphere slerp) with seeker FOV
/// break and ground cover/hill LOS break so missiles track realistically and remain dodgeable.
#[inline(never)]
fn steer_homing_projectile(proj: &mut crate::world::Projectile, dt: f32, world: &World) {
    let max_turn_rate = match proj.kind {
        ProjectileKind::Missile => 1.45, // ~83 deg/s: realistic curve, dodgeable by barrel roll
        ProjectileKind::ProtonTorpedo => crate::sim::vehicle_specs::PROTON_TORPEDO_HOMING_TURN_RATE, // ~54 deg/s: heavier anti-capital/anti-tank homing
        ProjectileKind::Rocket => 1.25, // ~72 deg/s: Heavy AV Rocket calibrated tracking
        ProjectileKind::EmpRocket => 1.65, // ~95 deg/s: Jet EMP Micro-Rocket agile tracking
        _ => return,
    };
    let Some(t_pos) = locked_target_pos(world, proj.homing_target) else {
        proj.homing_target = None;
        return;
    };
    let to_target = t_pos - proj.position;
    let dist = to_target.length();
    if dist < 1e-3 {
        return;
    }
    let desired_dir = to_target / dist;
    let speed = proj.velocity.length().max(120.0);
    let cur_dir = proj.velocity / speed;
    let cos_ang = clamp(cur_dir.dot(desired_dir), -1.0, 1.0);
    // Seeker gimbal break (~78 deg FOV): hard break / barrel roll shakes lock!
    if cos_ang < 0.20 {
        proj.homing_target = None;
        return;
    }
    // Terrain / building cover break for ground & low-altitude engagements
    if proj.position.y < 1400.0
        && t_pos.y < 1400.0
        && dist > 8.0
        && !world.has_line_of_sight(proj.position, t_pos)
    {
        proj.homing_target = None;
        return;
    }
    let angle = cos_ang.acos();
    let max_step = max_turn_rate * dt;
    let new_dir = if angle <= max_step || angle < 1e-4 {
        desired_dir
    } else {
        let frac = max_step / angle;
        let sin_a = angle.sin().max(1e-5);
        let w0 = ((1.0 - frac) * angle).sin() / sin_a;
        let w1 = (frac * angle).sin() / sin_a;
        (cur_dir * w0 + desired_dir * w1).normalize_or_zero()
    };
    proj.velocity = new_dir * speed;
}

#[inline(never)]
fn on_tank_destroyed(
    explosions: &mut Vec<crate::world::Explosion>,
    pos: Vec3,
    victim_fac: Faction,
    attacker_fac: Faction,
    by_player: bool,
    is_player_tank: bool,
    state: &mut MatchState<'_>,
) {
    const ORANGE: [f32; 4] = [1.0, 0.52, 0.14, 1.0];
    push_exp(explosions, &pos, 14.0, &ORANGE, 0.9);
    state.push_spatial_sound(SoundEvent::Explosion, pos, 50.0, 320.0);
    state.penalize_faction(victim_fac, 3);
    if by_player {
        state.on_player_kill(0.45, "ARMOR DESTROYED", 175, attacker_fac);
        state.push_feed_parts(
            &["PLAYER DESTROYED ", victim_fac.name(), " HOVER TANK"],
            attacker_fac,
        );
    } else if is_player_tank {
        state.push_feed_parts(
            &[attacker_fac.name(), " DESTROYED PLAYER HOVER TANK"],
            attacker_fac,
        );
    }
}

#[inline(never)]
pub fn damage_cruiser_subsystem(
    world: &mut World,
    cruiser_idx: usize,
    sub_idx: usize,
    damage: f32,
    by_player: bool,
    state: &mut MatchState<'_>,
) {
    let Some(sub_pos) = world
        .capital_ships
        .get(cruiser_idx)
        .map(|s| s.subsystem_world_pos(sub_idx))
    else {
        return;
    };
    damage_cruiser_subsystem_at(
        world,
        cruiser_idx,
        sub_idx,
        damage,
        by_player,
        sub_pos,
        false,
        state,
    );
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn damage_cruiser_subsystem_at(
    world: &mut World,
    cruiser_idx: usize,
    sub_idx: usize,
    damage: f32,
    by_player: bool,
    impact_pos: Vec3,
    is_internal: bool,
    state: &mut MatchState<'_>,
) {
    const SUB_ORANGE: [f32; 4] = [1.0, 0.56, 0.14, 1.0];
    let Some(ship) = world.capital_ships.get_mut(cruiser_idx) else {
        return;
    };
    let ext_pos = ship.subsystem_world_pos(sub_idx);
    let ship_name = ship.name;
    let ship_faction = ship.faction;

    let Some(sub) = ship.subsystems.get_mut(sub_idx) else {
        return;
    };
    if sub.destroyed {
        return;
    }
    if by_player {
        ship.player_contributed = true;
    }
    let sub_label = sub.kind.label();
    sub.health = (sub.health - damage).max(0.0);
    sub.hit_flash = 0.28;
    let sub_hp = sub.health;
    let sub_max = sub.max_health;
    let just_destroyed = sub_hp <= 0.0;
    if just_destroyed {
        sub.destroyed = true;
    }

    ship.hull = (ship.hull - damage * 0.65).max(0.0);
    if just_destroyed {
        ship.hull = (ship.hull - 320.0).max(0.0);
        if sub_idx == 0 {
            // Shield generator destroyed -> drop cruiser shields completely!
            ship.shield = 0.0;
        }
        if ship.all_subsystems_destroyed() {
            ship.hull = 0.0;
        }
    }

    if by_player {
        state.on_player_hit(false, 0.28, sub_hp, sub_max, just_destroyed, false);
    }

    if just_destroyed {
        if is_internal {
            // Crisp internal reactor blowout + exterior hull rupture
            push_exp(&mut world.explosions, &impact_pos, 11.5, &SUB_ORANGE, 1.15);
            push_exp(&mut world.explosions, &ext_pos, 32.0, &SUB_ORANGE, 1.35);
        } else {
            // Multi-burst colossal exterior subsystem explosion
            let offsets = [
                Vec3::ZERO,
                Vec3::new(14.0, 9.0, -10.0),
                Vec3::new(-12.0, 6.0, 12.0),
            ];
            for (i, off) in offsets.into_iter().enumerate() {
                let p = ext_pos + off;
                push_exp(
                    &mut world.explosions,
                    &p,
                    34.0 + (i as f32) * 8.0,
                    &SUB_ORANGE,
                    1.35 + (i as f32) * 0.22,
                );
            }
        }
        state.push_spatial_sound(SoundEvent::Explosion, impact_pos, 260.0, 1500.0);
        state.penalize_faction(ship_faction, 25);

        if by_player {
            *state.player_subsystems_destroyed += 1;
            *state.kill_marker = 0.65;
            state.push_score("SUBSYSTEM DESTROYED", 250, ship_faction.enemy());
            state.push_dual_override_haptic(HapticCue::KillConfirm, HapticCue::SubsystemDestroy);
        }
        state.push_feed_parts(
            &[ship_name, " ", sub_label, " DESTROYED (-25)"],
            ship_faction.enemy(),
        );
        // Catastrophic -45 ticket shock, breakup chain blasts, and +500 contributor score
        // fire once inside `cruiser_ops::step_capital_ship_dynamics` when `hull <= 0.0`.
    } else {
        if by_player {
            state.push_score("SUBSYSTEM HIT", 25, ship_faction.enemy());
        }
        let r = if is_internal { 3.2 } else { 7.5 };
        push_exp(&mut world.explosions, &impact_pos, r, &SUB_ORANGE, 0.30);
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn detonate_splash(
    world: &mut World,
    proj: &crate::world::Projectile,
    center: Vec3,
    dmg_scale: f32,
    exp_radius: f32,
    exp_dur: f32,
    emit_sound: bool,
    state: &mut MatchState<'_>,
) {
    const ORANGE: [f32; 4] = [1.0, 0.52, 0.14, 1.0];
    let radius = proj.splash_radius;
    let max_damage = proj.damage * dmg_scale;
    let tank_mul = proj.armor_multiplier_tank();
    let attacker_faction = proj.faction;
    let by_player = proj.owner_is_player;
    let player_is_infiltrator = world.player().class == crate::types::InfantryClass::Infiltrator;
    let arch = &world.arch;

    let mut best_pitch = 0.0f32;
    let mut best_event = SoundEvent::HitConfirm;
    let mut best_hit = |shield_hit: bool, cur: f32, max: f32, killed: bool| {
        let p = hit_confirm_pitch(if max > 0.0 { cur / max } else { 0.0 }, killed, false);
        if p > best_pitch {
            best_pitch = p;
            best_event = if shield_hit && !killed {
                SoundEvent::ShieldHit
            } else {
                SoundEvent::HitConfirm
            };
        }
    };
    let mut splash_player_kill = false;
    let emp_stall = proj.emp_stall_sec();
    for t in &mut world.troopers {
        if !t.alive || t.in_vehicle() || t.faction == attacker_faction {
            continue;
        }
        let victim_chest = t.position + Vec3::new(0.0, 1.0, 0.0);
        let d = victim_chest.distance(center);
        if d <= radius {
            // Solid roofs, interior walls, and cruiser bulkheads shield sheltered troopers from blast splash!
            let dir = (victim_chest - center) / d.max(1e-4);
            if d > 0.6 {
                let blocked = if center.y > 2800.0 {
                    world.capital_ships.iter().any(|s| {
                        s.is_in_interior(center)
                            && crate::physics::raycast_cruiser_interior(
                                s,
                                center + dir * 0.25,
                                dir,
                                d - 0.35,
                                0.0,
                                false,
                            )
                            .is_some()
                    })
                } else {
                    arch.raycast(center + dir * 0.25, dir, d - 0.35, false)
                        .is_some()
                };
                if blocked {
                    continue;
                }
            }
            let falloff = 1.0 - (d / radius) * 0.7;
            let dmg = max_damage * falloff;
            let is_player_victim = t.is_player;
            let victim_pos = t.position;
            let victim_fac = t.faction;
            let was_protected = t.spawn_invuln_timer > 0.0;
            let prev_shield = t.shield;
            let (shield_hit, killed) =
                t.take_damage_with_effects(dmg, proj.shield_multiplier(), false, emp_stall);
            if !was_protected {
                if is_player_victim {
                    state.on_player_damaged(
                        0.35,
                        center - victim_pos,
                        shield_hit,
                        prev_shield,
                        t.shield,
                        dmg,
                        proj,
                    );
                    if killed {
                        *state.death_info = death_attribution_from_projectile(proj, false);
                    }
                }
                if by_player {
                    best_hit(
                        shield_hit,
                        t.health + t.shield,
                        t.max_health + t.max_shield,
                        killed,
                    );
                    if killed {
                        splash_player_kill = true;
                        state.on_player_kill(0.42, "ELIMINATION", 100, attacker_faction);
                        state.push_feed_parts(
                            &["PLAYER BLASTED ", victim_fac.name(), " TROOPER"],
                            attacker_faction,
                        );
                    }
                }
            }
        }
    }
    if splash_player_kill {
        apply_player_kill_perks(world, proj.weapon_flags());
    }

    for tank in &mut world.hover_tanks {
        if !tank.alive
            || tank.faction == attacker_faction
            || (by_player && tank.pilot == PilotKind::Player)
        {
            continue;
        }
        let d = tank.position.distance(center);
        if d <= radius + 4.0 {
            let is_player_tank = tank.pilot == PilotKind::Player;
            let tank_pos = tank.position;
            let victim_fac = tank.faction;
            let falloff = 1.0 - (d / (radius + 4.0)) * 0.6;
            let splash_dmg = max_damage * falloff * tank_mul;
            let prev_shield = tank.shield;
            let (shield_hit, killed) = tank.take_damage(splash_dmg);
            if is_player_tank {
                state.on_player_damaged(
                    0.36,
                    center - tank_pos,
                    shield_hit,
                    prev_shield,
                    tank.shield,
                    splash_dmg,
                    proj,
                );
                if killed {
                    *state.death_info = death_attribution_from_projectile(proj, false);
                }
            }
            if by_player {
                best_hit(
                    shield_hit,
                    tank.health + tank.shield,
                    tank.max_health + tank.max_shield,
                    killed,
                );
                if killed {
                    on_tank_destroyed(
                        &mut world.explosions,
                        tank_pos,
                        victim_fac,
                        attacker_faction,
                        true,
                        is_player_tank,
                        state,
                    );
                }
            } else if killed && is_player_tank {
                on_tank_destroyed(
                    &mut world.explosions,
                    tank_pos,
                    victim_fac,
                    attacker_faction,
                    false,
                    true,
                    state,
                );
            }
        }
    }

    if center.y > 2800.0 {
        let mut sub_hits: [(usize, usize, f32, Vec3); 4] = [(0, 0, 0.0, Vec3::ZERO); 4];
        let mut sub_hit_n = 0usize;
        let mut sub_mul = proj.subsystem_multiplier();
        if by_player && player_is_infiltrator && !proj.is_suppressed() {
            sub_mul *= 1.35;
        }
        for (ci, ship) in world.capital_ships.iter().enumerate() {
            if ship.faction == attacker_faction || !ship.is_in_interior(center) {
                continue;
            }
            for (si, sub) in ship.subsystems.iter().enumerate() {
                if sub.destroyed || sub_hit_n >= 4 {
                    continue;
                }
                let core_pos = ship.internal_subsystem_world_pos_idx(si);
                let core_r = crate::world::CapitalShip::internal_subsystem_hit_radius(sub.kind);
                let reach = radius + core_r;
                let d = core_pos.distance(center);
                if d <= reach {
                    let dir = (core_pos - center) / d.max(1e-4);
                    let wall_span = (d - core_r).max(0.0);
                    if wall_span > 0.4
                        && crate::physics::raycast_cruiser_interior(
                            ship,
                            center + dir * 0.25,
                            dir,
                            wall_span - 0.25,
                            0.0,
                            false,
                        )
                        .is_some()
                    {
                        continue;
                    }
                    let falloff = 1.0 - (d / reach) * 0.55;
                    sub_hits[sub_hit_n] = (ci, si, max_damage * falloff * sub_mul, core_pos);
                    sub_hit_n += 1;
                }
            }
        }
        for &(ci, si, dmg, core_pos) in &sub_hits[..sub_hit_n] {
            damage_cruiser_subsystem_at(world, ci, si, dmg, by_player, core_pos, true, state);
        }

        // Exterior missile/ordnance splash can also damage nearby protruding exterior auto-turrets
        let mut tur_hits: [(usize, usize, f32, Vec3); 4] = [(0, 0, 0.0, Vec3::ZERO); 4];
        let mut tur_hit_n = 0usize;
        for (ci, ship) in world.capital_ships.iter().enumerate() {
            if ship.faction == attacker_faction || ship.is_in_interior(center) {
                continue;
            }
            for ti in 0..EXTERIOR_TURRET_COUNT {
                if ship.turrets[ti].destroyed || tur_hit_n >= 4 {
                    continue;
                }
                let t_pos = ship.turret_world_pos(ti) + ship.turret_world_normal(ti) * 1.6;
                let reach = radius + EXTERIOR_TURRET_HIT_RADIUS;
                let d = t_pos.distance(center);
                if d <= reach && d > 0.5 {
                    let falloff = 1.0 - (d / reach) * 0.65;
                    tur_hits[tur_hit_n] = (ci, ti, max_damage * falloff * sub_mul, t_pos);
                    tur_hit_n += 1;
                }
            }
        }
        for &(ci, ti, dmg, t_pos) in &tur_hits[..tur_hit_n] {
            damage_cruiser_turret(world, ci, ti, dmg, by_player, t_pos, state);
        }
    }

    if best_pitch > 0.0 {
        *state.hit_marker = (*state.hit_marker).max(0.25);
        AudioCue::push_ui_pitched(state.sounds, best_event, best_pitch);
        state.push_haptic(HapticCue::HitConfirm);
    }
    push_exp(&mut world.explosions, &center, exp_radius, &ORANGE, exp_dur);
    if emit_sound {
        state.push_splash_explosion(center, by_player);
    }
    let (p_alive, p_pos) = {
        let p = world.player();
        (p.alive, p.position)
    };
    state.push_explosion_near_at(p_alive, p_pos, center, EXPLOSION_NEAR_RADIUS);
}

#[inline]
fn trooper_ground_pos_in(
    tanks: &[crate::world::HoverTank],
    t: &crate::world::Trooper,
) -> Option<Vec3> {
    if !t.alive || t.in_ship_id.is_some() {
        return None;
    }
    if let Some(tid) = t.in_tank_id {
        tanks
            .iter()
            .find(|k| k.id == tid && k.alive)
            .map(|k| k.position)
    } else {
        Some(t.position)
    }
}

/// Resolves ground capture position for a living trooper (on foot OR driving a Hover Tank).
#[inline]
pub(crate) fn trooper_ground_pos(world: &World, t: &crate::world::Trooper) -> Option<Vec3> {
    trooper_ground_pos_in(&world.hover_tanks, t)
}

/// Updates Conquest Command Post capture progress and majority ticket bleed.
#[inline(never)]
pub fn step_conquest(
    dt: f32,
    world: &mut World,
    ticket_bleed_accum: &mut f32,
    state: &mut MatchState<'_>,
) {
    let capture_radius = 28.0;
    let player_fac = world.player().faction;

    for cp in &mut world.command_posts {
        let cp_pos = cp.position;
        let mut van_count = 0i32;
        let mut dom_count = 0i32;
        let mut player_inside = false;

        for t in &world.troopers {
            let Some(pos) = trooper_ground_pos_in(&world.hover_tanks, t) else {
                continue;
            };
            let dx = pos.x - cp_pos.x;
            let dz = pos.z - cp_pos.z;
            let dy = (pos.y - cp_pos.y).abs();
            if dx * dx + dz * dz <= capture_radius * capture_radius && dy < 14.0 {
                if t.is_player {
                    player_inside = true;
                }
                match t.faction {
                    Faction::Vanguard => van_count += 1,
                    Faction::Dominion => dom_count += 1,
                    Faction::Neutral => {}
                }
            }
        }

        cp.contested = van_count > 0 && dom_count > 0;
        let net = van_count - dom_count;

        if net != 0 {
            let prev_owner = cp.owner;
            let rate = 0.14 * (net.abs().min(4) as f32);
            let delta = if net > 0 { rate * dt } else { -rate * dt };
            let next_prog = clamp(cp.capture_progress + delta, -1.0, 1.0);

            if (next_prog - cp.capture_progress).abs() > 1e-5 {
                cp.capture_progress = next_prog;
                if player_inside {
                    cp.capture_tick_accum += dt;
                    if cp.capture_tick_accum >= 0.85 {
                        cp.capture_tick_accum = 0.0;
                        state.push_ui_sound(SoundEvent::CaptureTick);
                    }
                }
            }

            // Ownership flips when progress crosses full faction threshold or drops through neutral
            if cp.capture_progress >= 0.999 && cp.owner != Faction::Vanguard {
                cp.owner = Faction::Vanguard;
            } else if cp.capture_progress <= -0.999 && cp.owner != Faction::Dominion {
                cp.owner = Faction::Dominion;
            } else if (cp.owner == Faction::Vanguard && cp.capture_progress <= 0.05)
                || (cp.owner == Faction::Dominion && cp.capture_progress >= -0.05)
            {
                cp.owner = Faction::Neutral;
            }

            if cp.owner != prev_owner && cp.owner != Faction::Neutral {
                state.push_ui_sound(SoundEvent::CaptureComplete);
                if player_inside && cp.owner == player_fac {
                    *state.player_captures += 1;
                    state.push_score("CP CAPTURED", 150, player_fac);
                    state.push_haptic(HapticCue::CpCapture);
                }
                state.push_feed_parts(&[cp.owner.name(), " CAPTURED ", cp.spec.name], cp.owner);
            }
        }
    }

    // Majority Command Post ticket bleed + destroyed Bridge Conquest pressure (+25% bleed / pressure)
    let (mut van_posts, mut dom_posts) = (0i32, 0i32);
    for cp in &world.command_posts {
        match cp.owner {
            Faction::Vanguard => van_posts += 1,
            Faction::Dominion => dom_posts += 1,
            Faction::Neutral => {}
        }
    }
    let van_bridge_down = world
        .capital_ships
        .first()
        .is_some_and(|c| !c.bridge_alive());
    let dom_bridge_down = world
        .capital_ships
        .get(1)
        .is_some_and(|c| !c.bridge_alive());

    let majority = ((world.command_posts.len() as i32) / 2 + 1).max(2);
    let side_bleed = |ours: i32, theirs: i32, enemy_bridge_down: bool, own_bridge_down: bool| {
        if ours >= majority && ours > theirs {
            ((ours - theirs) as f32 / (majority as f32))
                * if enemy_bridge_down { 1.25 } else { 1.0 }
        } else if enemy_bridge_down && !own_bridge_down {
            0.20
        } else {
            0.0
        }
    };
    let net_bleed = side_bleed(van_posts, dom_posts, dom_bridge_down, van_bridge_down)
        - side_bleed(dom_posts, van_posts, van_bridge_down, dom_bridge_down);
    if net_bleed > 0.0 {
        *ticket_bleed_accum = (*ticket_bleed_accum).max(0.0) + dt * net_bleed;
        while *ticket_bleed_accum >= 1.0 {
            *ticket_bleed_accum -= 1.0;
            state.penalize_faction(Faction::Dominion, 1);
        }
    } else if net_bleed < 0.0 {
        *ticket_bleed_accum = (*ticket_bleed_accum).min(0.0) + dt * net_bleed;
        while *ticket_bleed_accum <= -1.0 {
            *ticket_bleed_accum += 1.0;
            state.penalize_faction(Faction::Vanguard, 1);
        }
    }
}

/// Computes skill-rewarding angular dispersion (radians) for an exterior cruiser auto-turret.
/// Tight against hovering/straight-line attackers (`~0.014-0.016 rad`), widening cleanly
/// (`0.055-0.085 rad`) against high-speed lateral strafing, boost, and active barrel rolls.
#[inline(never)]
pub fn turret_spread_rad(
    kind: ExteriorTurretKind,
    target_speed: f32,
    lateral_ang_vel: f32,
    rolling: bool,
    boosting: bool,
) -> f32 {
    let (base, max_evade, roll_spread) = match kind {
        ExteriorTurretKind::HeavyTurbolaser => (0.014, 0.072, 0.082),
        ExteriorTurretKind::PointDefense => (0.016, 0.064, 0.076),
    };
    if rolling {
        return roll_spread;
    }
    let spd_fac = clamp((target_speed - 115.0) / 210.0, 0.0, 1.0);
    let ang_fac = clamp((lateral_ang_vel - 0.13) / 0.50, 0.0, 1.0);
    let boost_fac = if boosting { 0.38 } else { 0.0 };
    let evade = clamp(spd_fac * 0.58 + ang_fac * 0.65 + boost_fac, 0.0, 1.0);
    base + (max_evade - base) * evade
}

/// Applies direct or splash damage to an individual Capital Cruiser exterior auto-turret.
#[inline(never)]
pub fn damage_cruiser_turret(
    world: &mut World,
    cruiser_idx: usize,
    turret_idx: usize,
    damage: f32,
    by_player: bool,
    impact_pos: Vec3,
    state: &mut MatchState<'_>,
) {
    const ORANGE: [f32; 4] = [1.0, 0.54, 0.14, 1.0];
    let Some(ship) = world.capital_ships.get_mut(cruiser_idx) else {
        return;
    };
    let ship_name = ship.name;
    let ship_faction = ship.faction;
    if by_player {
        ship.player_contributed = true;
    }
    let Some(turret) = ship.turrets.get_mut(turret_idx) else {
        return;
    };
    if turret.destroyed {
        return;
    }
    turret.health = (turret.health - damage).max(0.0);
    turret.hit_flash = 0.26;
    let hp = turret.health;
    let max_hp = turret.max_health;
    let just_destroyed = hp <= 0.0;
    if just_destroyed {
        turret.destroyed = true;
        turret.muzzle_flash = 0.0;
        turret.burst_left = 0;
        turret.smoke_timer = 0.65;
    }

    if by_player {
        state.on_player_hit(false, 0.26, hp, max_hp, just_destroyed, false);
    }

    if just_destroyed {
        push_exp(&mut world.explosions, &impact_pos, 16.0, &ORANGE, 0.95);
        state.push_spatial_sound(SoundEvent::Explosion, impact_pos, 110.0, 720.0);
        if by_player {
            *state.kill_marker = 0.48;
            state.push_score("AUTO-TURRET DESTROYED", 75, ship_faction.enemy());
            state.push_haptic(HapticCue::KillConfirm);
            state.push_feed_parts(
                &["PLAYER DESTROYED ", ship_name, " AUTO-TURRET"],
                ship_faction.enemy(),
            );
        }
    } else {
        push_exp(&mut world.explosions, &impact_pos, 3.8, &ORANGE, 0.25);
    }
}

/// Steps all 10 hull-mounted exterior auto-turrets per Capital Cruiser (PRD 037):
/// hemisphere acquisition, predictive velocity-lead tracking, evasion spread scaling,
/// Heavy Turbolaser Flak & Point-Defense burst fire, and `SubsystemKind::Turrets` power linkage.
#[inline(never)]
pub fn step_cruiser_exterior_turrets(
    dt: f32,
    world: &mut World,
    rng: &mut Rng,
    listener_pos: Vec3,
    listener_right: Vec3,
    sounds: &mut Vec<AudioCue>,
) {
    #[derive(Clone, Copy)]
    struct FighterSnap {
        pos: Vec3,
        vel: Vec3,
        faction: Faction,
        speed: f32,
        rolling: bool,
        boosting: bool,
    }
    let mut fighters = [FighterSnap {
        pos: Vec3::ZERO,
        vel: Vec3::ZERO,
        faction: Faction::Neutral,
        speed: 0.0,
        rolling: false,
        boosting: false,
    }; 32];
    let mut fighter_n = 0usize;
    for f in &world.starfighters {
        if f.alive && f.pilot != PilotKind::Parked && fighter_n < fighters.len() {
            fighters[fighter_n] = FighterSnap {
                pos: f.position,
                vel: f.velocity,
                faction: f.faction,
                speed: f.velocity.length().max(f.speed),
                rolling: f.dodge_roll_timer > 0.0,
                boosting: f.boosting,
            };
            fighter_n += 1;
        }
    }

    const EMBER_COL: [f32; 4] = [1.0, 0.42, 0.12, 1.0];
    let mut smoke_pts = [Vec3::ZERO; 8];
    let mut smoke_n = 0usize;
    let mut new_projs: [Option<Projectile>; 20] = [const { None }; 20];
    let mut proj_n = 0usize;

    for ship in &mut world.capital_ships {
        let powered = ship.turrets_powered();
        let fcs_spread_mul = super::cruiser_ops::fcs_spread_multiplier(ship.bridge_alive());
        let ship_fac = ship.faction;
        let ship_fwd = ship.rotation.mul_vec3(Vec3::NEG_Z).normalize_or_zero();

        for ti in 0..EXTERIOR_TURRET_COUNT {
            let t_pos = ship.turret_world_pos(ti);
            let world_normal = ship.turret_world_normal(ti);
            let (destroyed, kind) = {
                let t = &mut ship.turrets[ti];
                t.hit_flash = (t.hit_flash - dt).max(0.0);
                t.muzzle_flash = (t.muzzle_flash - dt).max(0.0);
                if t.destroyed {
                    t.smoke_timer -= dt;
                    if t.smoke_timer <= 0.0 {
                        t.smoke_timer = 1.45;
                        if smoke_n < smoke_pts.len() {
                            smoke_pts[smoke_n] = t_pos + world_normal * 1.5;
                            smoke_n += 1;
                        }
                    }
                } else if !powered {
                    t.burst_left = 0;
                    t.muzzle_flash = 0.0;
                    let droop = (world_normal * 0.25 + ship_fwd * 0.75).normalize_or_zero();
                    t.aim_dir = slew_unit_dir(t.aim_dir, droop, 1.8 * dt);
                } else {
                    t.cooldown = (t.cooldown - dt).max(0.0);
                }
                (t.destroyed, t.kind)
            };

            if destroyed || !powered {
                continue;
            }

            let range = kind.range();
            let range_sq = range * range;

            // Acquire closest enemy starfighter in turret's outward hemisphere & outside hangar bay
            let mut best_idx: Option<usize> = None;
            let mut best_d2 = range_sq;
            for (fi, f) in fighters[..fighter_n].iter().enumerate() {
                if f.faction == ship_fac || f.faction == Faction::Neutral {
                    continue;
                }
                let delta = f.pos - t_pos;
                let d2 = delta.length_squared();
                if d2 < 144.0 || d2 > best_d2 {
                    continue;
                }
                let inv_d = d2.sqrt().recip();
                let to_dir = delta * inv_d;
                if to_dir.dot(world_normal) <= 0.08 {
                    continue;
                }
                if ship.is_in_hangar(f.pos) {
                    continue;
                }
                best_d2 = d2;
                best_idx = Some(fi);
            }

            let t = &mut ship.turrets[ti];
            let Some(fi) = best_idx else {
                t.burst_left = 0;
                let rest = (world_normal * 0.65 + ship_fwd * 0.35).normalize_or_zero();
                t.aim_dir = slew_unit_dir(t.aim_dir, rest, 1.4 * dt);
                continue;
            };

            let target = fighters[fi];
            let delta = target.pos - t_pos;
            let dist = delta.length().max(1.0);
            let to_dir = delta / dist;
            let bolt_speed = kind.bolt_speed();
            let lead_mul = if target.rolling { 0.40 } else { 1.0 };
            let lead_t = clamp(dist / bolt_speed, 0.0, 2.2) * lead_mul;
            let lead_pos = target.pos + target.vel * lead_t;
            let mut desired = (lead_pos - t_pos).normalize_or_zero();
            let ndot = desired.dot(world_normal);
            if ndot < 0.08 {
                desired = (desired + world_normal * (0.08 - ndot)).normalize_or_zero();
            }

            let slew_rate = match kind {
                ExteriorTurretKind::HeavyTurbolaser => 2.6,
                ExteriorTurretKind::PointDefense => 4.6,
            };
            t.aim_dir = slew_unit_dir(t.aim_dir, desired, slew_rate * dt);

            if t.cooldown <= 0.0 && t.aim_dir.dot(desired) > 0.90 && proj_n < new_projs.len() {
                let v_perp = (target.vel - to_dir * target.vel.dot(to_dir)).length();
                let lat_ang_vel = v_perp / dist.max(25.0);
                let spread = turret_spread_rad(
                    kind,
                    target.speed,
                    lat_ang_vel,
                    target.rolling,
                    target.boosting,
                ) * fcs_spread_mul;

                let ref_up = if t.aim_dir.dot(world_normal).abs() < 0.96 {
                    world_normal
                } else if t.aim_dir.y.abs() < 0.9 {
                    Vec3::Y
                } else {
                    Vec3::X
                };
                let right = t.aim_dir.cross(ref_up).normalize_or_zero();
                let up = right.cross(t.aim_dir).normalize_or_zero();
                let jx = rng.range_f32(-spread, spread);
                let jy = rng.range_f32(-spread, spread);
                let mut fire_dir = (t.aim_dir + right * jx + up * jy).normalize_or_zero();
                let fnd = fire_dir.dot(world_normal);
                if fnd < 0.04 {
                    fire_dir = (fire_dir + world_normal * (0.04 - fnd)).normalize_or_zero();
                }

                match kind {
                    ExteriorTurretKind::HeavyTurbolaser => {
                        let muzzle = t_pos + world_normal * 2.2 + t.aim_dir * 6.8;
                        let color = if ship_fac == Faction::Vanguard {
                            [0.24, 0.90, 1.0, 1.0]
                        } else {
                            [1.0, 0.30, 0.18, 1.0]
                        };
                        new_projs[proj_n] = Some(Projectile {
                            position: muzzle,
                            origin: muzzle,
                            velocity: fire_dir * bolt_speed,
                            faction: ship_fac,
                            kind: ProjectileKind::Turbolaser,
                            owner_is_player: false,
                            source: ProjectileSource::CruiserTurretHeavy,
                            damage: 28.0,
                            splash_radius: 7.0,
                            ttl: 2.4,
                            max_ttl: 2.4,
                            scale: Vec3::new(3.2, 3.2, 9.0),
                            color,
                            homing_target: None,
                        });
                        proj_n += 1;
                        t.cooldown = 1.15 + rng.range_f32(-0.08, 0.08);
                        t.muzzle_flash = 0.18;
                        if let Some(mut cue) = spatialize_cue(
                            SoundEvent::HeavyFire,
                            muzzle,
                            listener_pos,
                            listener_right,
                            95.0,
                            780.0,
                        ) {
                            cue.pitch_mul = 0.68;
                            sounds.push(cue);
                        }
                    }
                    ExteriorTurretKind::PointDefense => {
                        if t.burst_left == 0 {
                            t.burst_left = 3;
                        }
                        let side = if t.burst_left.is_multiple_of(2) {
                            -0.85
                        } else {
                            0.85
                        };
                        let muzzle = t_pos + world_normal * 1.5 + t.aim_dir * 4.5 + right * side;
                        let color = if ship_fac == Faction::Vanguard {
                            [0.38, 0.96, 1.0, 1.0]
                        } else {
                            [1.0, 0.42, 0.24, 1.0]
                        };
                        new_projs[proj_n] = Some(Projectile {
                            position: muzzle,
                            origin: muzzle,
                            velocity: fire_dir * bolt_speed,
                            faction: ship_fac,
                            kind: ProjectileKind::FighterLaser,
                            owner_is_player: false,
                            source: ProjectileSource::CruiserTurretPointDef,
                            damage: 14.0,
                            splash_radius: 0.0,
                            ttl: 1.2,
                            max_ttl: 1.2,
                            scale: Vec3::new(1.15, 1.15, 3.2),
                            color,
                            homing_target: None,
                        });
                        proj_n += 1;
                        t.burst_left -= 1;
                        t.cooldown = if t.burst_left > 0 {
                            0.18
                        } else {
                            1.05 + rng.range_f32(-0.08, 0.08)
                        };
                        t.muzzle_flash = 0.11;
                        if let Some(mut cue) = spatialize_cue(
                            SoundEvent::BlasterFire,
                            muzzle,
                            listener_pos,
                            listener_right,
                            70.0,
                            520.0,
                        ) {
                            cue.pitch_mul = 1.18;
                            sounds.push(cue);
                        }
                    }
                }
            }
        }
    }

    for pt in &smoke_pts[..smoke_n] {
        push_exp(&mut world.explosions, pt, 4.2, &EMBER_COL, 0.72);
    }
    for slot in &mut new_projs[..proj_n] {
        if let Some(p) = slot.take() {
            world.spawn_projectile(p);
        }
    }
}

#[inline(never)]
fn slew_unit_dir(cur: Vec3, target: Vec3, max_angle: f32) -> Vec3 {
    let c = cur.normalize_or_zero();
    let t = target.normalize_or_zero();
    if c.length_squared() < 1e-6 {
        return t;
    }
    let cos_a = clamp(c.dot(t), -1.0, 1.0);
    let ang = cos_a.acos();
    if ang <= max_angle || ang < 1e-4 {
        return t;
    }
    let frac = max_angle / ang;
    let sin_a = ang.sin().max(1e-5);
    let w0 = ((1.0 - frac) * ang).sin() / sin_a;
    let w1 = (frac * ang).sin() / sin_a;
    (c * w0 + t * w1).normalize_or_zero()
}

/// Segment vs sphere intersection test for high-speed lasers & bolts.
#[inline(never)]
pub fn segment_sphere_hit(a: Vec3, b: Vec3, center: Vec3, radius: f32) -> bool {
    let ab = b - a;
    let len_sq = ab.length_squared();
    let closest = if len_sq > 1e-8 {
        let t = clamp((center - a).dot(ab) / len_sq, 0.0, 1.0);
        a + ab * t
    } else {
        a
    };
    closest.distance_squared(center) <= radius * radius
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::Simulation;
    use crate::types::{GamePhase, InputState};
    use crate::world::Projectile;

    fn make_player_bolt(pos: Vec3, vel: Vec3, kind: ProjectileKind, damage: f32) -> Projectile {
        Projectile {
            position: pos,
            origin: pos,
            velocity: vel,
            faction: Faction::Vanguard,
            kind,
            owner_is_player: true,
            source: ProjectileSource::SelfPlayer,
            damage,
            splash_radius: if matches!(kind, ProjectileKind::Grenade | ProjectileKind::Rocket) {
                7.0
            } else {
                0.0
            },
            ttl: 2.0,
            max_ttl: 2.0,
            scale: Vec3::splat(0.3),
            color: [0.3, 0.85, 1.0, 1.0],
            homing_target: None,
        }
    }

    #[test]
    fn hit_confirm_pitch_is_monotonic_with_vitality_headshot_and_kill_peaks() {
        let p_full = hit_confirm_pitch(1.0, false, false);
        let p_mid = hit_confirm_pitch(0.5, false, false);
        let p_low = hit_confirm_pitch(0.1, false, false);
        let p_sliver = hit_confirm_pitch(0.0, false, false);
        let p_kill = hit_confirm_pitch(0.0, true, false);
        let p_hs_kill = hit_confirm_pitch(0.0, true, true);

        assert!((p_full - 0.92).abs() < 1e-5, "full HP={p_full}");
        assert!((p_mid - 1.235).abs() < 1e-5, "half HP={p_mid}");
        assert!((p_low - 1.487).abs() < 1e-5, "low HP={p_low}");
        assert!((p_sliver - 1.55).abs() < 1e-5, "sliver HP={p_sliver}");
        assert!((p_kill - 1.75).abs() < 1e-5, "kill={p_kill}");
        assert!((p_hs_kill - 1.85).abs() < 1e-5, "headshot kill={p_hs_kill}");

        assert!(p_full < p_mid && p_mid < p_low && p_low < p_sliver && p_sliver < p_kill);
        assert!(p_kill < p_hs_kill);

        // Non-lethal headshots receive +0.12 upward bump clamped <= 1.72 (< 1.75 kill)
        for &rem in &[1.0f32, 0.5, 0.1, 0.0] {
            let body = hit_confirm_pitch(rem, false, false);
            let head = hit_confirm_pitch(rem, false, true);
            assert!(
                head > body && head <= 1.72 && head < p_kill,
                "headshot at rem={rem}: body={body}, head={head}"
            );
        }

        // Out-of-range and NaN inputs stay safely bounded and finite
        assert!((hit_confirm_pitch(2.5, false, false) - 0.92).abs() < 1e-5);
        assert!((hit_confirm_pitch(-0.5, false, false) - 1.55).abs() < 1e-5);
        assert!((hit_confirm_pitch(f32::NAN, false, false) - 0.92).abs() < 1e-5);
    }

    #[test]
    fn live_simulation_hits_emit_strictly_rising_pitch_from_full_hp_to_kill() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;

        // Isolate a single Dominion trooper directly in front of the player
        let target_idx = sim
            .world
            .troopers
            .iter()
            .position(|t| t.alive && !t.is_player && t.faction == Faction::Dominion)
            .expect("expected Dominion trooper");
        for (i, t) in sim.world.troopers.iter_mut().enumerate() {
            if !t.is_player && i != target_idx {
                t.alive = false;
            }
        }
        sim.world.projectiles.clear();

        let anchor = sim.world.player().position + Vec3::new(0.0, 0.0, -25.0);
        let gy = sim.world.ground_support_y(anchor.x, anchor.z);
        let tpos = Vec3::new(anchor.x, gy, anchor.z);
        {
            let target = &mut sim.world.troopers[target_idx];
            target.position = tpos;
            target.velocity = Vec3::ZERO;
            target.spawn_invuln_timer = 0.0;
            target.health = target.max_health;
            target.shield = target.max_shield;
        }

        // Fire 6 sequential 25-dmg player bolts across full shield -> half HP -> near death -> kill
        let input = InputState::default();
        let mut hit_cues: Vec<AudioCue> = Vec::new();
        for _ in 0..6 {
            let target = &mut sim.world.troopers[target_idx];
            if !target.alive {
                break;
            }
            target.position = tpos;
            target.velocity = Vec3::ZERO;
            target.shield_regen_delay = 5.0;
            let chest = tpos + Vec3::new(0.0, 1.05, 0.0);
            sim.world.projectiles.clear();
            sim.world.projectiles.push(make_player_bolt(
                chest + Vec3::new(0.0, 0.0, 1.5),
                Vec3::new(0.0, 0.0, -240.0),
                ProjectileKind::InfantryBlaster,
                25.0,
            ));
            let (cues, _) = sim.step(1.0 / 60.0, &input);
            for cue in cues {
                if matches!(cue.event, SoundEvent::HitConfirm | SoundEvent::ShieldHit) {
                    hit_cues.push(cue);
                }
            }
        }

        assert!(
            !sim.world.troopers[target_idx].alive,
            "trooper should be eliminated after 6 x 25 dmg"
        );
        assert!(
            hit_cues.len() >= 5,
            "expected >=5 progressive hit cues, got {hit_cues:?}"
        );
        // Verify strictly increasing pitch_mul on every consecutive hit through kill
        for w in hit_cues.windows(2) {
            assert!(
                w[1].pitch_mul > w[0].pitch_mul,
                "hit pitch must strictly increase: {:?} -> {:?}",
                w[0],
                w[1]
            );
        }
        assert_eq!(hit_cues[0].event, SoundEvent::ShieldHit);
        let last = hit_cues.last().unwrap();
        assert_eq!(last.event, SoundEvent::HitConfirm);
        assert!(
            (last.pitch_mul - 1.75).abs() < 1e-4,
            "finishing blow must emit 1.75x HitConfirm, got {last:?}"
        );
    }

    #[test]
    fn headshot_splash_vehicle_and_cruiser_hits_emit_vitality_pitched_cues() {
        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        let input = InputState::default();

        // 1. Direct non-lethal headshot emits bumped pitch, then headshot kill emits 1.85x HitConfirm
        let target_idx = sim
            .world
            .troopers
            .iter()
            .position(|t| t.alive && !t.is_player && t.faction == Faction::Dominion)
            .expect("expected Dominion trooper");
        let tpos = sim.world.troopers[target_idx].position;
        sim.world.troopers[target_idx].spawn_invuln_timer = 0.0;
        sim.world.troopers[target_idx].shield = 0.0;
        sim.world.troopers[target_idx].shield_regen_delay = 5.0;
        sim.world.troopers[target_idx].health = 100.0;
        sim.world.troopers[target_idx].max_health = 100.0;
        sim.world.troopers[target_idx].max_shield = 0.0;
        let head = tpos + Vec3::new(0.0, 1.62, 0.0);
        sim.world.projectiles.clear();
        sim.world.projectiles.push(make_player_bolt(
            head + Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, -240.0),
            ProjectileKind::InfantryBlaster,
            25.0, // 25 * 1.4 = 35 dmg -> 65/100 rem -> base 1.1405 + 0.12 = 1.2605
        ));
        let (cues_hs_hit, _) = sim.step(1.0 / 60.0, &input);
        let p_hs_hit = cues_hs_hit
            .iter()
            .find(|c| c.event == SoundEvent::HitConfirm)
            .expect("expected non-lethal headshot hit confirm")
            .pitch_mul;
        assert!(
            p_hs_hit > hit_confirm_pitch(0.65, false, false) + 0.10,
            "non-lethal headshot must include +0.12 upward bump: {p_hs_hit:.3}"
        );

        let head2 = sim.world.troopers[target_idx].position + Vec3::new(0.0, 1.62, 0.0);
        sim.world.projectiles.clear();
        sim.world.projectiles.push(make_player_bolt(
            head2 + Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, -240.0),
            ProjectileKind::SniperBolt,
            200.0,
        ));
        let (cues, _) = sim.step(1.0 / 60.0, &input);
        assert!(
            cues.iter()
                .any(|c| c.event == SoundEvent::HitConfirm && (c.pitch_mul - 1.85).abs() < 1e-4),
            "headshot kill must emit 1.85x HitConfirm: {cues:?}"
        );

        // 2. Direct & splash hits against enemy Hover Tank emit rising pitched cues through kill
        let tank_idx = sim
            .world
            .hover_tanks
            .iter()
            .position(|k| k.alive && k.faction == Faction::Dominion)
            .expect("expected Dominion tank");
        let tank_pos = sim.world.hover_tanks[tank_idx].position;
        sim.world.hover_tanks[tank_idx].shield = 0.0;
        sim.world.hover_tanks[tank_idx].shield_regen_delay = 5.0;
        sim.world.hover_tanks[tank_idx].health = 240.0;
        sim.world.projectiles.clear();
        sim.world.projectiles.push(make_player_bolt(
            tank_pos + Vec3::new(0.0, 1.4, 2.0),
            Vec3::new(0.0, 0.0, -240.0),
            ProjectileKind::TankShell,
            80.0, // 80 * 1.5 = 120 dmg -> 120 / 660 rem
        ));
        let (cues_tk_hit, _) = sim.step(1.0 / 60.0, &input);
        let p_tk_hit = cues_tk_hit
            .iter()
            .find(|c| c.event == SoundEvent::HitConfirm)
            .expect("expected direct hover tank hit confirm")
            .pitch_mul;
        assert!(
            p_tk_hit > 1.30 && p_tk_hit < 1.55,
            "direct hover tank hit pitch={p_tk_hit:.3}"
        );

        let tank_pos2 = sim.world.hover_tanks[tank_idx].position;
        sim.world.hover_tanks[tank_idx].shield = 0.0;
        sim.world.hover_tanks[tank_idx].shield_regen_delay = 5.0;
        sim.world.hover_tanks[tank_idx].health = 80.0;
        sim.world.projectiles.clear();
        let mut grenade = make_player_bolt(
            tank_pos2 + Vec3::new(0.0, 2.0, 0.0),
            Vec3::ZERO,
            ProjectileKind::Grenade,
            150.0,
        );
        grenade.ttl = 0.001; // detonate immediately this tick
        sim.world.projectiles.push(grenade);
        let (cues, _) = sim.step(1.0 / 60.0, &input);
        assert!(
            cues.iter()
                .any(|c| c.event == SoundEvent::HitConfirm && (c.pitch_mul - 1.75).abs() < 1e-4),
            "lethal splash kill on Hover Tank must emit 1.75x HitConfirm: {cues:?}"
        );

        // 3. Capital Cruiser Subsystem, Shield, and Hull hits scale with remaining vitality
        let sub_pos = sim.world.capital_ships[1].subsystem_world_pos(1);
        sim.world.capital_ships[1].subsystems[1].health = 400.0;
        sim.world.capital_ships[1].subsystems[1].max_health = 800.0;
        sim.world.projectiles.clear();
        sim.world.projectiles.push(make_player_bolt(
            sub_pos + Vec3::new(0.0, 0.0, 2.0),
            Vec3::new(0.0, 0.0, -300.0),
            ProjectileKind::FighterLaser,
            100.0,
        ));
        let (cues_mid, _) = sim.step(1.0 / 60.0, &input);
        let p_sub_mid = cues_mid
            .iter()
            .find(|c| c.event == SoundEvent::HitConfirm)
            .expect("expected subsystem hit confirm")
            .pitch_mul;
        sim.world.projectiles.clear();
        sim.world.projectiles.push(make_player_bolt(
            sub_pos + Vec3::new(0.0, 0.0, 2.0),
            Vec3::new(0.0, 0.0, -300.0),
            ProjectileKind::FighterLaser,
            500.0,
        ));
        let (cues_kill, _) = sim.step(1.0 / 60.0, &input);
        let p_sub_kill = cues_kill
            .iter()
            .find(|c| c.event == SoundEvent::HitConfirm)
            .expect("expected subsystem destroy confirm")
            .pitch_mul;
        assert!(
            p_sub_mid > 1.25 && p_sub_mid < 1.55 && (p_sub_kill - 1.75).abs() < 1e-4,
            "subsystem pitch mid={p_sub_mid:.3}, destroy={p_sub_kill:.3}"
        );

        // Cruiser Shield hit -> ShieldHit pitched by remaining shield, then Hull hit when shield == 0
        let hull_pt = sim.world.capital_ships[1].local_to_world(Vec3::new(0.0, -10.0, -140.0));
        sim.world.capital_ships[1].shield = 200.0;
        sim.world.capital_ships[1].max_shield = 800.0;
        sim.world.capital_ships[1].shield_regen_delay = 5.0;
        sim.world.projectiles.clear();
        sim.world.projectiles.push(make_player_bolt(
            hull_pt + Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, -60.0),
            ProjectileKind::FighterLaser,
            100.0,
        ));
        let (cues_csh, _) = sim.step(1.0 / 60.0, &input);
        let p_csh = cues_csh
            .iter()
            .find(|c| c.event == SoundEvent::ShieldHit)
            .expect("expected cruiser shield hit")
            .pitch_mul;
        assert!(
            p_csh > 1.40 && p_csh < 1.55,
            "cruiser shield pitch={p_csh:.3}"
        );

        sim.world.capital_ships[1].shield = 0.0;
        sim.world.capital_ships[1].shield_regen_delay = 5.0;
        sim.world.capital_ships[1].hull = 400.0;
        sim.world.capital_ships[1].max_hull = 2000.0;
        sim.world.projectiles.clear();
        sim.world.projectiles.push(make_player_bolt(
            hull_pt + Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, -60.0),
            ProjectileKind::FighterLaser,
            100.0,
        ));
        let (cues_chull, _) = sim.step(1.0 / 60.0, &input);
        let p_chull = cues_chull
            .iter()
            .find(|c| c.event == SoundEvent::HitConfirm)
            .expect("expected cruiser hull hit")
            .pitch_mul;
        assert!(
            p_chull > 1.40 && p_chull < 1.55,
            "cruiser hull pitch={p_chull:.3}"
        );

        // 4. Starfighter hits rise smoothly with remaining vitality
        let ship_idx = sim
            .world
            .starfighters
            .iter()
            .position(|s| s.alive && s.faction == Faction::Dominion)
            .expect("expected Dominion starfighter");
        let ship_pos = sim.world.starfighters[ship_idx].position;
        sim.world.starfighters[ship_idx].velocity = Vec3::ZERO;
        sim.world.starfighters[ship_idx].shield = 0.0;
        sim.world.starfighters[ship_idx].shield_regen_delay = 5.0;
        sim.world.starfighters[ship_idx].health = 220.0;
        sim.world.projectiles.clear();
        sim.world.projectiles.push(make_player_bolt(
            ship_pos + Vec3::new(0.0, 0.0, 2.0),
            Vec3::new(0.0, 0.0, -320.0),
            ProjectileKind::FighterLaser,
            60.0,
        ));
        let (cues_sf1, _) = sim.step(1.0 / 60.0, &input);
        let p_sf1 = cues_sf1
            .iter()
            .find(|c| c.event == SoundEvent::HitConfirm)
            .expect("expected starfighter hit 1")
            .pitch_mul;
        let ship_pos2 = sim.world.starfighters[ship_idx].position;
        sim.world.projectiles.clear();
        sim.world.projectiles.push(make_player_bolt(
            ship_pos2 + Vec3::new(0.0, 0.0, 2.0),
            Vec3::new(0.0, 0.0, -320.0),
            ProjectileKind::FighterLaser,
            200.0,
        ));
        let (cues_sf2, _) = sim.step(1.0 / 60.0, &input);
        let p_sf2 = cues_sf2
            .iter()
            .find(|c| c.event == SoundEvent::HitConfirm)
            .expect("expected starfighter kill")
            .pitch_mul;
        assert!(
            p_sf1 > 1.0 && p_sf1 < 1.55 && (p_sf2 - 1.75).abs() < 1e-4,
            "starfighter pitch hit={p_sf1:.3}, kill={p_sf2:.3}"
        );
    }
}
