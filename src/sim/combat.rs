use crate::math::{Vec2, Vec3, clamp};
use crate::terrain_math::terrain_height;
use crate::types::{Faction, KillFeedEntry, ScorePopup, SoundEvent};
use crate::world::{PilotKind, ProjectileKind, World};

use super::flight::locked_target_pos;
use super::{DAMAGE_INDICATOR_DURATION, DamageSource};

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
    pub sounds: &'a mut Vec<SoundEvent>,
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
}

/// Integrates all active projectiles, resolves hits, splash damage, explosions, and subsystem kills.
#[inline(never)]
pub fn step_projectiles_and_explosions(dt: f32, world: &mut World, state: &mut MatchState<'_>) {
    // Advance and expire explosions
    for exp in &mut world.explosions {
        exp.age += dt;
    }
    world.explosions.retain(|e| e.age < e.duration);

    let mut pending_explosions: Vec<(Vec3, f32, [f32; 4], f32)> = Vec::new();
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
                    proj.faction,
                    proj.owner_is_player,
                    state,
                );
                pending_explosions.push((
                    proj.position,
                    proj.splash_radius * 1.15,
                    [1.0, 0.52, 0.14, 1.0],
                    0.75,
                ));
                state.sounds.push(SoundEvent::Explosion);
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

        // 1. Check terrain impact
        if next_pos.y < 1400.0 {
            let ground_y = terrain_height(next_pos.x, next_pos.z);
            if next_pos.y <= ground_y {
                let hit_pos = Vec3::new(next_pos.x, ground_y + 0.35, next_pos.z);
                if proj.splash_radius > 0.0 {
                    apply_splash_damage(
                        world,
                        hit_pos,
                        proj.splash_radius,
                        proj.damage,
                        proj.faction,
                        proj.owner_is_player,
                        state,
                    );
                    pending_explosions.push((
                        hit_pos,
                        proj.splash_radius.max(4.5),
                        [1.0, 0.52, 0.15, 1.0],
                        0.65,
                    ));
                    if proj.owner_is_player || proj.splash_radius >= 6.0 {
                        state.sounds.push(SoundEvent::Explosion);
                    }
                } else {
                    pending_explosions.push((hit_pos, 1.1, proj.color, 0.22));
                }
                continue;
            }
        }

        // 2. Check Capital Cruiser Subsystems & Hull/Shields (orbital band)
        if next_pos.y > 2800.0 {
            let mut hit_cruiser = false;
            for ci in 0..world.capital_ships.len() {
                if world.capital_ships[ci].faction == proj.faction {
                    continue;
                }

                // Check destructible subsystems first (direct precision hits!)
                for si in 0..world.capital_ships[ci].subsystems.len() {
                    if world.capital_ships[ci].subsystems[si].destroyed {
                        continue;
                    }
                    let sub_pos = world.capital_ships[ci].subsystem_world_pos(si);
                    let hit_r = world.capital_ships[ci].subsystems[si].radius + 4.5;
                    if segment_sphere_hit(prev_pos, next_pos, sub_pos, hit_r) {
                        damage_cruiser_subsystem(
                            world,
                            ci,
                            si,
                            proj.damage,
                            proj.owner_is_player,
                            state,
                            &mut pending_explosions,
                        );
                        hit_cruiser = true;
                        break;
                    }
                }
                if hit_cruiser {
                    break;
                }

                // Check Capital Ship shield bubble / main hull
                let local = world.capital_ships[ci].world_to_local(next_pos);
                let in_shield = world.capital_ships[ci].shield > 0.0
                    && (local.x / 115.0).powi(2)
                        + (local.y / 70.0).powi(2)
                        + (local.z / 235.0).powi(2)
                        <= 1.0;
                let in_hull = local.x.abs() < 86.0
                    && local.y.abs() < 46.0
                    && local.z.abs() < 212.0
                    && !world.capital_ships[ci].is_in_hangar(next_pos);

                if in_shield {
                    let ship = &mut world.capital_ships[ci];
                    ship.shield = (ship.shield - proj.damage).max(0.0);
                    ship.shield_regen_delay = 4.0;
                    ship.shield_flash = 0.28;
                    pending_explosions.push((next_pos, 10.0, ship.faction.color(), 0.42));
                    if proj.owner_is_player {
                        *state.hit_marker = 0.25;
                        state.sounds.push(SoundEvent::ShieldHit);
                    }
                    hit_cruiser = true;
                    break;
                } else if in_hull {
                    let ship = &mut world.capital_ships[ci];
                    ship.hull = (ship.hull - proj.damage * 0.5).max(0.0);
                    pending_explosions.push((next_pos, 12.0, [1.0, 0.56, 0.16, 1.0], 0.55));
                    if proj.owner_is_player {
                        *state.hit_marker = 0.25;
                        state.sounds.push(SoundEvent::HitConfirm);
                    }
                    hit_cruiser = true;
                    break;
                }
            }
            if hit_cruiser {
                continue;
            }
        }

        // 3. Check Starfighters
        let mut hit_entity = false;
        for s_idx in 0..world.starfighters.len() {
            let ship = &world.starfighters[s_idx];
            if !ship.alive || ship.faction == proj.faction {
                continue;
            }
            if proj.owner_is_player && ship.pilot == PilotKind::Player {
                continue;
            }
            let hit_r = if proj.kind == ProjectileKind::Turbolaser {
                12.0
            } else {
                8.5
            };
            if segment_sphere_hit(prev_pos, next_pos, ship.position, hit_r) {
                let is_player_ship = ship.pilot == PilotKind::Player;
                let victim_fac = ship.faction;
                let ship_pos = ship.position;
                let (shield_hit, killed) = world.starfighters[s_idx].take_damage(proj.damage);

                if is_player_ship {
                    *state.damage_flash = 0.42;
                    state.push_damage_direction(-proj.velocity);
                    if shield_hit {
                        state.sounds.push(SoundEvent::ShieldHit);
                    }
                }
                if proj.owner_is_player {
                    *state.hit_marker = 0.25;
                    state.sounds.push(if shield_hit {
                        SoundEvent::ShieldHit
                    } else {
                        SoundEvent::HitConfirm
                    });
                }

                if killed {
                    pending_explosions.push((ship_pos, 18.0, [1.0, 0.54, 0.14, 1.0], 0.95));
                    state.sounds.push(SoundEvent::Explosion);
                    state.penalize_faction(victim_fac, 2);
                    if proj.owner_is_player {
                        *state.player_kills += 1;
                        *state.kill_marker = 0.45;
                        state.push_score("STARFIGHTER DOWN", 150, proj.faction);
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
                    pending_explosions.push((next_pos, 3.2, proj.color, 0.26));
                }
                hit_entity = true;
                break;
            }
        }
        if hit_entity {
            continue;
        }

        // 4. Check Hover Tanks
        for t_idx in 0..world.hover_tanks.len() {
            let tank = &world.hover_tanks[t_idx];
            if !tank.alive || tank.faction == proj.faction {
                continue;
            }
            let center = tank.position + Vec3::new(0.0, 1.4, 0.0);
            if segment_sphere_hit(prev_pos, next_pos, center, 5.2) {
                let victim_fac = tank.faction;
                let (shield_hit, killed) = world.hover_tanks[t_idx].take_damage(proj.damage);
                if proj.owner_is_player {
                    *state.hit_marker = 0.25;
                    state.sounds.push(if shield_hit {
                        SoundEvent::ShieldHit
                    } else {
                        SoundEvent::HitConfirm
                    });
                }
                if killed {
                    pending_explosions.push((center, 14.0, [1.0, 0.50, 0.14, 1.0], 0.9));
                    state.sounds.push(SoundEvent::Explosion);
                    state.penalize_faction(victim_fac, 3);
                    if proj.owner_is_player {
                        *state.player_kills += 1;
                        *state.kill_marker = 0.45;
                        state.push_score("ARMOR DESTROYED", 175, proj.faction);
                        state.push_feed_parts(
                            &["PLAYER DESTROYED ", victim_fac.name(), " HOVER TANK"],
                            proj.faction,
                        );
                    }
                } else {
                    pending_explosions.push((next_pos, 2.8, proj.color, 0.25));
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
            for idx in 0..world.troopers.len() {
                let t = &world.troopers[idx];
                if !t.alive || t.in_ship_id.is_some() || t.faction == proj.faction {
                    continue;
                }
                let chest = t.position + Vec3::new(0.0, 1.05, 0.0);
                let hit_r = if proj.splash_radius > 0.0 { 1.6 } else { 1.15 };
                if segment_sphere_hit(prev_pos, next_pos, chest, hit_r) {
                    let is_player_victim = t.is_player;
                    let victim_fac = t.faction;
                    let victim_class = t.class.name();
                    let (shield_hit, killed) = world.troopers[idx].take_damage(proj.damage);

                    if is_player_victim {
                        *state.damage_flash = 0.36;
                        state.push_damage_direction(-proj.velocity);
                        if shield_hit {
                            state.sounds.push(SoundEvent::ShieldHit);
                        }
                    }
                    if proj.owner_is_player {
                        *state.hit_marker = 0.22;
                        state.sounds.push(if shield_hit {
                            SoundEvent::ShieldHit
                        } else {
                            SoundEvent::HitConfirm
                        });
                    }

                    if killed {
                        pending_explosions.push((chest, 2.4, [1.0, 0.52, 0.18, 1.0], 0.35));
                        if proj.owner_is_player {
                            *state.player_kills += 1;
                            *state.kill_marker = 0.4;
                            state.push_score("ELIMINATION", 100, proj.faction);
                            state.push_feed_parts(
                                &["PLAYER ELIMINATED ", victim_fac.name(), " ", victim_class],
                                proj.faction,
                            );
                        }
                    } else {
                        pending_explosions.push((next_pos, 0.9, proj.color, 0.16));
                    }

                    if proj.splash_radius > 0.0 {
                        apply_splash_damage(
                            world,
                            chest,
                            proj.splash_radius,
                            proj.damage * 0.65,
                            proj.faction,
                            proj.owner_is_player,
                            state,
                        );
                        pending_explosions.push((
                            chest,
                            proj.splash_radius,
                            [1.0, 0.50, 0.14, 1.0],
                            0.55,
                        ));
                        state.sounds.push(SoundEvent::Explosion);
                    }
                    hit_entity = true;
                    break;
                }
            }
            if hit_entity {
                continue;
            }
        }

        // 6. Check Tactical Fortification Structures
        if next_pos.y < 300.0 {
            let mut hit_prop = false;
            for prop in &world.structures {
                if prop.aabb.contains_point(next_pos) {
                    if proj.splash_radius > 0.0 {
                        apply_splash_damage(
                            world,
                            next_pos,
                            proj.splash_radius,
                            proj.damage,
                            proj.faction,
                            proj.owner_is_player,
                            state,
                        );
                        pending_explosions.push((
                            next_pos,
                            proj.splash_radius,
                            [1.0, 0.52, 0.14, 1.0],
                            0.55,
                        ));
                    } else {
                        pending_explosions.push((next_pos, 1.0, proj.color, 0.18));
                    }
                    hit_prop = true;
                    break;
                }
            }
            if hit_prop {
                continue;
            }
        }

        survivors.push(proj);
    }

    world.projectiles = survivors;
    for (pos, r, color, dur) in pending_explosions {
        world.spawn_explosion(pos, r, color, dur);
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
    pending_explosions: &mut Vec<(Vec3, f32, [f32; 4], f32)>,
) {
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
        *state.hit_marker = 0.28;
        state.sounds.push(SoundEvent::HitConfirm);
    }

    if just_destroyed {
        // Multi-burst colossal subsystem explosion!
        let offsets = [
            Vec3::ZERO,
            Vec3::new(14.0, 9.0, -10.0),
            Vec3::new(-12.0, 6.0, 12.0),
        ];
        for (i, off) in offsets.into_iter().enumerate() {
            pending_explosions.push((
                sub_pos + off,
                34.0 + (i as f32) * 8.0,
                [1.0, 0.56, 0.14, 1.0],
                1.35 + (i as f32) * 0.22,
            ));
        }
        state.sounds.push(SoundEvent::Explosion);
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
            pending_explosions.push((center, 88.0, [1.0, 0.62, 0.18, 1.0], 2.2));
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
        pending_explosions.push((sub_pos, 7.5, [1.0, 0.62, 0.20, 1.0], 0.35));
    }
}

fn apply_splash_damage(
    world: &mut World,
    center: Vec3,
    radius: f32,
    max_damage: f32,
    attacker_faction: Faction,
    by_player: bool,
    state: &mut MatchState<'_>,
) {
    for idx in 0..world.troopers.len() {
        let t = &world.troopers[idx];
        if !t.alive || t.in_ship_id.is_some() || t.faction == attacker_faction {
            continue;
        }
        let d = (t.position + Vec3::new(0.0, 1.0, 0.0)).distance(center);
        if d <= radius {
            let falloff = 1.0 - (d / radius) * 0.7;
            let dmg = max_damage * falloff;
            let is_player_victim = t.is_player;
            let victim_pos = t.position;
            let victim_fac = t.faction;
            let (_, killed) = world.troopers[idx].take_damage(dmg);
            if is_player_victim {
                *state.damage_flash = 0.35;
                state.push_damage_direction(center - victim_pos);
            }
            if by_player {
                *state.hit_marker = 0.25;
                if killed {
                    *state.player_kills += 1;
                    *state.kill_marker = 0.42;
                    state.push_score("ELIMINATION", 100, attacker_faction);
                    state.push_feed_parts(
                        &["PLAYER BLASTED ", victim_fac.name(), " TROOPER"],
                        attacker_faction,
                    );
                }
            }
        }
    }

    for tank in &mut world.hover_tanks {
        if !tank.alive || tank.faction == attacker_faction {
            continue;
        }
        let d = tank.position.distance(center);
        if d <= radius + 4.0 {
            let falloff = 1.0 - (d / (radius + 4.0)) * 0.6;
            tank.take_damage(max_damage * falloff);
        }
    }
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

    for cp in &mut world.command_posts {
        let mut van_count = 0i32;
        let mut dom_count = 0i32;
        let mut player_inside = false;

        for t in &world.troopers {
            if !t.alive || t.in_ship_id.is_some() {
                continue;
            }
            let dx = t.position.x - cp.position.x;
            let dz = t.position.z - cp.position.z;
            let dy = (t.position.y - cp.position.y).abs();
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
                        state.sounds.push(SoundEvent::CaptureTick);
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
                state.sounds.push(SoundEvent::CaptureComplete);
                if player_inside && cp.owner == Faction::Vanguard {
                    *state.player_captures += 1;
                    state.push_score("CP CAPTURED", 150, Faction::Vanguard);
                }
                state.push_feed_parts(&[cp.owner.name(), " CAPTURED ", cp.spec.name], cp.owner);
            }
        }
    }

    // Majority Command Post ticket bleed (holding 3+ posts bleeds opposing team!)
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

    let advantage = (van_posts - dom_posts).abs();
    if van_posts >= 3 && van_posts > dom_posts {
        *ticket_bleed_accum += dt * (advantage as f32) / 3.0;
        while *ticket_bleed_accum >= 1.0 {
            *ticket_bleed_accum -= 1.0;
            state.penalize_faction(Faction::Dominion, 1);
        }
    } else if dom_posts >= 3 && dom_posts > van_posts {
        *ticket_bleed_accum += dt * (advantage as f32) / 3.0;
        while *ticket_bleed_accum >= 1.0 {
            *ticket_bleed_accum -= 1.0;
            state.penalize_faction(Faction::Vanguard, 1);
        }
    }
}

/// Segment vs sphere intersection test for high-speed lasers & bolts.
#[inline]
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
