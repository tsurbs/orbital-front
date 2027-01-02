//! Player infantry movement, jetpack, dodge/jet-dash, stamina/heat/weapons,
//! secondary ordnance/abilities, vehicle boarding, class switching & progression unlocks.

use crate::controls::GameAction;
use crate::math::{PI, Quat, QuatExt, Vec2, Vec3, clamp, lerp};
use crate::platform::HapticCue;
use crate::platform::gamepad::{GamepadButton, ads_sensitivity_scale};
use crate::types::{
    AudioCue, AwardTier, DeathAttribution, Faction, InfantryClass, InputState, Key, KillFeedEntry,
    ScorePopup, SoundEvent, WeaponVariant,
};
use crate::world::{
    BoardingKind, LockTarget, MAX_SECONDARY_AMMO, Projectile, ProjectileKind, ProjectileSource,
    World,
};

use super::aim_assist::{
    AimAssistRemotes, AssistDomain, InfantryAssistParams, apply_bullet_magnetism,
    step_infantry_aim_assist,
};
use super::flight::{LockMode, damp, step_manual_target_lock, try_board_starfighter};
use super::scene_emit::update_trooper_legs_yaw;
use super::tank::try_board_hover_tank;
use super::{CAPTURE_ZONE_RADIUS, Simulation, shields, weapons};

#[inline(never)]
fn class_fire_params(class: InfantryClass) -> (f32, f32, f32) {
    const TABLE: [(f32, f32, f32); 7] = [
        (0.14, 0.072, 4.5),
        (0.095, 0.042, 5.5),
        (0.44, 0.20, 5.0),
        (0.36, 0.13, 3.5),
        (0.115, 0.055, 4.0),
        (0.082, 0.036, 8.0),
        (0.115, 0.056, shields::DOME_SHIELD_COOLDOWN),
    ];
    TABLE[class as usize]
}

struct WeaponSpec {
    kind: ProjectileKind,
    speed: f32,
    dmg: f32,
    splash: f32,
    ttl: f32,
    scale: [f32; 3],
    color: [f32; 4],
    sound: SoundEvent,
}

const SECONDARY_WEAPONS: [WeaponSpec; 4] = [
    WeaponSpec {
        kind: ProjectileKind::Grenade,
        speed: 36.0,
        dmg: 120.0,
        splash: 10.5,
        ttl: 1.8,
        scale: [0.6, 0.6, 0.6],
        color: [1.0, 0.62, 0.16, 1.0],
        sound: SoundEvent::MissileLaunch,
    },
    WeaponSpec {
        kind: ProjectileKind::Rocket,
        speed: 195.0,
        dmg: 165.0,
        splash: 11.0,
        ttl: 3.2,
        scale: [0.95, 0.95, 2.2],
        color: [1.0, 0.56, 0.15, 1.0],
        sound: SoundEvent::MissileLaunch,
    },
    WeaponSpec {
        kind: ProjectileKind::SniperBolt,
        speed: 540.0,
        dmg: 140.0,
        splash: 0.0,
        ttl: 2.4,
        scale: [0.9, 0.9, 3.6],
        color: [0.45, 1.0, 0.92, 1.0],
        sound: SoundEvent::SniperFire,
    },
    WeaponSpec {
        kind: ProjectileKind::EmpRocket,
        speed: 235.0,
        dmg: 125.0,
        splash: 8.5,
        ttl: 3.0,
        scale: [0.88, 0.88, 2.0],
        color: [0.24, 0.92, 1.0, 1.0],
        sound: SoundEvent::MissileLaunch,
    },
];

const fn player_secondary_weapon(class: InfantryClass) -> Option<&'static WeaponSpec> {
    match class {
        InfantryClass::Trooper => Some(&SECONDARY_WEAPONS[0]),
        InfantryClass::Heavy => Some(&SECONDARY_WEAPONS[1]),
        InfantryClass::Marksman => Some(&SECONDARY_WEAPONS[2]),
        InfantryClass::Jet => Some(&SECONDARY_WEAPONS[3]),
        InfantryClass::Engineer | InfantryClass::Infiltrator | InfantryClass::Aegis => None,
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn spawn_weapon_proj_splash(
    world: &mut World,
    position: Vec3,
    velocity: Vec3,
    faction: Faction,
    s: &WeaponSpec,
    dmg_mul: f32,
    splash_mul: f32,
    homing_target: Option<LockTarget>,
) {
    world.spawn_projectile(Projectile {
        position,
        origin: position,
        velocity,
        faction,
        kind: s.kind,
        owner_is_player: true,
        source: ProjectileSource::SelfPlayer,
        damage: s.dmg * dmg_mul,
        splash_radius: s.splash * splash_mul,
        ttl: s.ttl,
        max_ttl: s.ttl,
        scale: Vec3::from_array(s.scale),
        color: s.color,
        homing_target,
    });
}

pub(super) fn read_class_hotkey(input: &InputState, faction: Faction) -> Option<InfantryClass> {
    const KEYS: [Key; 6] = [
        Key::Num1,
        Key::Num2,
        Key::Num3,
        Key::Num4,
        Key::Num5,
        Key::Num6,
    ];
    let slot = KEYS.iter().position(|&k| input.just_pressed(k))?;
    Some(shields::class_for_slot(faction, slot))
}

impl Simulation {
    #[inline]
    pub fn is_class_unlocked(&self, class: InfantryClass) -> bool {
        match class {
            InfantryClass::Jet => {
                self.unlocked_jet || self.player_score >= class.unlock_threshold()
            }
            InfantryClass::Infiltrator | InfantryClass::Aegis => {
                self.unlocked_infiltrator || self.player_score >= class.unlock_threshold()
            }
            _ => true,
        }
    }

    #[inline(never)]
    pub(super) fn check_bonus_unlocks(&mut self, sounds: &mut Vec<AudioCue>) {
        let p_fac = self.world.player().faction;
        if !self.unlocked_jet && self.player_score >= InfantryClass::Jet.unlock_threshold() {
            self.unlocked_jet = true;
            self.control_alert_text = if p_fac == Faction::Dominion {
                "SIEGE JET UNLOCKED [5]"
            } else {
                "JET COMMANDO UNLOCKED [5]"
            };
            self.control_alert_timer = 3.2;
            AudioCue::push_ui_pitched(sounds, SoundEvent::CaptureComplete, 1.18);
            self.push_rumble_haptic(HapticCue::CpCapture);
        }
        if !self.unlocked_infiltrator
            && self.player_score >= InfantryClass::Infiltrator.unlock_threshold()
        {
            self.unlocked_infiltrator = true;
            self.control_alert_text = if p_fac == Faction::Dominion {
                "SHADOW INFILTRATOR UNLOCKED [6]"
            } else {
                "AEGIS WARDEN UNLOCKED [6]"
            };
            self.control_alert_timer = 3.2;
            AudioCue::push_ui_pitched(sounds, SoundEvent::CaptureComplete, 1.32);
            self.push_rumble_haptic(HapticCue::CpCapture);
        }
    }

    #[inline]
    pub fn active_weapon_variant(&self, class: InfantryClass) -> WeaponVariant {
        self.selected_weapon_variant[class.slot_index()]
    }

    #[inline]
    pub fn active_weapon_tier(&self, class: InfantryClass) -> AwardTier {
        AwardTier::from_mastery(self.class_mastery[class.slot_index()])
    }

    #[inline(never)]
    pub fn set_class_weapon(&mut self, class: InfantryClass, variant: WeaponVariant) {
        let ci = class.slot_index();
        self.selected_weapon_variant[ci] = variant;
        let p = self.world.player_mut();
        if p.class == class {
            p.weapon_variant = variant;
            p.spool_frac = 0.0;
            p.charge_frac = 0.0;
            p.burst_shots_left = 0;
            p.burst_shot_timer = 0.0;
        }
    }

    #[inline(never)]
    pub fn toggle_class_weapon(&mut self, class: InfantryClass) {
        let next = self.selected_weapon_variant[class.slot_index()].toggle();
        self.set_class_weapon(class, next);
    }

    #[inline(never)]
    pub(super) fn sync_class_mastery(&mut self, prev_score: u32, sounds: &mut Vec<AudioCue>) {
        if self.player_score <= prev_score {
            return;
        }
        let delta = self.player_score - prev_score;
        let ci = self.selected_class.slot_index();
        let prev_tier = AwardTier::from_mastery(self.class_mastery[ci]);
        self.class_mastery[ci] = self.class_mastery[ci].saturating_add(delta);
        let new_tier = AwardTier::from_mastery(self.class_mastery[ci]);
        if new_tier > prev_tier {
            let spec = weapons::weapon_spec(self.selected_class, self.selected_weapon_variant[ci]);
            self.upgrade_alert_text = weapons::upgrade_alert_for(spec, new_tier);
            self.upgrade_alert_timer = 3.8;
            AudioCue::push_ui_pitched(
                sounds,
                SoundEvent::CaptureComplete,
                if new_tier == AwardTier::Mk3 {
                    1.40
                } else {
                    1.24
                },
            );
        }
    }

    fn apply_live_class_if_on_foot(&mut self, class: InfantryClass, apply_live: bool) {
        if apply_live && self.world.player().alive && !self.world.player().in_vehicle() {
            let var = self.selected_weapon_variant[class.slot_index()];
            let p = self.world.player_mut();
            p.apply_class(class);
            p.weapon_variant = var;
        }
    }

    #[inline(never)]
    pub(super) fn try_select_class(&mut self, new_class: InfantryClass, apply_live: bool) {
        if !self.is_class_unlocked(new_class) {
            self.control_alert_text = match new_class {
                InfantryClass::Jet => {
                    if self.world.player().faction == Faction::Dominion {
                        "SIEGE JET LOCKED // 400 PTS"
                    } else {
                        "JET COMMANDO LOCKED // 400 PTS"
                    }
                }
                InfantryClass::Aegis => "AEGIS WARDEN LOCKED // 750 PTS",
                InfantryClass::Infiltrator => "SHADOW INFILTRATOR LOCKED // 750 PTS",
                _ => "",
            };
            self.control_alert_timer = 2.0;
            return;
        }
        let prev_class = self.selected_class;
        self.selected_class = new_class;
        self.apply_live_class_if_on_foot(new_class, apply_live);
        if new_class != prev_class {
            self.recon_overcharge_timer = 0.0;
            self.push_haptic(HapticCue::UiSelect);
        }
    }

    #[inline(never)]
    pub(super) fn cycle_unlocked_class(&mut self, step_dir: i32, apply_live: bool) {
        let faction = self.world.player().faction;
        let prev_class = self.selected_class;
        let idx = self.selected_class.slot_index() as i32;
        let n = 6i32;
        for k in 1..=n {
            let slot = (idx + step_dir * k).rem_euclid(n) as usize;
            let cand = shields::class_for_slot(faction, slot);
            if self.is_class_unlocked(cand) {
                self.selected_class = cand;
                self.apply_live_class_if_on_foot(cand, apply_live);
                if cand != prev_class {
                    self.push_haptic(HapticCue::UiSelect);
                }
                break;
            }
        }
    }

    #[inline(never)]
    pub(super) fn apply_resume_fire_guard(&mut self, min_cd: f32) {
        let (ship_id, tank_id) = {
            let p = self.world.player_mut();
            p.fire_cooldown = p.fire_cooldown.max(min_cd);
            (p.in_ship_id, p.in_tank_id)
        };
        if let Some(id) = ship_id
            && let Some(ship) = self.world.fighter_by_id_mut(id)
        {
            ship.fire_cooldown = ship.fire_cooldown.max(min_cd);
        }
        if let Some(id) = tank_id
            && let Some(tank) = self.world.tank_by_id_mut(id)
        {
            tank.fire_cooldown = tank.fire_cooldown.max(min_cd);
            tank.coax_cooldown = tank.coax_cooldown.max(min_cd);
        }
    }

    fn finish_vehicle_board(&mut self, is_hijack: bool, chassis_faction: Faction, is_tank: bool) {
        self.ground_lock.clear();
        if is_hijack {
            let p_fac = self.world.player().faction;
            self.record_vehicle_hijack(p_fac, chassis_faction, is_tank);
        }
        self.gamepad_sprint_latched = false;
        self.interact_prompt = None;
        self.push_haptic(HapticCue::VehicleBoard);
    }

    fn apply_infantry_hazard_damage(
        &mut self,
        dmg: f32,
        flash: f32,
        heavy_thresh: Option<f32>,
        hazard_label: &'static str,
        sounds: &mut Vec<AudioCue>,
    ) {
        let prev_shield = self.world.player().shield;
        let (shield_hit, killed) = self.world.player_mut().take_damage(dmg);
        let shield_broke = prev_shield > 0.0 && self.world.player().shield <= 0.0;
        self.damage_flash = self.damage_flash.max(flash);
        if shield_hit {
            AudioCue::push_ui(sounds, SoundEvent::ShieldHit);
        }
        if shield_broke {
            self.push_haptic(HapticCue::ShieldBreak);
        } else if heavy_thresh.is_some_and(|t| dmg >= t) {
            self.push_haptic(HapticCue::HeavyDamage);
        } else {
            self.push_rumble_haptic(HapticCue::LightDamage);
        }
        if killed {
            self.world.player_mut().respawn_timer = 3.5;
            self.death_info =
                DeathAttribution::new("HAZARD", hazard_label, Faction::Neutral, false, false);
        }
    }

    #[inline(never)]
    pub(super) fn step_player_infantry(
        &mut self,
        dt: f32,
        input: &InputState,
        kb_axis: Vec2,
        sounds: &mut Vec<AudioCue>,
    ) {
        // Check seamless boarding for both Starfighters & Hover Tanks (pick whichever is closer!)
        let (ship_cand, tank_cand, pick_tank) = {
            let p = self.world.player();
            let sc = self
                .world
                .find_boarding_candidate(p.position, p.aim_dir(), p.faction);
            let tc = self
                .world
                .find_tank_boarding_candidate(p.position, p.faction);
            let use_tank = match (tc, sc) {
                (Some(t), Some(s)) => {
                    let td = self.world.hover_tanks[t.tank_idx]
                        .position
                        .distance(p.position);
                    let sd = if s.kind == BoardingKind::TransferAlliedAi {
                        f32::MAX
                    } else {
                        self.world.starfighters[s.ship_idx]
                            .position
                            .distance(p.position)
                    };
                    td < sd
                }
                (Some(_), None) => true,
                _ => false,
            };
            (sc, tc, use_tank)
        };
        self.interact_prompt = if pick_tank {
            tank_cand.map(|c| c.kind.tank_prompt().to_string())
        } else if let Some(c) = ship_cand {
            let fclass = self.world.starfighters[c.ship_idx].class;
            Some(c.kind.fighter_prompt(fclass).to_string())
        } else if !self.world.arch.blast_doors.is_empty()
            && self
                .world
                .arch
                .nearest_triggerable_door(self.world.player().position, 10.5)
                .is_some()
        {
            Some("[E] CYCLE BLAST DOOR".to_string())
        } else {
            None
        };
        if self.controls.action_pressed(GameAction::Interact, input) {
            if pick_tank
                && let Some(cand) = tank_cand
                && try_board_hover_tank(&mut self.world, cand, sounds)
            {
                let chassis_fac = self.world.hover_tanks[cand.tank_idx].chassis_faction;
                self.finish_vehicle_board(
                    cand.kind == BoardingKind::HijackEnemy,
                    chassis_fac,
                    true,
                );
                return;
            } else if !pick_tank
                && let Some(cand) = ship_cand
                && try_board_starfighter(&mut self.world, cand, sounds)
            {
                let chassis_fac = self.world.starfighters[cand.ship_idx].chassis_faction;
                self.finish_vehicle_board(
                    cand.kind == BoardingKind::HijackEnemy,
                    chassis_fac,
                    false,
                );
                return;
            } else if let Some(d_idx) = self
                .world
                .arch
                .nearest_triggerable_door(self.world.player().position, 10.5)
                && self.world.arch.blast_doors[d_idx].trigger_open()
            {
                AudioCue::push_ui_pitched(sounds, SoundEvent::BlastDoor, 1.05);
            }
        }

        // Two-finger trackpad scroll or Xbox D-Pad L/R on foot: cycle unlocked class at friendly CP/hangar
        let can_switch_here = self.player_can_switch_class();
        if can_switch_here {
            let dpad_dir = i32::from(input.gamepad.pressed(GamepadButton::DpadRight))
                - i32::from(input.gamepad.pressed(GamepadButton::DpadLeft));
            if dpad_dir != 0 {
                self.cycle_unlocked_class(dpad_dir, true);
            }
        }
        if input.scroll_delta.abs() > 1e-4 {
            if can_switch_here {
                self.scroll_class_accum += input.scroll_delta;
                if self.scroll_class_accum.abs() >= 1.0 {
                    let step_dir = if self.scroll_class_accum > 0.0 { 1 } else { -1 };
                    self.scroll_class_accum = 0.0;
                    self.cycle_unlocked_class(step_dir, true);
                }
            } else if !self.first_person {
                self.cam_zoom_offset =
                    clamp(self.cam_zoom_offset - input.scroll_delta * 0.28, -1.2, 2.4);
            }
        }

        // Standard 4-pillar aim assist for Controller & Touch (strictly zeroed for Mouse & KB, PRD 060)
        let gp_move = self.controls.move_stick(input);
        let gp_look = self.controls.look_stick(input);

        let mdx = if input.has_precise_scroll && self.smooth_mouse_delta.x.abs() < 0.12 {
            0.0
        } else {
            self.smooth_mouse_delta.x
        };
        let mdy = if input.has_precise_scroll && self.smooth_mouse_delta.y.abs() < 0.12 {
            0.0
        } else {
            self.smooth_mouse_delta.y
        };
        self.recon_overcharge_timer = (self.recon_overcharge_timer - dt).max(0.0);
        let is_marksman = self.world.player().class == InfantryClass::Marksman;
        let (ads_scale, gp_ads_scale) = if is_marksman {
            let s = lerp(1.0, 0.34, self.ads_factor);
            (s, s)
        } else {
            (
                lerp(1.0, 0.58, self.ads_factor),
                ads_sensitivity_scale(self.ads_factor),
            )
        };
        let sens = self.look_sensitivity * ads_scale;
        let gp_sens = self.look_sensitivity * gp_ads_scale;
        let pitch_sign = if self.invert_flight_pitch || self.controls.invert_y {
            -1.0
        } else {
            1.0
        };

        let kb_fwd = (if input.is_down(Key::W) { 1.0 } else { 0.0 })
            - (if input.is_down(Key::S) { 1.0 } else { 0.0 });
        let kb_right = (if input.is_down(Key::D) { 1.0 } else { 0.0 })
            - (if input.is_down(Key::A) { 1.0 } else { 0.0 });
        let fwd_in = clamp(kb_fwd + gp_move.y, -1.0, 1.0);
        let right_in = clamp(kb_right + gp_move.x, -1.0, 1.0);
        let wants_aim = self.controls.action_down(GameAction::ZoomAds, input);
        let wants_fire = self.controls.action_down(GameAction::Fire, input);

        let raw_user_yaw = -mdx * 0.0026 * sens - gp_look.x * 2.45 * gp_sens * dt;
        let raw_user_pitch = (-mdy * 0.0026 * sens + gp_look.y * 1.85 * gp_sens * dt) * pitch_sign;
        let move_mag = Vec2::new(right_in, fwd_in).length();
        let look_mag = gp_look.length().max(Vec2::new(mdx, mdy).length() / 12.0);
        let assist = {
            let p = self.world.player();
            let aa_remotes = AimAssistRemotes {
                remotes: &self.mp.remotes,
                mp_time: self.mp.mp_time,
            };
            step_infantry_aim_assist(
                &self.world,
                aa_remotes,
                &mut self.aim_assist_state,
                InfantryAssistParams {
                    dt,
                    eligible: input.aim_assist_eligible(),
                    level: self.controls.aim_assist,
                    origin: p.eye_pos(),
                    aim_dir: p.aim_dir(),
                    cur_yaw: p.yaw,
                    cur_pitch: p.pitch,
                    faction: p.faction,
                    cruiser_idx: p.on_cruiser_hangar,
                    is_marksman,
                    ads_factor: self.ads_factor,
                    wants_aim,
                    is_firing: wants_fire,
                    move_mag,
                    look_mag,
                    user_yaw_delta: raw_user_yaw,
                    user_pitch_delta: raw_user_pitch,
                },
            )
        };

        let yaw_delta = -mdx * 0.0026 * sens * assist.slowdown
            - kb_axis.x * 2.0 * sens * dt
            - gp_look.x * 2.45 * gp_sens * assist.slowdown * dt
            + assist.yaw_delta;
        let pitch_delta = (-mdy * 0.0026 * sens * assist.slowdown
            + kb_axis.y * 1.6 * sens * dt
            + gp_look.y * 1.85 * gp_sens * assist.slowdown * dt)
            * pitch_sign
            + assist.pitch_delta;

        let mut fire_primary = false;
        let mut fire_charge = 0.0f32;
        let mut ambush_shot = false;
        let mut fire_secondary = false;
        let mut just_overheated = false;
        let mut did_dodge = false;
        let mut did_jet_dash = false;
        let mut jetpack_thrusting = false;
        let mut landing_impact = 0.0f32;
        let is_sprinting_now;
        let is_dodging_now;
        let is_aiming_now;
        let pressed_fire = self.controls.action_pressed(GameAction::Fire, input);
        let jump_pressed = self.controls.action_pressed(GameAction::JumpJet, input);
        let jump_down = self.controls.action_down(GameAction::JumpJet, input);
        let dodge_pressed = self.controls.action_pressed(GameAction::DodgeRoll, input);
        let secondary_pressed = self.controls.action_pressed(GameAction::Secondary, input);

        if self.controls.gamepad_pressed(GameAction::Sprint, input) {
            self.gamepad_sprint_latched = !self.gamepad_sprint_latched;
        }
        if fwd_in <= 0.1 || wants_aim || self.stamina <= 0.02 {
            self.gamepad_sprint_latched = false;
        }
        let wants_sprint =
            self.controls.action_down(GameAction::Sprint, input) || self.gamepad_sprint_latched;

        // Live Primary A/B weapon swap via mapped SwapWeapon ([R] / [Y]) at friendly CP / Hangar when cool
        if self.controls.action_pressed(GameAction::SwapWeapon, input)
            && self.player_can_switch_class()
        {
            let can_swap = {
                let p = self.world.player();
                !p.overheated && p.weapon_heat <= 0.25
            };
            if can_swap {
                let cls = self.world.player().class;
                self.toggle_class_weapon(cls);
                let next_var = self.active_weapon_variant(cls);
                self.control_alert_text = weapons::weapon_spec(cls, next_var).name;
                self.control_alert_timer = 1.8;
                self.ui_feedback(sounds);
            }
        }

        let active_class = self.world.player().class;
        let active_variant = self.active_weapon_variant(active_class);
        let active_tier = self.active_weapon_tier(active_class);
        let active_spec = weapons::weapon_spec(active_class, active_variant);

        let (pre_hangar, prev_grounded, pre_land_vy) = {
            let p = self.world.player();
            let (_, h) = self.world.support_surface_y(p.position);
            (h, p.grounded, p.velocity.y)
        };

        let (liq_kind, liq_level) = (self.world.map.liquid_kind, self.world.map.liquid_level);
        {
            let p = self.world.player_mut();
            p.weapon_variant = active_variant;
            p.fire_cooldown = (p.fire_cooldown - dt).max(0.0);
            p.secondary_cooldown = (p.secondary_cooldown - dt).max(0.0);
            p.hit_flash = (p.hit_flash - dt).max(0.0);
            p.spawn_invuln_timer = (p.spawn_invuln_timer - dt).max(0.0);
            p.cloak_timer = (p.cloak_timer - dt).max(0.0);
            shields::tick_riot_shield(p, dt);
            p.recoil_timer = (p.recoil_timer - dt).max(0.0);
            p.muzzle_flash_timer = (p.muzzle_flash_timer - dt).max(0.0);
            p.landing_squash = (p.landing_squash - dt * 4.5).max(0.0);
            p.last_loud_fire_timer = (p.last_loud_fire_timer - dt).max(0.0);

            let p_prof = crate::world::FactionProfile::for_faction(p.faction);
            if p.shield_regen_delay > 0.0 {
                p.shield_regen_delay -= dt;
            } else if p.shield < p.max_shield {
                p.shield = (p.shield + p_prof.shield_regen_rate * dt).min(p.max_shield);
            }

            let cool_rate = if p.overheated { 0.34 } else { 0.45 }
                * weapons::tier_cool_mul(active_tier)
                * p_prof.heat_cool_mul;
            p.weapon_heat = (p.weapon_heat - cool_rate * dt).max(0.0);
            if p.overheated && p.weapon_heat <= 0.12 {
                p.overheated = false;
            }

            p.yaw += yaw_delta;
            p.pitch = clamp(p.pitch + pitch_delta, -1.28, 1.28);
            p.aiming = wants_aim;
            p.sprinting = wants_sprint && fwd_in > 0.1 && !p.aiming && self.stamina > 0.02;
            is_aiming_now = p.aiming;
            is_sprinting_now = p.sprinting;

            let fwd = p.forward_horizontal();
            let right = p.right_horizontal();
            let raw_wish = fwd * fwd_in + right * right_in;
            let wish_len = raw_wish.length();
            let move_wish = if wish_len > 1.0 {
                raw_wish / wish_len
            } else {
                raw_wish
            };
            let is_jet = p.class == InfantryClass::Jet;

            // Grounded combat dodge roll OR airborne Jet-Dash on C / LB / B
            if dodge_pressed && p.dodge_timer <= 0.0 {
                let dir = if move_wish.length_squared() > 1e-4 {
                    move_wish.normalize_or_zero()
                } else {
                    fwd
                };
                if p.grounded {
                    p.dodge_timer = 0.42;
                    did_dodge = true;
                    p.dodge_dir = dir;
                } else if is_jet && p.jet_fuel >= 0.22 && self.stamina >= 0.22 {
                    p.dodge_timer = 0.30;
                    p.jet_fuel = (p.jet_fuel - 0.22).max(0.0);
                    p.velocity.y = p.velocity.y.max(1.8);
                    did_jet_dash = true;
                    p.dodge_dir = dir;
                }
            }
            let air_jet_dashing = p.dodge_timer > 0.0 && !p.grounded && is_jet;
            is_dodging_now = p.dodge_timer > 0.0;

            let (dash_base, dash_peak, _) = shields::jet_dash_params(p.faction);
            let (horiz_vel, accel_rate) = if air_jet_dashing {
                p.dodge_timer = (p.dodge_timer - dt).max(0.0);
                let u = clamp(1.0 - p.dodge_timer / 0.30, 0.0, 1.0);
                let burst = dash_base + dash_peak * (u * PI).sin();
                (p.dodge_dir * burst, 28.0)
            } else if p.dodge_timer > 0.0 {
                p.dodge_timer = (p.dodge_timer - dt).max(0.0);
                let u = clamp(1.0 - p.dodge_timer / 0.42, 0.0, 1.0);
                let burst = 11.0 + 13.5 * (u * PI).sin();
                (p.dodge_dir * burst, 22.0)
            } else {
                let rate = if p.grounded {
                    if move_wish.length_squared() > 1e-4 {
                        18.0
                    } else {
                        14.5
                    }
                } else if is_jet {
                    10.5
                } else {
                    4.8
                };
                let wading = matches!(
                    liq_kind,
                    crate::terrain_math::LiquidKind::Water
                        | crate::terrain_math::LiquidKind::IceWater
                ) && liq_level.is_some_and(|ly| p.position.y < ly - 0.12);
                let speed_mul = if wading { 0.78 } else { 1.0 };
                (move_wish * (p.move_speed() * speed_mul), rate)
            };

            let h_blend = clamp(dt * accel_rate, 0.0, 1.0);
            p.velocity.x = lerp(p.velocity.x, horiz_vel.x, h_blend);
            p.velocity.z = lerp(p.velocity.z, horiz_vel.z, h_blend);

            // Coyote time (0.12s) + Jump buffer (0.12s) + Jet-hop / Jet Specialist flight (`Space` / `A`)
            if p.grounded {
                p.coyote_timer = 0.12;
                p.air_time = 0.0;
            } else {
                p.coyote_timer = (p.coyote_timer - dt).max(0.0);
                p.air_time += dt;
            }
            if jump_pressed {
                p.jump_buffer = 0.12;
            } else {
                p.jump_buffer = (p.jump_buffer - dt).max(0.0);
            }

            let (fuel_floor, climb_acc, climb_cap, burn_rate, recharge_rate) = if is_jet {
                (0.02, 42.0, 16.0, 0.30, 0.95)
            } else {
                (0.05, 34.0, 12.5, 0.85, 0.55)
            };
            p.jet_active = air_jet_dashing;
            if p.jump_buffer > 0.0 && p.coyote_timer > 0.0 {
                p.velocity.y = if is_jet { 11.8 } else { 10.5 };
                p.grounded = false;
                p.coyote_timer = 0.0;
                p.jump_buffer = 0.0;
                p.air_time = 0.0;
            } else if jump_down
                && !p.grounded
                && (p.velocity.y < 6.0 || p.air_time > 0.14 || is_jet)
                && p.jet_fuel > fuel_floor
            {
                p.velocity.y = (p.velocity.y + climb_acc * dt).min(climb_cap);
                p.jet_fuel = (p.jet_fuel - burn_rate * dt).max(0.0);
                p.jet_active = true;
                jetpack_thrusting = true;
            } else if p.grounded {
                p.jet_fuel = (p.jet_fuel + recharge_rate * dt).min(1.0);
            }

            // Gravity (reduced briefly during horizontal mid-air Jet-Dash; CCD resolved via physics)
            p.velocity.y -= if air_jet_dashing { 8.0 } else { 24.0 } * dt;
            p.on_cruiser_hangar = pre_hangar;

            let (_, _, sec_cd) = class_fire_params(p.class);
            // Primary weapon trigger state machine (spool, ADS charge, bursts, semi-auto, auto; LMB/F/RT)
            let trig = weapons::step_player_trigger(
                dt,
                active_spec,
                active_tier,
                wants_fire,
                pressed_fire,
                p.aiming,
                p.overheated,
                &mut p.fire_cooldown,
                &mut p.spool_frac,
                &mut p.charge_frac,
                &mut p.burst_shots_left,
                &mut p.burst_shot_timer,
                &mut self.spool_audio_timer,
            );
            if trig.emit_spool_cue {
                AudioCue::push_ui_pitched(sounds, SoundEvent::WeaponSpool, trig.spool_pitch);
            }
            if trig.fire_now {
                fire_primary = true;
                fire_charge = trig.charge_used;
                if p.burst_shots_left == 0 {
                    p.fire_cooldown *= p_prof.rof_cd_mul;
                }
                if p.cloak_timer > 0.0 {
                    ambush_shot = true;
                    p.cloak_timer = 0.0;
                }
                if !active_spec.suppressed {
                    p.last_loud_fire_timer = 3.0;
                }
                if active_spec.behavior == weapons::FireBehavior::TwinAlternating {
                    p.gun_side = -p.gun_side;
                }
                p.spawn_invuln_timer = 0.0;
                p.recoil_timer = 0.12;
                p.muzzle_flash_timer = 0.055;
                p.weapon_heat = (p.weapon_heat + active_spec.heat).min(1.0);
                if !p.overheated && p.weapon_heat >= 0.99 {
                    p.overheated = true;
                    just_overheated = true;
                }
            }

            // Secondary ability (Q, G, or Xbox RB)
            if secondary_pressed && p.secondary_cooldown <= 0.0 && p.ammo > 0 {
                fire_secondary = true;
                p.spawn_invuln_timer = 0.0;
                p.secondary_cooldown = sec_cd;
                p.ammo = (p.ammo - 1).max(0);
            }
        }

        // Unified CCD + steep-slope contour slide + 4-pass solid world/vehicle/hangar solver
        let (pre_pos, pre_vel) = {
            let p = self.world.player();
            (p.position, p.velocity)
        };
        let mv = crate::physics::move_and_slide_infantry(
            &self.world,
            pre_pos,
            pre_vel,
            dt,
            0.65,
            1.85,
            prev_grounded,
            1150.0,
        );
        if just_overheated {
            self.push_haptic(HapticCue::WeaponOverheat);
        }
        let mut hard_landing = false;
        let mut fall_dmg = 0.0f32;
        {
            let p = self.world.player_mut();
            p.position = mv.position;
            p.velocity = mv.velocity;
            p.on_cruiser_hangar = mv.on_cruiser_hangar;
            if mv.grounded {
                if !prev_grounded && pre_land_vy < -3.5 {
                    landing_impact = clamp((-pre_land_vy - 3.5) / 14.0, 0.15, 1.0);
                    p.landing_squash = p.landing_squash.max(landing_impact);
                    if pre_land_vy <= -11.0 {
                        hard_landing = true;
                    }
                    if pre_land_vy < -24.0 {
                        fall_dmg = (-pre_land_vy - 24.0) * 6.0;
                    }
                }
                p.grounded = true;
                p.air_time = 0.0;
            } else {
                p.grounded = false;
            }

            let horiz_speed = Vec2::new(p.velocity.x, p.velocity.z).length();
            if p.grounded {
                p.walk_phase += horiz_speed * dt * 1.15;
            }
            update_trooper_legs_yaw(p, dt);
        }
        if fall_dmg > 0.0 {
            self.apply_infantry_hazard_damage(fall_dmg, 0.42, Some(24.0), "FALL IMPACT", sounds);
        } else if hard_landing {
            self.push_haptic(HapticCue::HardLanding);
        }

        // One-shot CombatAlert upon boarding the enemy Capital Cruiser (PRD 024)
        if let Some(ci) = mv.on_cruiser_hangar {
            let p_fac = self.world.player().faction;
            if !self.boarded_enemy_cruiser_alerted
                && self
                    .world
                    .capital_ships
                    .get(ci)
                    .is_some_and(|c| c.faction != p_fac)
            {
                self.boarded_enemy_cruiser_alerted = true;
                self.control_alert_text = if p_fac == Faction::Dominion {
                    "BOARDED VCS RESOLUTE // SABOTAGE CORES"
                } else {
                    "BOARDED IDS SOVEREIGN // SABOTAGE CORES"
                };
                self.control_alert_timer = 4.0;
                AudioCue::push_ui_pitched(sounds, SoundEvent::CaptureComplete, 1.12);
            }
        } else {
            self.boarded_enemy_cruiser_alerted = false;
        }

        // Molten Lava environmental hazard for infantry on foot (`28 HP/s`; Hover Tanks & Jetpacks clear!)
        if self.world.map.liquid_kind == crate::terrain_math::LiquidKind::Lava
            && let Some(liq_y) = self.world.map.liquid_level
        {
            let in_lava = {
                let p = self.world.player();
                p.alive && !p.in_vehicle() && p.position.y < liq_y + 0.35
            };
            if in_lava {
                self.apply_infantry_hazard_damage(28.0 * dt, 0.28, None, "LAVA POOL", sounds);
            }
        }

        if landing_impact > 0.0 {
            self.cam_rig.landing_dip = self.cam_rig.landing_dip.max(landing_impact * 0.18);
        }

        // Friendly Command Post / Cruiser Hangar field-heal (+10 HP/s) & ordnance resupply (+1 / 6s)
        if self.player_in_friendly_supply_zone() {
            let p = self.world.player_mut();
            p.health = (p.health + 10.0 * dt).min(p.max_health);
            if p.ammo < MAX_SECONDARY_AMMO {
                p.resupply_timer += dt;
                if p.resupply_timer >= 6.0 {
                    p.resupply_timer -= 6.0;
                    p.ammo = (p.ammo + 1).min(MAX_SECONDARY_AMMO);
                }
            } else {
                p.resupply_timer = 0.0;
            }
        } else {
            self.world.player_mut().resupply_timer = 0.0;
        }

        // Update infantry stamina and ADS transition smoothly outside mutable player borrow
        if did_dodge {
            self.stamina = (self.stamina - 0.32).max(0.0);
            self.push_rumble_haptic(HapticCue::DashBurst);
        } else if did_jet_dash {
            self.stamina = (self.stamina - 0.25).max(0.0);
            AudioCue::push_ui_pitched(sounds, SoundEvent::MissileLaunch, 1.45);
            self.push_rumble_haptic(HapticCue::DashBurst);
        } else if jetpack_thrusting {
            self.push_rumble_haptic(HapticCue::JetpackPulse);
        }
        if is_sprinting_now {
            self.stamina = (self.stamina - 0.26 * dt).max(0.0);
        } else if !is_dodging_now {
            self.stamina = (self.stamina + 0.34 * dt).min(1.0);
        }
        let target_ads = if is_aiming_now { 1.0 } else { 0.0 };
        self.ads_factor = damp(self.ads_factor, target_ads, 12.0, dt);

        // Explicit manual [X] target lock & calibrated lock-on progression for Infantry (PRD 032)
        {
            let (eye, aim_dir, fac, cruiser_idx) = {
                let p = self.world.player();
                (p.eye_pos(), p.aim_dir(), p.faction, p.on_cruiser_hangar)
            };
            if step_manual_target_lock(
                dt,
                &self.world,
                eye,
                aim_dir,
                fac,
                LockMode::Infantry { cruiser_idx },
                self.controls.action_pressed(GameAction::TargetLock, input),
                &mut self.ground_lock,
                sounds,
            ) {
                self.push_haptic(HapticCue::TargetLock);
            }
        }

        if fire_primary {
            let (faction, eye_pos, base_aim, right_h, muzzle, airborne, cruiser_idx) = {
                let p = self.world.player();
                let scoped_marksman = p.class == InfantryClass::Marksman && self.ads_factor > 0.65;
                let aim = if scoped_marksman {
                    let aim_pitch = clamp(p.pitch + self.cam_rig.recoil_pitch, -1.32, 1.32);
                    Quat::from_euler_yxz(p.yaw, aim_pitch, 0.0).forward()
                } else {
                    p.aim_dir()
                };
                let right_h = p.right_horizontal();
                let eye = p.eye_pos();
                let muzzle = if scoped_marksman {
                    eye + aim * 0.7
                } else {
                    let side_off = if active_spec.behavior == weapons::FireBehavior::TwinAlternating
                    {
                        0.28 * p.gun_side
                    } else {
                        0.24
                    };
                    eye + right_h * side_off + aim * 0.7
                };
                (
                    p.faction,
                    eye,
                    aim,
                    right_h,
                    muzzle,
                    !p.grounded,
                    p.on_cruiser_hangar,
                )
            };
            // Pillar 4: Subtle bullet magnetism for direct-fire primary weapons on controller/touch ONLY
            let aim = if active_spec.gravity == 0.0 {
                let aa_remotes = AimAssistRemotes {
                    remotes: &self.mp.remotes,
                    mp_time: self.mp.mp_time,
                };
                apply_bullet_magnetism(
                    &self.world,
                    aa_remotes,
                    input.aim_assist_eligible(),
                    self.controls.aim_assist,
                    eye_pos,
                    muzzle,
                    base_aim,
                    faction,
                    AssistDomain::Infantry { cruiser_idx },
                    is_marksman,
                    self.ads_factor,
                )
            } else {
                base_aim
            };
            self.fire_bloom = (self.fire_bloom + active_spec.recoil_bloom).min(1.0);
            self.cam_rig.recoil_pitch =
                (self.cam_rig.recoil_pitch + active_spec.recoil_pitch).min(0.085);

            let seed_bits = self.time.to_bits().wrapping_mul(0x9E37_79B9)
                ^ (self.world.projectiles.len() as u32).wrapping_mul(0x85EB_CA6B);
            let cue = weapons::spawn_weapon_shots(
                &mut self.world,
                active_spec,
                active_tier,
                faction,
                true,
                muzzle,
                aim,
                right_h,
                self.ads_factor,
                self.fire_bloom,
                airborne,
                ambush_shot,
                fire_charge,
                seed_bits,
            );
            sounds.push(cue);
            if active_spec.is_heavy_shot() {
                self.push_haptic(HapticCue::HeavyShot);
            } else {
                self.push_rumble_haptic(HapticCue::PrimaryShot);
            }
        }

        if fire_secondary {
            self.fire_player_secondary(sounds);
        }
    }

    #[inline(never)]
    fn fire_player_secondary(&mut self, sounds: &mut Vec<AudioCue>) {
        let (class, faction, aim, pos, muzzle) = {
            let p = self.world.player();
            let aim = p.aim_dir();
            (p.class, p.faction, aim, p.position, p.eye_pos() + aim * 0.8)
        };
        if class == InfantryClass::Engineer {
            for ship in &mut self.world.starfighters {
                if ship.alive && ship.faction == faction && ship.position.distance(pos) < 32.0 {
                    ship.repair(130.0);
                }
            }
            for tank in &mut self.world.hover_tanks {
                if tank.alive && tank.faction == faction && tank.position.distance(pos) < 32.0 {
                    tank.repair(130.0);
                }
            }
            for t in &mut self.world.troopers {
                if t.alive && t.faction == faction && t.position.distance(pos) < 20.0 {
                    t.health = (t.health + 55.0).min(t.max_health);
                    t.shield = t.max_shield;
                }
            }
            // Friendly Engineer interior subsystem core repair (PRD 024)
            let mut repaired_core: Option<Vec3> = None;
            if let Some(ci) = self.world.player().on_cruiser_hangar
                && let Some(cruiser) = self.world.capital_ships.get_mut(ci)
                && cruiser.faction == faction
            {
                for si in 0..cruiser.subsystems.len() {
                    let cpos = cruiser.internal_subsystem_world_pos_idx(si);
                    if cpos.distance(pos) <= 13.5 {
                        let sub = &mut cruiser.subsystems[si];
                        if !sub.destroyed && sub.health < sub.max_health {
                            sub.health = (sub.health + 220.0).min(sub.max_health);
                            cruiser.hull = (cruiser.hull + 120.0).min(cruiser.max_hull);
                            if si == 0 {
                                cruiser.shield = (cruiser.shield + 120.0).min(cruiser.max_shield);
                            }
                            repaired_core = Some(cpos);
                        } else if sub.destroyed && !cruiser.destroyed_notified {
                            sub.destroyed = false;
                            sub.health = sub.max_health * 0.35;
                            cruiser.hull = (cruiser.hull + 200.0).min(cruiser.max_hull);
                            repaired_core = Some(cpos);
                        }
                    }
                }
            }
            if let Some(cpos) = repaired_core {
                self.push_player_score_popup("CORE REPAIRED", 50, faction);
                self.world
                    .spawn_explosion(cpos, 5.5, [0.22, 1.0, 0.78, 1.0], 0.55);
                AudioCue::push_ui_pitched(sounds, SoundEvent::CaptureComplete, 1.26);
            }
            self.world.spawn_explosion(
                pos + Vec3::new(0.0, 1.2, 0.0),
                6.0,
                [0.25, 1.0, 0.72, 1.0],
                0.45,
            );
            AudioCue::push_ui(sounds, SoundEvent::CaptureTick);
            self.push_rumble_haptic(HapticCue::OrdnanceLaunch);
        } else if class == InfantryClass::Aegis {
            let owner_id = self.world.player().id;
            shields::deploy_dome_shield(&mut self.world, owner_id, faction, pos, true);
            let tint = if faction == Faction::Dominion {
                [1.0, 0.28, 0.28, 0.85]
            } else {
                [0.24, 0.88, 1.0, 0.85]
            };
            self.world
                .spawn_explosion(pos + Vec3::new(0.0, 1.0, 0.0), 4.6, tint, 0.42);
            AudioCue::push_ui_pitched(sounds, SoundEvent::ShieldHit, 0.82);
            self.push_rumble_haptic(HapticCue::OrdnanceLaunch);
        } else if class == InfantryClass::Infiltrator {
            self.world.player_mut().cloak_timer = crate::world::MAX_CLOAK_DURATION;
            self.world.spawn_explosion(
                pos + Vec3::new(0.0, 1.1, 0.0),
                2.2,
                [0.35, 0.85, 1.0, 0.7],
                0.28,
            );
            AudioCue::push_ui_pitched(sounds, SoundEvent::ShieldHit, 1.38);
            self.push_rumble_haptic(HapticCue::OrdnanceLaunch);
        } else if let Some(spec) = player_secondary_weapon(class) {
            if class == InfantryClass::Marksman {
                let pm = self.world.player_mut();
                pm.shield = pm.max_shield;
                pm.weapon_heat = 0.0;
                pm.overheated = false;
                self.recon_overcharge_timer = 4.5;
            }
            let vel = aim * spec.speed
                + if class == InfantryClass::Trooper {
                    Vec3::Y * 9.5
                } else {
                    Vec3::ZERO
                };
            let homing = if matches!(class, InfantryClass::Heavy | InfantryClass::Jet)
                && self.ground_lock.is_locked()
            {
                self.ground_lock.target
            } else {
                None
            };
            let splash_mul = if class == InfantryClass::Jet {
                shields::jet_dash_params(faction).2
            } else {
                1.0
            };
            spawn_weapon_proj_splash(
                &mut self.world,
                muzzle,
                vel,
                faction,
                spec,
                1.0,
                splash_mul,
                homing,
            );
            AudioCue::push_ui(sounds, spec.sound);
            self.push_dual_haptic(HapticCue::HeavyShot, HapticCue::OrdnanceLaunch);
        }
    }

    #[inline(never)]
    pub(super) fn push_player_score_popup(
        &mut self,
        text: &'static str,
        points: i32,
        faction: Faction,
    ) {
        self.player_score = self.player_score.saturating_add(points as u32);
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

    #[inline(never)]
    pub(super) fn record_vehicle_hijack(
        &mut self,
        player_faction: Faction,
        chassis_faction: Faction,
        is_tank: bool,
    ) {
        self.push_player_score_popup(
            if is_tank {
                "TANK HIJACKED"
            } else {
                "SHIP HIJACKED"
            },
            75,
            player_faction,
        );
        let mut text = String::with_capacity(42);
        text.push_str("PLAYER HIJACKED ");
        text.push_str(chassis_faction.name());
        text.push_str(if is_tank {
            " HOVER TANK"
        } else {
            " STARFIGHTER"
        });
        self.kill_feed.push(KillFeedEntry {
            text,
            faction: player_faction,
            age_sec: 0.0,
        });
        while self.kill_feed.len() > 4 {
            self.kill_feed.remove(0);
        }
    }

    #[inline(never)]
    fn player_in_friendly_zone(&self, cp_radius: f32) -> bool {
        let player = self.world.player();
        if !player.alive {
            return false;
        }
        let near_cp = self.world.command_posts.iter().any(|cp| {
            cp.owner == player.faction && {
                let dx = player.position.x - cp.position.x;
                let dz = player.position.z - cp.position.z;
                let dy = (player.position.y - cp.position.y).abs();
                dx * dx + dz * dz <= cp_radius * cp_radius && dy < 14.0
            }
        });
        let in_hangar = player
            .on_cruiser_hangar
            .and_then(|ci| self.world.capital_ships.get(ci))
            .is_some_and(|c| c.faction == player.faction);
        near_cp || in_hangar
    }

    pub(super) fn player_can_switch_class(&self) -> bool {
        self.player_in_friendly_zone(34.0)
    }

    pub(super) fn player_in_friendly_supply_zone(&self) -> bool {
        self.player_in_friendly_zone(CAPTURE_ZONE_RADIUS)
    }
}
