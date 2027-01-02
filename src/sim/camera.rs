//! Spring-damped third-person, first-person, ADS, Marksman 3.0x optical scope,
//! vehicle, starfighter, respawn-preview, and title-orbit camera rig.

use crate::math::{Quat, QuatExt, Vec2, Vec3, Vec3Swizzles, clamp, lerp, smoothstep};
use crate::types::{GamePhase, InfantryClass, ORBITAL_SPAWN_ID};
use crate::world::World;

use super::Simulation;
use super::flight::{damp, damp_vec3};

/// Spring-damped stateful camera rig for silky infantry & starfighter feel (PRD 008).
#[derive(Debug, Clone, Copy)]
pub(super) struct CameraRig {
    pub initialized: bool,
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub fov_deg: f32,
    pub chase_bank: f32,
    pub landing_dip: f32,
    pub recoil_pitch: f32,
    pub cam_mode: u8,
    pub was_first_person: bool,
    pub last_anchor_pos: Vec3,
    pub last_anchor_yaw: f32,
    pub last_anchor_pitch: f32,
}

impl Default for CameraRig {
    fn default() -> Self {
        Self {
            initialized: false,
            eye: Vec3::ZERO,
            target: Vec3::NEG_Z,
            up: Vec3::Y,
            fov_deg: 65.0,
            chase_bank: 0.0,
            landing_dip: 0.0,
            recoil_pitch: 0.0,
            cam_mode: 0,
            was_first_person: false,
            last_anchor_pos: Vec3::ZERO,
            last_anchor_yaw: 0.0,
            last_anchor_pitch: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CameraOverride {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub fov_deg: f32,
    pub reentry_intensity: f32,
    pub speed_factor: f32,
    pub damage_flash: f32,
}

impl CameraOverride {
    #[inline]
    fn cinematic(eye: Vec3, target: Vec3, fov_deg: f32) -> Self {
        Self {
            eye,
            target,
            up: Vec3::Y,
            fov_deg,
            reentry_intensity: 0.0,
            speed_factor: 0.0,
            damage_flash: 0.0,
        }
    }
}

#[inline(never)]
fn pull_camera_from_walls(world: &World, pivot: Vec3, eye: Vec3) -> Vec3 {
    let frac = world.raycast_camera_fraction(pivot, eye);
    if frac < 0.999 {
        pivot.lerp(eye, frac)
    } else {
        eye
    }
}

#[inline(never)]
fn clamp_camera_above_terrain(world: &World, eye: &mut Vec3, clearance: f32) {
    let min_y = world.terrain.height(&world.map, eye.x, eye.z) + clearance;
    if eye.y < min_y {
        eye.y = min_y;
    }
}

impl Simulation {
    /// Computes the active audio listener frame `(position, right_axis)` from the piloted
    /// starfighter, hover tank, or infantry player heading.
    pub fn listener_frame(&self) -> (Vec3, Vec3) {
        let p = self.world.player();
        if let Some(ship_id) = p.in_ship_id
            && let Some(ship) = self.world.fighter_by_id(ship_id)
        {
            return (ship.position, ship.rotation.right().normalize_or_zero());
        }
        if let Some(tank_id) = p.in_tank_id
            && let Some(tank) = self.world.tank_by_id(tank_id)
        {
            let (s, c) = tank.turret_yaw.sin_cos();
            return (
                tank.position + Vec3::new(0.0, 2.4, 0.0),
                Vec3::new(c, 0.0, -s),
            );
        }
        (p.eye_pos(), p.right_horizontal())
    }

    pub(super) fn player_camera_mode(&self) -> u8 {
        if self.game_phase == GamePhase::Respawn {
            return 3;
        }
        let p = self.world.player();
        if p.in_ship_id.is_some() {
            1
        } else if p.in_tank_id.is_some() {
            2
        } else {
            0
        }
    }

    pub(super) fn player_camera_anchor(&self) -> (Vec3, f32, f32) {
        let p = self.world.player();
        if let Some(ship_id) = p.in_ship_id
            && let Some(ship) = self.world.fighter_by_id(ship_id)
        {
            (ship.position, ship.yaw, ship.pitch)
        } else if let Some(tank_id) = p.in_tank_id
            && let Some(tank) = self.world.tank_by_id(tank_id)
        {
            (tank.position, tank.turret_yaw, tank.turret_pitch)
        } else {
            (p.position, p.yaw, p.pitch)
        }
    }

    #[inline(never)]
    pub(super) fn update_camera_spring(&mut self, dt: f32) {
        self.cam_rig.landing_dip = damp(self.cam_rig.landing_dip, 0.0, 11.0, dt);
        self.cam_rig.recoil_pitch = damp(self.cam_rig.recoil_pitch, 0.0, 12.0, dt);

        if matches!(
            self.game_phase,
            GamePhase::Title | GamePhase::Lobby | GamePhase::Campaign
        ) {
            self.cam_rig.initialized = false;
            return;
        }

        let cam_mode = self.player_camera_mode();
        let mode_changed = !self.cam_rig.initialized
            || self.cam_rig.cam_mode != cam_mode
            || self.cam_rig.was_first_person != self.first_person;

        let (anchor_pos, anchor_yaw, anchor_pitch) = self.player_camera_anchor();

        if let Some(ship_id) = self.world.player().in_ship_id
            && let Some(ship) = self.world.fighter_by_id(ship_id)
        {
            let want_bank = ship.visual_bank * 0.22;
            self.cam_rig.chase_bank = if mode_changed {
                want_bank
            } else {
                damp(self.cam_rig.chase_bank, want_bank, 9.0, dt)
            };
        }

        let want = self.compute_instant_camera();
        if mode_changed
            || (cam_mode == 3 && self.cam_rig.eye.distance_squared(want.eye) > 810_000.0)
        {
            self.cam_rig.eye = want.eye;
            self.cam_rig.target = want.target;
            self.cam_rig.up = want.up;
            self.cam_rig.fov_deg = want.fov_deg;
        } else if cam_mode == 3 {
            self.cam_rig.eye = damp_vec3(self.cam_rig.eye, want.eye, 5.5, dt);
            if want.eye.y < 1000.0 {
                let min_y = self
                    .world
                    .map
                    .terrain_height(self.cam_rig.eye.x, self.cam_rig.eye.z)
                    + 28.0;
                if self.cam_rig.eye.y < min_y {
                    self.cam_rig.eye.y = min_y;
                }
            }
            self.cam_rig.target = damp_vec3(self.cam_rig.target, want.target, 6.5, dt);
            self.cam_rig.up = Vec3::Y;
            self.cam_rig.fov_deg = damp(self.cam_rig.fov_deg, want.fov_deg, 8.0, dt);
        } else if cam_mode == 1 {
            let eye_rate = if self.first_person { 40.0 } else { 14.0 };
            self.cam_rig.eye = damp_vec3(self.cam_rig.eye, want.eye, eye_rate, dt);
            if !self.first_person
                && let Some(ship_id) = self.world.player().in_ship_id
                && let Some(ship) = self.world.fighter_by_id(ship_id)
            {
                let pivot = ship.position + Vec3::Y * 1.5;
                self.cam_rig.eye = pull_camera_from_walls(&self.world, pivot, self.cam_rig.eye);
                if self.cam_rig.eye.y < 1400.0 {
                    clamp_camera_above_terrain(&self.world, &mut self.cam_rig.eye, 2.2);
                }
            }
            self.cam_rig.target = damp_vec3(self.cam_rig.target, want.target, 20.0, dt);
            self.cam_rig.up = damp_vec3(self.cam_rig.up, want.up, 10.0, dt).normalize_or_zero();
            self.cam_rig.fov_deg = damp(self.cam_rig.fov_deg, want.fov_deg, 8.0, dt);
        } else if cam_mode == 2 {
            let eye_rate = if self.first_person { 42.0 } else { 16.0 };
            self.cam_rig.eye = damp_vec3(self.cam_rig.eye, want.eye, eye_rate, dt);
            if !self.first_person
                && let Some(tank_id) = self.world.player().in_tank_id
                && let Some(tank) = self.world.tank_by_id(tank_id)
            {
                let pivot = tank.position + Vec3::new(0.0, 2.85, 0.0);
                self.cam_rig.eye = pull_camera_from_walls(&self.world, pivot, self.cam_rig.eye);
            }
            clamp_camera_above_terrain(&self.world, &mut self.cam_rig.eye, 1.25);
            self.cam_rig.target = want.target;
            self.cam_rig.up = Vec3::Y;
            self.cam_rig.fov_deg = damp(self.cam_rig.fov_deg, want.fov_deg, 9.0, dt);
        } else {
            let p = self.world.player();
            let scoped_eye = p.class == InfantryClass::Marksman && self.ads_factor > 0.45;
            let pivot = p.eye_pos() + p.right_horizontal() * 0.22;
            let pulling_in = !self.first_person
                && !scoped_eye
                && want.eye.distance_squared(pivot) < self.cam_rig.eye.distance_squared(pivot);
            let (xz_r, y_r) = if self.first_person || scoped_eye {
                (45.0, 36.0)
            } else if pulling_in {
                (42.0, 32.0)
            } else {
                (16.0, 12.0)
            };
            self.cam_rig.eye.x = damp(self.cam_rig.eye.x, want.eye.x, xz_r, dt);
            self.cam_rig.eye.z = damp(self.cam_rig.eye.z, want.eye.z, xz_r, dt);
            self.cam_rig.eye.y = damp(self.cam_rig.eye.y, want.eye.y, y_r, dt);
            if !self.first_person && !scoped_eye {
                self.cam_rig.eye = pull_camera_from_walls(&self.world, pivot, self.cam_rig.eye);
            }
            if p.on_cruiser_hangar.is_none() {
                clamp_camera_above_terrain(&self.world, &mut self.cam_rig.eye, 0.65);
            }
            self.cam_rig.target = want.target;
            self.cam_rig.up = Vec3::Y;
            let fov_rate = if p.class == InfantryClass::Marksman {
                12.0
            } else {
                10.0
            };
            self.cam_rig.fov_deg = damp(self.cam_rig.fov_deg, want.fov_deg, fov_rate, dt);
        }

        self.cam_rig.initialized = true;
        self.cam_rig.cam_mode = cam_mode;
        self.cam_rig.was_first_person = self.first_person;
        self.cam_rig.last_anchor_pos = anchor_pos;
        self.cam_rig.last_anchor_yaw = anchor_yaw;
        self.cam_rig.last_anchor_pitch = anchor_pitch;
    }

    #[inline(never)]
    pub(super) fn compute_instant_camera(&self) -> CameraOverride {
        if matches!(
            self.game_phase,
            GamePhase::Title | GamePhase::Lobby | GamePhase::Campaign
        ) {
            let hero = self.world.map.hero_focus_xz;
            if self.world.arch.is_indoor_base {
                // Orbit smoothly inside the generated layout's largest non-hangar hero chamber
                // (never blindly `(0, 0)` since RingComplex has a solid void at the center!).
                let floor_y = self
                    .world
                    .arch
                    .ground_floor_y(hero.x, hero.y)
                    .unwrap_or(crate::world::floorplan::BASE_FLOOR_Y);
                let target = Vec3::new(hero.x, floor_y + 2.4, hero.y);
                let a = self.time * 0.24 - 0.6;
                let desired = Vec3::new(
                    hero.x + a.cos() * 8.4,
                    floor_y + 5.4 + (self.time * 0.45).sin() * 0.8,
                    hero.y + a.sin() * 8.4,
                );
                return CameraOverride::cinematic(
                    pull_camera_from_walls(&self.world, target, desired),
                    target,
                    72.0,
                );
            }
            let focus_y = self.world.map.terrain_height(hero.x, hero.y);
            let a = self.time * 0.14 - 2.25 + self.world.map.axis_yaw;
            let orbit_r = 185.0 * self.world.map.map_size.outdoor_scale().clamp(0.75, 1.35);
            let ex = hero.x + a.cos() * orbit_r;
            let ez = hero.y + a.sin() * orbit_r;
            let ground_clear = self.world.map.terrain_height(ex, ez) + 46.0;
            let ey = (focus_y + 72.0 + (self.time * 0.3).sin() * 10.0).max(ground_clear);
            return CameraOverride::cinematic(
                Vec3::new(ex, ey, ez),
                Vec3::new(hero.x, focus_y + 28.0, hero.y),
                68.0,
            );
        }

        // Cinematic Live Respawn Preview Camera orbiting the selected spawn CP or friendly Flagship
        if self.game_phase == GamePhase::Respawn {
            let a = self.time * 0.22;
            let fi = crate::world::flagship_index(self.world.player().faction);
            if self.selected_spawn_cp == ORBITAL_SPAWN_ID
                && let Some(ship) = self.world.capital_ships.get(fi)
            {
                let c = ship.position;
                return CameraOverride::cinematic(
                    Vec3::new(
                        c.x + a.cos() * 230.0,
                        c.y + 72.0 + (self.time * 0.35).sin() * 14.0,
                        c.z + a.sin() * 230.0,
                    ),
                    c + Vec3::new(0.0, 6.0, 0.0),
                    64.0,
                );
            }
            let cp = self
                .world
                .command_posts
                .get(self.selected_spawn_cp)
                .or_else(|| self.world.command_posts.first())
                .map_or(Vec3::ZERO, |c| c.position);
            if self.world.arch.is_indoor_base {
                return CameraOverride::cinematic(
                    Vec3::new(
                        cp.x + a.cos() * 7.2,
                        cp.y + 4.8 + (self.time * 0.35).sin() * 0.6,
                        cp.z + a.sin() * 7.2,
                    ),
                    cp + Vec3::new(0.0, 1.8, 0.0),
                    68.0,
                );
            }
            let ex = cp.x + a.cos() * 135.0;
            let ez = cp.z + a.sin() * 135.0;
            let clear_y = self.world.map.terrain_height(ex, ez) + 38.0;
            let ey = (cp.y + 68.0 + (self.time * 0.35).sin() * 8.0).max(clear_y);
            return CameraOverride::cinematic(
                Vec3::new(ex, ey, ez),
                cp + Vec3::new(0.0, 14.0, 0.0),
                64.0,
            );
        }

        // Piloting a starfighter
        if let Some(ship_id) = self.world.player().in_ship_id
            && let Some(ship) = self.world.fighter_by_id(ship_id)
        {
            let fwd = ship.rotation.forward();
            let speed_factor = clamp((ship.speed - 140.0) / 240.0, 0.0, 1.0);
            let (eye, target, up) = if self.first_person {
                let e = ship.position + fwd * 2.2 + ship.rotation.up() * 1.15;
                (e, e + fwd * 200.0, ship.rotation.up())
            } else {
                let bank_follow = if self.cam_rig.initialized {
                    self.cam_rig.chase_bank
                } else {
                    ship.visual_bank * 0.22
                };
                let pivot = ship.position + Vec3::Y * 1.5;
                let desired = ship.position - fwd * (20.5 + speed_factor * 6.0) + Vec3::Y * 5.6
                    - ship.rotation.right() * (ship.visual_bank * 2.2);
                let mut e = pull_camera_from_walls(&self.world, pivot, desired);
                if e.y < 1400.0 {
                    clamp_camera_above_terrain(&self.world, &mut e, 2.4);
                }
                (
                    e,
                    ship.position + fwd * 120.0,
                    Quat::from_euler_yxz(ship.yaw, ship.pitch * 0.4, bank_follow).up(),
                )
            };
            return CameraOverride {
                eye,
                target,
                up,
                fov_deg: 66.0 + speed_factor * 12.0,
                reentry_intensity: ship.reentry_intensity,
                speed_factor,
                damage_flash: self.damage_flash,
            };
        }

        // Driving a Hover Tank (3P over-turret chase camera or V -> 1P gunner sight)
        if let Some(tank_id) = self.world.player().in_tank_id
            && let Some(tank) = self.world.tank_by_id(tank_id)
        {
            let aim_pitch = clamp(tank.turret_pitch + self.cam_rig.recoil_pitch, -0.24, 0.50);
            let trot = Quat::from_euler_yxz(tank.turret_yaw, aim_pitch, 0.0);
            let aim = trot.forward();
            let right = trot.right();
            let spd = tank.velocity.xz().length();
            let speed_factor = clamp((spd - 16.0) / 26.0, 0.0, 1.0);
            let recoil_back = clamp(tank.recoil_timer / 0.24, 0.0, 1.0) * 0.65;
            let (eye, target, fov_deg) = if self.first_person {
                let e =
                    tank.position + Vec3::new(0.0, 2.85, 0.0) + aim * (2.2 - recoil_back * 0.35);
                (e, e + aim * 160.0, 58.0 + speed_factor * 4.0)
            } else {
                let pivot = tank.position + Vec3::new(0.0, 2.85, 0.0);
                let desired = tank.position + Vec3::new(0.0, 5.55, 0.0)
                    - aim * (12.2 + speed_factor * 1.8 + recoil_back)
                    + right * 0.70;
                let mut e = pull_camera_from_walls(&self.world, pivot, desired);
                clamp_camera_above_terrain(&self.world, &mut e, 1.45);
                (
                    e,
                    tank.position + Vec3::new(0.0, 2.75, 0.0) + aim * 140.0,
                    66.0 + speed_factor * 6.5 + if tank.boosting { 3.5 } else { 0.0 },
                )
            };
            return CameraOverride {
                eye,
                target,
                up: Vec3::Y,
                fov_deg,
                reentry_intensity: 0.0,
                speed_factor: speed_factor * 0.45,
                damage_flash: self.damage_flash,
            };
        }

        // On foot (infantry 1st/3rd person + Marksman optical eye-height transition)
        let p = self.world.player();
        let aim_pitch = clamp(p.pitch + self.cam_rig.recoil_pitch, -1.32, 1.32);
        let aim = Quat::from_euler_yxz(p.yaw, aim_pitch, 0.0).forward();
        let right = p.right_horizontal();
        let is_marksman = p.class == InfantryClass::Marksman;
        let ads_fov = if is_marksman { 24.0 } else { 48.0 };
        let move_fov = if p.sprinting {
            70.5
        } else if p.dodge_timer > 0.0 {
            69.0
        } else {
            65.0
        };
        let scope_cam_t = if is_marksman {
            smoothstep(0.42, 0.78, self.ads_factor)
        } else {
            0.0
        };
        let horiz_speed = Vec2::new(p.velocity.x, p.velocity.z).length();
        let (bob_x, bob_y) = if p.grounded && horiz_speed > 0.5 && p.dodge_timer <= 0.0 {
            let bob_damp = if is_marksman { 0.95 } else { 0.85 };
            let amp = clamp(horiz_speed / 12.0, 0.0, 1.35) * (1.0 - self.ads_factor * bob_damp);
            (
                p.walk_phase.cos() * 0.02 * amp,
                (p.walk_phase * 2.0).sin().abs() * 0.035 * amp,
            )
        } else {
            (0.0, 0.0)
        };
        let dip = self.cam_rig.landing_dip;
        let eye_1p =
            p.eye_pos() + right * (bob_x * (1.0 - scope_cam_t)) + Vec3::new(0.0, bob_y - dip, 0.0);
        let target_1p = eye_1p + aim * 240.0;
        let (eye, target) = if self.first_person {
            (eye_1p, target_1p)
        } else {
            let pivot = p.eye_pos() + right * 0.22;
            let desired = p.position + Vec3::new(0.0, 2.05 + bob_y - dip, 0.0)
                - aim * lerp(4.2 + self.cam_zoom_offset, 2.7, self.ads_factor)
                + right * (lerp(1.15, 0.85, self.ads_factor) + bob_x);
            let mut e = pull_camera_from_walls(&self.world, pivot, desired);
            if p.on_cruiser_hangar.is_none() {
                clamp_camera_above_terrain(&self.world, &mut e, 0.65);
            }
            let target_3p = p.eye_pos() + aim * 90.0;
            if scope_cam_t > 0.001 {
                (
                    e.lerp(eye_1p, scope_cam_t),
                    target_3p.lerp(target_1p, scope_cam_t),
                )
            } else {
                (e, target_3p)
            }
        };
        CameraOverride {
            eye,
            target,
            up: Vec3::Y,
            fov_deg: lerp(move_fov, ads_fov, self.ads_factor),
            reentry_intensity: 0.0,
            speed_factor: 0.0,
            damage_flash: self.damage_flash,
        }
    }

    pub(super) fn compute_active_camera(&self) -> CameraOverride {
        let mut inst = self.compute_instant_camera();
        if matches!(
            self.game_phase,
            GamePhase::Title | GamePhase::Lobby | GamePhase::Campaign
        ) || !self.cam_rig.initialized
        {
            return inst;
        }
        let cam_mode = self.player_camera_mode();
        if self.cam_rig.cam_mode != cam_mode {
            return inst;
        }
        if cam_mode == 3 {
            if self.cam_rig.eye.distance_squared(inst.eye) < 810_000.0 {
                inst.eye = self.cam_rig.eye;
                inst.target = self.cam_rig.target;
                inst.up = self.cam_rig.up;
                inst.fov_deg = self.cam_rig.fov_deg;
            }
            return inst;
        }
        if self.cam_rig.was_first_person != self.first_person {
            return inst;
        }
        let (anchor_pos, anchor_yaw, anchor_pitch) = self.player_camera_anchor();
        if anchor_pos.distance_squared(self.cam_rig.last_anchor_pos) < 1e-4
            && (anchor_yaw - self.cam_rig.last_anchor_yaw).abs() < 1e-4
            && (anchor_pitch - self.cam_rig.last_anchor_pitch).abs() < 1e-4
        {
            inst.eye = self.cam_rig.eye;
            inst.target = self.cam_rig.target;
            inst.up = self.cam_rig.up;
            inst.fov_deg = self.cam_rig.fov_deg;
        }
        inst
    }
}
