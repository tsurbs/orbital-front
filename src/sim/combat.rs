use crate::math::{Vec2, Vec3, clamp};
use crate::types::{AudioCue, Faction, KillFeedEntry, ScorePopup, SoundEvent};
use crate::world::{PilotKind, ProjectileKind, World, push_explosion as push_exp};

use super::flight::locked_target_pos;
use super::{DAMAGE_INDICATOR_DURATION, DamageSource};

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

/// Mutable match-level scoring & feedback passed into combat & conquest updates.
pub struct MatchState<'a> {
    pub vanguard_tickets: &'a mut i32,
    pub dominion_tickets: &'a mut i32,
    pub player_kills: &'a mut u32,
    pub player_captures: &'a mut u32,
    pub player_subsystems_destroyed: &'a mut u32,
    pub hit_marker: &'a mut f32,
    pub kill_marker: &'a mut f32,
    pub damage_flash: &'a mut f32,
    pub kill_feed: &'a mut Vec<KillFeedEntry>,
    pub damage_sources: &'a mut Vec<DamageSource>,
    pub score_popups: &'a mut Vec<ScorePopup>,
    pub listener_pos: Vec3,
    pub listener_right: Vec3,
    pub sounds: &'a mut Vec<AudioCue>,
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
        if xz.length_sq() < 1e-6 {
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
        self.sounds.push(AudioCue::ui(event));
    }

    #[inline]
    pub fn push_spatial_sound(
        &mut self,
        event: SoundEvent,
        world_pos: Vec3,
        ref_dist: f32,
        max_dist: f32,
    ) {
        if let Some(cue) = spatialize_cue(
            event,
            world_pos,
            self.listener_pos,
            self.listener_right,
            ref_dist,
            max_dist,
        ) {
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
    fn on_player_hit(&mut self, shield_hit: bool, marker: f32) {
        *self.hit_marker = marker;
        self.push_ui_sound(if shield_hit {
            SoundEvent::ShieldHit
        } else {
            SoundEvent::HitConfirm
        });
    }

    #[inline(never)]
    fn on_player_damaged(&mut self, flash: f32, from_dir: Vec3, shield_hit: bool) {
        *self.damage_flash = flash;
        self.push_damage_direction(from_dir);
        if shield_hit {
            self.push_ui_sound(SoundEvent::ShieldHit);
        }
    }

    #[inline(never)]
    fn on_player_kill(&mut self, marker: f32, score_lbl: &'static str, pts: i32, faction: Faction) {
        *self.player_kills += 1;
        *self.kill_marker = marker;
        self.push_score(score_lbl, pts, faction);
    }
}

/// Integrates all active projectiles, resolves hits, splash damage, explosions, and subsystem kills.
pub fn step_projectiles_and_explosions(dt: f32, world: &mut World, state: &mut MatchState<'_>) {
    const ORANGE: [f32; 4] = [1.0, 0.52, 0.14, 1.0];
    // Advance and expire explosions
    for exp in &mut world.explosions {
        exp.age += dt;
    }
    world.explosions.retain(|e| e.age < e.duration);

    let mut survivors = Vec::with_capacity(world.projectiles.len());
    let projectiles = core::mem::take(&mut world.projectiles);

    for mut proj in projectiles {
        proj.ttl -= dt;
        if proj.ttl <= 0.0 {
            if proj.splash_radius > 0.0
                && matches!(proj.kind, ProjectileKind::Grenade | ProjectileKind::Missile)
            {
                apply_splash_damage(
                    world,
                    proj.position,
                    proj.splash_radius,
                    proj.damage,
                    proj.armor_multiplier_tank(),
                    proj.faction,
                    proj.owner_is_player,
                    state,
                );
                push_exp(
                    &mut world.explosions,
                    &proj.position,
                    proj.splash_radius * 1.15,
                    &ORANGE,
                    0.75,
                );
                state.push_splash_explosion(proj.position, proj.owner_is_player);
            }
            continue;
        }

        // Ballistic gravity for thermal grenades
        if proj.kind == ProjectileKind::Grenade {
            proj.velocity.y -= 24.0 * dt;
        }

        // Homing guidance for locked concussion missiles
        if proj.kind == ProjectileKind::Missile
            && let Some(t_pos) = locked_target_pos(world, proj.homing_target)
        {
            let speed = proj.velocity.length().max(260.0);
            let desired_dir = (t_pos - proj.position).normalize_or_zero();
            let cur_dir = proj.velocity.normalize_or_zero();
            let new_dir = cur_dir
                .lerp(desired_dir, clamp(dt * 5.8, 0.0, 1.0))
                .normalize_or_zero();
            proj.velocity = new_dir * speed;
        }

        let prev_pos = proj.position;
        let next_pos = prev_pos + proj.velocity * dt;
        proj.position = next_pos;

        // Precompute nearest solid architectural/fortification hit along [prev_pos, next_pos]
        // so fast bolts never tunnel through thin interior walls or hit enemies behind cover.
        let solid_hit = if prev_pos.y < 300.0 || next_pos.y < 300.0 {
            world.raycast_solid_hit(prev_pos, next_pos)
        } else {
            None
        };
        let seg_end = solid_hit.map_or(next_pos, |(hp, _)| hp);

        // 1. Check terrain impact (only if terrain is hit before an overhead roof or wall)
        if next_pos.y < 1400.0 {
            let ground_y = world.map.terrain_height(next_pos.x, next_pos.z);
            if next_pos.y <= ground_y {
                let hit_pos = Vec3::new(next_pos.x, ground_y + 0.35, next_pos.z);
                let solid_earlier = solid_hit.is_some_and(|(hp, _)| {
                    hp.distance_sq(prev_pos) + 1e-3 < hit_pos.distance_sq(prev_pos)
                });
                if !solid_earlier {
                    if proj.splash_radius > 0.0 {
                        apply_splash_damage(
                            world,
                            hit_pos,
                            proj.splash_radius,
                            proj.damage,
                            proj.armor_multiplier_tank(),
                            proj.faction,
                            proj.owner_is_player,
                            state,
                        );
                        push_exp(
                            &mut world.explosions,
                            &hit_pos,
                            proj.splash_radius.max(4.5),
                            &ORANGE,
                            0.65,
                        );
                        if proj.owner_is_player || proj.splash_radius >= 6.0 {
                            state.push_splash_explosion(hit_pos, proj.owner_is_player);
                        }
                    } else {
                        push_exp(&mut world.explosions, &hit_pos, 1.1, &proj.color, 0.22);
                    }
                    continue;
                }
            }
        }

        // 2. Check Capital Cruiser Subsystems & Hull/Shields (orbital band)
        if next_pos.y > 2800.0 {
            let mut hit_sub: Option<(usize, usize)> = None;
            let mut hit_cruiser = false;
            for (ci, ship) in world.capital_ships.iter_mut().enumerate() {
                if ship.faction == proj.faction {
                    continue;
                }

                // Check destructible subsystems first (direct precision hits!)
                for (si, sub) in ship.subsystems.iter().enumerate() {
                    if sub.destroyed {
                        continue;
                    }
                    let sub_pos = ship.subsystem_world_pos(si);
                    if segment_sphere_hit(prev_pos, next_pos, sub_pos, sub.radius + 4.5) {
                        hit_sub = Some((ci, si));
                        break;
                    }
                }
                if hit_sub.is_some() {
                    hit_cruiser = true;
                    break;
                }

                // Check Capital Ship shield bubble / main hull
                let local = ship.world_to_local(next_pos);
                let in_shield = ship.shield > 0.0
                    && (local.x / 115.0).powi(2)
                        + (local.y / 70.0).powi(2)
                        + (local.z / 235.0).powi(2)
                        <= 1.0;
                let in_hull = local.x.abs() < 86.0
                    && local.y.abs() < 46.0
                    && local.z.abs() < 212.0
                    && !ship.is_in_hangar(next_pos);

                if in_shield {
                    ship.shield = (ship.shield - proj.damage).max(0.0);
                    ship.shield_regen_delay = 4.0;
                    ship.shield_flash = 0.28;
                    let fc = ship.faction.color();
                    push_exp(&mut world.explosions, &next_pos, 10.0, &fc, 0.42);
                    if proj.owner_is_player {
                        state.on_player_hit(true, 0.25);
                    }
                    hit_cruiser = true;
                    break;
                } else if in_hull {
                    ship.hull = (ship.hull - proj.damage * 0.5).max(0.0);
                    push_exp(&mut world.explosions, &next_pos, 12.0, &ORANGE, 0.55);
                    if proj.owner_is_player {
                        state.on_player_hit(false, 0.25);
                    }
                    hit_cruiser = true;
                    break;
                }
            }
            if let Some((ci, si)) = hit_sub {
                let sub_dmg = proj.damage * proj.subsystem_multiplier();
                damage_cruiser_subsystem(world, ci, si, sub_dmg, proj.owner_is_player, state);
            }
            if hit_cruiser {
                continue;
            }
        }

        // 3. Check Starfighters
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
                let (shield_hit, killed) = ship.take_damage(ship_dmg);

                if is_player_ship {
                    state.on_player_damaged(0.42, -proj.velocity, shield_hit);
                }
                if proj.owner_is_player {
                    state.on_player_hit(shield_hit, 0.25);
                }

                if killed {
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
                let tank_dmg = proj.effective_damage(center) * proj.armor_multiplier_tank();
                let (shield_hit, killed) = tank.take_damage(tank_dmg);
                if is_player_tank {
                    state.on_player_damaged(0.42, -proj.velocity, shield_hit);
                }
                if proj.owner_is_player {
                    state.on_player_hit(shield_hit, 0.25);
                }
                if killed {
                    push_exp(&mut world.explosions, &center, 14.0, &ORANGE, 0.9);
                    state.push_spatial_sound(SoundEvent::Explosion, center, 50.0, 320.0);
                    state.penalize_faction(victim_fac, 3);
                    if proj.owner_is_player {
                        state.on_player_kill(0.45, "ARMOR DESTROYED", 175, proj.faction);
                        state.push_feed_parts(
                            &["PLAYER DESTROYED ", victim_fac.name(), " HOVER TANK"],
                            proj.faction,
                        );
                    } else if is_player_tank {
                        state.push_feed_parts(
                            &[proj.faction.name(), " DESTROYED PLAYER HOVER TANK"],
                            proj.faction,
                        );
                    }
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

        // 5. Check Infantry Troopers
        if next_pos.y < 1400.0 || next_pos.y > 3100.0 {
            let mut splash_center: Option<Vec3> = None;
            let hit_r = if proj.splash_radius > 0.0 { 1.6 } else { 1.15 };
            for t in &mut world.troopers {
                if !t.alive || t.in_vehicle() || t.faction == proj.faction {
                    continue;
                }
                let head = t.position + Vec3::new(0.0, 1.62, 0.0);
                let chest = t.position + Vec3::new(0.0, 1.05, 0.0);
                let headshot =
                    proj.can_headshot() && segment_sphere_hit(prev_pos, seg_end, head, 0.36);
                if headshot || segment_sphere_hit(prev_pos, seg_end, chest, hit_r) {
                    let hit_pt = if headshot { head } else { chest };
                    let mut dmg = proj.effective_damage(hit_pt);
                    if headshot {
                        dmg *= proj.headshot_multiplier();
                    }
                    let is_player_victim = t.is_player;
                    let victim_fac = t.faction;
                    let victim_class = t.class.name();
                    let was_protected = t.spawn_invuln_timer > 0.0;
                    let (shield_hit, killed) = t.take_damage(dmg);

                    if !was_protected {
                        if is_player_victim {
                            state.on_player_damaged(
                                if headshot { 0.48 } else { 0.36 },
                                -proj.velocity,
                                shield_hit,
                            );
                        }
                        if proj.owner_is_player {
                            state.on_player_hit(shield_hit, if headshot { 0.36 } else { 0.22 });
                        }
                    }

                    if killed {
                        push_exp(
                            &mut world.explosions,
                            &hit_pt,
                            if headshot { 3.0 } else { 2.4 },
                            &ORANGE,
                            0.35,
                        );
                        if proj.owner_is_player {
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
                            &next_pos,
                            if headshot { 1.4 } else { 0.9 },
                            &proj.color,
                            0.16,
                        );
                    }

                    if proj.splash_radius > 0.0 {
                        splash_center = Some(chest);
                    }
                    hit_entity = true;
                    break;
                }
            }
            if let Some(chest) = splash_center {
                apply_splash_damage(
                    world,
                    chest,
                    proj.splash_radius,
                    proj.damage * 0.65,
                    proj.armor_multiplier_tank(),
                    proj.faction,
                    proj.owner_is_player,
                    state,
                );
                push_exp(
                    &mut world.explosions,
                    &chest,
                    proj.splash_radius,
                    &ORANGE,
                    0.55,
                );
                state.push_splash_explosion(chest, proj.owner_is_player);
            }
            if hit_entity {
                continue;
            }
        }

        // 6. Swept Fortification & Indoor Architecture Wall/Roof Hits (plus Grenade corner-banking!)
        if let Some((hit_point, hit_normal)) = solid_hit {
            if proj.kind == ProjectileKind::Grenade && hit_normal.y.abs() < 0.65 && proj.ttl > 0.15
            {
                proj.velocity = proj.velocity.reflect(hit_normal) * 0.46;
                proj.position = hit_point + hit_normal * 0.16;
                survivors.push(proj);
                continue;
            }
            if proj.splash_radius > 0.0 {
                let blast_pt = hit_point + hit_normal * 0.12;
                apply_splash_damage(
                    world,
                    blast_pt,
                    proj.splash_radius,
                    proj.damage,
                    proj.armor_multiplier_tank(),
                    proj.faction,
                    proj.owner_is_player,
                    state,
                );
                push_exp(
                    &mut world.explosions,
                    &blast_pt,
                    proj.splash_radius,
                    &ORANGE,
                    0.55,
                );
                if proj.owner_is_player || proj.splash_radius >= 6.0 {
                    state.push_splash_explosion(blast_pt, proj.owner_is_player);
                }
            } else {
                push_exp(&mut world.explosions, &hit_point, 1.0, &proj.color, 0.18);
            }
            continue;
        }

        survivors.push(proj);
    }

    world.projectiles = survivors;
}

pub fn damage_cruiser_subsystem(
    world: &mut World,
    cruiser_idx: usize,
    sub_idx: usize,
    damage: f32,
    by_player: bool,
    state: &mut MatchState<'_>,
) {
    const SUB_ORANGE: [f32; 4] = [1.0, 0.56, 0.14, 1.0];
    let sub_pos = world.capital_ships[cruiser_idx].subsystem_world_pos(sub_idx);
    let ship_name = world.capital_ships[cruiser_idx].name;
    let ship_faction = world.capital_ships[cruiser_idx].faction;
    let sub_label = world.capital_ships[cruiser_idx].subsystems[sub_idx]
        .kind
        .label();

    let mut just_destroyed = false;
    {
        let ship = &mut world.capital_ships[cruiser_idx];
        let sub = &mut ship.subsystems[sub_idx];
        if sub.destroyed {
            return;
        }
        sub.health = (sub.health - damage).max(0.0);
        sub.hit_flash = 0.28;
        ship.hull = (ship.hull - damage * 0.65).max(0.0);
        if sub.health <= 0.0 {
            sub.destroyed = true;
            just_destroyed = true;
            ship.hull = (ship.hull - 320.0).max(0.0);
            if sub_idx == 0 {
                // Shield generator destroyed -> drop cruiser shields completely!
                ship.shield = 0.0;
            }
        }
    }

    if by_player {
        state.on_player_hit(false, 0.28);
    }

    if just_destroyed {
        // Multi-burst colossal subsystem explosion!
        let offsets = [
            Vec3::ZERO,
            Vec3::new(14.0, 9.0, -10.0),
            Vec3::new(-12.0, 6.0, 12.0),
        ];
        for (i, off) in offsets.into_iter().enumerate() {
            let p = sub_pos + off;
            push_exp(
                &mut world.explosions,
                &p,
                34.0 + (i as f32) * 8.0,
                &SUB_ORANGE,
                1.35 + (i as f32) * 0.22,
            );
        }
        state.push_spatial_sound(SoundEvent::Explosion, sub_pos, 260.0, 1500.0);
        state.penalize_faction(ship_faction, 25);

        if by_player {
            *state.player_subsystems_destroyed += 1;
            *state.kill_marker = 0.65;
            state.push_score("SUBSYSTEM DESTROYED", 250, ship_faction.enemy());
        }
        state.push_feed_parts(
            &[ship_name, " ", sub_label, " DESTROYED (-25)"],
            ship_faction.enemy(),
        );

        // If all 4 subsystems are destroyed, trigger massive catastrophic cruiser shock penalty!
        if world.capital_ships[cruiser_idx].all_subsystems_destroyed()
            && !world.capital_ships[cruiser_idx].destroyed_notified
        {
            world.capital_ships[cruiser_idx].destroyed_notified = true;
            world.capital_ships[cruiser_idx].hull = 0.0;
            state.penalize_faction(ship_faction, 40);
            let center = world.capital_ships[cruiser_idx].position;
            push_exp(&mut world.explosions, &center, 88.0, &SUB_ORANGE, 2.2);
            if by_player {
                state.push_score("CRUISER CRIPPLED", 500, ship_faction.enemy());
            }
            state.push_feed_parts(
                &[ship_name, " CRIPPLED (-40 TICKETS)"],
                ship_faction.enemy(),
            );
        }
    } else {
        if by_player {
            state.push_score("SUBSYSTEM HIT", 25, ship_faction.enemy());
        }
        push_exp(&mut world.explosions, &sub_pos, 7.5, &SUB_ORANGE, 0.35);
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_splash_damage(
    world: &mut World,
    center: Vec3,
    radius: f32,
    max_damage: f32,
    tank_mul: f32,
    attacker_faction: Faction,
    by_player: bool,
    state: &mut MatchState<'_>,
) {
    let arch = &world.arch;
    for t in &mut world.troopers {
        if !t.alive || t.in_vehicle() || t.faction == attacker_faction {
            continue;
        }
        let victim_chest = t.position + Vec3::new(0.0, 1.0, 0.0);
        let d = victim_chest.distance(center);
        if d <= radius {
            // Solid roofs and interior walls shield sheltered troopers from outside blast splash!
            let dir = (victim_chest - center) / d.max(1e-4);
            if d > 0.6
                && arch
                    .raycast(center + dir * 0.25, dir, d - 0.35, false)
                    .is_some()
            {
                continue;
            }
            let falloff = 1.0 - (d / radius) * 0.7;
            let dmg = max_damage * falloff;
            let is_player_victim = t.is_player;
            let victim_pos = t.position;
            let victim_fac = t.faction;
            let was_protected = t.spawn_invuln_timer > 0.0;
            let (_, killed) = t.take_damage(dmg);
            if !was_protected {
                if is_player_victim {
                    state.on_player_damaged(0.35, center - victim_pos, false);
                }
                if by_player {
                    *state.hit_marker = 0.25;
                    if killed {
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

    const ORANGE: [f32; 4] = [1.0, 0.52, 0.14, 1.0];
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
            let (shield_hit, killed) = tank.take_damage(max_damage * falloff * tank_mul);
            if is_player_tank {
                state.on_player_damaged(0.36, center - tank_pos, shield_hit);
            }
            if by_player {
                *state.hit_marker = 0.25;
                if killed {
                    push_exp(&mut world.explosions, &tank_pos, 14.0, &ORANGE, 0.9);
                    state.push_spatial_sound(SoundEvent::Explosion, tank_pos, 50.0, 320.0);
                    state.penalize_faction(victim_fac, 3);
                    state.on_player_kill(0.45, "ARMOR DESTROYED", 175, attacker_faction);
                    state.push_feed_parts(
                        &["PLAYER DESTROYED ", victim_fac.name(), " HOVER TANK"],
                        attacker_faction,
                    );
                }
            }
        }
    }
}

/// Resolves ground capture position for a living trooper (on foot OR driving a Hover Tank).
#[inline]
pub(crate) fn trooper_ground_pos(world: &World, t: &crate::world::Trooper) -> Option<Vec3> {
    if !t.alive || t.in_ship_id.is_some() {
        return None;
    }
    if let Some(tid) = t.in_tank_id {
        world
            .tank_by_id(tid)
            .filter(|k| k.alive)
            .map(|k| k.position)
    } else {
        Some(t.position)
    }
}

/// Updates Conquest Command Post capture progress and majority ticket bleed.
pub fn step_conquest(
    dt: f32,
    world: &mut World,
    ticket_bleed_accum: &mut f32,
    state: &mut MatchState<'_>,
) {
    let capture_radius = 28.0;

    for cp_idx in 0..world.command_posts.len() {
        let cp_pos = world.command_posts[cp_idx].position;
        let mut van_count = 0i32;
        let mut dom_count = 0i32;
        let mut player_inside = false;

        for t in &world.troopers {
            let Some(pos) = trooper_ground_pos(world, t) else {
                continue;
            };
            let dx = pos.x - cp_pos.x;
            let dz = pos.z - cp_pos.z;
            let dy = (pos.y - cp_pos.y).abs();
            if dx * dx + dz * dz <= capture_radius * capture_radius && dy < 14.0 {
                match t.faction {
                    Faction::Vanguard => {
                        van_count += 1;
                        if t.is_player {
                            player_inside = true;
                        }
                    }
                    Faction::Dominion => dom_count += 1,
                    Faction::Neutral => {}
                }
            }
        }

        let cp = &mut world.command_posts[cp_idx];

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
                if player_inside && cp.owner == Faction::Vanguard {
                    *state.player_captures += 1;
                    state.push_score("CP CAPTURED", 150, Faction::Vanguard);
                }
                state.push_feed_parts(&[cp.owner.name(), " CAPTURED ", cp.spec.name], cp.owner);
            }
        }
    }

    // Majority Command Post ticket bleed + destroyed Bridge Conquest pressure (+25% bleed / pressure)
    let van_posts = world
        .command_posts
        .iter()
        .filter(|cp| cp.owner == Faction::Vanguard)
        .count() as i32;
    let dom_posts = world
        .command_posts
        .iter()
        .filter(|cp| cp.owner == Faction::Dominion)
        .count() as i32;
    let van_bridge_down = world
        .capital_ships
        .first()
        .is_some_and(|c| !c.bridge_alive());
    let dom_bridge_down = world
        .capital_ships
        .get(1)
        .is_some_and(|c| !c.bridge_alive());

    let dom_bleed = if van_posts >= 3 && van_posts > dom_posts {
        ((van_posts - dom_posts) as f32 / 3.0) * if dom_bridge_down { 1.25 } else { 1.0 }
    } else if dom_bridge_down && !van_bridge_down {
        0.20
    } else {
        0.0
    };
    let van_bleed = if dom_posts >= 3 && dom_posts > van_posts {
        ((dom_posts - van_posts) as f32 / 3.0) * if van_bridge_down { 1.25 } else { 1.0 }
    } else if van_bridge_down && !dom_bridge_down {
        0.20
    } else {
        0.0
    };
    let net_bleed = dom_bleed - van_bleed;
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

/// Segment vs sphere intersection test for high-speed lasers & bolts.
#[inline(never)]
pub fn segment_sphere_hit(a: Vec3, b: Vec3, center: Vec3, radius: f32) -> bool {
    let ab = b - a;
    let len_sq = ab.length_sq();
    let closest = if len_sq > 1e-8 {
        let t = clamp((center - a).dot(ab) / len_sq, 0.0, 1.0);
        a + ab * t
    } else {
        a
    };
    closest.distance_sq(center) <= radius * radius
}
